//! Typed execution for a single grouped GT10 Init record.

use std::collections::BTreeSet;

use super::{record, script::GroupedRecord, value};
use crate::api::{Cmd, Ctx, Reply, Store};
use crate::err::Refusal;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum FixtureDiagnostic<'a> {
    OutsideSlice {
        line: usize,
        column: usize,
    },
    DuplicateArgument {
        line: usize,
        column: usize,
        argument: &'a str,
    },
    Value {
        line: usize,
        column: usize,
        argument: &'a str,
        issue: ValueIssue,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ValueIssue {
    NegativeSeed,
    UnsignedWidth,
    EscapedParameterOutsideSlice,
}

#[derive(Debug, PartialEq, Eq)]
enum LoweringError<'a> {
    Fixture(FixtureDiagnostic<'a>),
    Usage(Refusal),
}

pub(super) fn execute<'a>(
    record: &GroupedRecord<'a>,
    store: &mut Store,
) -> Result<Reply, FixtureDiagnostic<'a>> {
    match lower(record) {
        Ok(cmd) => Ok(store.run(&cmd, &Ctx::default())),
        Err(LoweringError::Usage(error)) => Ok(Reply::refused(error)),
        Err(LoweringError::Fixture(error)) => Err(error),
    }
}

fn lower<'a>(record: &GroupedRecord<'a>) -> Result<Cmd, LoweringError<'a>> {
    use record::FieldKind::Argument;

    let line = record.head.scanned.line;
    let outside = |column| LoweringError::Fixture(FixtureDiagnostic::OutsideSlice { line, column });
    let fields = match &record.head.kind {
        record::Kind::Numbered {
            command, fields, ..
        } if command.raw == "Init" => fields,
        record::Kind::Numbered { command, .. } => return Err(outside(command.token.column())),
        record::Kind::Step { marker, .. } => return Err(outside(marker.token.column())),
    };

    let mut keys = BTreeSet::new();
    for field in fields.iter().filter(|field| field.kind == Argument) {
        if !keys.insert(field.key) {
            return Err(LoweringError::Fixture(
                FixtureDiagnostic::DuplicateArgument {
                    line,
                    column: field.cell.token.column(),
                    argument: field.key,
                },
            ));
        }
    }

    // Admit the envelope and require a seed before converting values in source order.
    for field in fields {
        if field.kind != Argument {
            return Err(usage("ctx", "Init requires empty context"));
        }
        match field.key {
            "seed" | "params" => {}
            "tree" | "default_branch" => return Err(outside(field.cell.token.column())),
            key => return Err(usage(key, "unknown Init argument")),
        }
    }

    let values = || fields.iter().zip(&record.values);
    if !values()
        .any(|(field, parsed)| field.key == "seed" && parsed.nodes[0].kind != value::Kind::Null)
    {
        return Err(usage("seed", "Init requires a seed"));
    }

    let mut seed = 0;
    let mut params = Vec::new();
    for (field, parsed) in values() {
        match field.key {
            "seed" => seed = lower_seed(parsed)?,
            "params" => params = lower_params(parsed)?,
            _ => unreachable!("Init field passed shape admission"),
        }
    }
    Ok(Cmd::Init {
        seed,
        params,
        default_branch: None,
        tree: None,
    })
}

fn lower_seed<'a>(parsed: &value::LocatedValue<'a>) -> Result<u64, LoweringError<'a>> {
    let root = &parsed.nodes[0];
    if root.kind != value::Kind::Integer {
        return Err(usage("seed", "Init seed must be an integer"));
    }
    let located = |issue| {
        LoweringError::Fixture(FixtureDiagnostic::Value {
            line: parsed.line,
            column: root.span.start + 1,
            argument: "seed",
            issue,
        })
    };
    let raw = parsed.raw(root.span.clone());
    if let Some(magnitude) = raw.strip_prefix('-') {
        return if magnitude.bytes().all(|byte| byte == b'0') {
            Ok(0)
        } else {
            Err(located(ValueIssue::NegativeSeed))
        };
    }
    raw.parse().map_err(|_| located(ValueIssue::UnsignedWidth))
}

