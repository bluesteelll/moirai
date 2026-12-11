//! Typed execution for one ordinary grouped GT10 session Claim.

use super::{record, script::GroupedRecord, value};
use crate::api::{Cmd, Ctx, Reply, Store};

const REQUIRED_FIELDS: [(&str, record::FieldKind); 5] = [
    ("role", record::FieldKind::Argument),
    ("session", record::FieldKind::Argument),
    ("@agent", record::FieldKind::Context),
    ("@env.CLAUDECODE", record::FieldKind::Context),
    ("@env.CLAUDE_CODE_SESSION_ID", record::FieldKind::Context),
];

#[derive(Debug, PartialEq, Eq)]
enum Issue {
    OutsideSlice,
    Capture,
    DuplicateField(String),
    UnsupportedField(String),
    MissingField(String),
    InvalidValue(String),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Diagnostic {
    line: usize,
    column: usize,
    issue: Issue,
}

pub(super) fn run(group: &GroupedRecord<'_>, store: &mut Store) -> Result<Reply, Diagnostic> {
    let (cmd, ctx) = lower(group)?;
    Ok(store.run(&cmd, &ctx))
}

fn lower(group: &GroupedRecord<'_>) -> Result<(Cmd, Ctx), Diagnostic> {
    let line = group.head.scanned.line;
    let at = |column, issue| Diagnostic {
        line,
        column,
        issue,
    };
    let (ordinal, command, mutation_name, fields, capture) = match &group.head.kind {
        record::Kind::Numbered {
            ordinal,
            command,
            mutation_name,
            fields,
            capture,
        } => (ordinal, command, mutation_name, fields, capture),
        record::Kind::Step { marker, .. } => {
            return Err(at(marker.token.column(), Issue::OutsideSlice));
        }
    };
    if ordinal.raw != "3" {
        return Err(at(ordinal.token.column(), Issue::OutsideSlice));
    }
    if command.raw != "Claim" {
        return Err(at(command.token.column(), Issue::OutsideSlice));
    }
    if let Some(name) = mutation_name {
        return Err(at(name.token.column(), Issue::OutsideSlice));
    }
    if let Some(capture) = capture {
        return Err(at(capture.arrow.token.column(), Issue::Capture));
    }
    if let Some(statement) = group.statements.first() {
        return Err(Diagnostic {
            line: statement.scanned.line,
            column: statement.operation.token.column(),
            issue: Issue::OutsideSlice,
        });
    }
    if group.literal.is_some() {
        return Err(at(command.token.column(), Issue::OutsideSlice));
    }

    // Admit the complete envelope before converting any values.
    let mut seen = [false; REQUIRED_FIELDS.len()];
    for field in fields {
        let column = field.cell.token.column();
        let Some(index) = REQUIRED_FIELDS
            .iter()
            .position(|(key, kind)| field.key == *key && field.kind == *kind)
        else {
            return Err(at(column, Issue::UnsupportedField(field.key.into())));
        };
        if std::mem::replace(&mut seen[index], true) {
            return Err(at(column, Issue::DuplicateField(field.key.into())));
        }
    }
    for ((key, _), present) in REQUIRED_FIELDS.into_iter().zip(seen) {
        if !present {
            return Err(at(command.token.column(), Issue::MissingField(key.into())));
        }
    }

    let mut ctx = Ctx::default();
    for (field, parsed) in fields.iter().zip(&group.values) {
        let root = &parsed.nodes[0];
        let raw = parsed.raw(root.span.clone());
        let invalid = || Diagnostic {
            line: parsed.line,
            column: root.span.start + 1,
            issue: Issue::InvalidValue(field.key.into()),
        };
        match (field.key, root.kind) {
            ("role", value::Kind::Word) if raw == "orchestrator" => {}
            ("session", value::Kind::Boolean(true)) => {}
            ("@agent", value::Kind::Word) if !raw.is_empty() && parsed.labels.is_empty() => {
                ctx.agent = Some(raw.into());
            }
            ("@env.CLAUDECODE", value::Kind::Quoted) if raw == r#""1""# => {
                ctx.env.insert("CLAUDECODE".into(), "1".into());
            }
            ("@env.CLAUDE_CODE_SESSION_ID", value::Kind::Quoted) => {
                let session_id = &raw[1..raw.len() - 1];
                if session_id.is_empty() || session_id.contains('\\') {
                    return Err(invalid());
                }
                ctx.env
                    .insert("CLAUDE_CODE_SESSION_ID".into(), session_id.into());
            }
            _ => return Err(invalid()),
        }
    }

