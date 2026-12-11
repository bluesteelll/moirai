//! Typed execution for a single grouped GT10 EnvClock record.

use std::collections::BTreeSet;

use super::{record, script::GroupedRecord, value};
use crate::api::{Cmd, Ctx, Reply, Store};
use crate::clock::EnvClock;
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
    SignedWidth,
    UnsignedWidth,
    NegativeAdvance,
    BootModeDomain,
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
        Ok(args) => Ok(store.run(&Cmd::EnvClock(args), &Ctx::default())),
        Err(LoweringError::Usage(error)) => Ok(Reply::refused(error)),
        Err(LoweringError::Fixture(error)) => Err(error),
    }
}

fn lower<'a>(record: &GroupedRecord<'a>) -> Result<EnvClock, LoweringError<'a>> {
    use record::FieldKind::Argument;
    use value::Kind::{Boolean, Integer, Null, Quoted, Word};

    let line = record.head.scanned.line;
    let outside = |column| LoweringError::Fixture(FixtureDiagnostic::OutsideSlice { line, column });
    let fields = match &record.head.kind {
        record::Kind::Numbered {
            command, fields, ..
        } if command.raw == "EnvClock" => fields,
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

    // Admit the shape before converting any values.
    for field in fields {
        if field.kind != Argument {
            return Err(usage("ctx", "EnvClock requires empty context"));
        }
        if !matches!(
            field.key,
            "set_wall_ms" | "step_ms" | "advance_ms" | "reboot" | "boot_mode"
        ) {
            return Err(usage(field.key, "unknown EnvClock argument"));
        }
    }

    let mut args = EnvClock::default();
    for (field, parsed) in fields.iter().zip(&record.values) {
        let argument = field.key;
        let root = &parsed.nodes[0];
        let raw = || parsed.raw(root.span.clone());
        let located = |issue| {
            LoweringError::Fixture(FixtureDiagnostic::Value {
                line: parsed.line,
                column: root.span.start + 1,
                argument,
                issue,
            })
        };
        let signed = || {
            raw()
                .parse::<i64>()
                .map_err(|_| located(ValueIssue::SignedWidth))
        };
        match (argument, root.kind) {
            (_, Null) => {}
            ("set_wall_ms", Integer) => args.set_wall_ms = Some(signed()?),
            ("step_ms", Integer) => args.step_ms = Some(signed()?),
            ("advance_ms", Integer) => {
                args.advance_ms = Some(parse_advance(raw()).map_err(located)?)
            }
            ("reboot", Boolean(value)) => args.reboot = value,
            ("boot_mode", Word | Quoted) => {
                let mode = raw();
                let matches = |name| match root.kind {
                    Quoted => quoted_is(mode, name),
                    _ => mode == name,
                };
                args.boot_unknown = Some(if matches("known") {
                    false
                } else if matches("unknown") {
                    true
                } else {
                    return Err(located(ValueIssue::BootModeDomain));
                });
            }
            _ => return Err(usage(argument, "EnvClock argument has the wrong type")),
        }
    }
    Ok(args)
}

fn usage(argument: &str, detail: &str) -> LoweringError<'static> {
    LoweringError::Usage(Refusal::usage_arg(argument, detail))
}

fn parse_advance(raw: &str) -> Result<u64, ValueIssue> {
    if let Some(magnitude) = raw.strip_prefix('-') {
        return if magnitude.bytes().all(|byte| byte == b'0') {
            Ok(0)
        } else {
            Err(ValueIssue::NegativeAdvance)
        };
    }
    raw.parse().map_err(|_| ValueIssue::UnsignedWidth)
}