fn lower_params<'a>(parsed: &value::LocatedValue<'a>) -> Result<Vec<String>, LoweringError<'a>> {
    use value::Kind::{Array, Null, Quoted};

    let root = &parsed.nodes[0];
    let mut params = Vec::new();
    match root.kind {
        Null => return Ok(params),
        Array => {}
        _ => return Err(usage("params", "Init params must be an array")),
    }

    let mut next = 1;
    while next < root.subtree_end {
        let node = &parsed.nodes[next];
        if node.kind != Quoted {
            return Err(usage(
                "params",
                "Init params elements must be quoted strings",
            ));
        }
        let quoted = parsed.raw(node.span.clone());
        let interior = &quoted[1..quoted.len() - 1];
        if let Some(backslash) = interior.find('\\') {
            return Err(LoweringError::Fixture(FixtureDiagnostic::Value {
                line: parsed.line,
                column: node.span.start + 2 + backslash,
                argument: "params",
                issue: ValueIssue::EscapedParameterOutsideSlice,
            }));
        }
        params.push(interior.to_owned());
        next = node.subtree_end;
    }
    Ok(params)
}

fn usage(argument: &str, detail: &str) -> LoweringError<'static> {
    LoweringError::Usage(Refusal::usage_arg(argument, detail))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Ctx, Data, Outcome};
    use crate::err::Kv;
    use crate::suite::gt10::{Kind, LocatedLine, Payload, parse, script, value};

    const EXTENT: &str = "store.log-extent-bytes";
    const INLINE: &str = "store.commit.inline-max-bytes";

    fn with_script(rows: &[&str], check: impl FnOnce(&[LocatedLine<'_>])) {
        let bytes = format!(
            "# synthetic Init\n%% case synthetic\n%% script\n{}\n%% end\n",
            rows.join("\n")
        );
        let frames = parse(bytes.as_bytes()).expect("synthetic case must frame");
        assert_eq!(frames.comments[0].line, 1);
        assert_eq!(frames.cases[0].line, 2);
        let directive = &frames.cases[0].directives[0];
        assert_eq!((directive.kind, directive.line), (Kind::Script, 3));
        let Payload::Block(lines) = &directive.payload else {
            panic!("expected Script block");
        };
        assert_eq!(
            lines
                .iter()
                .map(|row| (row.line, row.text))
                .collect::<Vec<_>>(),
            rows.iter()
                .enumerate()
                .map(|(i, row)| (i + 4, *row))
                .collect::<Vec<_>>()
        );
        check(lines);
    }

    fn with_group(rows: &[&str], check: impl FnOnce(&[GroupedRecord<'_>])) {
        with_script(rows, |lines| {
            let prepared = script::PreparedScript::new(lines);
            let records = prepared.group().expect("synthetic rows must group");
            assert_eq!(records.len(), rows.len());
            for (record, line) in records.iter().zip(lines) {
                let scan = record.head.scanned;
                assert_eq!((scan.line, scan.text), (line.line, line.text));
                assert!(record.literal.is_none());
                assert!(record.statements.is_empty());
                match &record.head.kind {
                    record::Kind::Numbered {
                        ordinal,
                        command,
                        fields,
                        ..
                    } => {
                        let (number, rest) = line.text.split_once(' ').unwrap();
                        let name = rest.split(' ').next().unwrap();
                        assert_eq!((ordinal.raw, ordinal.token.column()), (number, 1));
                        assert_eq!(
                            (command.raw, command.token.column()),
                            (name, number.len() + 2)
                        );
                        assert_eq!(fields.len(), record.values.len());
                        let mut start = number.len() + 1 + name.len();
                        for (field, value) in fields.iter().zip(&record.values) {
                            start += 1;
                            assert_eq!(field.cell.token.column(), start + 1);
                            assert_eq!(
                                field.cell.raw,
                                &line.text[start..start + field.cell.raw.len()]
                            );
                            assert_eq!(
                                field.cell.raw.split_once('='),
                                Some((field.key, field.value))
                            );
                            let node = &value.nodes[0];
                            assert_eq!(value.line, line.line);
                            assert_eq!(node.span.start, start + field.key.len() + 1);
                            assert_eq!(value.raw(node.span.clone()), field.value);
                            start += field.cell.raw.len();
                        }
                    }
                    record::Kind::Step { marker, .. } => {
                        assert_eq!((marker.raw, marker.token.column()), ("-", 1));
                        assert!(record.values.is_empty());
                    }
                }
            }
            check(&records);
        });
    }

    fn native_cmd(seed: u64, params: &[&str]) -> Cmd {
        Cmd::Init {
            seed,
            params: params.iter().map(|param| (*param).into()).collect(),
            default_branch: None,
            tree: None,
        }
    }

    fn native_run(store: &mut Store, cmd: &Cmd) -> Reply {
        store.run(cmd, &Ctx::default())
    }

    fn pin_initialized(store: &Store, reply: &Reply, seed: u64, n: u64) {
        assert_eq!((reply.outcome, reply.exit), (Outcome::Ok, 0));
        assert_eq!(reply.branch.as_deref(), Some("main"));
        assert_eq!(
            (reply.rev, reply.commit, reply.rev_new),
            (Some(0), None, None)
        );
        assert!(reply.error.is_none());
        let Data::Init(id, init, config) = &reply.data else {
            panic!("expected native Init data");
        };
        assert_ne!(*id, [0; 16]);
        assert_eq!(init.len(), 3);
        let fixed = store.inited.as_ref().unwrap();
        assert_eq!((store.n, fixed.seed, fixed.store_id), (n, seed, *id));
        assert_eq!((&fixed.init, &fixed.config), (init, config));
        assert_eq!(store.commit_seq, 0);
        assert_eq!(store.dag.refs.len(), 1);
        let main = &store.dag.refs[&0];
        assert_eq!((main.id, main.name.as_str(), main.tip), (0, "main", None));
    }

    fn is_empty_at(store: &Store, n: u64) -> bool {
        store.n == n && store.inited.is_none() && store.dag.refs.is_empty() && store.commit_seq == 0
    }

    fn pin_refusal<'a>(reply: &'a Reply, code: &str) -> &'a crate::err::Refusal {
        assert_eq!((reply.outcome, reply.exit), (Outcome::Refused, 2));
        assert_eq!(reply.data, Data::None);
        let error = reply.error.as_ref().unwrap();
        assert_eq!((error.code.as_str(), error.exit), (code, 2));
        error
    }

    #[derive(Default)]
    struct Observations {
        mismatches: Vec<String>,
    }

    impl Observations {
        fn check(&mut self, matched: bool, label: &str, detail: std::fmt::Arguments<'_>) {
            if matched {
                eprintln!("U154 observation {label}: matched");
            } else {
                eprintln!("U154 observation {label}: {detail}");
                self.mismatches.push(label.into());
            }
        }

        fn reply<'a>(
            &mut self,
            label: &str,
            grouped: Result<Reply, FixtureDiagnostic<'a>>,
            native: &Reply,
        ) -> Option<Reply> {
            self.check(
                grouped.as_ref().is_ok_and(|reply| reply == native),
                label,
                format_args!(
                    "expected typed {:?}/{}; got {grouped:?}",
                    native.outcome, native.exit
                ),
            );
            grouped.ok().filter(|reply| reply == native)
        }

        fn finish(self) {
            assert!(
                self.mismatches.is_empty(),
                "GT10 Init projection mismatch in {:?}",
                self.mismatches
            );
        }
    }

    #[test]
    fn executes_grouped_init_with_strings() {
        let rows = [
            r#"1 Init seed=41 params=["store.log-extent-bytes=64KiB","store.commit.inline-max-bytes=4KiB"] => bootstrap"#,
        ];
        with_group(&rows, |grouped| {
            let entry = &grouped[0];
            let record::Kind::Numbered {
                capture: Some(capture),
                ..
            } = &entry.head.kind
            else {
                panic!("expected retained capture");
            };
            assert_eq!(capture.label.raw, "bootstrap");
            assert_eq!(capture.label.token.column(), 96);
            let cmd = native_cmd(
                41,
                &[
                    "store.log-extent-bytes=64KiB",
                    "store.commit.inline-max-bytes=4KiB",
                ],
            );
            let mut native = Store::new();
            let control = native_run(&mut native, &cmd);
            pin_initialized(&native, &control, 41, 1);
            let Data::Init(_, init, config) = &control.data else {
                unreachable!()
            };
            assert_eq!(init[EXTENT], 65_536);
            assert_eq!(config.len(), 1);
            assert!(config.contains_key(INLINE));
            eprintln!(
                "U154 native compatible line 4: Ok/0 main rev=0 no commit extent=65536 inline={}",
                config[INLINE]
            );
            let mut store = Store::new();
            let mut seen = Observations::default();
            if let Some(reply) =
                seen.reply("compatible line 4", execute(entry, &mut store), &control)
            {
                pin_initialized(&store, &reply, 41, 1);
            }
            seen.finish();
            assert_eq!(lower(entry).unwrap(), cmd);
        });
        with_group(
            &[r#"1 Init seed=41 params=["X=$literal c@9 = text "]"#],
            |grouped| {
                assert_eq!(
                    lower(&grouped[0]).unwrap(),
                    native_cmd(41, &["X=$literal c@9 = text "])
                );
            },
        );
    }

    #[test]
    fn defaults_optional_params_and_preserves_seed_limits() {
        let inputs = [
            ("omitted", "1 Init seed=0", 0),
            ("null", "1 Init params=null seed=0", 0),
            ("empty array", "1 Init seed=0 params=[]", 0),
            ("maximum", "1 Init seed=18446744073709551615", u64::MAX),
            ("leading zeros", "1 Init seed=00041", 41),
            ("negative zero", "1 Init seed=-0", 0),
        ];
        let mut seen = Observations::default();
        for (label, row, seed) in inputs {
            with_group(&[row], |grouped| {
                let cmd = native_cmd(seed, &[]);
                let mut native = Store::new();
                let control = native_run(&mut native, &cmd);
                pin_initialized(&native, &control, seed, 1);
                assert!(native.inited.as_ref().unwrap().config.is_empty());
                eprintln!("U154 native {label} line 4: Ok/0 seed={seed}, empty config");
                let mut store = Store::new();
                if let Some(reply) = seen.reply(label, execute(&grouped[0], &mut store), &control) {
                    pin_initialized(&store, &reply, seed, 1);
                }
            });
        }
        seen.finish();

        for (_, row, seed) in inputs {
            with_group(&[row], |grouped| {
                assert_eq!(lower(&grouped[0]).unwrap(), native_cmd(seed, &[]));
            });
        }
    }

    #[test]
    fn passes_through_invalid_configuration_refusal() {
        let mut native = Store::new();
        let alone = native_run(
            &mut native,
            &native_cmd(51, &["store.log-extent-bytes=1KiB"]),
        );
        assert_eq!(
            pin_refusal(&alone, "config_value").get_str("key"),
            Some(EXTENT)
        );
        assert!(is_empty_at(&native, 1));
        let retry = native_run(&mut native, &native_cmd(52, &[]));
        pin_initialized(&native, &retry, 52, 2);
        eprintln!(
            "U154 native invalid then retry: line 4 Refused/2 config_value key={EXTENT}, line 5 Ok/0"
        );

        let orders = [
            (
                "log-first line 4",
                r#"1 Init seed=53 params=["store.log-extent-bytes=1KiB","store.commit.inline-max-bytes=1KiB"]"#,
                native_cmd(53, &["store.log-extent-bytes=1KiB", "store.commit.inline-max-bytes=1KiB"]),
                EXTENT,
            ),
            (
                "inline-first line 4",
                r#"1 Init seed=53 params=["store.commit.inline-max-bytes=1KiB","store.log-extent-bytes=1KiB"]"#,
                native_cmd(53, &["store.commit.inline-max-bytes=1KiB", "store.log-extent-bytes=1KiB"]),
                INLINE,
            ),
        ].map(|(label, row, cmd, key)| {
            let mut native = Store::new();
            let control = native_run(&mut native, &cmd);
            let error = pin_refusal(&control, "config_value");
            assert_eq!(error.get_str("key"), Some(key));
            assert_eq!(error.key_names(), ["key"]);
            assert!(is_empty_at(&native, 1));
            eprintln!("U154 native {label}: Refused/2 config_value key={key}; n=1 uninitialized and ref-free");
            (label, row, control)
        });

        let mut seen = Observations::default();
        with_group(
            &[
                r#"1 Init seed=51 params=["store.log-extent-bytes=1KiB"]"#,
                "2 Init seed=52",
            ],
            |grouped| {
                let mut store = Store::new();
                let grouped_alone = execute(&grouped[0], &mut store);
                seen.reply("invalid extent line 4", grouped_alone, &alone);
                seen.check(
                    is_empty_at(&store, 1),
                    "invalid extent state",
                    format_args!("expected n=1 and empty Store, n={}", store.n),
                );
                let grouped_retry = execute(&grouped[1], &mut store);
                if let Some(reply) = seen.reply("retry line 5", grouped_retry, &retry) {
                    pin_initialized(&store, &reply, 52, 2);
                }
            },
        );
        for (label, row, control) in orders {
            with_group(&[row], |grouped| {
                let mut store = Store::new();
                seen.reply(label, execute(&grouped[0], &mut store), &control);
                seen.check(
                    is_empty_at(&store, 1),
                    label,
                    format_args!("expected n=1 and empty Store, n={}", store.n),
                );
            });
        }
        seen.finish();
    }

    #[test]
    fn passes_through_repeated_init_refusal() {
        with_group(&["1 Init seed=61", "2 Init seed=62"], |grouped| {
            let mut native = Store::new();
            let first = native_run(&mut native, &native_cmd(61, &[]));
            pin_initialized(&native, &first, 61, 1);
            let second = native_run(&mut native, &native_cmd(62, &[]));
            assert_eq!(
                pin_refusal(&second, "usage").get("argument"),
                Some(&Kv::Null)
            );
            pin_initialized(&native, &first, 61, 2);
            eprintln!(
                "U154 native same-store repeat: line 4 Ok/0 seed=61, line 5 Refused/2 usage argument=null, n=2 retained seed=61"
            );
            let mut seen = Observations::default();
            let mut store = Store::new();
            let grouped_first = seen.reply(
                "first Init line 4",
                execute(&grouped[0], &mut store),
                &first,
            );
            if let Some(reply) = &grouped_first {
                pin_initialized(&store, reply, 61, 1);
            }
            let grouped_second = seen.reply(
                "repeated Init line 5",
                execute(&grouped[1], &mut store),
                &second,
            );
            if let (Some(first), Some(_)) = (grouped_first, grouped_second) {
                pin_initialized(&store, &first, 61, 2);
            }
            seen.finish();
        });
    }

    #[test]
    fn refuses_invalid_envelopes_before_store_dispatch() {
        let rows = [
            ("missing seed", "1 Init", "seed"),
            ("null seed", "1 Init seed=null", "seed"),
            ("quoted seed", r#"1 Init seed="1""#, "seed"),
            ("context", "1 Init seed=1 @actor=persona", "ctx"),
            (
                "context null then negative",
                "1 Init @actor=null seed=-1",
                "ctx",
            ),
            (
                "negative then context null",
                "1 Init seed=-1 @actor=null",
                "ctx",
            ),
            ("unknown key", "1 Init seed=1 extra=null", "extra"),
            ("unknown then negative", "1 Init extra=1 seed=-1", "extra"),
            ("negative then unknown", "1 Init seed=-1 extra=1", "extra"),
            (
                "scalar params",
                r#"1 Init seed=1 params="key=value""#,
                "params",
            ),
            ("non-string element", "1 Init seed=1 params=[1]", "params"),
            ("null element", "1 Init seed=1 params=[null]", "params"),
            (
                "trailing null element",
                r#"1 Init seed=1 params=["store.commit.inline-max-bytes=4KiB",null]"#,
                "params",
            ),
            (
                "nested array",
                r#"1 Init seed=1 params=[["store.commit.inline-max-bytes=4KiB"]]"#,
                "params",
            ),
            (
                "trailing nested array",
                r#"1 Init seed=1 params=["store.commit.inline-max-bytes=4KiB",["store.commit.inline-max-bytes=4KiB"]]"#,
                "params",
            ),
        ];
        let mut seen = Observations::default();
        for (label, row, arg) in rows {
            with_group(&[row], |grouped| {
                let mut store = Store::new();
                let result = execute(&grouped[0], &mut store);
                let is_usage = result.as_ref().is_ok_and(|reply| {
                    reply.outcome == Outcome::Refused
                        && reply.exit == 2
                        && reply.data == Data::None
                        && reply.error.as_ref().is_some_and(|error| {
                            error.code == "usage"
                                && error.exit == 2
                                && error.get_str("argument") == Some(arg)
                        })
                });
                seen.check(
                    is_usage,
                    label,
                    format_args!("expected usage/2 argument={arg}; got {result:?}"),
                );
                seen.check(
                    is_empty_at(&store, 0),
                    label,
                    format_args!("expected n=0 and empty Store, n={}", store.n),
                );
                let followup = native_run(&mut store, &native_cmd(71, &[]));
                let successful = matches!(followup.data, Data::Init(..));
                seen.check(
                    successful,
                    label,
                    format_args!(
                        "native follow-up expected Ok/0; got {:?}/{}",
                        followup.outcome, followup.exit
                    ),
                );
                if successful {
                    pin_initialized(&store, &followup, 71, 1);
                    eprintln!("U154 native followup after {label} line 4: Ok/0 n=1");
                }
            });
        }
        seen.finish();
    }

    #[test]
    fn locates_out_of_slice_and_value_diagnostics() {
        use FixtureDiagnostic::{DuplicateArgument, OutsideSlice, Value};
        use ValueIssue::{EscapedParameterOutsideSlice, NegativeSeed, UnsignedWidth};

        let escaped = r#"1 Init seed=1 params=["\u0073tore.commit.inline-max-bytes=4KiB"]"#;
        let cases: &[(&str, &[&str], usize, FixtureDiagnostic<'_>)] = &[
            (
                "negative",
                &["1 Init seed=-1"],
                0,
                Value {
                    line: 4,
                    column: 13,
                    argument: "seed",
                    issue: NegativeSeed,
                },
            ),
            (
                "negative too wide",
                &["1 Init seed=-18446744073709551616"],
                0,
                Value {
                    line: 4,
                    column: 13,
                    argument: "seed",
                    issue: NegativeSeed,
                },
            ),
            (
                "unsigned too wide",
                &["1 Init seed=18446744073709551616"],
                0,
                Value {
                    line: 4,
                    column: 13,
                    argument: "seed",
                    issue: UnsignedWidth,
                },
            ),
            (
                "other numbered command",
                &["1 Tx"],
                0,
                OutsideSlice { line: 4, column: 3 },
            ),
            (
                "step",
                &["- ImageMergeOurs repo=r ref=b other=c author=a"],
                0,
                OutsideSlice { line: 4, column: 1 },
            ),
            (
                "second seed",
                &["1 Init seed=1 seed=2"],
                0,
                DuplicateArgument {
                    line: 4,
                    column: 15,
                    argument: "seed",
                },
            ),
            (
                "tree null",
                &["1 Init seed=1 tree=null"],
                0,
                OutsideSlice {
                    line: 4,
                    column: 15,
                },
            ),
            (
                "default branch null",
                &["1 Init seed=1 default_branch=null"],
                0,
                OutsideSlice {
                    line: 4,
                    column: 15,
                },
            ),
            (
                "escaped parameter",
                &[escaped],
                0,
                Value {
                    line: 4,
                    column: 24,
                    argument: "params",
                    issue: EscapedParameterOutsideSlice,
                },
            ),
            (
                "later physical row",
                &["1 Tx", "9 Init seed=-1"],
                1,
                Value {
                    line: 5,
                    column: 13,
                    argument: "seed",
                    issue: NegativeSeed,
                },
            ),
            (
                "repeated null params",
                &["1 Init params=[] params=null seed=-1"],
                0,
                DuplicateArgument {
                    line: 4,
                    column: 18,
                    argument: "params",
                },
            ),
        ];

        let mut seen = Observations::default();
        for (label, rows, index, expected) in cases {
            with_group(rows, |grouped| {
                let entry = &grouped[*index];
                if rows[*index] == escaped {
                    let parameter = &entry.values[1];
                    let node = &parameter.nodes[1];
                    assert_eq!(
                        (parameter.line, node.kind, node.span.start + 1),
                        (4, value::Kind::Quoted, 23)
                    );
                    assert_eq!(
                        parameter.raw(node.span.clone()),
                        r#""\u0073tore.commit.inline-max-bytes=4KiB""#
                    );
                }
                let mut store = Store::new();
                let result = execute(entry, &mut store);
                seen.check(
                    result.as_ref().err() == Some(expected),
                    label,
                    format_args!("expected {expected:?}; got {result:?}"),
                );
                seen.check(
                    is_empty_at(&store, 0),
                    label,
                    format_args!("expected n=0 and empty Store, n={}", store.n),
                );
            });
        }
        seen.finish();
    }

    #[test]
    fn retains_upstream_grouping_diagnostics() {
        with_script(&[r#"1 Init seed=1 params=["bad\q"]"#], |lines| {
            let prepared = script::PreparedScript::new(lines);
            let actual = prepared.group().unwrap_err();
            assert_eq!(
                actual,
                script::Diagnostic::Value(value::Diagnostic {
                    line: 4,
                    column: 27,
                    issue: value::Issue::MalformedEscape,
                })
            );
            eprintln!("U154 upstream {actual:?}");
        });
        with_script(&["1 Init seed=1", "  create as=n kind=note"], |lines| {
            let prepared = script::PreparedScript::new(lines);
            let actual = prepared.group().unwrap_err();
            assert_eq!(
                actual,
                script::Diagnostic::Grouping {
                    line: 5,
                    column: 3,
                    issue: script::Issue::NoEligibleOwner,
                }
            );
            eprintln!("U154 upstream {actual:?}");
        });
    }
}
