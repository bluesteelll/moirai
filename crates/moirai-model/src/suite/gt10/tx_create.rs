//! Typed execution for a single grouped GT10 task create.

use super::{
    record::{self, Field, FieldKind, Statement},
    script::GroupedRecord,
    value,
};
use crate::api::{Cmd, Ctx, Reply, Store};
use crate::lq::ctx::Value as P;
use crate::tx::{Stmt, parse_lease};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum FixtureDiagnostic {
    Shape {
        issue: ShapeIssue,
        line: usize,
        column: usize,
    },
    Value(value::Diagnostic),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShapeIssue {
    WrongHead,
    Capture,
    Literal,
    MissingHeadField,
    RepeatedHeadField,
    UnexpectedHeadField,
    LeaseSpelling,
    StatementCount,
    WrongOperation,
    MissingChildKey,
    UnexpectedChildKey,
    Alias,
    Kind,
    MapShape,
    MapKey,
    TitleForm,
}

pub(super) fn execute(
    grouped: &GroupedRecord<'_>,
    store: &mut Store,
) -> Result<Reply, FixtureDiagnostic> {
    let (command, context) = lower(grouped)?;
    Ok(store.run(&command, &context))
}

fn lower(grouped: &GroupedRecord<'_>) -> Result<(Cmd, Ctx), FixtureDiagnostic> {
    use ShapeIssue::*;

    let line = grouped.head.scanned.line;
    let at = |issue, column| FixtureDiagnostic::Shape {
        issue,
        line,
        column,
    };
    let (command, fields, capture) = match &grouped.head.kind {
        record::Kind::Numbered {
            command,
            fields,
            capture,
            mutation_name: None,
            ..
        } if command.raw == "Tx" => (command, fields, capture),
        record::Kind::Numbered { command, .. } => {
            return Err(at(WrongHead, command.token.column()));
        }
        record::Kind::Step { marker, .. } => return Err(at(WrongHead, marker.token.column())),
    };
    if let Some(capture) = capture {
        return Err(at(Capture, capture.arrow.token.column()));
    }
    if grouped.literal.is_some() {
        let marker = fields
            .iter()
            .find(|field| {
                field.kind == FieldKind::Argument && field.key == "lq" && field.value == "|"
            })
            .expect("a grouped literal has an lq marker");
        return Err(at(Literal, marker.cell.token.column()));
    }

    let mut lease = None;
    for (field, parsed) in fields.iter().zip(&grouped.values) {
        if field.kind != FieldKind::Context || field.key != "@lease" {
            return Err(at(UnexpectedHeadField, field.cell.token.column()));
        }
        if lease.replace(parsed).is_some() {
            return Err(at(RepeatedHeadField, field.cell.token.column()));
        }
    }
    let parsed = lease.ok_or_else(|| at(MissingHeadField, command.token.column()))?;
    let root = &parsed.nodes[0];
    let lease = parsed.raw(root.span.clone());
    if root.kind != value::Kind::Word || parse_lease(lease).is_none() {
        return Err(at(LeaseSpelling, root.span.start + 1));
    }

    let statement = match grouped.statements.as_slice() {
        [one] => one,
        [] => return Err(at(StatementCount, command.token.column())),
        [_, extra, ..] => {
            return Err(FixtureDiagnostic::Shape {
                issue: StatementCount,
                line: extra.scanned.line,
                column: extra.operation.token.column(),
            });
        }
    };
    let create = lower_create(statement)?;
    Ok((
        Cmd::Tx {
            stmts: vec![create],
            message: String::new(),
        },
        Ctx {
            lease: Some(lease.to_owned()),
            ..Ctx::default()
        },
    ))
}

fn lower_create(statement: &Statement<'_>) -> Result<Stmt, FixtureDiagnostic> {
    use ShapeIssue::*;

    let line = statement.scanned.line;
    let at = |issue, column| FixtureDiagnostic::Shape {
        issue,
        line,
        column,
    };
    let operation = statement.operation;
    if operation.raw != "create" {
        return Err(at(WrongOperation, operation.token.column()));
    }

    let (mut alias, mut kind, mut fields) = (None, None, None);
    for field in &statement.fields {
        match field.key {
            "as" => alias = Some(field),
            "kind" => kind = Some(field),
            "fields" => fields = Some(field),
            _ => return Err(at(UnexpectedChildKey, field.cell.token.column())),
        }
    }
    let (Some(alias), Some(kind), Some(fields)) = (alias, kind, fields) else {
        return Err(at(MissingChildKey, operation.token.column()));
    };
    if !record::is_canonical_name(alias.value) {
        return Err(at(Alias, value_start(alias) + 1));
    }
    if kind.value != "task" {
        return Err(at(Kind, value_start(kind) + 1));
    }

    let parsed =
        value::parse(fields.value, line, value_start(fields)).map_err(FixtureDiagnostic::Value)?;
    let root = &parsed.nodes[0];
    let [_, key, title, ..] = parsed.nodes.as_slice() else {
        return Err(at(MapShape, root.span.start + 1));
    };
    if root.kind != value::Kind::Map {
        return Err(at(MapShape, root.span.start + 1));
    }
    if key.kind != value::Kind::Key || parsed.raw(key.span.clone()) != "title" {
        return Err(at(MapKey, key.span.start + 1));
    }
    let title_column = title.span.start + 1;
    if title.kind != value::Kind::Quoted {
        return Err(at(TitleForm, title_column));
    }
    let quoted = parsed.raw(title.span.clone());
    let text = &quoted[1..quoted.len() - 1];
    if !text
        .bytes()
        .all(|byte| (b' '..=b'~').contains(&byte) && byte != b'\\')
    {
        return Err(at(TitleForm, title_column));
    }
    if let Some(extra) = parsed.nodes.get(title.subtree_end) {
        return Err(at(MapShape, extra.span.start + 1));
    }

    Ok(Stmt::Create {
        name: Some(alias.value.to_owned()),
        kind: kind.value.to_owned(),
        fields: vec![("title".into(), P::Text(text.to_owned()))],
        body: None,
        under: None,
        position: None,
        edges_out: Vec::new(),
        edges_in: Vec::new(),
    })
}

fn value_start(field: &Field<'_>) -> usize {
    let token = field.cell.token;
    let assignment = token
        .assignment_offset
        .expect("a grouped field has an assignment");
    token.span.start + assignment + 1
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::OnceLock;

    use super::super::LocatedLine;
    use super::super::script;
    use super::*;
    use crate::api::{Data, Meta, Outcome};
    use crate::clock::{EnvSlots, SlotsResult};
    use crate::err::Kv;
    use crate::lease::{self, AnchorKind, LeaseKind, Live};
    use crate::value::{Nid, Uid};

    const FIRST: &str = r#"  create as=task_alpha kind=task fields={title="Amber ledger"}"#;
    const SECOND: &str = r#"  create fields={title="Slate:  north"} as=task_beta kind=task"#;
    const SEED: u64 = 161_094;

    #[derive(Clone, Copy, Debug)]
    enum Expected {
        Commit,
        Shape(ShapeIssue, usize, usize),
        ChildValue(value::Issue, usize, usize),
        Refused(&'static str),
    }

    impl Expected {
        fn description(self) -> String {
            match self {
                Self::Commit => {
                    "typed-ok main rev=0 commit=rev_new=1 task=#1 exact-ctx-and-uid".into()
                }
                Self::Shape(reason, line, col) => {
                    format!("local-shape {reason:?} line={line} column={col}")
                }
                Self::ChildValue(issue, line, col) => {
                    format!("child-value {issue:?} line={line} column={col}")
                }
                Self::Refused(id) => {
                    format!("typed-refused E407/5 lease={id} holder=null written=false exact-ctx")
                }
            }
        }
    }

    struct Positive {
        writer: &'static str,
        spare: Option<&'static str>,
        alias: &'static str,
        title: &'static str,
        child: &'static str,
        ordinal: u64,
    }

    const PRIMARY: Positive = Positive {
        writer: "u161-amber",
        spare: None,
        alias: "task_alpha",
        title: "Amber ledger",
        child: FIRST,
        ordinal: 4,
    };
    const ALTERNATE: Positive = Positive {
        writer: "u161-slate",
        spare: Some("u161-spare"),
        alias: "task_beta",
        title: "Slate:  north",
        child: SECOND,
        ordinal: 5,
    };

    struct Ledger {
        positive: Vec<RowComparison>,
        negative: Vec<RowComparison>,
        faults: Vec<String>,
    }

    struct RowComparison {
        id: &'static str,
        differences: Vec<String>,
        absent_payload: Option<String>,
    }

    struct NativeControl {
        reply: Reply,
        uid: Uid,
        refusal: Option<Reply>,
    }

    fn emit(id: &str, phase: &str, detail: impl std::fmt::Display) {
        println!("U161\t{id}\t{phase}\t{detail}");
    }

    fn explicit_lease(id: &str) -> Ctx {
        Ctx {
            lease: Some(id.into()),
            ..Ctx::default()
        }
    }

    fn assert_ok(reply: &Reply) {
        assert_eq!(
            (reply.outcome, reply.exit, &reply.error),
            (Outcome::Ok, 0, &None)
        );
    }

    fn mint(store: &mut Store, thread: &str, expected: &str) -> String {
        let reply = store.run(
            &Cmd::Claim {
                ids: Vec::new(),
                next: false,
                scope: None,
                role: Some("orchestrator".into()),
                agent: None,
                ttl: None,
                start: false,
                run: None,
                session: true,
            },
            &Ctx {
                meta: Some(Meta {
                    thread_id: Some(thread.into()),
                    session_id: Some(thread.into()),
                    ..Meta::default()
                }),
                ..Ctx::default()
            },
        );
        assert_ok(&reply);
        assert!(reply.commit.is_none());
        let [yielded] = reply.yields.as_slice() else {
            panic!("Claim must yield once")
        };
        assert_eq!(yielded.proc, "tx.claim");
        let [row] = yielded.rows.as_slice() else {
            panic!("Claim must yield one lease row")
        };
        let id = row
            .iter()
            .find(|(key, _)| key == "lease")
            .unwrap()
            .1
            .clone();
        assert_eq!(id, expected);
        id
    }

    fn assert_held(store: &Store, id: &str, thread: &str) {
        let number = parse_lease(id).unwrap();
        let lease = &store.leases[&number];
        let holder = format!("codex:{thread}");
        assert_eq!(lease.kind, LeaseKind::Role);
        assert!(lease.session_role);
        assert_eq!(lease.role, "orchestrator");
        assert_eq!(lease.holder, holder);
        assert_eq!(lease.anchor, AnchorKind::SessionTtl);
        assert_eq!(lease.session.as_deref(), Some(holder.as_str()));
        assert!(lease.bound.is_some());
        assert!(store.env.holds_slot(&holder));
        assert_eq!(lease::is_live(lease, &store.env), Live::Alive);
        let caller = store.resolve(&explicit_lease(id), false).unwrap();
        assert_eq!(caller.lease, Some(number));
        assert_eq!((caller.branch.as_str(), caller.session), ("main", None));
        assert_eq!(
            (
                caller.actor.as_str(),
                caller.actor_src,
                caller.role.as_str()
            ),
            (holder.as_str(), "lease", "orchestrator")
        );
    }

    fn setup(spec: &Positive) -> (Store, String) {
        let mut store = Store::new();
        let threads: Vec<_> = spec.spare.into_iter().chain([spec.writer]).collect();
        let mut holds: Vec<_> = threads
            .iter()
            .map(|thread| format!("codex:{thread}"))
            .collect();
        holds.sort();
        let slots = store.run(
            &Cmd::EnvSlots(EnvSlots {
                hold: holds.clone(),
                ..EnvSlots::default()
            }),
            &Ctx::default(),
        );
        assert_ok(&slots);
        assert_eq!(
            slots.data,
            Data::Slots(SlotsResult {
                held: holds,
                unheld: Vec::new(),
                readable: true
            })
        );
        let init = store.run(
            &Cmd::Init {
                seed: SEED,
                params: Vec::new(),
                default_branch: None,
                tree: None,
            },
            &Ctx::default(),
        );
        assert_ok(&init);
        assert!(matches!(init.data, Data::Init(..)));
        let lease = if let Some(spare_thread) = spec.spare {
            let spare = mint(&mut store, spare_thread, "L-1");
            let second = mint(&mut store, spec.writer, "L-2");
            assert_held(&store, &spare, spare_thread);
            second
        } else {
            mint(&mut store, spec.writer, "L-1")
        };
        assert_held(&store, &lease, spec.writer);
        assert_eq!(store.leases.len(), threads.len());
        assert_eq!(store.inited.as_ref().unwrap().seed, SEED);
        assert_eq!(store.n + 1, spec.ordinal);
        assert_eq!((store.commit_seq, store.next_id, tip(&store)), (0, 1, None));
        assert!(store.dag.commits.is_empty());
        assert!(
            store.alloc.rows.is_empty()
                && store.alloc.uidx.is_empty()
                && store.alloc.uids.is_empty()
        );
        assert!(store.snapshot("main", tip(&store)).nodes.is_empty());
        assert_eq!(store.n + 1, spec.ordinal);
        (store, lease)
    }

    fn native_create(store: &mut Store, spec: &Positive, lease: &str) -> Reply {
        store.run(
            &Cmd::Tx {
                message: String::new(),
                stmts: vec![Stmt::Create {
                    name: Some(spec.alias.into()),
                    kind: "task".into(),
                    fields: vec![("title".into(), P::Text(spec.title.into()))],
                    body: None,
                    under: None,
                    position: None,
                    edges_out: Vec::new(),
                    edges_in: Vec::new(),
                }],
            },
            &explicit_lease(lease),
        )
    }

    fn tip(store: &Store) -> Option<u64> {
        store.dag.live("main").expect("main must be live").tip
    }

    fn observe_commit(store: &Store, reply: &Reply, spec: &Positive, lease: &str) -> Uid {
        assert_ok(reply);
        assert_eq!(
            (
                reply.branch.as_deref(),
                reply.rev,
                reply.commit,
                reply.rev_new
            ),
            (Some("main"), Some(0), Some(1), Some(1))
        );
        assert_eq!(reply.lease.as_deref(), Some(lease));
        let [stmt] = reply.statements.as_slice() else {
            panic!("one typed statement result expected")
        };
        assert_eq!((stmt.index, stmt.targets.as_slice()), (1, &[Nid(1)][..]));
        assert!(
            stmt.text.starts_with(&format!("CREATE ({}:", spec.alias)),
            "{}",
            stmt.text
        );
        let start = store.n;
        assert_eq!(start, spec.ordinal);
        let actual_tip = tip(store);
        assert_eq!(actual_tip, reply.commit);
        let commit = &store.dag.commits[&actual_tip.unwrap()];
        assert_eq!(
            (
                commit.kind,
                commit.stmt_origin,
                commit.role.as_str(),
                commit.actor.as_str(),
                commit.actor_src.as_str(),
                commit.session.as_str(),
                commit.parents.as_slice()
            ),
            (
                "ordinary",
                "tx",
                "orchestrator",
                format!("codex:{}", spec.writer).as_str(),
                "lease",
                "",
                &[][..]
            )
        );
        let snapshot = store.snapshot("main", actual_tip);
        let [task] = snapshot.nodes.as_slice() else {
            panic!("one node expected")
        };
        assert_eq!(
            (
                task.id,
                task.node.live(),
                task.node.kind.as_str(),
                task.node.text("title")
            ),
            (Nid(1), true, "task", Some(spec.title))
        );
        assert_eq!(
            (
                store.dag.commits.len(),
                store.commit_seq,
                store.next_id,
                store.alloc.rows.len()
            ),
            (1, 1, 2, 1)
        );
        assert_eq!(store.alloc.uids[&task.id], task.node.uid);
        assert_eq!(store.n, start);
        task.node.uid
    }

    fn observe_unchanged(before: &Store, after: &Store, calls: u64) {
        let start = after.n;
        assert_eq!(start, before.n + calls);
        assert_eq!((after.fence, &after.leases), (before.fence, &before.leases));
        assert_eq!(
            (after.next_id, after.next_anchor, after.commit_seq),
            (before.next_id, before.next_anchor, before.commit_seq)
        );
        assert_eq!(
            (&after.alloc.rows, &after.alloc.uids, &after.alloc.uidx),
            (&before.alloc.rows, &before.alloc.uids, &before.alloc.uidx)
        );
        assert_eq!(
            (&after.dag.commits, after.dag.live("main")),
            (&before.dag.commits, before.dag.live("main"))
        );
        assert_eq!(
            after.snapshot("main", tip(after)),
            before.snapshot("main", tip(before))
        );
        assert_eq!(after.n, start);
    }

    fn observe_refusal(reply: &Reply, id: &str) -> String {
        assert_eq!((reply.outcome, reply.exit), (Outcome::Refused, 5));
        assert!(reply.commit.is_none() && reply.rev_new.is_none());
        let error = reply.error.as_ref().expect("a typed refusal");
        assert_eq!((error.code.as_str(), error.exit), ("E407", 5));
        let expected = vec![
            ("lease".into(), Kv::Str(id.into())),
            ("holder".into(), Kv::Null),
            ("written".into(), Kv::Bool(false)),
        ];
        assert_eq!(error.keys, expected);
        match &error.keys[0].1 {
            Kv::Str(presented) => presented.clone(),
            other => panic!("unexpected typed lease value {other:?}"),
        }
    }

    fn grouped<T>(
        head: &str,
        body: &[&str],
        observe: impl FnOnce(&script::GroupedRecord<'_>) -> T,
    ) -> T {
        let lines: Vec<_> = std::iter::once(head)
            .chain(body.iter().copied())
            .enumerate()
            .map(|(i, text)| LocatedLine { line: i + 3, text })
            .collect();
        let prepared = script::PreparedScript::new(&lines);
        let records = prepared
            .group()
            .expect("row must group through PreparedScript");
        let [record] = records.as_slice() else {
            panic!("exactly one grouped record")
        };
        observe(record)
    }

    fn check_grouped_facts(id: &str, source: &script::GroupedRecord<'_>) -> String {
        let field_value = |field: &record::Field<'_>| {
            let token = field.cell.token;
            let start = token.span.start + token.assignment_offset.unwrap() + 1;
            start..token.span.end
        };
        let fields = || {
            source.statements[0]
                .fields
                .iter()
                .find(|f| f.key == "fields")
                .unwrap()
        };
        match id {
            "lease-wrong-context-key" => {
                let record::Kind::Numbered {
                    command, fields, ..
                } = &source.head.kind
                else {
                    panic!("expected numbered head");
                };
                assert_eq!(command.raw, "Tx");
                assert_eq!(source.statements.len(), 1);
                assert_eq!(source.statements[0].operation.raw, "create");
                let [field] = fields.as_slice() else {
                    panic!("one head field")
                };
                assert_eq!(
                    (field.key, &field.kind, field.cell.raw),
                    ("@agent", &record::FieldKind::Context, "@agent=L-1")
                );
                assert_eq!(field.cell.token.span, 5..15);
                assert_eq!(
                    (field.cell.token.span.start..field.cell.token.span.start + field.key.len()),
                    5..11
                );
                assert_eq!(field.cell.token.assignment_offset, Some(6));
                let [located] = source.values.as_slice() else {
                    panic!("one aligned value")
                };
                let [word] = located.nodes.as_slice() else {
                    panic!("one located root")
                };
                assert_eq!(
                    (word.kind, word.span.clone(), located.raw(word.span.clone())),
                    (value::Kind::Word, 12..15, "L-1")
                );
                "retained singleton Context @agent=L-1 token=5..15 key=5..11 assignment=6 Word=12..15".into()
            }
            "title-non-ascii" => {
                let field = fields();
                let range = field_value(field);
                assert_eq!(range, 40..63);
                let parsed = value::parse(field.value, 4, range.start).unwrap();
                let [_, _, quote] = parsed.nodes.as_slice() else {
                    panic!("one map title")
                };
                assert_eq!(
                    (quote.kind, quote.span.clone()),
                    (value::Kind::Quoted, 47..62)
                );
                assert_eq!(
                    &source.statements[0].scanned.text.as_bytes()[51..53],
                    "\u{00e9}".as_bytes()
                );
                "raw fields=40..63 Quoted=47..62 U+00E9=51..53".into()
            }
            "map-bad-syntax" => {
                let field = fields();
                let error = value::parse(field.value, 4, field_value(field).start).unwrap_err();
                assert_eq!(
                    (error.issue, error.line, error.column),
                    (value::Issue::MissingMapEquals, 4, 47)
                );
                "balanced raw child grouped, independent child value parser MissingMapEquals line=4 column=47".into()
            }
            _ => format!(
                "children={} literal={}",
                source.statements.len(),
                source.literal.is_some()
            ),
        }
    }

    fn native_control(
        id: &str,
        before: &Store,
        spec: &Positive,
        expected: Expected,
        live: &str,
    ) -> NativeControl {
        let mut native = before.clone();
        let reply = native_create(&mut native, spec, live);
        let uid = observe_commit(&native, &reply, spec, live);
        emit(
            id,
            "native-success",
            format!(
                "ok lease={live} branch=main rev=0 tip=commit=rev_new=1 statement={:?} target=#1 title={:?} uid={uid} kind=ordinary parents=[] stmt_origin=tx role=orchestrator actor=codex:{} actor_src=lease next_id=2 n={}",
                reply.statements[0].text, spec.title, spec.writer, native.n
            ),
        );

        let refusal = if let Expected::Refused(id_text) = expected {
            assert!(!before.leases.contains_key(&parse_lease(id_text).unwrap()));
            let mut store = before.clone();
            let reply = native_create(&mut store, spec, id_text);
            assert_eq!(observe_refusal(&reply, id_text), id_text);
            observe_unchanged(before, &store, 1);
            emit(
                id,
                "native-refusal",
                format!(
                    "refused E407/5 keys={:?} invocations=1 graph-allocation-leases=unchanged",
                    reply.error.as_ref().unwrap().keys
                ),
            );
            Some(reply)
        } else {
            None
        };
        NativeControl {
            reply,
            uid,
            refusal,
        }
    }

    fn panic_detail(panic: &(dyn std::any::Any + Send)) -> &str {
        panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("non-string panic")
    }

    fn compare(differences: &mut Vec<String>, subject: &str, check: impl FnOnce()) {
        if let Err(panic) = catch_unwind(AssertUnwindSafe(check)) {
            differences.push(format!(
                "{subject}: {}",
                panic_detail(&*panic).replace('\n', " ")
            ));
        }
    }

    fn check_candidate(
        id: &'static str,
        grouped: &script::GroupedRecord<'_>,
        before: &Store,
        spec: &Positive,
        expected: Expected,
        live: &str,
        native: &NativeControl,
    ) -> RowComparison {
        let mut store = before.clone();
        let actual = execute(grouped, &mut store);
        match &actual {
            Ok(reply) => emit(
                id,
                "adapter",
                format!(
                    "Ok typed {:?} exit={} branch={:?} rev={:?} commit={:?} rev_new={:?} lease={:?} statements={:?} error={:?}",
                    reply.outcome,
                    reply.exit,
                    reply.branch,
                    reply.rev,
                    reply.commit,
                    reply.rev_new,
                    reply.lease,
                    reply.statements,
                    reply.error.as_ref().map(|e| (&e.code, e.exit, &e.keys)),
                ),
            ),
            Err(error) => emit(id, "adapter", format!("Err({error:?})")),
        }
        let tip = tip(&store);
        let snapshot = store.snapshot("main", tip);
        let task = snapshot.nodes.first();
        emit(
            id,
            "store-effects",
            format!(
                "invocations={} n={}->{} main_tip={tip:?} commit_seq={} next_id={} node_count={} title={:?} uid={:?} fence-and-leases-unchanged={}",
                store.n - before.n,
                before.n,
                store.n,
                store.commit_seq,
                store.next_id,
                snapshot.nodes.len(),
                task.and_then(|task| task.node.text("title")),
                task.map(|task| task.node.uid),
                (store.fence, &store.leases) == (before.fence, &before.leases)
            ),
        );

        let mut differences = Vec::new();
        let context_lease = match expected {
            Expected::Commit => Some(live),
            Expected::Refused(unissued) => Some(unissued),
            _ => None,
        };
        if let Some(id_text) = context_lease {
            compare(&mut differences, "typed context", || {
                let (_, context) =
                    lower(grouped).expect("admitted row must project a typed context");
                assert_eq!(context, explicit_lease(id_text));
                emit(id, "context", format!("exact {context:?}"));
            });
        }

        let mut absent_payload = None;
        match expected {
            Expected::Commit => {
                compare(&mut differences, "typed success reply", || {
                    let reply = actual
                        .as_ref()
                        .expect("grouped create must return a typed reply");
                    assert_eq!(reply, &native.reply);
                });
                compare(&mut differences, "same-Store commit and UID", || {
                    let reply = actual
                        .as_ref()
                        .expect("grouped create must return a typed reply");
                    let uid = observe_commit(&store, reply, spec, live);
                    assert_eq!(uid, native.uid);
                    assert_eq!((store.fence, &store.leases), (before.fence, &before.leases));
                    for lease in store.leases.values() {
                        assert_eq!(lease::is_live(lease, &store.env), Live::Alive);
                    }
                });
            }
            Expected::Refused(id_text) => {
                compare(&mut differences, "typed native refusal", || {
                    let reply = actual
                        .as_ref()
                        .expect("canonical unissued lease must reach Store");
                    let payload = observe_refusal(reply, id_text);
                    let actual_error = reply.error.as_ref().unwrap();
                    let native_error = native.refusal.as_ref().unwrap().error.as_ref().unwrap();
                    assert_eq!(
                        (&actual_error.code, actual_error.exit, &actual_error.keys),
                        (&native_error.code, native_error.exit, &native_error.keys)
                    );
                    absent_payload = Some(payload);
                });
                compare(&mut differences, "native refusal Store effects", || {
                    observe_unchanged(before, &store, 1);
                });
            }
            Expected::Shape(..) | Expected::ChildValue(..) => {
                let diagnostic = match expected {
                    Expected::Shape(issue, line, column) => FixtureDiagnostic::Shape {
                        issue,
                        line,
                        column,
                    },
                    Expected::ChildValue(issue, line, column) => {
                        FixtureDiagnostic::Value(value::Diagnostic {
                            line,
                            column,
                            issue,
                        })
                    }
                    _ => unreachable!("checked diagnostic expectation"),
                };
                compare(&mut differences, "fixture diagnostic", || {
                    assert_eq!(actual.as_ref().err(), Some(&diagnostic));
                });
                compare(&mut differences, "no-dispatch Store effects", || {
                    observe_unchanged(before, &store, 0);
                });
            }
        }

        RowComparison {
            id,
            differences,
            absent_payload,
        }
    }

    fn compare_row(
        id: &'static str,
        spec: &Positive,
        expected: Expected,
        source: impl FnOnce(&str) -> (String, Vec<&'static str>),
    ) -> RowComparison {
        emit(id, "expectation", expected.description());
        let (before, live) = setup(spec);
        let holder = format!("codex:{}", spec.writer);
        emit(
            id,
            "setup",
            format!(
                "ok n={} seed={SEED} lease={live} holder={holder} leases={} anchor=SessionTtl held=true bound=true resolved=true main_tip=None commits=0 next_id=1 nodes=0",
                before.n,
                before.leases.len()
            ),
        );

        let native = native_control(id, &before, spec, expected, &live);
        let admitted_head = format!("{} Tx @lease={live}", spec.ordinal);
        let mut matched_differences = grouped(&admitted_head, &[spec.child], |accepted| {
            let record::Kind::Numbered {
                ordinal,
                command,
                fields,
                capture,
                ..
            } = &accepted.head.kind
            else {
                panic!("matched source is numbered");
            };
            assert_eq!(ordinal.raw.parse::<u64>(), Ok(before.n + 1));
            assert_eq!(command.raw, "Tx");
            assert!(capture.is_none() && accepted.literal.is_none());
            assert_eq!(fields.len(), 1);
            assert_eq!((fields[0].key, fields[0].value), ("@lease", live.as_str()));
            assert_eq!(fields[0].kind, FieldKind::Context);
            assert_eq!(accepted.statements[0].operation.raw, "create");
            assert_eq!(accepted.statements.len(), 1);
            assert_eq!(accepted.statements[0].scanned.text, spec.child);

            let mut differences = Vec::new();
            if !matches!(expected, Expected::Commit) {
                let mut store = before.clone();
                let result = execute(accepted, &mut store);
                emit(
                    id,
                    "matched-execution",
                    format!(
                        "outcome={:?} tip={:?} invocations={}",
                        result.as_ref().map(|reply| reply.outcome),
                        tip(&store),
                        store.n - before.n
                    ),
                );
                compare(&mut differences, "matched grouped control", || {
                    let reply = result.expect("matched grouped source must reach Store");
                    assert_eq!(reply, native.reply);
                    assert_eq!(observe_commit(&store, &reply, spec, &live), native.uid);
                });
            }
            differences
        });

        let (head, body) = source(&live);
        let mut row = grouped(&head, &body, |record| {
            let facts = check_grouped_facts(id, record);
            emit(id, "grouping", format!("matched=ok alternate=ok {facts}"));
            check_candidate(id, record, &before, spec, expected, &live, &native)
        });
        row.differences.append(&mut matched_differences);
        if row.differences.is_empty() {
            emit(id, "comparison", format!("PASS {}", expected.description()));
        } else {
            for difference in &row.differences {
                emit(id, "comparison", format!("FAIL {difference}"));
            }
        }
        row
    }

    fn collect(
        ledger: &mut Ledger,
        id: &'static str,
        spec: &Positive,
        expected: Expected,
        source: impl FnOnce(&str) -> (String, Vec<&'static str>),
    ) {
        match catch_unwind(AssertUnwindSafe(|| compare_row(id, spec, expected, source))) {
            Ok(comparison) if matches!(expected, Expected::Commit) => {
                ledger.positive.push(comparison)
            }
            Ok(comparison) => ledger.negative.push(comparison),
            Err(panic) => {
                let message = panic_detail(&*panic);
                emit(
                    id,
                    "comparison",
                    format!("UNRELATED-FAILURE {}", message.replace('\n', " ")),
                );
                ledger.faults.push(format!("{id}: {message}"));
            }
        }
    }

    fn matrix() -> &'static Ledger {
        static MATRIX: OnceLock<Ledger> = OnceLock::new();
        MATRIX.get_or_init(|| {
            use Expected::{ChildValue, Commit, Refused, Shape};
            let mut ledger = Ledger {
                positive: Vec::new(), negative: Vec::new(), faults: Vec::new(),
            };
            for (id, spec) in [("first-create", &PRIMARY), ("alternate-create", &ALTERNATE)] {
                collect(&mut ledger, id, spec, Commit, |lease| {
                    (format!("{} Tx @lease={lease}", spec.ordinal), vec![spec.child])
                });
            }

            for (id, head, body, expected) in [
                ("head-command", "4 State", vec![], Shape(ShapeIssue::WrongHead, 3, 3)),
                ("head-step", "- ImageEdit repo=r ref=main node=$n author=a remove-file", vec![], Shape(ShapeIssue::WrongHead, 3, 1)),
                ("head-capture", "4 Tx @lease={live} => captured", vec![FIRST], Shape(ShapeIssue::Capture, 3, 17)),
                ("head-literal", "4 Tx @lease={live} lq=|", vec!["    synthetic literal"], Shape(ShapeIssue::Literal, 3, 17)),
                ("lease-missing", "4 Tx", vec![FIRST], Shape(ShapeIssue::MissingHeadField, 3, 3)),
                ("lease-repeat", "4 Tx @lease={live} @lease={live}", vec![FIRST], Shape(ShapeIssue::RepeatedHeadField, 3, 17)),
                ("lease-extra", "4 Tx @lease={live} note=extra", vec![FIRST], Shape(ShapeIssue::UnexpectedHeadField, 3, 17)),
                ("lease-as-arg", "4 Tx lease={live}", vec![FIRST], Shape(ShapeIssue::UnexpectedHeadField, 3, 6)),
                ("lease-quoted", r#"4 Tx @lease="{live}""#, vec![FIRST], Shape(ShapeIssue::LeaseSpelling, 3, 13)),
                ("lease-leading-zero", "4 Tx @lease=L-01", vec![FIRST], Shape(ShapeIssue::LeaseSpelling, 3, 13)),
                ("child-missing", "4 Tx @lease={live}", vec![], Shape(ShapeIssue::StatementCount, 3, 3)),
                ("child-two", "4 Tx @lease={live}", vec![FIRST, SECOND], Shape(ShapeIssue::StatementCount, 5, 3)),
                ("child-op", "4 Tx @lease={live}", vec![r#"  set as=task_alpha kind=task fields={title="Amber ledger"}"#], Shape(ShapeIssue::WrongOperation, 4, 3)),
                ("child-extra", "4 Tx @lease={live}", vec![r#"  create as=task_alpha kind=task fields={title="Amber ledger"} body=none"#], Shape(ShapeIssue::UnexpectedChildKey, 4, 64)),
                ("child-missing-as", "4 Tx @lease={live}", vec![r#"  create kind=task fields={title="Amber ledger"}"#], Shape(ShapeIssue::MissingChildKey, 4, 3)),
                ("child-missing-kind", "4 Tx @lease={live}", vec![r#"  create as=task_alpha fields={title="Amber ledger"}"#], Shape(ShapeIssue::MissingChildKey, 4, 3)),
                ("child-missing-fields", "4 Tx @lease={live}", vec!["  create as=task_alpha kind=task"], Shape(ShapeIssue::MissingChildKey, 4, 3)),
                ("alias-invalid", "4 Tx @lease={live}", vec![r#"  create as=Task_alpha kind=task fields={title="Amber ledger"}"#], Shape(ShapeIssue::Alias, 4, 13)),
                ("alias-quoted", "4 Tx @lease={live}", vec![r#"  create as="task_alpha" kind=task fields={title="Amber ledger"}"#], Shape(ShapeIssue::Alias, 4, 13)),
                ("kind-other", "4 Tx @lease={live}", vec![r#"  create as=task_alpha kind=run fields={title="Amber ledger"}"#], Shape(ShapeIssue::Kind, 4, 29)),
                ("kind-quoted", "4 Tx @lease={live}", vec![r#"  create as=task_alpha kind="task" fields={title="Amber ledger"}"#], Shape(ShapeIssue::Kind, 4, 29)),
                ("map-scalar", "4 Tx @lease={live}", vec!["  create as=task_alpha kind=task fields=amber"], Shape(ShapeIssue::MapShape, 4, 41)),
                ("map-bad-syntax", "4 Tx @lease={live}", vec!["  create as=task_alpha kind=task fields={title}"], ChildValue(value::Issue::MissingMapEquals, 4, 47)),
                ("map-empty", "4 Tx @lease={live}", vec!["  create as=task_alpha kind=task fields={}"], Shape(ShapeIssue::MapShape, 4, 41)),
                ("map-wrong-only-key", "4 Tx @lease={live}", vec![r#"  create as=task_alpha kind=task fields={notice="Amber ledger"}"#], Shape(ShapeIssue::MapKey, 4, 42)),
                ("map-extra-key", "4 Tx @lease={live}", vec![r#"  create as=task_alpha kind=task fields={title="Amber ledger",note="x"}"#], Shape(ShapeIssue::MapShape, 4, 63)),
                ("map-repeat-title", "4 Tx @lease={live}", vec![r#"  create as=task_alpha kind=task fields={title="Amber ledger",title="x"}"#], Shape(ShapeIssue::MapShape, 4, 63)),
                ("title-bare", "4 Tx @lease={live}", vec!["  create as=task_alpha kind=task fields={title=Amber}"], Shape(ShapeIssue::TitleForm, 4, 48)),
                ("title-escaped", "4 Tx @lease={live}", vec![r#"  create as=task_alpha kind=task fields={title="Amber\u0020ledger"}"#], Shape(ShapeIssue::TitleForm, 4, 48)),
                ("lease-unissued-a", "4 Tx @lease=L-7", vec![FIRST], Refused("L-7")),
                ("lease-unissued-b", "4 Tx @lease=L-8", vec![FIRST], Refused("L-8")),
                ("lease-wrong-context-key", "4 Tx @agent={live}", vec![FIRST], Shape(ShapeIssue::UnexpectedHeadField, 3, 6)),
                ("title-non-ascii", "4 Tx @lease={live}", vec!["  create as=task_alpha kind=task fields={title=\"Amb\u{00e9}r ledger\"}"], Shape(ShapeIssue::TitleForm, 4, 48)),
            ] {
                collect(&mut ledger, id, &PRIMARY, expected, |lease| {
                    (head.replace("{live}", lease), body)
                });
            }
            let failures = ledger.positive.iter().chain(&ledger.negative)
                .filter(|row| !row.differences.is_empty()).count();
            emit("matrix", "census", format!("positive={} negative={} differing={failures} unrelated={}",
                ledger.positive.len(), ledger.negative.len(), ledger.faults.len()));
            ledger
        })
    }

    fn assert_matrix_completed(ledger: &Ledger) {
        assert!(
            ledger.faults.is_empty(),
            "unrelated matrix failure: {:?}",
            ledger.faults
        );
        assert_eq!(ledger.positive.len(), 2);
        assert_eq!(ledger.negative.len(), 33);
    }

    fn assert_expected(rows: &[RowComparison]) {
        let differences: Vec<_> = rows
            .iter()
            .filter(|row| !row.differences.is_empty())
            .map(|row| (row.id, &row.differences))
            .collect();
        assert!(
            differences.is_empty(),
            "U161 matrix differences: {differences:?}"
        );
    }

    #[test]
    fn first_create_commits_under_native_session_lease() {
        let ledger = matrix();
        assert_matrix_completed(ledger);
        assert_expected(&ledger.positive);
    }

    #[test]
    fn unsupported_create_shapes_stop_before_store_dispatch() {
        let ledger = matrix();
        assert_matrix_completed(ledger);
        assert_expected(&ledger.negative);
        let payloads: Vec<_> = ledger
            .negative
            .iter()
            .filter_map(|row| row.absent_payload.as_deref())
            .collect();
        assert_eq!(payloads, ["L-7", "L-8"]);
    }
}