// The value parser has already validated the quotes and escape syntax. The
// letters in both names can be written literally or as Unicode escapes.
fn quoted_is(raw: &str, name: &str) -> bool {
    let mut text = &raw[1..raw.len() - 1];
    for letter in name.chars() {
        if let Some(escaped) = text.strip_prefix("\\u") {
            let (hex, tail) = escaped.split_at(4);
            if u16::from_str_radix(hex, 16).ok() != Some(letter as u16) {
                return false;
            }
            text = tail;
        } else if let Some(tail) = text.strip_prefix(letter) {
            text = tail;
        } else {
            return false;
        }
    }
    text.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Data, Outcome};
    use crate::suite::gt10::{LocatedLine, script};

    const INITIAL: (i64, bool, u64, u64) = (1_790_000_000_000, true, 1, 1_000_000_000);
    const ALL_NULL: &str =
        "6 EnvClock set_wall_ms=null step_ms=null advance_ms=null reboot=null boot_mode=null";

    fn located_rows<'a>(texts: &[&'a str]) -> Vec<LocatedLine<'a>> {
        texts
            .iter()
            .enumerate()
            .map(|(index, text)| LocatedLine {
                line: index + 3,
                text,
            })
            .collect()
    }

    fn with_record<T>(text: &str, check: impl FnOnce(&GroupedRecord<'_>) -> T) -> T {
        let lines = located_rows(&[text]);
        let prepared = script::PreparedScript::new(&lines);
        let records = prepared.group().unwrap();
        let [record] = records.as_slice() else {
            panic!("expected exactly one grouped record");
        };
        check(record)
    }

    fn direct(store: &mut Store, args: EnvClock) -> Reply {
        store.run(&Cmd::EnvClock(args), &Ctx::default())
    }

    fn probe(store: &mut Store) -> Reply {
        direct(store, EnvClock::default())
    }

    fn assert_clock(reply: &Reply, expected: (i64, bool, u64, u64)) -> u64 {
        assert_eq!(
            (reply.outcome, reply.exit, &reply.error),
            (Outcome::Ok, 0, &None)
        );
        let Data::Clock(wall, known, boot, hash, boot_ns) = reply.data else {
            panic!("expected Clock data, got {:?}", reply.data);
        };
        assert_eq!((wall, known, boot, boot_ns), expected);
        if known {
            assert_ne!(hash, 0);
        } else {
            assert_eq!(hash, 0);
        }
        hash
    }

    #[test]
    fn executes_env_clock_in_order_before_init() {
        let lines = located_rows(&[
            "1 EnvClock",
            "2 EnvClock set_wall_ms=-10 step_ms=-3 advance_ms=2",
            r#"3 EnvClock step_ms=4 boot_mode="un\u006bnown""#,
            "4 EnvClock advance_ms=5 => clock_tag",
            "5 EnvClock reboot=true boot_mode=known",
            ALL_NULL,
        ]);
        let prepared = script::PreparedScript::new(&lines);
        let records = prepared.group().unwrap();
        let typed = [
            EnvClock::default(),
            EnvClock {
                set_wall_ms: Some(-10),
                step_ms: Some(-3),
                advance_ms: Some(2),
                ..EnvClock::default()
            },
            EnvClock {
                step_ms: Some(4),
                boot_unknown: Some(true),
                ..EnvClock::default()
            },
            EnvClock {
                advance_ms: Some(5),
                ..EnvClock::default()
            },
            EnvClock {
                reboot: true,
                boot_unknown: Some(false),
                ..EnvClock::default()
            },
            EnvClock::default(),
        ];
        let pins = [
            INITIAL,
            (-11, true, 1, 1_002_000_000),
            (-7, false, 1, 1_002_000_000),
            (-2, false, 1, 1_002_000_000),
            (-2, true, 2, 1_000_000_000),
            (-2, true, 2, 1_000_000_000),
        ];
        assert_eq!(records.len(), pins.len());
        let mut store = Store::new();
        let mut control = Store::new();
        let hashes: Vec<_> = records
            .iter()
            .zip(typed)
            .zip(pins)
            .map(|((record, args), pin)| {
                let reply = execute(record, &mut store).unwrap();
                let hash = assert_clock(&reply, pin);
                assert_eq!(reply, direct(&mut control, args));
                hash
            })
            .collect();
        let [
            boot_one,
            also_boot_one,
            zero,
            also_zero,
            boot_two,
            also_boot_two,
        ] = hashes.as_slice()
        else {
            panic!("expected six replies");
        };
        assert_eq!(boot_one, also_boot_one);
        assert_eq!((*zero, *also_zero), (0, 0));
        assert_eq!(boot_two, also_boot_two);
        assert_ne!(boot_one, boot_two);
        let record::Kind::Numbered {
            capture: Some(capture),
            ..
        } = &records[3].head.kind
        else {
            panic!("expected capture to remain available");
        };
        assert_eq!(capture.label.raw, "clock_tag");
    }

    #[test]
    fn lowers_env_clock_optional_values_at_integer_limits() {
        let lines = located_rows(&[
            r#"1 EnvClock set_wall_ms=-9223372036854775808 step_ms=9223372036854775807 advance_ms=18446744073709551615 reboot=false boot_mode="known""#,
            "2 EnvClock set_wall_ms=-0000000000000000000000000000000010 step_ms=0000000000000000000000000000000003 advance_ms=0000000000000000000000000000000002",
            "3 EnvClock step_ms=-0 advance_ms=-0000000000000000000000000000000000",
            "4 EnvClock advance_ms=0000000000000000000000000000000000",
            "5 EnvClock advance_ms=-0",
            ALL_NULL,
            "7 EnvClock",
        ]);
        let prepared = script::PreparedScript::new(&lines);
        let records = prepared.group().unwrap();
        let typed = [
            EnvClock {
                set_wall_ms: Some(i64::MIN),
                step_ms: Some(i64::MAX),
                advance_ms: Some(u64::MAX),
                reboot: false,
                boot_unknown: Some(false),
            },
            EnvClock {
                set_wall_ms: Some(-10),
                step_ms: Some(3),
                advance_ms: Some(2),
                ..EnvClock::default()
            },
            EnvClock {
                step_ms: Some(0),
                advance_ms: Some(0),
                ..EnvClock::default()
            },
            EnvClock {
                advance_ms: Some(0),
                ..EnvClock::default()
            },
            EnvClock {
                advance_ms: Some(0),
                ..EnvClock::default()
            },
            EnvClock::default(),
            EnvClock::default(),
        ];
        assert_eq!(records.len(), typed.len());
        for (record, args) in records.iter().zip(&typed) {
            assert_eq!(
                &lower(record).unwrap(),
                args,
                "{}",
                record.head.scanned.text
            );
        }

        // Dispatch only the ordinary magnitudes and zeros.
        let mut store = Store::new();
        let mut control = Store::new();
        let mut boot_one = None;
        for (record, args) in records[1..4].iter().zip(&typed[1..4]) {
            let reply = execute(record, &mut store).unwrap();
            let hash = assert_clock(&reply, (-5, true, 1, 1_002_000_000));
            assert_eq!(hash, *boot_one.get_or_insert(hash));
            assert_eq!(reply, direct(&mut control, args.clone()));
        }

        for (argument, raw, column, issue) in [
            (
                "set_wall_ms",
                "-9223372036854775809",
                24,
                ValueIssue::SignedWidth,
            ),
            (
                "step_ms",
                "9223372036854775808",
                20,
                ValueIssue::SignedWidth,
            ),
            (
                "advance_ms",
                "18446744073709551616",
                23,
                ValueIssue::UnsignedWidth,
            ),
            ("advance_ms", "-1", 23, ValueIssue::NegativeAdvance),
            ("boot_mode", r#""maybe""#, 22, ValueIssue::BootModeDomain),
        ] {
            with_record(&format!("1 EnvClock {argument}={raw}"), |record| {
                assert_eq!(
                    lower(record),
                    Err(LoweringError::Fixture(FixtureDiagnostic::Value {
                        line: 3,
                        column,
                        argument,
                        issue,
                    }))
                );
            });
        }
    }

    #[test]
    fn refuses_bad_env_clock_calls_without_changing_the_clock() {
        for (token, argument) in [
            ("future=null", "future"),
            ("@agent=null", "ctx"),
            ("@env.MODE=agent", "ctx"),
            (r#"set_wall_ms="1""#, "set_wall_ms"),
            ("step_ms=1.5", "step_ms"),
            ("advance_ms=[1]", "advance_ms"),
            (r#"reboot="true""#, "reboot"),
            ("boot_mode=1", "boot_mode"),
            ("advance_ms=c@2", "advance_ms"),
        ] {
            let mut store = Store::new();
            let initial = probe(&mut store);
            let boot_one = assert_clock(&initial, INITIAL);
            let (setting, wall) = if argument == "set_wall_ms" {
                ("step_ms=7", INITIAL.0 + 7)
            } else {
                ("set_wall_ms=7", 7)
            };
            let refused = with_record(&format!("1 EnvClock {setting} {token}"), |record| {
                execute(record, &mut store).unwrap()
            });
            assert_eq!(refused.outcome, Outcome::Refused, "{token}");
            assert_eq!(refused.exit, 2, "{token}");
            assert_eq!(refused.data, Data::None, "{token}");
            let error = refused.error.unwrap();
            assert_eq!(error.code, "usage", "{token}");
            assert_eq!(error.get_str("argument"), Some(argument), "{token}");
            assert_eq!(probe(&mut store), initial, "{token}");

            let changed = with_record(&format!("1 EnvClock {setting}"), |record| {
                execute(record, &mut store).unwrap()
            });
            assert_eq!(assert_clock(&changed, (wall, true, 1, INITIAL.3)), boot_one);
            assert_eq!(probe(&mut store), changed);
        }

        let mut mismatches = Vec::new();
        for (text, argument) in [
            ("1 EnvClock advance_ms=-1 @agent=null", "ctx"),
            ("1 EnvClock @agent=null advance_ms=-1", "ctx"),
            ("1 EnvClock advance_ms=-1 future=null", "future"),
            ("1 EnvClock future=null advance_ms=-1", "future"),
        ] {
            let mut store = Store::new();
            let initial = probe(&mut store);
            with_record(text, |record| match execute(record, &mut store) {
                Ok(reply)
                    if reply.outcome == Outcome::Refused
                        && reply.exit == 2
                        && reply.data == Data::None
                        && reply.error.as_ref().is_some_and(|error| {
                            error.code == "usage"
                                && error.exit == 2
                                && error.get_str("argument") == Some(argument)
                        }) => {}
                actual => mismatches.push((text, argument, format!("{actual:?}"))),
            });
            assert_eq!(probe(&mut store), initial, "{text}");
        }
        assert!(
            mismatches.is_empty(),
            "expected typed usage for each input and argument, observed mismatches {mismatches:#?}"
        );

        let mut store = Store::new();
        let initial = probe(&mut store);
        with_record("1 EnvClock set_wall_ms=7 advance_ms=-1", |record| {
            assert_eq!(
                execute(record, &mut store),
                Err(FixtureDiagnostic::Value {
                    line: 3,
                    column: 37,
                    argument: "advance_ms",
                    issue: ValueIssue::NegativeAdvance,
                })
            );
        });
        assert_eq!(probe(&mut store), initial);
    }

    #[test]
    fn keeps_env_clock_fixture_admission_separate_from_api_usage() {
        let lines = located_rows(&["1 EnvClock advance_ms={x}"]);
        let prepared = script::PreparedScript::new(&lines);
        assert_eq!(
            prepared.group(),
            Err(script::Diagnostic::Value(value::Diagnostic {
                line: 3,
                column: 25,
                issue: value::Issue::MissingMapEquals,
            }))
        );

        let mut store = Store::new();
        let initial = probe(&mut store);
        let boot_one = assert_clock(&initial, INITIAL);
        with_record("1 EnvClock step_ms=null step_ms=2", |record| {
            assert_eq!(
                execute(record, &mut store),
                Err(FixtureDiagnostic::DuplicateArgument {
                    line: 3,
                    column: 25,
                    argument: "step_ms",
                })
            );
        });
        assert_eq!(probe(&mut store), initial);
        with_record("1 EnvSlots", |record| {
            assert_eq!(
                execute(record, &mut store),
                Err(FixtureDiagnostic::OutsideSlice { line: 3, column: 3 })
            );
        });
        assert_eq!(probe(&mut store), initial);

        with_record("1 EnvClock step_ms=null", |record| {
            assert_eq!(lower(record), Ok(EnvClock::default()));
            assert_eq!(execute(record, &mut store).unwrap(), initial);
        });
        with_record("1 EnvClock step_ms=2", |record| {
            assert_eq!(
                lower(record),
                Ok(EnvClock {
                    step_ms: Some(2),
                    ..EnvClock::default()
                })
            );
            let reply = execute(record, &mut store).unwrap();
            assert_eq!(
                assert_clock(&reply, (INITIAL.0 + 2, true, 1, INITIAL.3)),
                boot_one
            );
        });
    }
}