    let cmd = Cmd::Claim {
        ids: Vec::new(),
        next: false,
        scope: None,
        role: Some("orchestrator".into()),
        agent: None,
        ttl: None,
        start: false,
        run: None,
        session: true,
    };
    Ok((cmd, ctx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Data, Outcome, RuntimeSnap};
    use crate::clock::{EnvSlots, Slot, SlotsResult};
    use crate::lease::{AnchorKind, LeaseKind, Live};
    use crate::suite::gt10::{LocatedLine, script::PreparedScript};

    const LINE: usize = 23;
    const SEED: u64 = 159;
    const BASELINE: &str = r#"3 Claim role=orchestrator session=true @agent=seed-agent @env.CLAUDECODE="1" @env.CLAUDE_CODE_SESSION_ID="seed-thread""#;
    const REORDERED: &str = r#"3 Claim @env.CLAUDE_CODE_SESSION_ID="seed-thread" @agent=seed-agent session=true @env.CLAUDECODE="1" role=orchestrator"#;

    struct Case {
        name: &'static str,
        text: &'static str,
        actor: &'static str,
        session_id: &'static str,
        held: &'static str,
    }

    const CASES: [Case; 3] = [
        Case {
            name: "baseline values",
            text: BASELINE,
            actor: "seed-agent",
            session_id: "seed-thread",
            held: "claude:seed-thread",
        },
        Case {
            name: "actor changes",
            text: r#"3 Claim role=orchestrator session=true @agent=sample-agent-two @env.CLAUDECODE="1" @env.CLAUDE_CODE_SESSION_ID="seed-thread""#,
            actor: "sample-agent-two",
            session_id: "seed-thread",
            held: "claude:seed-thread",
        },
        Case {
            name: "session changes",
            text: r#"3 Claim role=orchestrator session=true @agent=seed-agent @env.CLAUDECODE="1" @env.CLAUDE_CODE_SESSION_ID="sample-thread-two""#,
            actor: "seed-agent",
            session_id: "sample-thread-two",
            held: "claude:sample-thread-two",
        },
    ];

    fn with_group<T>(text: &str, check: impl FnOnce(&GroupedRecord<'_>) -> T) -> T {
        let rows = [LocatedLine { line: LINE, text }];
        let prepared = PreparedScript::new(&rows);
        let groups = prepared.group().expect("synthetic rows must group");
        let [group] = groups.as_slice() else {
            panic!("expected one grouped record");
        };
        check(group)
    }

    fn typed_claim(case: &Case) -> (Cmd, Ctx) {
        let command = Cmd::Claim {
            ids: Vec::new(),
            next: false,
            scope: None,
            role: Some("orchestrator".into()),
            agent: None,
            ttl: None,
            start: false,
            run: None,
            session: true,
        };
        let context = Ctx {
            agent: Some(case.actor.into()),
            env: [
                ("CLAUDECODE".into(), "1".into()),
                ("CLAUDE_CODE_SESSION_ID".into(), case.session_id.into()),
            ]
            .into(),
            ..Ctx::default()
        };
        (command, context)
    }

    fn pin_graph(store: &Store, runtime: &RuntimeSnap) {
        assert_eq!((store.commit_seq, runtime.counters.0), (0, 0));
        assert!(store.dag.commits.is_empty());
        assert!(runtime.alloc.is_empty());
        let [main] = runtime.refs.as_slice() else {
            panic!("expected only main");
        };
        assert_eq!((main.id, main.name.as_str(), main.tip), (0, "main", None));
    }

    fn setup(case: &Case) -> Store {
        let mut store = Store::new();
        let reply = store.run(
            &Cmd::EnvSlots(EnvSlots {
                hold: vec![case.held.into()],
                ..EnvSlots::default()
            }),
            &Ctx::default(),
        );
        assert_eq!(
            (reply.outcome, reply.exit, reply.error),
            (Outcome::Ok, 0, None)
        );
        assert_eq!(
            reply.data,
            Data::Slots(SlotsResult {
                held: vec![case.held.into()],
                unheld: Vec::new(),
                readable: true,
            }),
        );
        assert_eq!(store.n, 1);
        assert!(store.env.readable);
        assert_eq!(store.env.slots.len(), 1);
        assert_eq!(
            store.env.slots.get(case.held),
            Some(&Slot {
                identity: case.held.into(),
                alias: None
            }),
        );

        let reply = store.run(
            &Cmd::Init {
                seed: SEED,
                params: Vec::new(),
                default_branch: None,
                tree: None,
            },
            &Ctx::default(),
        );
        assert_eq!(
            (reply.outcome, reply.exit, reply.error),
            (Outcome::Ok, 0, None)
        );
        assert_eq!(reply.branch.as_deref(), Some("main"));
        assert_eq!(
            (reply.rev, reply.commit, reply.rev_new),
            (Some(0), None, None)
        );
        let Data::Init(id, initial, config) = &reply.data else {
            panic!("expected native Init data");
        };
        let init = store.inited.as_ref().expect("Init must be visible");
        assert_ne!(*id, [0; 16]);
        assert_eq!(
            (init.seed, &init.store_id, &init.init, &init.config),
            (SEED, id, initial, config)
        );

        let runtime = store.runtime();
        assert_eq!((store.n, store.fence, runtime.counters.3), (2, 0, 0));
        assert!(store.leases.is_empty());
        assert!(runtime.leases.is_empty());
        assert_eq!(store.env.slots.len(), 1);
        assert!(store.env.slots.contains_key(case.held));
        pin_graph(&store, &runtime);
        store
    }

    fn pin_claim(case: &Case, store: &Store, reply: &Reply, n_before: u64) {
        assert_eq!(
            (reply.outcome, reply.exit, reply.error.as_ref()),
            (Outcome::Ok, 0, None),
            "{}",
            case.name
        );
        assert_eq!(reply.branch.as_deref(), Some("main"), "{}", case.name);
        assert_eq!((reply.commit, reply.rev_new), (None, None), "{}", case.name);
        assert_eq!(reply.data, Data::None, "{}", case.name);
        let runtime = store.runtime();
        let [observed] = runtime.leases.as_slice() else {
            panic!("{}: missing lease readback from supplied Store", case.name);
        };
        let lease = &observed.lease;
        assert_eq!(
            (
                lease.role.as_str(),
                lease.holder.as_str(),
                lease.branch.as_str()
            ),
            ("orchestrator", case.actor, "main"),
            "{}: supplied Store runtime role, holder, and branch",
            case.name
        );
        assert_eq!(
            (lease.anchor, lease.session.as_deref()),
            (AnchorKind::Session, Some(case.held)),
            "{}: supplied Store runtime session and anchor",
            case.name
        );
        assert_eq!(observed.live, Live::Alive, "{}", case.name);
        assert_eq!(
            (lease.id, lease.token, lease.kind),
            (1, 1, LeaseKind::Role),
            "{}",
            case.name
        );
        assert_eq!(
            (lease.task, lease.run, lease.ended),
            (None, None, None),
            "{}",
            case.name
        );
        assert!(lease.session_role, "{}", case.name);
        assert!(!lease.run_scoped, "{}", case.name);
        assert_eq!(store.leases.len(), 1, "{}", case.name);
        assert_eq!(store.leases.get(&1), Some(lease), "{}", case.name);
        assert_eq!(
            (store.n, store.fence, runtime.counters.3),
            (n_before + 1, 1, 1),
            "{}",
            case.name
        );
        pin_graph(store, &runtime);

        let [yielded] = reply.yields.as_slice() else {
            panic!("{}: expected only one yield", case.name);
        };
        let [row] = yielded.rows.as_slice() else {
            panic!("{}: expected only one grant row", case.name);
        };
        assert_eq!(yielded.proc, "tx.claim", "{}", case.name);
        let member = |key| {
            row.iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.as_str())
        };
        for (key, expected) in [
            ("lease", "L-1"),
            ("token", "1"),
            ("branch", "main"),
            ("task", "null"),
            ("role", "orchestrator"),
            ("holder", case.actor),
            ("anchor", "session"),
            ("run", "null"),
            ("reused", "false"),
        ] {
            assert_eq!(member(key), Some(expected), "{}: {key}", case.name);
        }
    }

    #[test]
    fn lowers_grouped_session_claim_to_typed_inputs() {
        let rows = CASES
            .iter()
            .map(|case| (case, case.text))
            .chain(std::iter::once((&CASES[0], REORDERED)));
        let observations: Vec<_> = rows
            .map(|(case, text)| (case, with_group(text, lower), typed_claim(case)))
            .collect();
        for (case, actual, expected) in observations {
            let Ok(actual) = actual else {
                panic!(
                    "{}: expected successful grouped Claim lowering, got {actual:?}",
                    case.name
                );
            };
            assert_eq!(actual.0, expected.0, "{}: Cmd", case.name);
            assert_eq!(actual.1, expected.1, "{}: Ctx", case.name);
        }
    }

    #[test]
    fn executes_grouped_session_claim_in_supplied_store() {
        let controls = CASES.each_ref().map(|case| {
            let mut store = setup(case);
            let n_before = store.n;
            let (command, context) = typed_claim(case);
            let reply = store.run(&command, &context);
            pin_claim(case, &store, &reply, n_before);
            let runtime = store.runtime();
            let lease = &runtime.leases[0];
            eprintln!(
                "TYPED CONTROL OK [{}] outcome={:?} branch={:?} grant=L-{} token={} kind={:?} role={} holder={} anchor={:?} session={} live={:?} ended={:?} task={:?} run={:?} session_role={} fence={} n={}->{} graph_commits={} main_tip={:?}",
                case.name, reply.outcome, reply.branch, lease.lease.id, lease.lease.token, lease.lease.kind,
                lease.lease.role, lease.lease.holder, lease.lease.anchor, case.held, lease.live,
                lease.lease.ended, lease.lease.task, lease.lease.run, lease.lease.session_role,
                runtime.counters.3, n_before, store.n, store.dag.commits.len(), runtime.refs[0].tip,
            );
            reply
        });
        let observations = CASES.each_ref().map(|case| {
            let mut supplied = setup(case);
            let n_before = supplied.n;
            let result = with_group(case.text, |group| run(group, &mut supplied));
            (supplied, n_before, result)
        });
        for ((case, control), (supplied, n_before, actual)) in
            CASES.iter().zip(controls).zip(observations)
        {
            let Ok(reply) = actual else {
                panic!(
                    "{}: expected successful grouped Claim execution, got {actual:?}",
                    case.name
                );
            };
            pin_claim(case, &supplied, &reply, n_before);
            assert_eq!(reply, control, "{}: full typed reply", case.name);
        }
    }

    #[test]
    fn rejects_nonordinary_session_claim_before_dispatch() {
        let quoted = BASELINE.replace("session=true", r#"session="true""#);
        let rows = [
            (format!("{BASELINE} => lease_grant"), "=>", Issue::Capture),
            (
                format!("{BASELINE} role=orchestrator"),
                "role=",
                Issue::DuplicateField("role".into()),
            ),
            (
                format!("{BASELINE} @branch=main"),
                "@branch=",
                Issue::UnsupportedField("@branch".into()),
            ),
            (
                format!("{BASELINE} next=true"),
                "next=",
                Issue::UnsupportedField("next".into()),
            ),
            (
                BASELINE.replace("session=true ", ""),
                "Claim",
                Issue::MissingField("session".into()),
            ),
            (
                quoted.clone(),
                r#""true""#,
                Issue::InvalidValue("session".into()),
            ),
            (
                format!("{quoted} agent=seed-agent"),
                "agent=",
                Issue::UnsupportedField("agent".into()),
            ),
        ];
        let observed: Vec<_> = rows
            .into_iter()
            .map(|(text, marker, issue)| {
                let column = text.rfind(marker).expect("expected diagnostic marker") + 1;
                let mut supplied = setup(&CASES[0]);
                let (before, n_before) = (supplied.runtime(), supplied.n);
                let local = with_group(&text, |group| run(group, &mut supplied));
                (
                    local,
                    Diagnostic {
                        line: LINE,
                        column,
                        issue,
                    },
                    (text, supplied, before, n_before),
                )
            })
            .collect();

        eprintln!(
            "GROUPED REJECTION CONTROLS OK: {:?}",
            observed
                .iter()
                .map(|(_, expected, _)| expected)
                .collect::<Vec<_>>()
        );
        for (actual, expected, (text, supplied, before, n_before)) in observed {
            match actual {
                Err(local) => assert_eq!(local, expected),
                _ => panic!(
                    "expected specific local Claim admission diagnostic {expected:?}, got {actual:?}"
                ),
            }
            assert_eq!(supplied.n, n_before, "{text}");
            assert_eq!(supplied.runtime(), before, "{text}");
            assert!(supplied.leases.is_empty(), "{text}");
            assert_eq!(supplied.fence, 0, "{text}");
        }
    }
}
