//! Streams through the Store API: the base stream of [API §19] examples 02–05 and the refusals of [API §9.1], §10.

use super::*;
use crate::api::{Data, Door, LeaseSnap, Meta, RuntimeSnap, StampCtx};
use crate::clock::{EnvClock, Stamp};
use crate::lease::{AnchorKind, Live};
use crate::state::Aspect;
use crate::tx::{Guard, Take};

/// Example 02: a data-level `Tx` creating a parent, two ordered children and a `blocks` edge ([API §9.1], §9.5,
/// §5.8), then an E105 refusal.
fn base_tx(s: &mut S) -> Reply {
    let mut ctx = orch();
    ctx.key = Some("plan-api".into());
    let stmts = vec![
        Stmt::Create {
            name: Some("api".into()),
            kind: "task".into(),
            fields: vec![
                ("title".into(), t("Ship the Store API")),
                ("priority".into(), t("P1")),
            ],
            body: None,
            under: None,
            position: None,
            edges_out: vec![],
            edges_in: vec![],
        },
        child("ch", "Write the chapter", Target::Var("api".into())),
        Stmt::Create {
            name: Some("ex".into()),
            kind: "task".into(),
            fields: vec![("title".into(), t("Write the examples"))],
            body: None,
            under: Some(Target::Var("api".into())),
            position: Some(Position::Last),
            edges_out: vec![],
            edges_in: vec![("blocks".into(), Target::Var("ch".into()))],
        },
    ];
    s.ok(
        Cmd::Tx {
            stmts,
            message: "plan the Store API work".into(),
        },
        ctx,
    )
}

#[test]
fn example_02_creates_and_orders() {
    let mut s = S::base();
    let rt = s.st.runtime();
    let l1 = &rt.leases[0];
    assert_eq!(
        (l1.lease.id, l1.lease.token, l1.lease.holder.as_str()),
        (1, 1, "orch")
    );
    assert_eq!(l1.lease.anchor.name(), "session");
    assert!(l1.lease.session_role);
    let r = base_tx(&mut s);
    assert_eq!((r.rev, r.rev_new, r.commit), (Some(0), Some(1), Some(1)));
    assert_eq!(r.key.as_deref(), Some("plan-api"));
    assert_eq!(
        r.statements.len(),
        6,
        "create, create + move, create + move + edge"
    );
    assert_eq!(r.ready, vec![Nid(2)]);
    assert_eq!(r.other, vec![Nid(1), Nid(3)]);
    let snap = s.st.snapshot("main", Some(1));
    let n = |id: u32| snap.nodes.iter().find(|x| x.id == Nid(id)).unwrap();
    assert_eq!(n(2).node.order.as_deref(), Some("V"));
    assert_eq!(n(3).node.order.as_deref(), Some("k"));
    assert_eq!(n(2).node.parent, Some(Nid(1)));
    assert!(n(1).derived.as_ref().unwrap().container);
    assert!(n(2).derived.as_ref().unwrap().unblocked);
    assert!(n(3).derived.as_ref().unwrap().blocked);
    assert_eq!(n(1).node.creator.role, "orchestrator");
    assert_eq!(n(2).local, (1, 1, 1));
    // An unknown kind is E105, exit 2, and nothing is written.
    let e = s.refused(
        tx(vec![node("x", "tsk", &[("title", t("x"))])]),
        orch(),
        "E105",
    );
    assert_eq!(e.exit, 2);
    assert_eq!(s.st.commit_seq, 1);
}

#[test]
fn example_03_a_guard_conflict_then_success() {
    let mut s = S::base();
    base_tx(&mut s);
    let guarded = |status: &str| Stmt::Set {
        target: Target::Id(Nid(2)),
        fields: vec![("title".into(), t("Write chapter 1"))],
        incr: vec![],
        body: None,
        guard: Some(Guard {
            if_status: Some(status.to_string()),
            ..Default::default()
        }),
    };
    let e = s.refused(tx(vec![guarded("in_progress")]), orch(), "E401");
    assert_eq!(e.exit, 4);
    let r = s.ok(tx(vec![guarded("open")]), orch());
    assert_eq!(r.rev_new, Some(2));
}

#[test]
fn example_04_claim_start_and_complete() {
    let mut s = S::base();
    base_tx(&mut s);
    s.ok(
        Cmd::EnvSlots(EnvSlots {
            alias: vec![("claude:s1".into(), "claude:s1c".into())],
            ..Default::default()
        }),
        Ctx::default(),
    );
    let ctx = Ctx {
        door: Door::Mcp,
        client_info: Some("claude-code".into()),
        stamp: Some(StampCtx {
            session_id: Some("s1".into()),
            agent_id: Some("ag7".into()),
            agent_type: Some("developer".into()),
            cwd: Some("C:/work/moirai".into()),
        }),
        ..Default::default()
    };
    let r = s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(2))],
            next: false,
            scope: None,
            role: None,
            agent: None,
            ttl: None,
            start: true,
            run: None,
            session: false,
        },
        ctx,
    );
    assert_eq!(
        r.rev_new,
        Some(2),
        "claim --start commits open -> in_progress"
    );
    let y = &r.yields[0].rows[0];
    assert!(y.contains(&("lease".into(), "L-2".into())));
    assert!(y.contains(&("holder".into(), "claude:ag7".into())));
    assert!(y.contains(&("anchor".into(), "session".into())));
    assert!(y.contains(&("role".into(), "developer".into())));
    s.ok(
        Cmd::EnvClock(EnvClock {
            advance_ms: Some(600_000),
            ..Default::default()
        }),
        Ctx::default(),
    );
    let r = s.ok(
        Cmd::Complete {
            id: Target::Id(Nid(2)),
            outcome: "done".into(),
            summary: "chapter written".into(),
            evidence: vec!["commit:abc1234".into()],
            move_lease: None,
        },
        Ctx {
            lease: Some("L-2".into()),
            ..Default::default()
        },
    );
    assert_eq!(r.rev_new, Some(3));
    assert_eq!(r.ready, vec![Nid(3)], "#3 was blocked by #2 only");
    let c = &s.st.dag.commits[&3];
    assert_eq!(c.message, "chapter written\n\nevidence: commit:abc1234");
    let snap = s.st.snapshot("main", Some(3));
    let two = snap.nodes.iter().find(|x| x.id == Nid(2)).unwrap();
    assert_eq!(
        (two.node.status.as_str(), two.node.resolution.as_str()),
        ("done", "completed")
    );
    assert!(s.st.leases[&2].ended.is_some(), "released into settled");
}

#[test]
fn example_05_idempotency_replays_and_mismatches() {
    let mut s = S::base();
    base_tx(&mut s);
    let r = base_tx(&mut s);
    assert_eq!(r.outcome, Outcome::Replayed);
    assert_eq!(r.commit, Some(1));
    assert_eq!(s.st.commit_seq, 1);
    let mut ctx = orch();
    ctx.key = Some("plan-api".into());
    let e = s.refused(tx(vec![task("z", "another")]), ctx, "E408");
    assert_eq!(e.exit, 9);
    // A refusal records nothing: the same key can be retried after the refusal.
    let mut ctx = orch();
    ctx.key = Some("k2".into());
    s.refused(
        tx(vec![node("x", "tsk", &[("title", t("x"))])]),
        ctx.clone(),
        "E105",
    );
    s.ok(tx(vec![task("y", "y")]), ctx.clone());
    // A default key replays within its window and not after it.
    let dctx = orch();
    let a = s.ok(tx(vec![task("q", "same")]), dctx.clone());
    let b = s.ok(tx(vec![task("q", "same")]), dctx.clone());
    assert_eq!(b.outcome, Outcome::Replayed);
    assert_eq!(a.rev_new, b.commit);
    s.ok(
        Cmd::EnvClock(EnvClock {
            advance_ms: Some(601_000),
            ..Default::default()
        }),
        Ctx::default(),
    );
    let c = s.ok(tx(vec![task("q", "same")]), dctx);
    assert_eq!(
        c.outcome,
        Outcome::Ok,
        "the default window of 10 min passed"
    );
}

#[test]
fn the_role_write_policy_refuses_without_a_lease() {
    let mut s = S::base();
    // An unleased caller may remember a note (WC-029) but not create a task; from a Claude Code session, whose model
    // profile writes free-form `TX` ([90 §8.2]).
    s.ok(
        tx(vec![node("n", "note", &[("title", t("a note"))])]),
        Ctx {
            client: Some("claude".into()),
            ..Ctx::default()
        },
    );
    let e = s.refused(tx(vec![task("x", "t")]), Ctx::default(), "E406");
    assert_eq!(e.exit, 6);
    // A node DELETE is the orchestrator's (WX-001, the binder's E406).
    base_tx(&mut s);
    s.refused(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(4)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }]),
        Ctx::default(),
        "E406",
    );
}

#[test]
fn status_machines_guard_transitions() {
    let mut s = S::base();
    base_tx(&mut s);
    // Direct done -> open is refused. REOPEN changes done -> reopened (GR-001).
    s.ok(tx(vec![set(3, &[("status", t("in_progress"))])]), orch());
    s.ok(tx(vec![set(3, &[("done", P::Bool(true))])]), orch());
    s.refused(tx(vec![set(3, &[("status", t("open"))])]), orch(), "E404");
    s.refused(
        tx(vec![set(3, &[("done", P::Bool(false))])]),
        orch(),
        "E404",
    );
    let r = s.ok(
        tx(vec![Stmt::Reopen {
            target: Target::Id(Nid(3)),
            reason: "not done".into(),
        }]),
        orch(),
    );
    let snap = s.st.snapshot("main", r.rev_new);
    let three = snap.nodes.iter().find(|x| x.id == Nid(3)).unwrap();
    assert_eq!(three.node.status, "reopened");
    assert_eq!(
        three.node.fields.get("reopen_count"),
        Some(&crate::value::Value::Counter(1))
    );
    // A parent with an unfinished child cannot be done (GD-001).
    s.refused(tx(vec![set(1, &[("status", t("done"))])]), orch(), "E404");
    // A verdict gating #3 refuses its completion (GD-002) but not its readiness.
    s.ok(
        tx(vec![
            node(
                "v",
                "verdict",
                &[("title", t("review")), ("outcome", t("fail_fixable"))],
            ),
            Stmt::Link {
                src: Target::Var("v".into()),
                kind: "gates".into(),
                dst: Target::Id(Nid(3)),
                pinned: None,
            },
        ]),
        orch(),
    );
    s.ok(tx(vec![set(3, &[("status", t("in_progress"))])]), orch());
    s.refused(tx(vec![set(3, &[("status", t("done"))])]), orch(), "E404");
}

/// TG-001 and GD-001 on the typed transaction SET door.
#[test]
fn an_in_progress_task_cannot_finish_with_an_unfinished_child() {
    let snapshot = |s: &S| s.st.snapshot("main", s.st.dag.live("main").unwrap().tip);
    for terminal_status in ["done", "cancelled"] {
        let mut s = S::base();
        let created = s.ok(
            tx(vec![
                task("parent", "Parent"),
                child("child", "Child", Target::Var("parent".into())),
            ]),
            orch(),
        );
        let parent = created.statements[0].targets[0];
        let child_id = created.statements[1].targets[0];
        let assert_tasks = |snap: &crate::api::Snapshot, parent_status, child_status| {
            for (id, status, parent_id) in [
                (parent, parent_status, None),
                (child_id, child_status, Some(parent)),
            ] {
                let node = &snap.nodes.iter().find(|row| row.id == id).unwrap().node;
                assert!(node.live(), "{id} is live");
                assert_eq!(node.kind, "task");
                assert_eq!((node.status.as_str(), node.parent), (status, parent_id));
            }
        };
        let finish_parent = || tx(vec![set(parent.0, &[("status", t("done"))])]);
        s.ok(
            tx(vec![set(parent.0, &[("status", t("in_progress"))])]),
            orch(),
        );
        let before = snapshot(&s);
        assert_tasks(&before, "in_progress", "open");
        let refused = s.refused(finish_parent(), orch(), "E404");
        assert_eq!(
            refused.error.unwrap().detail,
            format!("{parent} has unfinished children: {child_id}")
        );
        assert_eq!(snapshot(&s), before, "refusal preserves tip and state");

        s.ok(
            tx(vec![set(child_id.0, &[("status", t(terminal_status))])]),
            orch(),
        );
        let child_finished = snapshot(&s);
        assert_tasks(&child_finished, "in_progress", terminal_status);
        let completed = s.ok(finish_parent(), orch());
        let after = snapshot(&s);
        assert!(completed.commit.is_some());
        assert_eq!(after.commit, completed.commit);
        assert_ne!(after.commit, child_finished.commit);
        assert_tasks(&after, "done", terminal_status);
    }
}

#[test]
fn deleting_a_gate_endpoint_drops_or_repoints_the_structural_edge() {
    use crate::markers::MKind;
    use crate::state::{EdgeKey, EdgeProps, Tomb};
    use std::collections::BTreeMap;

    let [task_id, verdict_id, replacement_task, replacement_verdict] = [1, 2, 3, 4].map(Nid);
    let verdict = |name, title| {
        node(
            name,
            "verdict",
            &[
                ("title", t(title)),
                ("role", t("architecture-critic")),
                ("outcome", t("fail_fixable")),
            ],
        )
    };
    let gate_to = |dst| EdgeKey {
        kind: "gates".into(),
        dst,
        disc: None,
    };
    let original_key = gate_to(task_id);
    let replacement_key = gate_to(replacement_task);
    let main_snapshot = |s: &S| s.st.snapshot("main", s.st.dag.live("main").unwrap().tip);
    let reason = "Remove gate endpoint";

    for (row, target, replacement) in [
        ("EG-011", task_id, None),
        ("EG-012", task_id, Some(replacement_task)),
        ("EG-013", verdict_id, Some(replacement_verdict)),
    ] {
        let mut s = S::base();
        let setup = s.run(
            tx(vec![
                task("gated", "Gated task"),
                verdict("gate", "Gating verdict"),
                task("other", "Other gated task"),
                verdict("other_gate", "Other gating verdict"),
            ]),
            orch(),
        );
        assert_eq!(
            (setup.outcome, setup.exit),
            (Outcome::Ok, 0),
            "{row}: create endpoints"
        );
        let setup = s.run(
            tx(vec![
                link(verdict_id.0, "gates", task_id.0),
                link(replacement_verdict.0, "gates", replacement_task.0),
            ]),
            orch(),
        );
        assert_eq!(
            (setup.outcome, setup.exit),
            (Outcome::Ok, 0),
            "{row}: link two live gates"
        );

        let before = main_snapshot(&s);
        let before_nodes: BTreeMap<_, _> = before.nodes.iter().map(|n| (n.id, &n.node)).collect();
        let endpoints = [task_id, verdict_id, replacement_task, replacement_verdict];
        for id in endpoints {
            assert!(
                before_nodes.get(&id).is_some_and(|node| node.live()),
                "{row}: {id} is live before deletion"
            );
        }
        let original = &before_nodes[&verdict_id].out;
        let control = &before_nodes[&replacement_verdict].out;
        assert_eq!(
            original,
            &BTreeMap::from([(original_key.clone(), EdgeProps::default())]),
            "{row}: original gate before deletion"
        );
        assert_eq!(
            control,
            &BTreeMap::from([(replacement_key.clone(), EdgeProps::default())]),
            "{row}: control gate before deletion"
        );
        let original_props = &original[&original_key];

        let deleted = s.run(
            tx(vec![Stmt::Delete {
                target: Target::Id(target),
                policy: None,
                replaced_by: replacement.map(Target::Id),
                release: false,
                reason: Some(reason.into()),
            }]),
            orch(),
        );
        let commit = before
            .commit
            .unwrap_or_else(|| panic!("{row}: setup committed the original gates"))
            + 1;
        assert_eq!(
            (
                deleted.outcome,
                deleted.exit,
                deleted.branch.as_deref(),
                deleted.rev,
                deleted.commit,
                deleted.rev_new
            ),
            (
                Outcome::Ok,
                0,
                Some("main"),
                before.commit,
                Some(commit),
                Some(commit)
            ),
            "{row}: delete commit receipt, refusal {:?}",
            deleted.error
        );
        assert_eq!(deleted.markers.len(), 1, "{row}: one delete marker");
        let marker = &deleted.markers[0];
        assert_eq!(
            (marker.kind, marker.id, marker.ref_.as_str(), marker.commit),
            (MKind::Deleted, target, "main", commit),
            "{row}: delete marker identifies the endpoint and commit"
        );

        let after = main_snapshot(&s);
        assert_eq!(after.commit, Some(commit), "{row}: deletion advances main");
        let after_nodes: BTreeMap<_, _> = after.nodes.iter().map(|n| (n.id, &n.node)).collect();
        assert_eq!(
            after_nodes.get(&target).and_then(|node| node.tomb.as_ref()),
            Some(&Tomb {
                reason: Some(reason.into()),
                replaced_by: replacement,
            }),
            "{row}: deleted endpoint tombstone"
        );
        for id in endpoints.into_iter().filter(|id| *id != target) {
            assert!(
                after_nodes.get(&id).is_some_and(|node| node.live()),
                "{row}: {id} survives deletion"
            );
        }

        let original_out = &after_nodes[&verdict_id].out;
        let replacement_out = &after_nodes[&replacement_verdict].out;
        if target == verdict_id {
            let mut expected = control.clone();
            expected.insert(original_key.clone(), original_props.clone());
            assert_eq!(
                replacement_out, &expected,
                "{row}: source repoint moves the exact gate to the replacement Verdict"
            );
            assert!(original_out.is_empty(), "{row}: old source loses its gate");
        } else {
            if replacement.is_some() {
                assert_eq!(
                    original_out,
                    &BTreeMap::from([(replacement_key.clone(), original_props.clone())]),
                    "{row}: destination repoint preserves the gate at the replacement Task"
                );
            } else {
                assert!(
                    original_out.is_empty(),
                    "{row}: destination deletion drops the original gate"
                );
            }
            assert_eq!(replacement_out, control, "{row}: control gate is unchanged");
            if replacement.is_none() {
                let [
                    [task_before, verdict_before, control_before],
                    [task_after, verdict_after, control_after],
                ] = [&before, &after].map(|snapshot| {
                    [task_id, verdict_id, replacement_task].map(|id| {
                        snapshot
                            .nodes
                            .iter()
                            .find(|node| node.id == id)
                            .unwrap_or_else(|| panic!("{row}: snapshot contains {id}"))
                            .derived
                            .as_ref()
                    })
                });
                assert!(
                    task_before.is_some_and(|task| task.gated),
                    "{row}: original Task was gated"
                );
                assert!(
                    task_after.is_none(),
                    "{row}: deleted Task has no derived row"
                );
                assert!(
                    control_before.is_some_and(|task| task.gated),
                    "{row}: control Task was gated"
                );
                assert!(
                    control_after.is_some_and(|task| task.gated),
                    "{row}: control Task is still gated"
                );
                assert_eq!(
                    verdict_before
                        .expect("EG-011: surviving Verdict has a derived row before deletion"),
                    verdict_after
                        .expect("EG-011: surviving Verdict has a derived row after deletion"),
                    "{row}: surviving Verdict derived row changed"
                );
            }
        }
    }
}

#[test]
fn flagged_gates_allows_claim_and_refuses_completion() {
    // policies.cases: $g_t (#12) is #1 here and $g_v (#13) is #2.
    let task_id = Nid(1);
    let verdict_id = Nid(2);
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("g_t", "Gates: gated task T"),
            node(
                "g_v",
                "verdict",
                &[
                    ("title", t("Gates: failing verdict V")),
                    ("role", t("architecture-critic")),
                    ("outcome", t("fail_fixable")),
                ],
            ),
            Stmt::Link {
                src: Target::Var("g_v".into()),
                kind: "gates".into(),
                dst: Target::Var("g_t".into()),
                pinned: None,
            },
        ]),
        orch(),
    );

    // eg-014: deleting the failing verdict keeps its flagged gates edge.
    let deleted = s.ok(
        mutation(
            "tx.rm",
            &[("id", t(&verdict_id.to_string())), ("reason", t("gone"))],
        ),
        orch(),
    );
    assert_eq!(deleted.exit, 0);
    assert!(deleted.ready.is_empty());
    assert_eq!(deleted.markers.len(), 1);
    let marker = &deleted.markers[0];
    assert_eq!(
        (marker.kind, marker.id, marker.ref_.as_str()),
        (crate::markers::MKind::Deleted, verdict_id, "main")
    );

    let main_snapshot = |s: &S| s.st.snapshot("main", s.st.dag.live("main").unwrap().tip);
    let after_delete = main_snapshot(&s);
    let verdict = after_delete
        .nodes
        .iter()
        .find(|n| n.id == verdict_id)
        .unwrap();
    assert!(!verdict.node.live());
    assert_eq!(verdict.node.out.len(), 1);
    let (edge, props) = verdict.node.out.iter().next().unwrap();
    assert_eq!((edge.kind.as_str(), edge.dst), ("gates", task_id));
    assert!(props.flagged, "the retained gates edge must be flagged");

    let target = after_delete.nodes.iter().find(|n| n.id == task_id).unwrap();
    assert_eq!(target.node.status, "open");
    let row = target.derived.as_ref().unwrap();
    assert!(row.has_dangling);
    assert!(row.unblocked);
    assert!(row.gated);
    assert_eq!(
        crate::coord::ready_set(
            &s.st.dag,
            &s.st.alloc,
            "main",
            &s.st.leases,
            &s.st.env,
            Some("dev#14"),
            None,
        ),
        [task_id]
    );

    // Both eg-014-claim and eg-014-complete branch from eg-014.
    let mut completion = S { st: s.st.clone() };
    let claim = s.ok(
        claim_one(task_id.0, None),
        Ctx {
            branch: Some("main".into()),
            agent: Some("dev#14".into()),
            ..Default::default()
        },
    );
    assert_eq!((claim.outcome, claim.exit), (Outcome::Ok, 0));
    assert_eq!(claim.yields.len(), 1);
    let lease_yield = &claim.yields[0];
    assert_eq!(lease_yield.proc, "tx.claim");
    assert_eq!(lease_yield.rows.len(), 1);
    let fields = &lease_yield.rows[0];
    for (key, expected) in [
        ("lease", "L-2"),
        ("task", "#1"),
        ("holder", "dev#14"),
        ("branch", "main"),
        ("run", "null"),
    ] {
        let actual = fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str());
        assert_eq!(actual, Some(expected), "Claim yield field {key}");
    }
    let runtime = s.st.runtime();
    let lease = runtime.leases.iter().find(|l| l.lease.id == 2).unwrap();
    assert_eq!(
        (
            lease.lease.task,
            lease.lease.holder.as_str(),
            lease.lease.branch.as_str(),
            lease.lease.run,
            lease.live,
        ),
        (Some(task_id), "dev#14", "main", None, Live::Alive)
    );
    assert_eq!(main_snapshot(&s), after_delete);

    let before_complete = completion.st.commit_seq;
    let refused = completion.refused(
        mutation(
            "tx.set",
            &[("id", t(&task_id.to_string())), ("done", P::Bool(true))],
        ),
        orch(),
        "E404",
    );
    assert_eq!((refused.exit, refused.commit), (6, None));
    assert!(
        refused
            .error
            .unwrap()
            .detail
            .contains(&verdict_id.to_string())
    );
    assert_eq!(completion.st.commit_seq, before_complete);
    assert_eq!(main_snapshot(&completion), after_delete);
}

#[test]
fn deleting_verdict_with_drop_notify_names_the_task_in_complete_affected() {
    use crate::lq::eval::{QueryReq, V};

    let task_id = Nid(1);
    let verdict_id = Nid(2);
    let main_snapshot = |s: &S| s.st.snapshot("main", s.st.dag.live("main").unwrap().tip);
    let derived_rows = |snapshot: &crate::api::Snapshot| {
        snapshot
            .nodes
            .iter()
            .filter_map(|n| n.derived.clone().map(|row| (n.id, row)))
            .collect()
    };

    for (case, outcome, linked) in [
        ("linked failing verdict", "fail_fixable", true),
        ("unlinked passing verdict", "pass", false),
        ("linked passing verdict", "pass", true),
    ] {
        let mut s = S::base();
        s.ok(
            Cmd::Schema {
                items: vec![crate::schema::Item::Policy(crate::schema::PolicyItem {
                    name: "edges.gates.on-src-deleted".into(),
                    value: Some("drop-notify".into()),
                })],
                message: String::new(),
            },
            orch(),
        );
        let mut stmts = vec![
            task("g_t", "Gates: task T"),
            node(
                "g_v",
                "verdict",
                &[
                    ("title", t("Gates: verdict V")),
                    ("role", t("architecture-critic")),
                    ("outcome", t(outcome)),
                ],
            ),
        ];
        if linked {
            stmts.push(Stmt::Link {
                src: Target::Var("g_v".into()),
                kind: "gates".into(),
                dst: Target::Var("g_t".into()),
                pinned: None,
            });
        }
        s.ok(tx(stmts), orch());

        let before = main_snapshot(&s);
        let verdict = before.nodes.iter().find(|n| n.id == verdict_id).unwrap();
        assert!(
            verdict.node.live(),
            "{case}: verdict must be live before deletion"
        );
        assert_eq!(
            verdict.node.out.len(),
            usize::from(linked),
            "{case}: expected outgoing edge count before deletion"
        );
        if linked {
            let (edge, props) = verdict.node.out.iter().next().unwrap();
            assert_eq!(
                (edge.kind.as_str(), edge.dst, props.flagged),
                ("gates", task_id, false),
                "{case}: live gates edge before deletion"
            );
        }
        let before_task = before.nodes.iter().find(|n| n.id == task_id).unwrap();
        let before_row = before_task.derived.as_ref().unwrap();
        let initially_gated = outcome == "fail_fixable";
        assert_eq!(
            (before_row.gated, before_row.has_dangling),
            (initially_gated, false),
            "{case}"
        );

        let complete_task = || {
            mutation(
                "tx.set",
                &[("id", t(&task_id.to_string())), ("done", P::Bool(true))],
            )
        };
        if initially_gated {
            assert_eq!(
                (before_task.node.live(), before_task.node.status.as_str()),
                (true, "open"),
                "{case}: task is live and open before deletion"
            );
            let mut blocked = S { st: s.st.clone() };
            let refused = blocked.refused(complete_task(), orch(), "E404");
            assert_eq!((refused.exit, refused.commit), (6, None), "{case}");
            assert!(
                refused
                    .error
                    .unwrap()
                    .detail
                    .contains(&verdict_id.to_string()),
                "{case}: refusal names the gating verdict"
            );
            assert_eq!(main_snapshot(&blocked), before, "{case}");
        }

        let deleted = s.ok(
            mutation(
                "tx.rm",
                &[("id", t(&verdict_id.to_string())), ("reason", t("gone"))],
            ),
            orch(),
        );
        assert_eq!((deleted.outcome, deleted.exit), (Outcome::Ok, 0), "{case}");
        let commit = deleted.commit.expect("the delete commits");
        assert_eq!(deleted.markers.len(), 1, "{case}");
        let marker = &deleted.markers[0];
        assert_eq!(
            (marker.kind, marker.id, marker.ref_.as_str()),
            (crate::markers::MKind::Deleted, verdict_id, "main"),
            "{case}"
        );

        let after = main_snapshot(&s);
        assert_eq!(
            after.commit,
            Some(commit),
            "{case}: delete commit is the tip"
        );
        let verdict = after.nodes.iter().find(|n| n.id == verdict_id).unwrap();
        assert!(!verdict.node.live(), "{case}: verdict is a tombstone");
        assert!(verdict.node.out.is_empty(), "{case}: gates edge is gone");
        let after_task = after.nodes.iter().find(|n| n.id == task_id).unwrap();
        assert!(after_task.node.live(), "{case}: task survives");
        assert_eq!(after_task.node.status, "open", "{case}");
        let after_row = after_task.derived.as_ref().unwrap();
        assert_eq!(
            (after_row.gated, after_row.has_dangling),
            (false, false),
            "{case}"
        );

        // A passing verdict leaves every task predicate unchanged. Only the linked arm has a notification.
        if !initially_gated {
            assert_eq!(before_row, after_row, "{case}: task P_F15 row changed");
        }
        let expected_derived: &[Nid] = if initially_gated {
            &[task_id, verdict_id]
        } else {
            &[verdict_id]
        };
        let derived = crate::derived::affected(&derived_rows(&before), &derived_rows(&after));
        assert_eq!(
            derived.into_iter().collect::<Vec<_>>(),
            expected_derived,
            "{case}: derived-only changes"
        );

        let expected_affected: &[Nid] = if linked {
            &[task_id, verdict_id]
        } else {
            &[verdict_id]
        };
        let stored = &s.st.dag.commits[&commit];
        assert!(stored.affected_complete, "{case}: affected is complete");
        assert_eq!(
            stored.affected, expected_affected,
            "{case}: stored affected list"
        );

        let parent = before.commit.expect("the delete has a parent commit");
        let feed_query = format!(
            "CALL changes(since: s{parent}) YIELD seq, ref, commit, node, op, aspect, name, affected \
             WHERE name = 'GATES' RETURN seq, ref, commit, node, op, aspect, name, affected"
        );
        let rows =
            s.st.query(&QueryReq::lq(&feed_query), &orch())
                .expect("the change feed is readable")
                .rows;
        if linked {
            let delete_seq =
                i64::try_from(commit).expect("the delete sequence fits in an LQ integer");
            assert_eq!(
                rows,
                [vec![
                    V::Int(delete_seq),
                    V::text("main"),
                    V::Rev(commit),
                    V::Node(verdict_id),
                    V::text("-"),
                    V::text("edge"),
                    V::text("GATES"),
                    V::List(vec![V::Node(task_id), V::Node(verdict_id)]),
                ]],
                "{case}: GATES removal feed row"
            );
        } else {
            assert!(
                rows.is_empty(),
                "{case}: unexpected GATES feed rows {rows:?}"
            );
        }

        if initially_gated {
            let completed = s.run(complete_task(), orch());
            assert_eq!(
                (completed.outcome, completed.exit),
                (Outcome::Ok, 0),
                "{case}: completion after verdict deletion: {:?}",
                completed.error
            );
            let completion_commit = completed.commit.expect("the completion commits");
            assert_ne!(completion_commit, commit, "{case}: a distinct commit");
            let completed = main_snapshot(&s);
            assert_eq!(
                completed.commit,
                Some(completion_commit),
                "{case}: completion commit is the tip"
            );
            let task = completed.nodes.iter().find(|n| n.id == task_id).unwrap();
            assert!(task.node.live(), "{case}: completed task survives");
            assert_eq!(task.node.status, "done", "{case}");
        }
    }
}

/// [F08 §8.4.6], EG-009 and EG-015: the default policy silently drops an edge from a nonblocking source.
#[test]
fn deleting_nonblocking_sources_with_default_policy_drops_edges_without_notice() {
    use crate::derived::recompute_all;
    use crate::value::Value;

    let [source, survivor] = [Nid(1), Nid(2)];
    let passing_verdict = node(
        "verdict",
        "verdict",
        &[
            ("title", t("Passing verdict")),
            ("role", t("architecture-critic")),
            ("outcome", t("pass")),
        ],
    );
    for (case, edge_kind, create_source) in [
        ("EG-009", "blocks", task("blocker", "Blocker")),
        ("EG-015", "gates", passing_verdict),
    ] {
        let mut s = S::base();
        s.ok(
            tx(vec![create_source, task("survivor", "Survivor")]),
            orch(),
        );
        s.ok(tx(vec![link(source.0, edge_kind, survivor.0)]), orch());
        if edge_kind == "blocks" {
            s.ok(tx(vec![set(source.0, &[("done", P::Bool(true))])]), orch());
        }

        let parent = s.st.dag.live("main").unwrap().tip.unwrap();
        let before = s.st.dag.state_at(Some(parent), &s.st.alloc);
        let live_source = before.live(source).expect("the source starts live");
        assert_eq!(live_source.out.len(), 1, "{case}: one outgoing edge");
        let (edge, props) = live_source.out.iter().next().unwrap();
        assert_eq!(
            (edge.kind.as_str(), edge.dst, edge.disc, props.flagged),
            (edge_kind, survivor, None, false),
            "{case}: live, unflagged crossing edge"
        );

        let before_rows = recompute_all(&before);
        if edge_kind == "blocks" {
            assert_eq!(
                before_rows[&source].done,
                Some(true),
                "{case}: finished blocker"
            );
        } else {
            assert_eq!(
                live_source.fields.get("outcome"),
                Some(&Value::Enum("pass".into())),
                "{case}: passing verdict"
            );
        }
        let before_row = &before_rows[&survivor];
        assert_eq!(
            (
                before_row.open_blockers,
                before_row.gated,
                before_row.has_dangling
            ),
            (0, false, false),
            "{case}: the source is already nonblocking"
        );
        let live_survivor = before.live(survivor).expect("the survivor starts live");

        let deleted = s.ok(
            tx(vec![Stmt::Delete {
                target: Target::Id(source),
                policy: None,
                replaced_by: None,
                release: false,
                reason: None,
            }]),
            orch(),
        );
        assert_eq!((deleted.outcome, deleted.exit), (Outcome::Ok, 0), "{case}");
        let commit = deleted.commit.expect("the delete commits");
        assert_eq!(
            s.st.dag.live("main").unwrap().tip,
            Some(commit),
            "{case}: delete commit is the tip"
        );
        let stored = &s.st.dag.commits[&commit];
        assert_eq!(stored.parents, [parent], "{case}: delete parent");
        let after = s.st.dag.state_at(Some(commit), &s.st.alloc);
        let tombstone = &after.nodes[&source];
        assert!(!tombstone.live(), "{case}: source is a tombstone");
        assert!(
            tombstone.out.is_empty(),
            "{case}: source tombstone must have no outgoing edge"
        );
        assert_eq!(
            after.live(survivor),
            Some(live_survivor),
            "{case}: live survivor"
        );
        assert_eq!(
            &recompute_all(&after)[&survivor],
            before_row,
            "{case}: survivor predicates"
        );
        assert!(stored.affected_complete, "{case}: affected is complete");
        assert_eq!(stored.affected, [source], "{case}: affected is source-only");
    }
}

/// EG-004/EF-004 and EG-032 apply the structural source-delete policies of [F08 §9.6].
#[test]
fn deleting_structural_sources_updates_parent_and_drops_dependencies() {
    use crate::derived::Row;
    use crate::state::{EdgeKey, EdgeProps};

    let delete = |id| {
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(id)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }])
    };

    {
        let case = "EG-004/EF-004";
        let (parent, leaf) = (1, 2);
        let rollup = |row: &Row| {
            (
                row.children_total,
                row.children_done,
                row.container,
                row.ready_to_close,
            )
        };
        let mut s = S::base();
        s.ok(
            tx(vec![
                task("parent", "Parent"),
                child("leaf", "Leaf", Target::Var("parent".into())),
            ]),
            orch(),
        );
        s.ok(tx(vec![i8_close(leaf)]), orch());

        let before = i8_snapshot(&s, "main");
        let child = i8_snap_node(&before, leaf);
        assert!(child.node.live(), "{case}: leaf starts live");
        assert_eq!(
            i8_pair(child),
            ("done", "completed"),
            "{case}: completed leaf"
        );
        assert_eq!(
            child.node.parent,
            Some(Nid(parent)),
            "{case}: initial parent"
        );
        assert_eq!(
            rollup(i8_snap_node(&before, parent).derived.as_ref().unwrap()),
            (1, 1, true, true),
            "{case}: parent rollup before deletion"
        );

        let reply = s.ok(delete(leaf), orch());
        let after = i8_snapshot(&s, "main");
        assert_eq!(
            reply.commit,
            before.commit.map(|seq| seq + 1),
            "{case}: delete commits"
        );
        assert_eq!(
            after.commit, reply.commit,
            "{case}: delete commit is the tip"
        );
        let tombstone = &i8_snap_node(&after, leaf).node;
        assert!(tombstone.tomb.is_some(), "{case}: leaf is a tombstone");
        assert_eq!(
            tombstone.parent, None,
            "{case}: leaf tombstone has no parent"
        );
        let survivor = i8_snap_node(&after, parent);
        assert!(survivor.node.live(), "{case}: parent stays live");
        assert_eq!(
            rollup(survivor.derived.as_ref().unwrap()),
            (0, 0, false, false),
            "{case}: parent rollup after deletion"
        );
    }

    {
        let case = "EG-032";
        let (source, destination) = (1, 2);
        let edge = EdgeKey {
            kind: "depends_on".into(),
            dst: Nid(destination),
            disc: None,
        };
        let mut s = S::base();
        s.ok(
            tx(vec![
                node("source", "doc", &[("title", t("Source"))]),
                node("destination", "doc", &[("title", t("Destination"))]),
            ]),
            orch(),
        );
        s.ok(tx(vec![link(source, "depends_on", destination)]), orch());

        let before = i8_snapshot(&s, "main");
        let live_source = &i8_snap_node(&before, source).node;
        assert!(live_source.live(), "{case}: source starts live");
        assert_eq!(live_source.out.len(), 1, "{case}: one outgoing edge");
        assert_eq!(
            live_source.out.get(&edge),
            Some(&EdgeProps::default()),
            "{case}: exact initial dependency with default props"
        );
        let before_destination = i8_snap_node(&before, destination);
        assert!(
            before_destination.node.live(),
            "{case}: destination starts live"
        );
        let before_row = before_destination.derived.as_ref().unwrap();

        let reply = s.run(delete(source), orch());
        assert_eq!(
            (reply.outcome, reply.exit),
            (Outcome::Ok, 0),
            "{case}: source delete succeeds, got {:?}",
            reply.error
        );
        let after = i8_snapshot(&s, "main");
        assert_eq!(
            reply.commit,
            before.commit.map(|seq| seq + 1),
            "{case}: delete commits"
        );
        assert_eq!(
            after.commit, reply.commit,
            "{case}: delete commit is the tip"
        );
        let tombstone = &i8_snap_node(&after, source).node;
        assert!(tombstone.tomb.is_some(), "{case}: source is a tombstone");
        assert!(
            !tombstone.out.contains_key(&edge),
            "{case}: source tombstone drops the exact dependency"
        );
        let after_destination = i8_snap_node(&after, destination);
        assert!(
            after_destination.node.live(),
            "{case}: destination stays live"
        );
        assert_eq!(
            after_destination.node, before_destination.node,
            "{case}: destination node is unchanged"
        );
        assert_eq!(
            after_destination.derived.as_ref(),
            Some(before_row),
            "{case}: destination predicates are unchanged"
        );
    }
}

/// [F08 §9.6] and EG-041 through EG-056 preserve directed historical edges on either endpoint deletion.
#[test]
fn deleting_either_endpoint_preserves_directed_historical_edges() {
    use crate::derived::recompute_all;
    use crate::state::{EdgeKey, EdgeProps, Tomb};

    let endpoint = |name, kind, title| {
        let mut fields = vec![("title", t(title))];
        if kind == "finding" {
            fields.push(("failure_scenario", t("Synthetic finding")));
        }
        node(name, kind, &fields)
    };

    for (edge_kind, src_kind, dst_kind, dst_case, src_case) in [
        ("refutes", "finding", "finding", "EG-041", "EG-042"),
        ("confirms", "finding", "finding", "EG-043", "EG-044"),
        ("verifies", "verdict", "task", "EG-045", "EG-046"),
        ("addresses", "task", "finding", "EG-047", "EG-048"),
        ("about", "note", "task", "EG-049", "EG-050"),
        ("discovered_from", "note", "task", "EG-051", "EG-052"),
        ("produced", "run", "note", "EG-053", "EG-054"),
        ("consumed", "run", "note", "EG-055", "EG-056"),
    ] {
        for (case, delete_source) in [(dst_case, false), (src_case, true)] {
            let mut s = S::base();
            let apply = |s: &mut S, phase: &str, stmts| {
                let reply = s.run(tx(stmts), orch());
                assert_eq!(
                    (reply.outcome, reply.exit),
                    (Outcome::Ok, 0),
                    "{case}: {phase} refused: {:?}",
                    reply.error
                );
                let commit = reply
                    .commit
                    .unwrap_or_else(|| panic!("{case}: {phase} has no commit"));
                (reply, commit)
            };
            let (created, fixture_commit) = apply(
                &mut s,
                "create",
                vec![
                    endpoint("src", src_kind, "Source"),
                    endpoint("dst", dst_kind, "Destination"),
                ],
            );
            let [src_create, dst_create] = created.statements.as_slice() else {
                panic!("{case}: expected two create receipts");
            };
            let [destination] = dst_create.targets.as_slice() else {
                panic!("{case}: expected one destination");
            };
            let [source] = src_create.targets.as_slice() else {
                panic!("{case}: expected one source");
            };
            let (source, destination) = (*source, *destination);

            let pinned = (edge_kind == "consumed").then(|| s.st.dag.commits[&fixture_commit].id);
            let (_, parent) = apply(
                &mut s,
                "link",
                vec![Stmt::Link {
                    src: Target::Id(source),
                    kind: edge_kind.into(),
                    dst: Target::Id(destination),
                    pinned: pinned.map(|_| "main".into()),
                }],
            );
            let before = s.st.dag.state_at(Some(parent), &s.st.alloc);
            let edge = EdgeKey {
                kind: edge_kind.into(),
                dst: destination,
                disc: None,
            };
            let live_source = before
                .live(source)
                .unwrap_or_else(|| panic!("{case}: source starts live"));
            let live_destination = before
                .live(destination)
                .unwrap_or_else(|| panic!("{case}: destination starts live"));
            assert!(
                live_source.uid > live_destination.uid,
                "{case}: stored direction runs from the higher UID"
            );
            let source_out = &live_source.out;
            assert_eq!(source_out.len(), 1, "{case}: one outgoing edge");
            let props = EdgeProps {
                pinned,
                ..EdgeProps::default()
            };
            assert_eq!(
                source_out.get_key_value(&edge),
                Some((&edge, &props)),
                "{case}: original {edge_kind} key and properties"
            );
            assert!(
                live_destination.out.is_empty(),
                "{case}: no reciprocal edge"
            );

            let (target, survivor) = if delete_source {
                (source, destination)
            } else {
                (destination, source)
            };
            let reason = "Directed history endpoint removed";
            let (_, commit) = apply(
                &mut s,
                "delete",
                vec![Stmt::Delete {
                    target: Target::Id(target),
                    policy: None,
                    replaced_by: None,
                    release: false,
                    reason: Some(reason.into()),
                }],
            );
            assert_eq!(
                s.st.dag.live("main").and_then(|branch| branch.tip),
                Some(commit),
                "{case}: delete commit is the tip"
            );
            assert_eq!(
                s.st.dag.commits[&commit].parents,
                [parent],
                "{case}: delete parent"
            );
            let after = s.st.dag.state_at(Some(commit), &s.st.alloc);
            if delete_source {
                let tomb_source = after.nodes.get(&source).filter(|node| !node.live());
                assert_eq!(
                    tomb_source.and_then(|node| node.out.get_key_value(&edge)),
                    Some((&edge, &props)),
                    "{case}: original {edge_kind} key and properties on the source tombstone"
                );
            } else {
                assert_eq!(
                    after
                        .live(source)
                        .and_then(|node| node.out.get_key_value(&edge)),
                    Some((&edge, &props)),
                    "{case}: original {edge_kind} key and properties on the live source"
                );
            }

            let mut tombstone = before.nodes[&target].clone();
            // The finding fixture's kind field is dropped by TB-012.
            tombstone.fields.remove("failure_scenario");
            tombstone.tomb = Some(Tomb {
                reason: Some(reason.into()),
                replaced_by: None,
            });
            assert_eq!(
                after.nodes.get(&target),
                Some(&tombstone),
                "{case}: exact tombstone"
            );
            assert_eq!(
                after.live(survivor),
                before.live(survivor),
                "{case}: unchanged live survivor"
            );
            assert_eq!(
                recompute_all(&after).get(&survivor),
                recompute_all(&before).get(&survivor),
                "{case}: unchanged survivor predicates"
            );
        }
    }
}

/// [F08 §10.4] and [RULES/delete-policy-matrix] EG-059/060 retain text-derived mentions across endpoint deletion.
#[test]
fn deleting_mention_endpoints_preserves_text_and_history() {
    use crate::api::{QueryInput, SnapNode, Snapshot};
    use crate::lq::ctx::Params;
    use crate::lq::eval::{Mode, V};
    use crate::state::{Body, EdgeKey, EdgeProps, Tomb};

    fn state(s: &mut S, at: Option<u64>) -> Box<Snapshot> {
        let reply = s.ok(
            Cmd::State {
                ref_: None,
                at,
                parts: None,
            },
            orch(),
        );
        let Data::State(snapshot) = reply.data else {
            panic!("expected a State snapshot");
        };
        snapshot
    }

    fn at(snap: &Snapshot, id: Nid) -> &SnapNode {
        snap.nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap_or_else(|| panic!("missing {id}"))
    }

    for (case, delete_source) in [("EG-059", false), ("EG-060", true)] {
        let mut s = S::base();
        let create = s.ok(
            tx(vec![
                node("src", "note", &[("title", t("Source"))]),
                node("dst", "note", &[("title", t("Destination"))]),
            ]),
            orch(),
        );
        let [src, dst] = create.statements.as_slice() else {
            panic!("{case}: expected two create receipts");
        };
        let ([source], [destination]) = (src.targets.as_slice(), dst.targets.as_slice()) else {
            panic!("{case}: each create must name one endpoint");
        };
        let (source, destination) = (*source, *destination);
        let text = format!("see {destination}");
        let edge = EdgeKey {
            kind: "mentions".into(),
            dst: destination,
            disc: None,
        };
        let exact_edge = [(edge, EdgeProps::default())].into_iter().collect();

        let set = s.ok(
            tx(vec![Stmt::Set {
                target: Target::Id(source),
                fields: vec![],
                incr: vec![],
                body: Some(Some(text.clone())),
                guard: None,
            }]),
            orch(),
        );
        let [set_body] = set.statements.as_slice() else {
            panic!("{case}: expected one Set receipt");
        };
        assert_eq!(set_body.targets, [source], "{case}: Set target");
        assert_eq!(set.rev, create.commit, "{case}: Set begins after Create");
        let parent = set.commit.expect("Set commits");
        let before = state(&mut s, None);
        assert_eq!(before.commit, Some(parent), "{case}: Set commit is current");
        let live_source = &at(&before, source).node;
        assert!(live_source.live(), "{case}: source starts live");
        assert!(
            at(&before, destination).node.live(),
            "{case}: destination starts live"
        );
        assert_eq!(
            live_source.body,
            Some(Body::Text(text.clone())),
            "{case}: stored source body"
        );
        assert_eq!(
            live_source.out, exact_edge,
            "{case}: body creates the exact mention"
        );

        let target = if delete_source { source } else { destination };
        let reason = "Mention endpoint removed";
        let delete = s.ok(
            tx(vec![Stmt::Delete {
                target: Target::Id(target),
                policy: None,
                replaced_by: None,
                release: false,
                reason: Some(reason.into()),
            }]),
            orch(),
        );
        let [deleted] = delete.statements.as_slice() else {
            panic!("{case}: expected one Delete receipt");
        };
        assert!(
            deleted.targets.contains(&target),
            "{case}: Delete receipt includes the explicit target"
        );
        assert_eq!(delete.rev, Some(parent), "{case}: Delete begins after Set");
        let commit = delete.commit.expect("Delete commits");
        assert_ne!(commit, parent, "{case}: Delete advances the tip");
        let after = state(&mut s, None);
        assert_eq!(
            after.commit,
            Some(commit),
            "{case}: Delete commit is current"
        );
        let actual_source = &at(&after, source).node;
        assert_eq!(
            at(&after, target).node.tomb,
            Some(Tomb {
                reason: Some(reason.into()),
                replaced_by: None,
            }),
            "{case}: deleted endpoint is the expected tombstone"
        );
        if delete_source {
            assert_eq!(
                actual_source.out, exact_edge,
                "{case}: exact mention on source tombstone"
            );
            assert_eq!(
                at(&after, destination),
                at(&before, destination),
                "{case}: live destination is unchanged"
            );
        } else {
            assert!(actual_source.live(), "{case}: source remains live");
            assert_eq!(
                actual_source.out, exact_edge,
                "{case}: exact mention to destination tombstone"
            );
            let reply = s.ok(
                Cmd::Query {
                    input: QueryInput::Lq(format!(
                        "MATCH (src:note {{id: {source}}})-[:MENTIONS]->(dst:DELETED)                          RETURN src.body, dst.id, dst.deleted_reason"
                    )),
                    params: Params::new(),
                    at: None,
                    mode: Mode::Run,
                    strict_gql: false,
                    ablations: Default::default(),
                },
                orch(),
            );
            let Data::Query(out) = reply.data else {
                panic!("{case}: expected query rows");
            };
            assert_eq!(
                out.rows,
                vec![vec![V::text(text), V::Node(destination), V::text(reason)]],
                "{case}: unchanged source text and destination tombstone through MENTIONS"
            );
        }

        let past = state(&mut s, Some(parent));
        assert_eq!(past.commit, before.commit, "{case}: historical commit");
        assert_eq!(
            past.nodes, before.nodes,
            "{case}: pre-delete nodes remain readable"
        );
    }
}

/// [F08 §9.6] and EG-057/058/061/062 preserve the normalized edge and the survivor's derived state.
#[test]
fn deleting_either_endpoint_preserves_normalized_symmetric_history() {
    use crate::state::{EdgeKey, EdgeProps, Tomb};

    for (case, edge_kind, node_kind, delete_source) in [
        ("EG-057", "contradicts", "rule", false),
        ("EG-058", "contradicts", "rule", true),
        ("EG-061", "relates", "note", false),
        ("EG-062", "relates", "note", true),
    ] {
        let mut s = S::base();
        let created = s.ok(
            tx(vec![
                node("first", node_kind, &[("title", t("First endpoint"))]),
                node("second", node_kind, &[("title", t("Second endpoint"))]),
            ]),
            orch(),
        );
        let mut endpoints = [
            created.statements[0].targets[0],
            created.statements[1].targets[0],
        ];
        let pair = s.st.dag.state_at(created.commit, &s.st.alloc);
        endpoints.sort_by_key(|id| pair.nodes[id].uid);
        let [source, destination] = endpoints;
        assert!(
            pair.nodes[&source].uid < pair.nodes[&destination].uid,
            "{case}: distinct endpoint UIDs"
        );

        let linked = s.ok(tx(vec![link(destination.0, edge_kind, source.0)]), orch());
        let parent = linked.commit.expect("the link commits");
        let before = s.st.dag.state_at(Some(parent), &s.st.alloc);
        let edge = EdgeKey {
            kind: edge_kind.into(),
            dst: destination,
            disc: None,
        };
        let source_out = &before.live(source).expect("the source starts live").out;
        let props = source_out
            .get(&edge)
            .unwrap_or_else(|| panic!("{case}: reverse link normalizes to the lower UID"));
        assert_eq!(*props, EdgeProps::default(), "{case}: original properties");
        assert_eq!(source_out.len(), 1, "{case}: one normalized edge");
        assert!(
            before.live(destination).unwrap().out.is_empty(),
            "{case}: no reciprocal edge"
        );

        let (target, survivor, source_state) = if delete_source {
            (source, destination, "source tombstone")
        } else {
            (destination, source, "live source")
        };
        let expected_identity = (survivor, pair.nodes[&survivor].uid);
        let survivor_row = |snapshot: crate::api::Snapshot, checkpoint: &str| {
            let observed = snapshot
                .nodes
                .into_iter()
                .find(|node| node.id == survivor)
                .unwrap_or_else(|| panic!("{case}: {checkpoint} survivor is in the snapshot"));
            assert_eq!(
                (observed.id, observed.node.uid),
                expected_identity,
                "{case}: {checkpoint} survivor identity"
            );
            assert!(
                observed.node.live(),
                "{case}: {checkpoint} survivor is live"
            );
            observed
                .derived
                .unwrap_or_else(|| panic!("{case}: {checkpoint} survivor derived row is present"))
        };
        let before_snapshot = s.st.snapshot("main", Some(parent));

        let reason = "Historical endpoint removed";
        let deleted = s.ok(
            tx(vec![Stmt::Delete {
                target: Target::Id(target),
                policy: None,
                replaced_by: None,
                release: false,
                reason: Some(reason.into()),
            }]),
            orch(),
        );
        assert_eq!((deleted.outcome, deleted.exit), (Outcome::Ok, 0), "{case}");
        let commit = deleted.commit.expect("the delete commits");
        assert_eq!(
            s.st.dag.live("main").unwrap().tip,
            Some(commit),
            "{case}: delete commit is the tip"
        );
        assert_eq!(
            s.st.dag.commits[&commit].parents,
            [parent],
            "{case}: delete parent"
        );
        let after = s.st.dag.state_at(Some(commit), &s.st.alloc);
        let source_out = &after.nodes[&source].out;
        assert_eq!(
            source_out.get_key_value(&edge),
            Some((&edge, props)),
            "{case}: original {edge_kind} key and properties on the {source_state}"
        );

        let mut tombstone = before.nodes[&target].clone();
        tombstone.tomb = Some(Tomb {
            reason: Some(reason.into()),
            replaced_by: None,
        });
        assert_eq!(
            after.nodes.get(&target),
            Some(&tombstone),
            "{case}: exact tombstone"
        );
        assert_eq!(
            after.live(survivor),
            before.live(survivor),
            "{case}: unchanged live survivor"
        );

        let after_snapshot = s.st.snapshot("main", Some(commit));
        assert_eq!(
            survivor_row(before_snapshot, "pre-delete"),
            survivor_row(after_snapshot, "post-delete"),
            "{case}: unchanged survivor derived row"
        );
    }
}

#[test]
fn merge_after_delete_notifies_only_the_surviving_source() {
    let source = Nid(1);
    let destination = Nid(2);
    let main_snapshot = |s: &S| s.st.snapshot("main", s.st.dag.live("main").unwrap().tip);
    let derived_rows = |snapshot: &crate::api::Snapshot| {
        snapshot
            .nodes
            .iter()
            .filter_map(|n| n.derived.clone().map(|row| (n.id, row)))
            .collect()
    };
    fn at(snap: &crate::api::Snapshot, id: Nid) -> &crate::api::SnapNode {
        snap.nodes.iter().find(|row| row.id == id).unwrap()
    }

    for (case, target, survivor, expected_affected) in [
        (
            "EG-017 destination deleted",
            destination,
            source,
            &[source, destination][..],
        ),
        ("EG-018 source deleted", source, destination, &[source][..]),
    ] {
        let mut s = S::base();
        s.ok(
            tx(vec![
                node("a", "lane", &[("title", t("Lane A"))]),
                node("b", "lane", &[("title", t("Lane B"))]),
                Stmt::Link {
                    src: Target::Var("a".into()),
                    kind: "merge_after".into(),
                    dst: Target::Var("b".into()),
                    pinned: None,
                },
            ]),
            orch(),
        );
        let before = main_snapshot(&s);
        assert_eq!(before.nodes.len(), 2, "{case}");
        assert_eq!(s.st.dag.refs.len(), 1, "{case}: only the main ref");
        for id in [source, destination] {
            let lane = &at(&before, id).node;
            assert!(lane.live(), "{case}: lane {id} is live before deletion");
            assert_eq!(lane.kind, "lane", "{case}: kind of {id}");
            assert_eq!(lane.parent, None, "{case}: parent of {id}");
        }
        let outgoing = &at(&before, source).node.out;
        assert_eq!(outgoing.len(), 1, "{case}: only one outgoing edge from A");
        let (edge, props) = outgoing.iter().next().unwrap();
        assert_eq!(
            (edge.kind.as_str(), edge.dst, edge.disc, props.flagged),
            ("merge_after", destination, None, false),
            "{case}: unflagged crossing edge"
        );
        assert!(at(&before, destination).node.out.is_empty(), "{case}");
        let survivor_before = at(&before, survivor).derived.as_ref().unwrap();

        let deleted = s.ok(
            tx(vec![Stmt::Delete {
                target: Target::Id(target),
                policy: None,
                replaced_by: None,
                release: false,
                reason: None,
            }]),
            orch(),
        );
        assert_eq!((deleted.outcome, deleted.exit), (Outcome::Ok, 0), "{case}");
        let commit = deleted.commit.expect("the delete commits");
        let after = main_snapshot(&s);
        assert_eq!(
            after.commit,
            Some(commit),
            "{case}: delete commit is the tip"
        );
        assert!(
            !at(&after, target).node.live(),
            "{case}: target is a tombstone"
        );
        assert!(
            at(&after, survivor).node.live(),
            "{case}: other lane survives"
        );
        assert!(
            at(&after, source).node.out.is_empty(),
            "{case}: crossing edge is gone"
        );
        assert_eq!(
            at(&after, survivor).derived.as_ref().unwrap(),
            survivor_before,
            "{case}: survivor P_F15 row"
        );
        let derived = crate::derived::affected(&derived_rows(&before), &derived_rows(&after));
        assert_eq!(
            derived.into_iter().collect::<Vec<_>>(),
            [target],
            "{case}: derived-only changes"
        );

        let stored = &s.st.dag.commits[&commit];
        assert!(stored.affected_complete, "{case}: affected is complete");
        assert_eq!(
            stored.affected, expected_affected,
            "{case}: stored affected list"
        );

        let key_rows =
            s.st.feed.rows.iter().filter(|row| {
                row.commit == Some(commit) && matches!(row.op.as_str(), "+" | "-" | "~")
            });
        let mut has_target_existence = false;
        for row in key_rows {
            has_target_existence |= row.node == Some(target) && row.aspect == "existence";
            assert_eq!(
                row.affected, expected_affected,
                "{case}: feed affected list for {:?} {} {}",
                row.node, row.aspect, row.name
            );
        }
        assert!(has_target_existence, "{case}: target existence key in feed");
    }
}

#[test]
fn invariants_refuse_cycles_and_depth() {
    let mut s = S::base();
    base_tx(&mut s);
    // #3 blocks #2 closes a cycle with #2 blocks #3 (I5′).
    let e = s.refused(tx(vec![link(3, "blocks", 2)]), orch(), "E405");
    assert!(e.error.unwrap().detail.contains("Cycle"));
    // A node never blocks its own descendant.
    s.refused(tx(vec![link(1, "blocks", 2)]), orch(), "E405");
    // A self-edge.
    s.refused(tx(vec![link(2, "relates", 2)]), orch(), "E405");
    // A finding needs failure_scenario (I11).
    s.refused(
        tx(vec![node("f", "finding", &[("title", t("f"))])]),
        orch(),
        "E405",
    );
    // A supersedes edge moves the target to superseded in the same commit (I6).
    s.ok(
        tx(vec![
            node("a", "note", &[("title", t("old"))]),
            node("b", "note", &[("title", t("new"))]),
            Stmt::Link {
                src: Target::Var("b".into()),
                kind: "supersedes".into(),
                dst: Target::Var("a".into()),
                pinned: None,
            },
        ]),
        orch(),
    );
    let snap = s.st.snapshot("main", s.st.dag.live("main").unwrap().tip);
    assert!(
        snap.nodes
            .iter()
            .any(|x| x.node.kind == "note" && x.node.status == "superseded")
    );
}

#[test]
fn leases_expire_renew_and_fence() {
    let mut completed_witnesses = Vec::new();
    let mut s = S::base();
    base_tx(&mut s);
    let dev = Ctx {
        agent: Some("dev".into()),
        ..Default::default()
    };
    s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(2))],
            next: false,
            scope: None,
            role: None,
            agent: None,
            ttl: Some(t("1m")),
            start: false,
            run: None,
            session: false,
        },
        dev.clone(),
    );
    let granted = &s.st.leases[&2];
    assert_eq!(
        (granted.id, granted.token),
        (2, 2),
        "grant key, id and token"
    );
    // Another holder cannot claim it (PD-011); the same holder gets the same lease back.
    s.refused(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(2))],
            next: false,
            scope: None,
            role: None,
            agent: None,
            ttl: None,
            start: false,
            run: None,
            session: false,
        },
        Ctx {
            agent: Some("other".into()),
            ..Default::default()
        },
        "E404",
    );
    let again = s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(2))],
            next: false,
            scope: None,
            role: None,
            agent: None,
            ttl: Some(t("1m")),
            start: false,
            run: None,
            session: false,
        },
        Ctx {
            no_dedupe: true,
            ..dev.clone()
        },
    );
    assert!(again.yields[0].rows[0].contains(&("reused".into(), "true".into())));
    let fence_before = s.st.fence;
    let token_before = s.st.leases[&2].token;
    let expires_before = s.st.leases[&2].expires;
    assert_eq!(fence_before, 2);
    // After the deadline the lease is not live (LL-003) and the task is ready again for others.
    s.ok(
        Cmd::EnvClock(EnvClock {
            advance_ms: Some(61_000),
            ..Default::default()
        }),
        Ctx::default(),
    );
    let rt = s.st.runtime();
    assert_eq!(
        rt.leases.iter().find(|l| l.lease.id == 2).unwrap().live,
        Live::Deadline
    );
    let expired = &s.st.leases[&2];
    assert_eq!(
        (expired.token, s.st.fence),
        (token_before, fence_before),
        "expiry preserves lease token and store fence"
    );
    assert!(crate::lease::i17p_fencing(expired, token_before));
    assert!(
        !crate::lease::i17p_fencing(expired, s.st.leases[&1].token),
        "an older token cannot fence an open lease"
    );

    s.refused(
        Cmd::Heartbeat {
            lease: "L-2".into(),
        },
        Ctx {
            agent: Some("other".into()),
            ..Default::default()
        },
        "E407",
    );
    // Its holder renews it by a heartbeat (I17′: the same token).
    let hb = s.ok(
        Cmd::Heartbeat {
            lease: "L-2".into(),
        },
        dev.clone(),
    );
    assert!(hb.yields[0].rows[0].contains(&("renewed".into(), "true".into())));
    let renewed = &s.st.leases[&2];
    assert_ne!(
        renewed.expires, expires_before,
        "renewal changes the deadline"
    );
    assert_eq!(crate::lease::is_live(renewed, &s.st.env), Live::Alive);
    assert_eq!(
        (renewed.token, s.st.fence),
        (token_before, fence_before),
        "renewal preserves lease token and store fence"
    );
    // Release by another actor is refused; by the holder it ends the lease.
    s.refused(
        Cmd::Release {
            lease: "L-2".into(),
        },
        Ctx {
            agent: Some("x".into()),
            ..Default::default()
        },
        "E407",
    );
    s.ok(
        Cmd::Release {
            lease: "L-2".into(),
        },
        dev.clone(),
    );
    // The same release again replays under its default key; without it, the ended lease is E407.
    assert_eq!(
        s.run(
            Cmd::Release {
                lease: "L-2".into()
            },
            dev.clone()
        )
        .outcome,
        Outcome::Replayed
    );
    s.refused(
        Cmd::Release {
            lease: "L-2".into(),
        },
        Ctx {
            no_dedupe: true,
            ..dev
        },
        "E407",
    );
    // A lost lease presented to a write is E407, exit 5.
    let e = s.refused(
        tx(vec![set(2, &[("title", t("x"))])]),
        Ctx {
            lease: Some("L-2".into()),
            ..Default::default()
        },
        "E407",
    );
    assert_eq!(e.exit, 5);

    known_writer_unknown_checker();
    completed_witnesses.push("KNOWN-WRITER-UNKNOWN-CHECKER");
    unknown_writer_known_checker();
    completed_witnesses.push("UNKNOWN-WRITER-KNOWN-CHECKER");
    assert_eq!(
        completed_witnesses,
        [
            "KNOWN-WRITER-UNKNOWN-CHECKER",
            "UNKNOWN-WRITER-KNOWN-CHECKER"
        ],
        "U433-BOOT-LEASE-WITNESSES"
    );
}

const BOOT_LEASE_THREAD: &str = "boot-lease";
const BOOT_LEASE_PRIMARY: &str = "codex:boot-lease";

fn boot_lease_codex() -> Ctx {
    Ctx {
        meta: Some(Meta {
            thread_id: Some(BOOT_LEASE_THREAD.into()),
            session_id: None,
            sandbox_cwd: None,
        }),
        ..Default::default()
    }
}

fn claim_finite_lease(s: &mut S, task: Nid, ctx: Ctx) -> u64 {
    let claim = s.ok(claim_one(task.0, Some("1m")), ctx);
    assert_eq!(
        (claim.outcome, claim.exit),
        (Outcome::Ok, 0),
        "finite claim for {task}"
    );
    let [grant] = claim.yields.as_slice() else {
        panic!("one claim yield for {task}: {:?}", claim.yields);
    };
    assert_eq!(grant.proc, "tx.claim");
    let [row] = grant.rows.as_slice() else {
        panic!("one grant row for {task}: {:?}", grant.rows);
    };
    assert!(
        row.contains(&("reused".into(), "false".into())),
        "fresh grant for {task}"
    );
    row.iter()
        .find_map(|(name, value)| (name == "lease").then_some(value))
        .and_then(|lease| lease.strip_prefix("L-"))
        .and_then(|id| id.parse().ok())
        .expect("claim yield carries the granted lease ID")
}

fn boot_lease_runtime(s: &mut S) -> Box<RuntimeSnap> {
    let runtime = s.ok(Cmd::Runtime, Ctx::default());
    assert_eq!((runtime.outcome, runtime.exit), (Outcome::Ok, 0), "Runtime");
    let Data::Runtime(snapshot) = runtime.data else {
        panic!("expected Runtime snapshot, got {:?}", runtime.data);
    };
    snapshot
}

fn boot_lease_row(runtime: &RuntimeSnap, task: Nid, id: u64) -> &LeaseSnap {
    let row = runtime
        .leases
        .iter()
        .find(|row| row.lease.task == Some(task) && row.lease.id == id)
        .unwrap_or_else(|| panic!("Runtime lost granted lease L-{id} for {task}"));
    assert_eq!(
        row.lease.ended, None,
        "Runtime lease L-{id} remains unended"
    );
    row
}

fn check_lease_clock(s: &mut S, change: EnvClock, stamp: Stamp, boot_no: u64, boot_ns: u64) {
    let reply = s.ok(Cmd::EnvClock(change), Ctx::default());
    assert_eq!((reply.outcome, reply.exit), (Outcome::Ok, 0), "EnvClock");
    assert_eq!(
        reply.data,
        Data::Clock(
            stamp.wall as i64,
            stamp.boot_hash != 0,
            boot_no,
            stamp.boot_hash,
            boot_ns
        ),
        "EnvClock preserves the simulated boot ordinal and counter"
    );
    assert_eq!(s.st.env.now(), stamp, "checker stamp");
}

fn known_writer_unknown_checker() {
    let mut s = S::base();
    let created = s.ok(tx(vec![task("anchored", "Anchored finite lease")]), orch());
    let task = created.statements[0].targets[0];
    s.ok(slots(&[BOOT_LEASE_PRIMARY], &[]), Ctx::default());

    let writer = s.st.env.now();
    let boot_no = s.st.env.boot_no;
    let boot_ns = writer.boot_ns;
    assert_ne!(writer.boot_hash, 0);
    let id = claim_finite_lease(&mut s, task, boot_lease_codex());
    let grant = boot_lease_runtime(&mut s);
    let lease = &boot_lease_row(&grant, task, id).lease;
    let deadline = writer.wall + 60_000;
    assert_eq!(lease.anchor, AnchorKind::SessionTtl);
    assert_eq!(lease.session.as_deref(), Some(BOOT_LEASE_PRIMARY));
    assert_eq!(lease.ttl_ms, 60_000);
    assert_eq!(lease.anchor_boot_hash, writer.boot_hash);
    assert_eq!(
        lease.expires,
        Stamp {
            wall: deadline,
            boot_hash: writer.boot_hash,
            boot_ns: boot_ns + 60_000_000_000,
        }
    );

    let observe = |s: &mut S| {
        let runtime = boot_lease_runtime(s);
        let row = boot_lease_row(&runtime, task, id);
        assert_eq!(
            &row.lease, lease,
            "observed the original lease and fencing token"
        );
        assert_eq!(runtime.counters.3, grant.counters.3, "Runtime fence");
        row.live
    };
    let before_deadline = Stamp {
        wall: deadline - 1,
        boot_hash: 0,
        boot_ns: 0,
    };
    check_lease_clock(
        &mut s,
        EnvClock {
            set_wall_ms: Some(before_deadline.wall as i64),
            boot_unknown: Some(true),
            ..Default::default()
        },
        before_deadline,
        boot_no,
        boot_ns,
    );
    assert_eq!(
        observe(&mut s),
        Live::Alive,
        "LL-009: readable matching slot at D-1"
    );

    let unreadable = s.ok(
        Cmd::EnvSlots(EnvSlots {
            readable: Some(false),
            ..Default::default()
        }),
        Ctx::default(),
    );
    assert_eq!(
        (unreadable.outcome, unreadable.exit),
        (Outcome::Ok, 0),
        "EnvSlots"
    );
    let live = observe(&mut s);
    assert_eq!(live, Live::Unknown, "U433-UNREADABLE-SLOT-LIVE");
    assert!(
        live.is_live(),
        "LL-012: unreadable slot before the deadline reserves the lease"
    );

    s.ok(
        Cmd::EnvSlots(EnvSlots {
            release: vec![BOOT_LEASE_PRIMARY.into()],
            readable: Some(true),
            ..Default::default()
        }),
        Ctx::default(),
    );
    assert_eq!(
        observe(&mut s),
        Live::Dead,
        "LL-011: readable missing slot at D-1"
    );
    s.ok(slots(&[BOOT_LEASE_PRIMARY], &[]), Ctx::default());
    assert_eq!(
        observe(&mut s),
        Live::Alive,
        "LE-009: the re-held primary revives the same lease"
    );

    let at_deadline = Stamp {
        wall: deadline,
        ..before_deadline
    };
    check_lease_clock(
        &mut s,
        EnvClock {
            step_ms: Some(1),
            ..Default::default()
        },
        at_deadline,
        boot_no,
        boot_ns,
    );
    assert_eq!(
        observe(&mut s),
        Live::Deadline,
        "LL-010: held readable slot at wall deadline D"
    );

    check_lease_clock(
        &mut s,
        EnvClock {
            boot_unknown: Some(false),
            ..Default::default()
        },
        Stamp {
            wall: deadline,
            ..writer
        },
        boot_no,
        boot_ns,
    );
    assert_eq!(
        observe(&mut s),
        Live::Alive,
        "LL-009: same known boot before the boot deadline"
    );
    check_lease_clock(
        &mut s,
        EnvClock {
            boot_unknown: Some(true),
            ..Default::default()
        },
        at_deadline,
        boot_no,
        boot_ns,
    );
    assert_eq!(
        observe(&mut s),
        Live::Deadline,
        "LL-010: Unknown again at the same wall deadline"
    );
}

fn unknown_writer_known_checker() {
    let mut s = S::base();
    let created = s.ok(
        tx(vec![
            task("anchored", "Anchored finite lease"),
            task("unanchored", "Unanchored finite lease"),
        ]),
        orch(),
    );
    let anchored = created.statements[0].targets[0];
    let unanchored = created.statements[1].targets[0];
    s.ok(slots(&[BOOT_LEASE_PRIMARY], &[]), Ctx::default());

    let known = s.st.env.now();
    let boot_no = s.st.env.boot_no;
    let boot_ns = known.boot_ns;
    assert_ne!(known.boot_hash, 0);
    assert!(boot_ns > 0);
    let writer = Stamp {
        wall: known.wall,
        boot_hash: 0,
        boot_ns: 0,
    };
    check_lease_clock(
        &mut s,
        EnvClock {
            boot_unknown: Some(true),
            ..Default::default()
        },
        writer,
        boot_no,
        boot_ns,
    );

    let anchored_id = claim_finite_lease(&mut s, anchored, boot_lease_codex());
    let unanchored_id = claim_finite_lease(
        &mut s,
        unanchored,
        Ctx {
            agent: Some("plain-agent".into()),
            ..Default::default()
        },
    );
    assert_eq!(
        s.st.env.now(),
        writer,
        "both granted at the same Unknown stamp"
    );
    let grant = boot_lease_runtime(&mut s);
    let anchored_lease = &boot_lease_row(&grant, anchored, anchored_id).lease;
    let unanchored_lease = &boot_lease_row(&grant, unanchored, unanchored_id).lease;
    assert_eq!(anchored_lease.anchor, AnchorKind::SessionTtl);
    assert_eq!(anchored_lease.session.as_deref(), Some(BOOT_LEASE_PRIMARY));
    assert_eq!(unanchored_lease.anchor, AnchorKind::None);
    assert_eq!(unanchored_lease.session, None);

    let deadline = writer.wall + 60_000;
    let expires = Stamp {
        wall: deadline,
        boot_hash: 0,
        boot_ns: 0,
    };
    for lease in [anchored_lease, unanchored_lease] {
        assert_eq!(lease.ttl_ms, 60_000);
        assert_eq!(lease.anchor_boot_hash, 0);
        assert_eq!(lease.expires, expires);
    }
    let observe = |s: &mut S, live, why| {
        let runtime = boot_lease_runtime(s);
        assert_eq!(runtime.counters.3, grant.counters.3, "Runtime fence");
        for (task, id, lease) in [
            (anchored, anchored_id, anchored_lease),
            (unanchored, unanchored_id, unanchored_lease),
        ] {
            let row = boot_lease_row(&runtime, task, id);
            assert_eq!(
                &row.lease, lease,
                "observed the original lease and fencing token"
            );
            assert_eq!(row.live, live, "L-{id} for {task}: {why}");
        }
    };
    check_lease_clock(
        &mut s,
        EnvClock {
            set_wall_ms: Some(deadline as i64 - 1),
            ..Default::default()
        },
        Stamp {
            wall: deadline - 1,
            ..writer
        },
        boot_no,
        boot_ns,
    );
    observe(&mut s, Live::Alive, "LL-009/LL-004: Unknown checker at D-1");
    check_lease_clock(
        &mut s,
        EnvClock {
            boot_unknown: Some(false),
            ..Default::default()
        },
        Stamp {
            wall: deadline - 1,
            ..known
        },
        boot_no,
        boot_ns,
    );
    observe(
        &mut s,
        Live::Alive,
        "LL-009/LL-004: Known checker at the same wall time",
    );
    check_lease_clock(
        &mut s,
        EnvClock {
            set_wall_ms: Some(deadline as i64),
            ..Default::default()
        },
        Stamp {
            wall: deadline,
            ..known
        },
        boot_no,
        boot_ns,
    );
    observe(&mut s, Live::Deadline, "LL-010/LL-003: Known checker at D");
    check_lease_clock(
        &mut s,
        EnvClock {
            boot_unknown: Some(true),
            ..Default::default()
        },
        expires,
        boot_no,
        boot_ns,
    );
    observe(
        &mut s,
        Live::Deadline,
        "LL-010/LL-003: Unknown checker at the same deadline",
    );
}

fn claim_one(n: u32, ttl: Option<&str>) -> Cmd {
    Cmd::Claim {
        ids: vec![Target::Id(Nid(n))],
        next: false,
        scope: None,
        role: None,
        agent: None,
        ttl: ttl.map(t),
        start: false,
        run: None,
        session: false,
    }
}

fn slots(hold: &[&str], release: &[&str]) -> Cmd {
    Cmd::EnvSlots(EnvSlots {
        hold: hold.iter().map(|x| x.to_string()).collect(),
        release: release.iter().map(|x| x.to_string()).collect(),
        ..Default::default()
    })
}

/// LE-012 and LE-011: once another holder claims a task whose TTL lease expired, the claim's group ends that lease
/// (reason 4), so its old holder can no longer renew it and the task never has two live leases ([AR §6.2]).
#[test]
fn a_claim_ends_an_expired_lease_so_it_cannot_be_renewed() {
    let mut s = S::base();
    base_tx(&mut s);
    let dev = Ctx {
        agent: Some("dev".into()),
        no_dedupe: true,
        ..Default::default()
    };
    let other = Ctx {
        agent: Some("other".into()),
        no_dedupe: true,
        ..Default::default()
    };
    s.ok(claim_one(2, Some("1m")), dev.clone());
    s.ok(
        Cmd::EnvClock(EnvClock {
            advance_ms: Some(61_000),
            ..Default::default()
        }),
        Ctx::default(),
    );
    let c = s.ok(claim_one(2, None), other.clone());
    assert!(c.yields[0].rows[0].contains(&("lease".into(), "L-3".into())));
    assert_eq!(
        s.st.leases[&2].ended,
        Some(crate::lease::EndReason::Dead),
        "LE-012"
    );
    let ends: Vec<_> =
        s.st.feed
            .rows
            .iter()
            .filter(|r| r.aspect == "lease")
            .map(|r| (r.op.as_str(), r.name.as_str()))
            .collect();
    assert!(
        ends.ends_with(&[("end", "L-2"), ("grant", "L-3")]),
        "{ends:?}"
    );
    // The old holder's heartbeat is E407: the lease has ended.
    s.refused(
        Cmd::Heartbeat {
            lease: "L-2".into(),
        },
        dev,
        "E407",
    );
    let rt = s.st.runtime();
    let on1: Vec<(u64, Live)> = rt
        .leases
        .iter()
        .filter(|l| l.lease.task == Some(Nid(2)))
        .map(|l| (l.lease.id, l.live))
        .collect();
    assert_eq!(on1, [(3, Live::Alive)]);
}

/// LE-009 and LE-012 with a session anchor whose slot is released and held again. A read appends nothing (I-F5), so a
/// Dead lease that nothing ended lives again with its slot; once another holder claimed the task, the claim ended it
/// (reason 4) and a re-held slot no longer revives it.
#[test]
fn a_dead_anchor_is_ended_by_the_next_claim_of_its_task() {
    let mut s = S::base();
    base_tx(&mut s);
    s.ok(slots(&["claude:s2"], &[]), Ctx::default());
    let mut dev = Ctx {
        agent: Some("dev".into()),
        no_dedupe: true,
        ..Default::default()
    };
    dev.env.insert("CLAUDECODE".into(), "1".into());
    dev.env.insert("CLAUDE_CODE_SESSION_ID".into(), "s2".into());
    s.ok(claim_one(2, None), dev.clone());
    assert_eq!(
        s.st.leases[&2].anchor,
        crate::lease::AnchorKind::Session,
        "SL-1"
    );
    let live2 = |s: &S| {
        s.st.runtime()
            .leases
            .iter()
            .find(|l| l.lease.id == 2)
            .map(|l| l.live)
    };
    s.ok(slots(&[], &["claude:s2"]), Ctx::default());
    assert_eq!(live2(&s), Some(Live::Dead), "LL-006");
    s.ok(Cmd::Runtime, Ctx::default());
    s.ok(slots(&["claude:s2"], &[]), Ctx::default());
    assert_eq!(
        live2(&s),
        Some(Live::Alive),
        "no write ended it: the slot keeps it again (LL-005)"
    );
    // The slot goes again, another holder claims #1: the claim ends the Dead lease in its group.
    s.ok(slots(&[], &["claude:s2"]), Ctx::default());
    let other = Ctx {
        agent: Some("other".into()),
        no_dedupe: true,
        ..Default::default()
    };
    s.ok(claim_one(2, None), other);
    assert_eq!(s.st.leases[&2].ended, Some(crate::lease::EndReason::Dead));
    s.ok(slots(&["claude:s2"], &[]), Ctx::default());
    assert_eq!(live2(&s), None, "an ended lease is not listed");
    let on1: Vec<u64> =
        s.st.runtime()
            .leases
            .iter()
            .filter(|l| l.lease.task == Some(Nid(2)) && l.live.is_live())
            .map(|l| l.lease.id)
            .collect();
    assert_eq!(on1, [3], "one live lease on #2");
    s.refused(
        Cmd::Heartbeat {
            lease: "L-2".into(),
        },
        dev,
        "E407",
    );
}

/// LE-008: `branch -D` releases every task lease on the branch that has not ended — an expired one included, which
/// could otherwise be renewed on a deleted branch — and records an `end` entry per lease in the feed after the ref's
/// marker entries; role leases stay.
#[test]
fn a_branch_deletion_ends_its_task_leases_in_the_feed() {
    let mut s = S::base();
    base_tx(&mut s);
    s.ok(tx(vec![task("d", "D")]), orch());
    s.ok(
        Cmd::BranchCreate {
            name: "x".into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    let on_x = |agent: &str| Ctx {
        agent: Some(agent.into()),
        branch: Some("lane/x".into()),
        no_dedupe: true,
        ..Default::default()
    };
    s.ok(claim_one(2, Some("1m")), on_x("dev"));
    s.ok(claim_one(4, Some("1h")), on_x("dev2"));
    // A run role lease taken on the branch (L-4): it holds no node of the branch and stays.
    s.ok(
        Cmd::RunOpen {
            name: "r1".into(),
            fields: vec![],
        },
        orch_on("lane/x"),
    );
    s.ok(
        Cmd::Claim {
            ids: vec![],
            next: false,
            scope: None,
            role: Some("tester".into()),
            agent: Some("w1".into()),
            ttl: None,
            start: false,
            run: Some("r1".into()),
            session: false,
        },
        orch_on("lane/x"),
    );
    assert_eq!(s.st.leases[&4].branch, "lane/x");
    s.ok(
        Cmd::EnvClock(EnvClock {
            advance_ms: Some(61_000),
            ..Default::default()
        }),
        Ctx::default(),
    );
    let d = s.ok(
        Cmd::BranchDelete {
            name: "lane/x".into(),
            force: true,
        },
        orch(),
    );
    assert!(
        matches!(d.data, Data::BranchDelete(_, _, _, ref rel) if rel == &vec![2, 3]),
        "{:?}",
        d.data
    );
    assert!(
        s.st.leases[&1].ended.is_none(),
        "the session role lease stays"
    );
    assert!(
        s.st.leases[&4].ended.is_none(),
        "a role lease on the branch stays"
    );
    let tail: Vec<(String, String, String)> =
        s.st.feed
            .rows
            .iter()
            .rev()
            .take(3)
            .rev()
            .map(|r| (r.op.clone(), r.aspect.clone(), r.name.clone()))
            .collect();
    assert_eq!(
        tail,
        [
            ("delete".into(), "ref".into(), "lane/x".into()),
            ("end".into(), "lease".into(), "L-2".into()),
            ("end".into(), "lease".into(), "L-3".into()),
        ]
    );
    s.refused(
        Cmd::Heartbeat {
            lease: "L-2".into(),
        },
        Ctx {
            agent: Some("dev".into()),
            ..Default::default()
        },
        "E407",
    );
}

#[test]
fn a_reboot_kills_ttl_leases_but_not_run_scoped_ones() {
    let mut s = S::base();
    base_tx(&mut s);
    s.ok(
        Cmd::RunOpen {
            name: "r1".into(),
            fields: vec![],
        },
        orch(),
    );
    s.ok(
        Cmd::Claim {
            ids: vec![],
            next: false,
            scope: None,
            role: Some("developer".into()),
            agent: Some("w1".into()),
            ttl: None,
            start: false,
            run: Some("r1".into()),
            session: false,
        },
        orch(),
    );
    s.ok(
        Cmd::EnvClock(EnvClock {
            reboot: true,
            ..Default::default()
        }),
        Ctx::default(),
    );
    let rt = s.st.runtime();
    let live: Vec<(u64, Live)> = rt.leases.iter().map(|l| (l.lease.id, l.live)).collect();
    assert!(live.contains(&(2, Live::Alive)), "LL-001: {live:?}");
    assert!(
        live.contains(&(1, Live::Dead)),
        "LL-002 (the session role lease's slot is gone): {live:?}"
    );
}

#[test]
fn run_close_releases_the_runs_leases() {
    let mut s = S::base();
    s.ok(
        Cmd::RunOpen {
            name: "r1".into(),
            fields: vec![],
        },
        orch(),
    );
    s.ok(
        Cmd::Claim {
            ids: vec![],
            next: false,
            scope: None,
            role: Some("tester".into()),
            agent: Some("w1".into()),
            ttl: None,
            start: false,
            run: Some("r1".into()),
            session: false,
        },
        orch(),
    );
    let r = s.run(
        Cmd::RunClose {
            name: "r1".into(),
            outcome: "red".into(),
        },
        Ctx::default(),
    );
    assert_eq!(
        r.error.map(|e| e.code),
        Some("E406".into()),
        "run close is the orchestrator's (WV-023)"
    );
    let r = s.ok(
        Cmd::RunClose {
            name: "r1".into(),
            outcome: "red".into(),
        },
        orch(),
    );
    assert!(matches!(r.data, Data::RunClose(_, ref st, ref rel) if st == "red" && rel == &vec![2]));
    assert!(s.st.leases[&2].ended.is_some());
}

#[test]
fn the_caller_context_resolves_actor_session_and_branch() {
    let s = S::base();
    let mut ctx = Ctx {
        meta: Some(Meta {
            thread_id: Some("T1".into()),
            session_id: Some("S0".into()),
            sandbox_cwd: None,
        }),
        ..Default::default()
    };
    ctx.env.insert("MOIRAI_BRANCH".into(), "lane/x".into());
    let c = s.st.resolve(&ctx, false).unwrap();
    assert_eq!((c.actor.as_str(), c.actor_src), ("codex:T1", "meta"));
    assert_eq!(c.session.as_deref(), Some("codex:T1"));
    assert_eq!(c.branch, "lane/x");
    assert_eq!(c.role, "general-purpose");
    let mut two = Ctx::default();
    two.env.insert("CLAUDECODE".into(), "1".into());
    two.env.insert("CODEX_THREAD_ID".into(), "T2".into());
    let c = s.st.resolve(&two, false).unwrap();
    assert_eq!(c.client, "generic");
    assert_eq!(
        c.session, None,
        "CX-7: two harnesses give no session identity"
    );
    assert!(c.warnings.contains(&"two_harnesses".to_string()));
    let e =
        s.st.resolve(
            &Ctx {
                lease: Some("L-9".into()),
                ..Default::default()
            },
            false,
        )
        .unwrap_err();
    assert_eq!((e.code.as_str(), e.exit), ("E407", 5));
}

#[test]
fn branches_follow_the_ref_name_rules() {
    let mut s = S::base();
    base_tx(&mut s);
    let r = s.ok(
        Cmd::BranchCreate {
            name: "a".into(),
            from: None,
            kind: None,
        },
        orch(),
    );
    assert!(matches!(r.data, Data::BranchCreate(ref n, 1, _, Some(1)) if n == "lane/a"));
    // The same command again replays under its default key ([API §7.4], looked up before RN-7); without the key the
    // name is taken.
    let again = s.run(
        Cmd::BranchCreate {
            name: "a".into(),
            from: None,
            kind: None,
        },
        orch(),
    );
    assert_eq!(again.outcome, Outcome::Replayed);
    assert_eq!(again.data, r.data);
    s.refused(
        Cmd::BranchCreate {
            name: "a".into(),
            from: None,
            kind: None,
        },
        Ctx {
            no_dedupe: true,
            ..orch()
        },
        "ref_exists",
    );
    s.refused(
        Cmd::BranchCreate {
            name: "a/b".into(),
            from: None,
            kind: None,
        },
        orch(),
        "ref_prefix",
    );
    s.refused(
        Cmd::BranchCreate {
            name: "merge".into(),
            from: None,
            kind: None,
        },
        orch(),
        "bad_ref_name",
    );
    // A write on the lane does not reach main.
    s.ok(
        tx(vec![set(2, &[("title", t("lane title"))])]),
        orch_on("lane/a"),
    );
    let main = s.st.snapshot("main", s.st.dag.live("main").unwrap().tip);
    assert_eq!(
        main.nodes
            .iter()
            .find(|x| x.id == Nid(2))
            .unwrap()
            .node
            .text("title"),
        Some("Write the chapter")
    );
    // An unmerged lane is not deleted without force.
    s.refused(
        Cmd::BranchDelete {
            name: "lane/a".into(),
            force: false,
        },
        orch(),
        "not_merged",
    );
    let d = s.ok(
        Cmd::BranchDelete {
            name: "lane/a".into(),
            force: true,
        },
        orch(),
    );
    assert!(matches!(
        d.data,
        Data::BranchDelete(_, 1, Some((1, 0, 0)), _)
    ));
}

#[test]
fn schema_items_weaken_and_are_used() {
    let mut s = S::base();
    let item = crate::schema::Item::Field(crate::schema::FieldItem {
        kind: Some("task".into()),
        name: "effort".into(),
        ty: crate::schema::Ty::Int,
        class: "scalar",
        storage: crate::schema::Storage::Field,
        decl: 40,
        optional: true,
        default: None,
        range: None,
        one_line: false,
        ascii: false,
        shape: crate::schema::Shape::Plain,
        index: "none",
        coerce: "none",
        retired: false,
    });
    let r = s.ok(
        Cmd::Schema {
            items: vec![item.clone()],
            message: String::new(),
        },
        orch(),
    );
    assert!(
        matches!(&r.data, Data::Schema(k) if k == &vec!["schema:field:task.effort".to_string()])
    );
    s.refused(
        Cmd::Schema {
            items: vec![item],
            message: String::new(),
        },
        Ctx {
            no_dedupe: true,
            ..orch()
        },
        "E405",
    );
    s.ok(
        tx(vec![node(
            "x",
            "task",
            &[("title", t("x")), ("effort", P::Int(3))],
        )]),
        orch(),
    );
}

#[test]
fn a_crash_in_the_next_command_keeps_both_candidates() {
    let mut s = S::base();
    s.ok(Cmd::EnvCrash { in_next: true }, Ctx::default());
    let r = s.run(tx(vec![task("a", "a")]), orch());
    assert_eq!(r.error.map(|e| e.code), Some("outcome_unknown".into()));
    assert_eq!(s.st.commit_seq, 1, "the applied candidate");
    s.st.adopt_without();
    assert_eq!(s.st.commit_seq, 0, "the candidate without it");
    // A retry with the same key converges.
    let r = s.ok(tx(vec![task("a", "a")]), orch());
    assert_eq!(r.rev_new, Some(1));
}

#[test]
fn resolve_is_a_staging_statement() {
    let mut s = S::base();
    base_tx(&mut s);
    // Plant a conflict value on #2's title as a merge would ([F12 §6.3]): the node's member holds ours.
    let tip = s.st.dag.live("main").unwrap().tip;
    let st = s.st.dag.state_at(tip, &s.st.alloc);
    assert!(st.nodes[&Nid(2)].conflicts.is_empty());
    let r = s.run(
        tx(vec![Stmt::Resolve {
            key: "#2.title".into(),
            take: Take::Theirs,
        }]),
        orch(),
    );
    assert_eq!(
        r.error.map(|e| e.code),
        Some("not_found".into()),
        "#2.title holds no conflict value"
    );
    let _ = Aspect::Status;
}

fn mutation(name: &str, params: &[(&str, P)]) -> Cmd {
    Cmd::Mutation {
        name: name.into(),
        params: params
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
        message: String::new(),
        move_lease: None,
    }
}

#[test]
fn named_mutations_expand_and_run() {
    let mut s = S::base();
    base_tx(&mut s);
    let r = s.ok(
        mutation(
            "tx.add",
            &[
                ("kind", t("task")),
                ("title", t("Review")),
                ("parent", t("#1")),
                ("blocked_by", P::List(vec![t("#3")])),
                ("fields", P::List(vec![t("priority=P0"), t("estimate=3")])),
            ],
        ),
        orch(),
    );
    assert_eq!(r.statements.len(), 2);
    let st = s.st.dag.state_at(r.rev_new, &s.st.alloc);
    let four = &st.nodes[&Nid(4)];
    assert_eq!(four.parent, Some(Nid(1)));
    assert_eq!(
        four.fields.get("estimate"),
        Some(&crate::value::Value::Int(3))
    );
    assert!(
        st.nodes[&Nid(3)]
            .out
            .keys()
            .any(|k| k.kind == "blocks" && k.dst == Nid(4))
    );
    // The same verb again replays under its default key (the payload is H of the expansion).
    let again = s.run(
        mutation(
            "tx.add",
            &[
                ("kind", t("task")),
                ("title", t("Review")),
                ("parent", t("#1")),
                ("blocked_by", P::List(vec![t("#3")])),
                ("fields", P::List(vec![t("priority=P0"), t("estimate=3")])),
            ],
        ),
        orch(),
    );
    assert_eq!(again.outcome, Outcome::Replayed);
    // tx.retract goes through the door `retract` (DR-007): a note to retracted with its reason.
    s.ok(
        tx(vec![node("n", "note", &[("title", t("a claim"))])]),
        orch(),
    );
    let r = s.ok(
        mutation("tx.retract", &[("id", t("#5")), ("reason", t("wrong"))]),
        orch(),
    );
    let st = s.st.dag.state_at(r.rev_new, &s.st.alloc);
    assert_eq!(st.nodes[&Nid(5)].status, "retracted");
    assert_eq!(st.nodes[&Nid(5)].text("reason"), Some("wrong"));
    // A plain set of the same status has no transition (GR-001).
    s.ok(
        tx(vec![node("m", "note", &[("title", t("another"))])]),
        orch(),
    );
    s.refused(
        tx(vec![set(6, &[("status", t("retracted"))])]),
        orch(),
        "E404",
    );
}

#[test]
fn answer_is_the_owners() {
    let mut s = S::base();
    s.ok(
        tx(vec![node("q", "question", &[("title", t("Which codec?"))])]),
        orch(),
    );
    // Presented with the orchestrator's session lease, `--by owner` attests the owner (WT-012, WV-018).
    let r = s.ok(
        mutation(
            "tx.answer",
            &[("q", t("#1")), ("text", t("LZ4.\nBecause it is fast."))],
        ),
        orch(),
    );
    let st = s.st.dag.state_at(r.rev_new, &s.st.alloc);
    assert_eq!(st.nodes[&Nid(1)].status, "answered");
    assert_eq!(st.nodes[&Nid(2)].text("title"), Some("LZ4."));
    assert_eq!(
        st.nodes[&Nid(2)].fields.get("authority"),
        Some(&crate::value::Value::Enum("owner".into()))
    );
    // An unleased caller may not answer.
    s.ok(
        tx(vec![node("q2", "question", &[("title", t("Another?"))])]),
        orch(),
    );
    s.refused(
        mutation("tx.answer", &[("q", t("#3")), ("text", t("x"))]),
        Ctx::default(),
        "E406",
    );
}

#[test]
fn question_answer_requires_both_evidence_and_text() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            node("q", "question", &[("title", t("Which codec?"))]),
            node("n", "note", &[("title", t("Codec measurements"))]),
        ]),
        orch(),
    );
    let main_tip = |s: &S| s.st.dag.live("main").unwrap().tip;
    let base_tip = main_tip(&s);
    let question = Nid(1);
    let note = Nid(2);
    let edge = crate::state::EdgeKey {
        kind: "answers".into(),
        dst: question,
        disc: None,
    };
    let answer = || set(1, &[("answer", t("LZ4"))]);
    let evidence = || link(2, "answers", 1);
    let done = || set(1, &[("done", P::Bool(true))]);

    let r = s.refused(tx(vec![answer(), done()]), orch(), "E404");
    assert_eq!(r.exit, 6);
    assert_eq!(r.error.unwrap().detail, "#1 has no answers edge");
    assert_eq!(main_tip(&s), base_tip);
    let st = s.st.dag.state_at(main_tip(&s), &s.st.alloc);
    assert_eq!(st.nodes[&question].status, "open");
    assert!(!st.nodes[&question].fields.contains_key("answer"));

    let r = s.refused(tx(vec![evidence(), done()]), orch(), "E404");
    assert_eq!(r.exit, 6);
    assert_eq!(r.error.unwrap().detail, "#1 has no answer");
    assert_eq!(main_tip(&s), base_tip);
    let st = s.st.dag.state_at(main_tip(&s), &s.st.alloc);
    assert_eq!(st.nodes[&question].status, "open");
    assert!(!st.nodes[&note].out.contains_key(&edge));

    let r = s.ok(tx(vec![evidence(), answer(), done()]), orch());
    let tip = main_tip(&s);
    assert_eq!((r.outcome, r.exit), (Outcome::Ok, 0));
    assert_eq!((r.rev, r.commit, r.rev_new), (base_tip, tip, tip));
    assert_ne!(tip, base_tip);
    let st = s.st.dag.state_at(tip, &s.st.alloc);
    assert_eq!(st.nodes[&question].status, "answered");
    assert_eq!(st.nodes[&question].text("answer"), Some("LZ4"));
    assert!(st.nodes[&note].out.contains_key(&edge));
}

/// EG-022 (EF-014): losing the last answer reopens the Question and restores its blocking effect.
#[test]
fn deleting_last_answer_reblocks_the_dependent_task() {
    use crate::derived::recompute_all;
    use crate::state::EdgeKey;

    let mut s = S::base();
    let [question, note, dependent] = [Nid(1), Nid(2), Nid(3)];
    let answers = EdgeKey {
        kind: "answers".into(),
        dst: question,
        disc: None,
    };
    let blocks = EdgeKey {
        kind: "blocks".into(),
        dst: dependent,
        disc: None,
    };
    s.ok(
        tx(vec![
            node("q", "question", &[("title", t("Which paper size?"))]),
            node("n", "note", &[("title", t("Paper size measurements"))]),
            task("dependent", "Print the map"),
        ]),
        orch(),
    );
    s.ok(
        tx(vec![
            link(question.0, "blocks", dependent.0),
            link(note.0, "answers", question.0),
            set(question.0, &[("answer", t("A4"))]),
            set(question.0, &[("done", P::Bool(true))]),
        ]),
        orch(),
    );
    let parent = s.st.dag.live("main").unwrap().tip;
    let before = s.st.dag.state_at(parent, &s.st.alloc);
    let before_question = before.live(question).unwrap();
    assert_eq!(before_question.status, "answered");
    let blocking_edge = before_question
        .out
        .get(&blocks)
        .expect("Question blocks Task");
    assert!(!blocking_edge.flagged);
    assert!(before.live(note).unwrap().out.contains_key(&answers));
    assert!(before.live(dependent).is_some());
    let before_rows = recompute_all(&before);
    assert_eq!(before_rows[&question].answered, Some(true));
    let before_task = &before_rows[&dependent];
    assert_eq!(before_task.open_blockers, 0);
    assert!(before_task.unblocked);
    assert!(!before_task.blocked);

    let deleted = s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(note),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }]),
        orch(),
    );
    let commit = deleted.commit.expect("the delete commits");
    assert_eq!(deleted.rev, parent);
    assert_eq!(deleted.rev_new, Some(commit));
    assert_eq!(s.st.dag.live("main").unwrap().tip, Some(commit));
    let after = s.st.dag.state_at(Some(commit), &s.st.alloc);
    let deleted_note = &after.nodes[&note];
    assert!(!deleted_note.live());
    assert!(!deleted_note.out.contains_key(&answers));
    let after_question = after.live(question).unwrap();
    assert_eq!(after_question.status, "open");
    assert_eq!(after_question.out.get(&blocks), Some(blocking_edge));
    assert!(after.live(dependent).is_some());
    let after_rows = recompute_all(&after);
    assert_eq!(after_rows[&question].answered, Some(false));
    let after_task = &after_rows[&dependent];
    assert_eq!(
        after_task.open_blockers, 1,
        "the reopened Question blocks its Task"
    );
    assert!(after_task.blocked);
    assert!(!after_task.unblocked);
}

/// EG-008 (EF-008, FL-003): deleting an unanswered Question keeps its Task subtree blocked.
#[test]
fn deleting_an_unanswered_question_preserves_inherited_block() {
    use crate::state::{EdgeKey, EdgeProps, Tomb};

    let mut s = S::base();
    let [question, parent, leaf] = [Nid(1), Nid(2), Nid(3)];
    let blocks_key = EdgeKey {
        kind: "blocks".into(),
        dst: parent,
        disc: None,
    };
    let ready = |s: &S| {
        crate::coord::ready_set(
            &s.st.dag,
            &s.st.alloc,
            "main",
            &s.st.leases,
            &s.st.env,
            None,
            None,
        )
    };
    let assert_open_task = |task: &crate::api::SnapNode, expected_parent| {
        assert!(task.node.live());
        assert_eq!(task.node.kind, "task");
        assert_eq!(task.node.status, "open");
        assert_eq!(task.node.parent, expected_parent);
    };

    s.ok(
        tx(vec![
            node("q", "question", &[("title", t("Where is the map?"))]),
            task("parent", "Plan the walk"),
            child("leaf", "Pick the route", Target::Var("parent".into())),
        ]),
        orch(),
    );
    let unlinked = i8_snapshot(&s, "main");
    assert_open_task(i8_snap_node(&unlinked, leaf.0), Some(parent));
    assert_eq!(ready(&s), [Nid(3)]);

    s.ok(tx(vec![link(question.0, "blocks", parent.0)]), orch());
    let before = i8_snapshot(&s, "main");
    let live_question = i8_snap_node(&before, question.0);
    assert!(live_question.node.live());
    assert_eq!(live_question.node.kind, "question");
    assert_eq!(live_question.node.status, "open");
    assert_eq!(live_question.node.parent, None);
    assert_eq!(
        live_question.derived.as_ref().unwrap().answered,
        Some(false)
    );
    assert!(!before.nodes.iter().any(|entry| {
        entry
            .node
            .out
            .keys()
            .any(|edge| edge.kind == "answers" && edge.dst == question)
    }));
    assert_eq!(live_question.node.out.len(), 1);
    assert_eq!(
        live_question.node.out.get(&blocks_key),
        Some(&EdgeProps::default())
    );

    let before_parent = i8_snap_node(&before, parent.0);
    let before_leaf = i8_snap_node(&before, leaf.0);
    assert_open_task(before_parent, None);
    assert_open_task(before_leaf, Some(parent));
    let before_parent_row = before_parent.derived.as_ref().unwrap();
    assert!(before_parent_row.container);
    assert!(!before_parent_row.has_dangling);
    assert_eq!(before_parent_row.open_blockers, 1);
    assert_eq!(before_parent_row.open_blockers_exo, 1);
    assert!(before_parent_row.blocked);
    assert!(!before_parent_row.unblocked);
    let before_leaf_row = before_leaf.derived.as_ref().unwrap();
    assert!(!before_leaf_row.container);
    assert!(!before_leaf_row.has_dangling);
    assert_eq!(before_leaf_row.open_blockers, 0);
    assert_eq!(before_leaf_row.open_blockers_exo, 0);
    assert!(before_leaf_row.blocked);
    assert!(!before_leaf_row.unblocked);
    assert_eq!(ready(&s), []);

    let deleted = s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(question),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }]),
        orch(),
    );
    assert_eq!((deleted.outcome, deleted.exit), (Outcome::Ok, 0));
    let commit = deleted.commit.expect("the Question delete commits");
    assert_eq!(deleted.rev, before.commit);
    assert_ne!(Some(commit), before.commit);
    assert_eq!(s.st.dag.live("main").unwrap().tip, Some(commit));
    let after = i8_snapshot(&s, "main");
    assert_eq!(after.commit, Some(commit));
    let tombstoned_question = i8_snap_node(&after, question.0);
    assert_eq!(tombstoned_question.id, live_question.id);
    assert_eq!(tombstoned_question.node.kind, "question");
    assert_eq!(
        tombstoned_question.node.tomb,
        Some(Tomb {
            reason: None,
            replaced_by: None,
        })
    );
    assert_eq!(tombstoned_question.derived, None);
    assert_eq!(
        tombstoned_question.node.out.get(&blocks_key),
        Some(&EdgeProps {
            flagged: true,
            pinned: None,
            anchor: None,
        }),
        "the Question tombstone retains the exact flagged blocks edge"
    );
    assert_eq!(tombstoned_question.node.out.len(), 1);

    let after_parent = i8_snap_node(&after, parent.0);
    let after_leaf = i8_snap_node(&after, leaf.0);
    assert_open_task(after_parent, None);
    assert_open_task(after_leaf, Some(parent));
    let after_parent_row = after_parent.derived.as_ref().unwrap();
    assert!(after_parent_row.container);
    assert!(after_parent_row.has_dangling);
    assert_eq!(after_parent_row.open_blockers, 1);
    let after_leaf_row = after_leaf.derived.as_ref().unwrap();
    assert!(!after_leaf_row.container);
    assert!(!after_leaf_row.has_dangling);
    assert_eq!(
        after_leaf_row.open_blockers, 0,
        "an inherited block does not add a direct blocker to the leaf"
    );
    assert_eq!(after_leaf_row.open_blockers_exo, 0);
    assert!(after_leaf_row.blocked);
    assert!(!after_leaf_row.unblocked);
    assert_eq!(ready(&s), []);
    assert_eq!(after_parent_row.open_blockers_exo, 1);
    assert!(after_parent_row.blocked);
    assert!(!after_parent_row.unblocked);
}

/// EG-021 (DP-006): deleting the Question at the destination of an `answers` edge is restricted.
#[test]
fn deleting_a_question_with_an_inbound_answer_is_refused_without_writes() {
    use crate::err::Kv;
    use crate::state::{EdgeKey, EdgeProps};

    let question = Nid(1);
    let note = Nid(2);
    let answer_edge = EdgeKey {
        kind: "answers".into(),
        dst: question,
        disc: None,
    };
    for linked in [false, true] {
        let mut s = S::base();
        s.ok(
            tx(vec![
                node("question", "question", &[("title", t("Where is the map?"))]),
                node("answer", "note", &[("title", t("Map location"))]),
            ]),
            orch(),
        );
        if linked {
            s.ok(tx(vec![link(note.0, "answers", question.0)]), orch());
        }

        let before = i8_snapshot(&s, "main");
        assert_eq!(before.nodes.len(), 2);
        let question_node = &i8_snap_node(&before, question.0).node;
        assert!(question_node.live());
        assert_eq!(question_node.kind, "question");
        assert_eq!(question_node.status, "open");
        assert_eq!(question_node.parent, None);
        assert!(question_node.out.is_empty());
        let note_node = &i8_snap_node(&before, note.0).node;
        assert!(note_node.live());
        assert_eq!(note_node.kind, "note");
        assert_eq!(note_node.status, "active");
        assert_eq!(note_node.parent, None);
        let expected = linked
            .then(|| (answer_edge.clone(), EdgeProps::default()))
            .into_iter()
            .collect();
        assert_eq!(note_node.out, expected, "answers setup (linked={linked})");

        let delete = tx(vec![Stmt::Delete {
            target: Target::Id(question),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }]);
        if !linked {
            let reply = s.ok(delete, orch());
            assert_eq!((reply.outcome, reply.exit), (Outcome::Ok, 0));
            assert_eq!(reply.commit, before.commit.map(|seq| seq + 1));
            let after = i8_snapshot(&s, "main");
            assert_eq!(after.commit, reply.commit);
            assert!(i8_snap_node(&after, question.0).node.tomb.is_some());
            assert_eq!(&i8_snap_node(&after, note.0).node, note_node);
            continue;
        }

        let runtime = s.ok(Cmd::Runtime, orch()).data;
        let feed = s.st.feed.rows.clone();
        let reply = s.run(delete, orch());
        assert_eq!(
            reply.outcome,
            Outcome::Refused,
            "EG-021 linked delete must be refused"
        );
        assert_eq!(reply.exit, 6);
        let error = reply.error.unwrap();
        assert_eq!(error.code, "E409");
        assert_eq!(
            error.detail,
            format!("restricted references: {note} answers {question}")
        );
        assert_eq!(error.get("written"), Some(&Kv::Bool(false)));
        assert_eq!((reply.commit, reply.rev_new), (None, None));
        assert!(reply.diff.is_empty() && reply.markers.is_empty());
        assert_eq!(i8_snapshot(&s, "main"), before);
        assert_eq!(s.ok(Cmd::Runtime, orch()).data, runtime);
        assert_eq!(s.st.feed.rows, feed);
    }
}

#[test]
fn deleting_active_answer_keeps_a_live_superseded_answer() {
    // EG-023 / CD-007: the superseded Note still answers the Question after the active answer is deleted.
    let mut s = S::base();
    s.ok(
        tx(vec![
            node(
                "question",
                "question",
                &[("title", t("When does the library open?"))],
            ),
            node("active", "note", &[("title", t("Current hours"))]),
            node("alternate", "note", &[("title", t("Earlier hours"))]),
            node("successor", "note", &[("title", t("Revised hours"))]),
        ]),
        orch(),
    );
    s.ok(
        tx(vec![
            link(2, "answers", 1),
            set(1, &[("answer", t("Nine o'clock"))]),
            set(1, &[("done", P::Bool(true))]),
            link(4, "supersedes", 3),
        ]),
        orch(),
    );
    s.ok(tx(vec![link(3, "answers", 1)]), orch());

    let answer_edge = crate::state::EdgeKey {
        kind: "answers".into(),
        dst: Nid(1),
        disc: None,
    };
    let before = i8_snapshot(&s, "main");
    let active = &i8_snap_node(&before, 2).node;
    let alternate = &i8_snap_node(&before, 3).node;
    assert!(active.live());
    assert_eq!(active.status, "active");
    assert!(active.out.contains_key(&answer_edge));
    assert!(alternate.live());
    assert_eq!(alternate.status, "superseded");
    let alternate_edge = &alternate.out[&answer_edge];
    assert_eq!(i8_snap_node(&before, 1).node.status, "answered");

    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(2)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: Some("gone".into()),
        }]),
        orch(),
    );

    let after = i8_snapshot(&s, "main");
    let deleted = &i8_snap_node(&after, 2).node;
    assert_eq!(
        deleted.tomb.as_ref().unwrap().reason.as_deref(),
        Some("gone")
    );
    assert!(!deleted.out.contains_key(&answer_edge));
    let alternate = &i8_snap_node(&after, 3).node;
    assert!(alternate.live());
    assert_eq!(alternate.status, "superseded");
    assert_eq!(alternate.out.get(&answer_edge), Some(alternate_edge));
    let question = i8_snap_node(&after, 1);
    assert_eq!(
        question.node.status, "answered",
        "EG-023 Question status after deleting the active answer"
    );
    assert_eq!(question.derived.as_ref().unwrap().answered, Some(true));
}

#[test]
fn mcp_writes_follow_the_mcp_write_rows() {
    let mut s = S::base();
    base_tx(&mut s);
    let mcp = Ctx {
        door: Door::Mcp,
        lease: Some("L-1".into()),
        ..Default::default()
    };
    // The orchestrator's `mcp_write` is no (WO-001, OP-8): the write tool refuses it.
    s.refused(
        mutation(
            "tx.set",
            &[("id", t("#2")), ("fields", P::List(vec![t("priority=P3")]))],
        ),
        mcp.clone(),
        "E406",
    );
    s.refused(tx(vec![set(2, &[("priority", t("P3"))])]), mcp, "E406");
}
fn i8_on_key(branch: &str, key: &str) -> Ctx {
    Ctx {
        key: Some(key.into()),
        ..orch_on(branch)
    }
}

fn i8_key(key: &str) -> Ctx {
    i8_on_key("main", key)
}

fn i8_snapshot(s: &S, branch: &str) -> crate::api::Snapshot {
    s.st.snapshot(branch, s.st.dag.live(branch).unwrap().tip)
}

fn i8_snap_node(snap: &crate::api::Snapshot, n: u32) -> &crate::api::SnapNode {
    snap.nodes.iter().find(|x| x.id == Nid(n)).unwrap()
}

fn i8_pair(node: &crate::api::SnapNode) -> (&str, &str) {
    (node.node.status.as_str(), node.node.resolution.as_str())
}

fn i8_pair_value(status: &str, resolution: &str) -> crate::state::KState {
    crate::state::KState::Plain(Some(crate::state::KVal::Status {
        status: status.into(),
        resolution: resolution.into(),
    }))
}

fn i8_counter() -> Aspect {
    Aspect::Counter("reopen_count".into())
}

fn i8_counter_at(node: &crate::api::SnapNode) -> i64 {
    match node.node.fields.get("reopen_count") {
        Some(crate::value::Value::Counter(n)) => *n,
        None => 0,
        v => panic!("expected reopen counter, found {v:?}"),
    }
}

fn i8_close(n: u32) -> Stmt {
    set(n, &[("done", P::Bool(true))])
}

fn i8_reopen(n: u32) -> Stmt {
    i8_reopen_target(Target::Id(Nid(n)))
}

fn i8_reopen_target(target: Target) -> Stmt {
    Stmt::Reopen {
        target,
        reason: "Recheck the work".into(),
    }
}

fn i8_create_close_reopen() -> Cmd {
    let target = Target::Var("t".into());
    tx(vec![
        task("t", "Task"),
        Stmt::Set {
            target: target.clone(),
            fields: vec![("done".into(), P::Bool(true))],
            incr: vec![],
            body: None,
            guard: None,
        },
        i8_reopen_target(target),
    ])
}

fn i8_move(n: u32, parent: Option<u32>) -> Stmt {
    Stmt::Move {
        target: Target::Id(Nid(n)),
        under: parent.map(|id| Target::Id(Nid(id))),
        position: parent.map(|_| Position::Last),
    }
}

fn i8_refused(s: &mut S, cmd: Cmd, ctx: Ctx, code: &str) -> crate::err::Refusal {
    let branch = ctx.branch.as_deref().unwrap_or("main").to_string();
    let snap = i8_snapshot(s, &branch);
    let runtime = s.st.runtime();
    let feed = s.st.feed.rows.clone();
    let e = s.refused(cmd, ctx, code).error.unwrap();
    assert_eq!(i8_snapshot(s, &branch), snap);
    assert_eq!(s.st.runtime(), runtime);
    assert_eq!(s.st.feed.rows, feed);
    e
}

type I8FixturePair<'a> = (&'a str, &'a str);

#[derive(Clone, Copy)]
struct I8FixtureNode<'a> {
    pair: I8FixturePair<'a>,
    count: i64,
}

struct I8Fixture<'a> {
    child: (&'a str, &'a str),
    rollup: (I8FixturePair<'a>, u32, u32, bool),
    gate: (&'a str, &'a str),
    closed: [I8FixtureNode<'a>; 3],
    direct: &'a str,
    binding: (&'a str, &'a str),
    reopened: [I8FixtureNode<'a>; 5],
    repeat: &'a str,
    join: I8FixturePair<'a>,
    fork: (&'a str, [I8FixturePair<'a>; 3]),
    domain: [(&'a str, bool); 5],
}

fn i8_fixture_input() -> String {
    use std::fs::File;
    use std::io::{ErrorKind, Read};

    const MAX_BYTES: usize = 768;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/canonical/i8-status-machine-v1.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!("I8_INPUT_ABSENT: pinned independent fixture");
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert!(
        bytes.len() <= MAX_BYTES,
        "I8 fixture exceeds its byte limit"
    );
    assert_eq!(
        bytes.last(),
        Some(&b'\n'),
        "I8 fixture requires terminal LF"
    );
    assert!(
        bytes
            .iter()
            .all(|b| *b == b'\n' || (b' '..=b'~').contains(b)),
        "I8 fixture requires printable ASCII and LF"
    );
    String::from_utf8(bytes).expect("I8 fixture decoding")
}

fn i8_fixture_fields<const N: usize>(record: &str) -> [&str; N] {
    let mut fields = record.split(' ');
    let result = std::array::from_fn(|_| fields.next().expect("missing I8 fixture field"));
    assert!(
        fields.next().is_none(),
        "extra I8 fixture fields in {record:?}"
    );
    result
}

fn i8_fixture_pair([status, resolution]: [&str; 2]) -> I8FixturePair<'_> {
    assert!(
        matches!(
            status,
            "open" | "reopened" | "in_progress" | "done" | "cancelled"
        ),
        "unknown I8 status {status:?}"
    );
    assert!(
        matches!(resolution, "none" | "completed"),
        "unknown I8 resolution {resolution:?}"
    );
    (status, resolution)
}

fn i8_fixture_decode(input: &str) -> I8Fixture<'_> {
    let mut lines = input.lines();
    assert_eq!(lines.clone().count(), 22, "I8 fixture record count");
    assert_eq!(
        lines.next(),
        Some("i8-status-machine-v1"),
        "I8 fixture header"
    );
    let mut next = |label| {
        let line = lines
            .next()
            .unwrap_or_else(|| panic!("missing I8 {label} record"));
        assert!(
            line.len() <= 64
                && !line.starts_with(' ')
                && !line.ends_with(' ')
                && !line.contains("  "),
            "malformed I8 {label} record: {line:?}"
        );
        let (tag, fields) = line.split_once(' ').expect("I8 record needs fields");
        assert_eq!(tag, label, "I8 fixture record order");
        fields
    };
    let code = |value: &str| {
        assert!(
            matches!(
                value.as_bytes(),
                [b'E', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9']
            ),
            "malformed I8 refusal code {value:?}"
        );
    };
    let count = |value: &str| {
        assert!(
            matches!(value.as_bytes(), [b'0'..=b'9'] | [b'1'..=b'9', b'0'..=b'9']),
            "malformed I8 count {value:?}"
        );
        value.parse::<u32>().expect("I8 count fits in u32")
    };
    let pair = i8_fixture_pair;
    let node = |label, role, record| {
        let [who, status, resolution, counter] = i8_fixture_fields(record);
        assert_eq!(who, role, "I8 {label} role order");
        I8FixtureNode {
            pair: pair([status, resolution]),
            count: i64::from(count(counter)),
        }
    };

    let [child_code, child_role] = i8_fixture_fields(next("child"));
    code(child_code);
    assert!(
        matches!(child_role, "L" | "S"),
        "I8 child must name a child of P"
    );
    let [status, resolution, total, done, bit] = i8_fixture_fields(next("rollup"));
    assert!(matches!(bit, "0" | "1"), "I8 rollup boolean");
    let rollup = (
        pair([status, resolution]),
        count(total),
        count(done),
        bit == "1",
    );
    let [gate_code, gate_role] = i8_fixture_fields(next("gate"));
    code(gate_code);
    assert_eq!(gate_role, "V", "I8 gate refuser role");
    let closed = ["L", "P", "G"].map(|role| node("closed", role, next("closed")));
    let [direct] = i8_fixture_fields(next("direct"));
    code(direct);
    let mut binding_fields = next("binding").splitn(3, ' ');
    let binding_code = binding_fields.next().expect("I8 binding refusal code");
    code(binding_code);
    assert_eq!(binding_fields.next(), Some("P"), "I8 blank-reason selector");
    let binding_detail = binding_fields.next().expect("I8 binding detail");
    let reopened = ["L", "P", "G", "U", "S"].map(|role| node("reopen", role, next("reopen")));
    let [repeat] = i8_fixture_fields(next("repeat"));
    code(repeat);
    let join = pair(i8_fixture_fields(next("join")));
    let [class, key, b, br, o, or, t, tr] = i8_fixture_fields(next("fork"));
    assert_eq!(class, "StatusFork", "I8 fork class");
    assert_eq!(key, "L", "I8 fork status key role");
    let fork = (class, [pair([b, br]), pair([o, or]), pair([t, tr])]);
    let domain = ["reopened", "blocked", "ready", "stale", "claimed"].map(|selector| {
        let [token, verdict] = i8_fixture_fields(next("domain"));
        assert_eq!(token, selector, "I8 stored domain selector order");
        assert!(
            matches!(verdict, "accept" | "reject"),
            "I8 stored domain verdict"
        );
        (token, verdict == "accept")
    });
    assert!(lines.next().is_none(), "trailing I8 fixture records");
    I8Fixture {
        child: (child_code, child_role),
        rollup,
        gate: (gate_code, gate_role),
        closed,
        direct,
        binding: (binding_code, binding_detail),
        reopened,
        repeat,
        join,
        fork,
        domain,
    }
}

fn i8_fixture_tip(s: &S, branch: &str) -> Option<u64> {
    s.st.dag.live(branch).expect("I8 fixture ref exists").tip
}

fn i8_fixture_write(s: &mut S, cmd: Cmd, branch: &str, key: &str) -> Reply {
    let before = s.st.commit_seq;
    let tip = i8_fixture_tip(s, branch);
    let reply = s.run(cmd, i8_on_key(branch, key));
    assert_eq!(
        (reply.outcome, reply.exit, &reply.error),
        (Outcome::Ok, 0, &None),
        "I8 {key}: {reply:?}"
    );
    let seq = reply
        .commit
        .unwrap_or_else(|| panic!("I8 {key}: expected one commit"));
    assert_eq!(
        (
            seq,
            s.st.commit_seq,
            reply.rev_new,
            i8_fixture_tip(s, branch)
        ),
        (before + 1, seq, Some(seq), Some(seq)),
        "I8 {key}: commit and destination tip"
    );
    let commit = &s.st.dag.commits[&seq];
    assert_eq!(
        (commit.kind, commit.ref_id),
        ("ordinary", s.st.dag.live(branch).unwrap().id),
        "I8 {key}: ordinary commit"
    );
    assert_eq!(
        commit.parents.as_slice(),
        tip.as_slice(),
        "I8 {key}: prior tip"
    );
    reply
}

fn i8_fixture_refused(s: &mut S, cmd: Cmd, key: &str, code: &str, detail: &str) {
    use crate::err::Kv;

    let snap = i8_snapshot(s, "main");
    let before = (i8_fixture_tip(s, "main"), s.st.commit_seq);
    let runtime = s.st.runtime();
    let feed = s.st.feed.rows.clone();
    let reply = s.run(cmd, i8_key(key));
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Refused, 6),
        "I8 {key}: {reply:?}"
    );
    let error = reply
        .error
        .as_ref()
        .expect("I8 refusal includes a native error");
    assert_eq!(
        (error.code.as_str(), error.exit),
        (code, 6),
        "I8 {key}: refusal code"
    );
    assert_eq!(error.detail, detail, "I8 {key}: native detail");
    assert_eq!(
        error.keys,
        [
            ("statement".into(), Kv::Int(1)),
            ("written".into(), Kv::Bool(false))
        ],
        "I8 {key}: refusal keys"
    );
    assert!(
        matches!(
            reply,
            Reply {
                branch: None,
                rev: None,
                commit: None,
                rev_new: None,
                key: None,
                lease: None,
                targets: None,
                data: Data::None,
                ..
            }
        ),
        "I8 {key}: refusal identity and data"
    );
    assert_eq!(
        [
            reply.diff.len(),
            reply.statements.len(),
            reply.ready.len(),
            reply.other.len(),
            reply.yields.len(),
            reply.warnings.len(),
            reply.markers.len(),
            reply.hints.len(),
        ],
        [0; 8],
        "I8 {key}: refusal payload"
    );
    assert_eq!(
        (i8_fixture_tip(s, "main"), s.st.commit_seq),
        before,
        "I8 {key}: no commit or tip change"
    );
    assert_eq!(i8_snapshot(s, "main"), snap, "I8 {key}: no snapshot change");
    assert_eq!(s.st.runtime(), runtime, "I8 {key}: no runtime change");
    assert_eq!(s.st.feed.rows, feed, "I8 {key}: no committed feed change");
    println!("I8 {key}: {code} {detail}");
}

fn i8_fixture_id(snap: &crate::api::Snapshot, title: &str) -> Nid {
    let mut matches = snap
        .nodes
        .iter()
        .filter(|x| x.node.text("title") == Some(title));
    let found = matches
        .next()
        .unwrap_or_else(|| panic!("I8 missing role {title}"));
    assert!(
        matches.next().is_none() && found.node.live(),
        "I8 role {title} must be unique and live"
    );
    found.id
}

fn i8_fixture_plain(node: &crate::api::SnapNode) -> I8FixturePair<'_> {
    assert!(
        node.node.live()
            && node.node.kind == "task"
            && !node.node.conflicts.contains_key(&Aspect::Status),
        "I8 {} must be a live task with a plain status",
        node.id
    );
    i8_pair(node)
}

fn i8_fixture_rollup(
    s: &S,
    l: Nid,
    p: Nid,
    sibling: Nid,
    expected: (I8FixturePair<'_>, u32, u32, bool),
) {
    let snap = i8_snapshot(s, "main");
    for (id, pair) in [(l, ("done", "completed")), (sibling, ("cancelled", "none"))] {
        let child = i8_snap_node(&snap, id.0);
        assert_eq!(
            (child.node.parent, i8_fixture_plain(child)),
            (Some(p), pair),
            "I8 rollup child {id}"
        );
    }
    let parent = i8_snap_node(&snap, p.0);
    let row = parent
        .derived
        .as_ref()
        .expect("I8 live parent has a derived row");
    assert_eq!(
        (
            i8_fixture_plain(parent),
            row.children_total,
            row.children_done,
            row.ready_to_close
        ),
        expected,
        "I8 actual stored and derived rollup"
    );
}

fn i8_fixture_binding(s: &mut S, l: Nid, p: Nid, code: &str, detail: &str) {
    use crate::lq::ctx::Params;
    use crate::lq::eval::{QueryReq, V};

    assert_ne!(l, p, "I8 REOPEN bindings must be distinct");
    let snap = i8_snapshot(s, "main");
    for id in [l, p] {
        assert_eq!(
            i8_fixture_plain(i8_snap_node(&snap, id.0)),
            ("done", "completed"),
            "I8 binding {id}"
        );
    }
    let matching = format!("MATCH (t:task) WHERE t.id IN [{l}, {p}]");
    let read = format!("{matching} RETURN t.id ORDER BY t.id");
    let found =
        s.st.query(&QueryReq::lq(&read), &orch())
            .expect("I8 completed task binding query");
    let mut ids = [l, p];
    ids.sort_unstable();
    assert_eq!(
        found.rows,
        ids.map(|id| vec![V::Node(id)]),
        "I8 exact binding IDs"
    );
    let lq = format!(
        "TX {{ {matching} EXPECT 2 REOPEN t REASON CASE WHEN t.id = {p} THEN '' ELSE 'Recheck the work' END }}"
    );
    i8_fixture_refused(
        s,
        Cmd::TxLq {
            lq,
            params: Params::new(),
            message: String::new(),
            if_targets: None,
        },
        "i8-fixture-binding",
        code,
        detail,
    );
}

fn i8_fixture_merge(s: &mut S, base: u64, l: Nid, fixture: &I8Fixture<'_>, fork: bool) {
    use crate::dag::RefKind;
    use crate::state::{Conflict, KState, Key};

    let (label, dst, src) = if fork {
        ("fork", "lane/i8-fork-dst", "lane/i8-fork-src")
    } else {
        ("join", "lane/i8-join-dst", "lane/i8-join-src")
    };
    let before_forks = s.st.commit_seq;
    for (branch, side) in [(dst, "dst"), (src, "src")] {
        let reply = s.run(
            Cmd::BranchCreate {
                name: branch.into(),
                from: Some("main".into()),
                kind: None,
            },
            i8_on_key("main", &format!("i8-fixture-{label}-fork-{side}")),
        );
        assert_eq!(
            (reply.outcome, reply.exit),
            (Outcome::Ok, 0),
            "I8 {label} fork: {reply:?}"
        );
        let Data::BranchCreate(name, id, RefKind::Work, Some(at)) = reply.data else {
            panic!("I8 {label}: unexpected branch reply {reply:?}");
        };
        let observed = s.st.dag.live(branch).unwrap();
        assert_eq!(
            (
                name.as_str(),
                at,
                observed.id,
                observed.kind,
                observed.fork,
                observed.tip
            ),
            (branch, base, id, RefKind::Work, Some(base), Some(base)),
            "I8 {label}: fork at actual reopen"
        );
    }
    assert_eq!(
        s.st.commit_seq, before_forks,
        "I8 {label}: fork does not commit"
    );
    assert_ne!(
        s.st.dag.live(src).unwrap().id,
        s.st.dag.live(dst).unwrap().id,
        "I8 {label}: distinct work refs"
    );
    i8_fixture_write(
        s,
        tx(vec![set(l.0, &[("status", t("in_progress"))])]),
        dst,
        &format!("i8-fixture-{label}-edit-dst"),
    );
    let (source_stmt, source_pair) = if fork {
        (
            set(l.0, &[("status", t("cancelled"))]),
            ("cancelled", "none"),
        )
    } else {
        (i8_close(l.0), ("done", "completed"))
    };
    i8_fixture_write(
        s,
        tx(vec![source_stmt]),
        src,
        &format!("i8-fixture-{label}-edit-src"),
    );
    for (branch, pair) in [(dst, ("in_progress", "none")), (src, source_pair)] {
        assert_eq!(
            i8_fixture_plain(i8_snap_node(&i8_snapshot(s, branch), l.0)),
            pair,
            "I8 {label}: actual {branch} input"
        );
    }

    let [dst_tip, src_tip] = [dst, src].map(|branch| i8_fixture_tip(s, branch).unwrap());
    assert_eq!(
        i8_fixture_tip(s, "main"),
        Some(base),
        "I8 {label}: original reopen base"
    );
    let before_seq = s.st.commit_seq;
    let refs = s.st.dag.refs.clone();
    let commits = s.st.dag.commits.clone();
    let unrelated: Vec<_> =
        s.st.dag
            .live_refs()
            .filter(|reference| reference.name != dst)
            .map(|reference| (reference.name.clone(), i8_snapshot(s, &reference.name)))
            .collect();
    let before_dst = s.st.dag.state_at(Some(dst_tip), &s.st.alloc);
    let reply = s.run(
        Cmd::Merge {
            src: src.into(),
            into: Some(dst.into()),
            policy: None,
            strict: Some(false),
            base: None,
            message: String::new(),
        },
        i8_on_key(dst, &format!("i8-fixture-{label}-merge")),
    );
    assert_eq!(
        (reply.outcome, reply.exit, &reply.error),
        (Outcome::Ok, 0, &None),
        "I8 {label}: merge reply {reply:?}"
    );
    let Data::Merge(data) = &reply.data else {
        panic!("I8 {label}: expected native merge data");
    };
    assert_eq!(
        (data.outcome, data.src.as_str(), data.into.as_str()),
        ("landed", src, dst),
        "I8 {label}: direct landed merge"
    );
    assert_eq!(data.lca, [base], "I8 {label}: original reopen LCA");
    assert!(
        !data.virtual_base
            && data.sync.is_none()
            && data.staging_ref.is_none()
            && data.violations.is_empty(),
        "I8 {label}: no staging, virtual base, sync or violation"
    );
    let merged = reply.commit.expect("I8 merge commit");
    assert_eq!(
        (reply.branch.as_deref(), reply.rev, reply.rev_new),
        (Some(dst), Some(dst_tip), Some(merged)),
        "I8 {label}: merge identity"
    );
    assert_eq!(
        (merged, s.st.commit_seq, i8_fixture_tip(s, dst)),
        (before_seq + 1, merged, Some(merged)),
        "I8 {label}: destination advancement"
    );
    let commit = &s.st.dag.commits[&merged];
    let new_dst = s.st.dag.live(dst).unwrap();
    assert_eq!(
        (commit.kind, commit.ref_id, commit.parents.as_slice()),
        ("merge", new_dst.id, [dst_tip, src_tip].as_slice()),
        "I8 {label}: stored ordered parents"
    );
    assert_eq!(s.st.dag.refs.len(), refs.len(), "I8 {label}: no new ref");
    for (id, old) in refs {
        if id != new_dst.id {
            assert_eq!(
                s.st.dag.refs[&id], old,
                "I8 {label}: unrelated ref {}",
                old.name
            );
        }
    }
    assert_eq!(
        s.st.dag.commits.len(),
        commits.len() + 1,
        "I8 {label}: exactly one added commit"
    );
    for (seq, old) in commits {
        assert_eq!(
            s.st.dag.commits[&seq], old,
            "I8 {label}: prior commit {seq}"
        );
    }

    for (branch, before) in unrelated {
        assert_eq!(
            i8_snapshot(s, &branch),
            before,
            "I8 {label}: unrelated live snapshot {branch}"
        );
    }

    let key = Key::Node(l, Aspect::Status);
    let after = s.st.dag.state_at(Some(merged), &s.st.alloc);
    let actual = after.kstate(&key);
    let actual_node = after.live(l).expect("I8 merge keeps L live");
    if fork {
        let (class, [base_pair, ours, theirs]) = fixture.fork;
        assert_eq!(
            data.conflicts,
            [(format!("{l}.status"), class.into())],
            "I8 fork rendered status key"
        );
        let value = |(status, resolution): I8FixturePair<'_>| {
            Some(crate::state::KVal::Status {
                status: status.into(),
                resolution: resolution.into(),
            })
        };
        let expected = KState::Conflict(Box::new(Conflict {
            class: class.into(),
            base: value(base_pair),
            ours: value(ours),
            theirs: value(theirs),
            prov: None,
            images: [None, None, None],
        }));
        assert_eq!(
            actual, expected,
            "I8 fork typed base, destination and source"
        );
        assert_eq!(
            (actual_node.status.as_str(), actual_node.resolution.as_str()),
            ours,
            "I8 fork destination projection"
        );
    } else {
        assert!(data.conflicts.is_empty(), "I8 join must be clean");
        assert_eq!(
            actual,
            i8_pair_value(fixture.join.0, fixture.join.1),
            "I8 join pair"
        );
    }
    assert_eq!(
        commit.changeset.len(),
        1,
        "I8 {label}: only one status change"
    );
    assert_eq!(
        commit.changeset[&key],
        (before_dst.kstate(&key), actual),
        "I8 {label}: stored status change"
    );
    let mut normalized = (*after).clone();
    let before_node = &before_dst.nodes[&l];
    let node = normalized.nodes.get_mut(&l).unwrap();
    node.status.clone_from(&before_node.status);
    node.resolution.clone_from(&before_node.resolution);
    node.conflicts.remove(&Aspect::Status);
    assert_eq!(
        &normalized,
        before_dst.as_ref(),
        "I8 {label}: no unrelated state or counter effect"
    );
    println!("I8 {label}: native landed merge at {merged}");
}

fn i8_fixture_domain(s: &S, reopened: u64, l: Nid, probes: [(&str, bool); 5]) {
    let original = s.st.dag.state_at(Some(reopened), &s.st.alloc);
    let initial = original.live(l).expect("I8 reopened L remains live");
    assert_eq!(
        (
            initial.kind.as_str(),
            initial.status.as_str(),
            initial.resolution.as_str()
        ),
        ("task", "reopened", "none"),
        "I8 stored domain actual starting task"
    );
    assert!(
        !initial.conflicts.contains_key(&Aspect::Status),
        "I8 stored domain input is plain"
    );
    for (token, accepts) in probes {
        let result = if token == "reopened" {
            crate::status::i8_status_machine(&original)
        } else {
            let mut probe = (*original).clone();
            let former =
                std::mem::replace(&mut probe.nodes.get_mut(&l).unwrap().status, token.into());
            assert_eq!(probe.nodes[&l].status, token, "I8 typed stored status slot");
            let result = crate::status::i8_status_machine(&probe);
            probe.nodes.get_mut(&l).unwrap().status = former;
            assert_eq!(
                &probe,
                original.as_ref(),
                "I8 {token}: only the status slot changed"
            );
            result
        };
        assert_eq!(
            result.is_ok(),
            accepts,
            "I8 stored domain {token}: {result:?}"
        );
        if let Err(detail) = result {
            assert_eq!(
                detail,
                format!("{l}: {token} is not a status of task"),
                "I8 typed stored status refusal"
            );
        }
        println!(
            "I8 stored domain {token}: {}",
            if accepts { "accepted" } else { "refused" }
        );
    }
    assert_eq!(
        i8_fixture_tip(s, "main"),
        Some(reopened),
        "I8 domain controls use the committed reopen state"
    );
    assert_eq!(
        s.st.dag.state_at(Some(reopened), &s.st.alloc),
        original,
        "I8 domain probes leave original state intact"
    );
}

/// Independent I8 guard, reopen, merge and stored-status observations.
#[test]
fn i8_status_machine_independent_fixture() {
    use crate::state::{KState, KVal, Key};
    use crate::value::Value;

    let input = i8_fixture_input();
    let fixture = i8_fixture_decode(&input);
    let mut s = S::base();
    i8_fixture_write(
        &mut s,
        tx(vec![
            task("u", "U"),
            child("g", "G", Target::Var("u".into())),
            child("p", "P", Target::Var("g".into())),
            child("l", "L", Target::Var("p".into())),
            child("s", "S", Target::Var("p".into())),
        ]),
        "main",
        "i8-fixture-seed",
    );
    let seed = i8_snapshot(&s, "main");
    let [l, p, g, u, sibling] = ["L", "P", "G", "U", "S"].map(|title| i8_fixture_id(&seed, title));
    assert_eq!(seed.nodes.len(), 5, "I8 seed task set");
    for (id, parent) in [
        (u, None),
        (g, Some(u)),
        (p, Some(g)),
        (l, Some(p)),
        (sibling, Some(p)),
    ] {
        let node = i8_snap_node(&seed, id.0);
        assert_eq!(
            (
                node.node.parent,
                i8_fixture_plain(node),
                i8_counter_at(node)
            ),
            (parent, ("open", "none"), 0),
            "I8 seed {id}"
        );
    }
    i8_fixture_write(
        &mut s,
        tx(vec![set(sibling.0, &[("status", t("cancelled"))])]),
        "main",
        "i8-fixture-cancel-s",
    );
    let early = i8_snapshot(&s, "main");
    for (id, pair) in [(l, ("open", "none")), (sibling, ("cancelled", "none"))] {
        let node = i8_snap_node(&early, id.0);
        assert_eq!(
            (node.node.parent, i8_fixture_plain(node)),
            (Some(p), pair),
            "I8 premature P close child {id}"
        );
    }
    let blocker = i8_fixture_id(&early, fixture.child.1);
    i8_fixture_refused(
        &mut s,
        tx(vec![i8_close(p.0)]),
        "i8-fixture-child",
        fixture.child.0,
        &format!("{p} has unfinished children: {blocker}"),
    );
    i8_fixture_write(
        &mut s,
        tx(vec![i8_close(l.0)]),
        "main",
        "i8-fixture-close-l",
    );
    i8_fixture_rollup(&s, l, p, sibling, fixture.rollup);

    let mut gated = S { st: s.st.clone() };
    i8_fixture_write(
        &mut gated,
        tx(vec![
            node(
                "v",
                "verdict",
                &[("title", t("V")), ("outcome", t("fail_fixable"))],
            ),
            Stmt::Link {
                src: Target::Var("v".into()),
                kind: "gates".into(),
                dst: Target::Id(p),
                pinned: None,
            },
        ]),
        "main",
        "i8-fixture-add-gate",
    );
    let gated_snap = i8_snapshot(&gated, "main");
    let v = i8_fixture_id(&gated_snap, fixture.gate.1);
    let verdict = &i8_snap_node(&gated_snap, v.0).node;
    assert_eq!(
        (
            verdict.kind.as_str(),
            verdict.status.as_str(),
            verdict.text("outcome")
        ),
        ("verdict", "open", Some("fail_fixable")),
        "I8 live failing verdict"
    );
    let gate_key = crate::state::EdgeKey {
        kind: "gates".into(),
        dst: p,
        disc: None,
    };
    assert!(
        !verdict.out[&gate_key].flagged,
        "I8 actual gate is unflagged"
    );
    i8_fixture_rollup(&gated, l, p, sibling, fixture.rollup);
    i8_fixture_refused(
        &mut gated,
        tx(vec![i8_close(p.0)]),
        "i8-fixture-gate",
        fixture.gate.0,
        &format!("{p} is gated by verdict {v}"),
    );

    i8_fixture_write(
        &mut s,
        tx(vec![i8_close(p.0)]),
        "main",
        "i8-fixture-close-p",
    );
    i8_fixture_write(
        &mut s,
        tx(vec![i8_close(g.0)]),
        "main",
        "i8-fixture-close-g",
    );
    let closed = i8_snapshot(&s, "main");
    for (id, expected) in [l, p, g].into_iter().zip(fixture.closed) {
        let node = i8_snap_node(&closed, id.0);
        assert_eq!(
            (i8_fixture_plain(node), i8_counter_at(node)),
            (expected.pair, expected.count),
            "I8 completed task {id}"
        );
    }
    for (id, expected) in [(u, ("open", "none")), (sibling, ("cancelled", "none"))] {
        let node = i8_snap_node(&closed, id.0);
        assert_eq!(
            (i8_fixture_plain(node), i8_counter_at(node)),
            (expected, 0),
            "I8 untouched completed-checkpoint task {id}"
        );
    }
    i8_fixture_refused(
        &mut s,
        tx(vec![set(l.0, &[("status", t("reopened"))])]),
        "i8-fixture-direct",
        fixture.direct,
        "task: done -> reopened goes through reopen",
    );
    i8_fixture_binding(&mut s, l, p, fixture.binding.0, fixture.binding.1);

    let feed_before = s.st.feed.rows.len();
    let reply = i8_fixture_write(
        &mut s,
        tx(vec![i8_reopen(l.0)]),
        "main",
        "i8-fixture-reopen",
    );
    let reopened = reply.commit.unwrap();
    let after = i8_snapshot(&s, "main");
    for ((id, role), expected) in [l, p, g, u, sibling]
        .into_iter()
        .zip(["L", "P", "G", "U", "S"])
        .zip(fixture.reopened)
    {
        let actual = i8_snap_node(&after, id.0);
        let before = i8_snap_node(&closed, id.0);
        assert_eq!(
            (i8_fixture_plain(actual), i8_counter_at(actual)),
            (expected.pair, expected.count),
            "I8 reopen {role}: stored pair and count"
        );
        assert_eq!(
            actual.node.parent, before.node.parent,
            "I8 reopen {role}: preserved topology"
        );
        if id == u || id == sibling {
            assert_eq!(
                (&actual.node, actual.local),
                (&before.node, before.local),
                "I8 reopen {role}: unrelated task unchanged"
            );
        }
        println!(
            "I8 reopen {role}: {}/{} count {}",
            expected.pair.0, expected.pair.1, expected.count
        );
    }
    assert_eq!(
        reply.diff.len(),
        6,
        "I8 reopen exactly three status and counter changes"
    );
    for (id, expected) in [l, p, g].into_iter().zip(fixture.reopened) {
        let (before_status, before_resolution) = i8_pair(i8_snap_node(&closed, id.0));
        assert_eq!(
            reply.diff[&Key::Node(id, Aspect::Status)],
            (
                i8_pair_value(before_status, before_resolution),
                i8_pair_value(expected.pair.0, expected.pair.1)
            ),
            "I8 reopen status {id}"
        );
        assert_eq!(
            reply.diff[&Key::Node(id, i8_counter())],
            (
                KState::ABSENT,
                KState::Plain(Some(KVal::Value(Value::Counter(expected.count))))
            ),
            "I8 reopen count {id}"
        );
    }
    assert_eq!(
        s.st.dag.commits[&reopened].changeset, reply.diff,
        "I8 durable reopen changes"
    );
    let mut effects = [l, p, g];
    effects.sort_unstable();
    assert_eq!(reply.statements.len(), 1, "I8 one REOPEN statement");
    assert_eq!(
        reply.statements[0].targets, effects,
        "I8 actual reopen effect targets"
    );
    let added = &s.st.feed.rows[feed_before..];
    assert!(
        !added.is_empty() && added.iter().all(|row| row.group == Some(reopened)),
        "I8 reopen feed belongs to its one commit"
    );
    i8_fixture_refused(
        &mut s,
        tx(vec![i8_reopen(l.0)]),
        "i8-fixture-repeat",
        fixture.repeat,
        "task: no transition reopened -> open",
    );

    i8_fixture_merge(&mut s, reopened, l, &fixture, false);
    i8_fixture_merge(&mut s, reopened, l, &fixture, true);
    i8_fixture_domain(&s, reopened, l, fixture.domain);
}

fn i8_tree() -> S {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("p", "Parent"),
            child("c", "Child", Target::Var("p".into())),
            task("f", "Fresh leaf"),
        ]),
        i8_key("make-tree"),
    );
    s
}

fn i8_closed_tree() -> S {
    let mut s = i8_tree();
    s.ok(tx(vec![i8_close(2)]), i8_key("close-child"));
    s.ok(tx(vec![i8_close(1)]), i8_key("close-parent"));
    s
}

#[test]
fn i8_reopen_completed_child_reopens_closed_parent() {
    use crate::markers::MKind;
    use crate::state::{KState, KVal, Key};
    use crate::value::Value;

    let mut s = i8_tree();
    let e = i8_refused(&mut s, tx(vec![i8_close(1)]), i8_key("k1"), "E404");
    assert_eq!(e.exit, 6);
    assert!(e.detail.contains("#2"), "{e}");
    let child_close = s.ok(tx(vec![i8_close(2)]), i8_key("k2"));
    let snap = i8_snapshot(&s, "main");
    let parent = i8_snap_node(&snap, 1);
    let row = parent.derived.as_ref().unwrap();
    assert_eq!(i8_pair(parent), ("open", "none"));
    assert_eq!(
        (row.children_total, row.children_done, row.ready_to_close),
        (1, 1, true)
    );

    let parent_close = s.ok(tx(vec![i8_close(1)]), i8_key("k3"));
    let before = i8_snapshot(&s, "main");
    for id in [1, 2] {
        assert_eq!(i8_pair(i8_snap_node(&before, id)), ("done", "completed"));
    }
    let feed_before = s.st.feed.rows.len();
    let reopen = mutation(
        "tx.reopen",
        &[("id", t("#2")), ("reason", t("Inspect the result"))],
    );
    let r = s.ok(reopen.clone(), i8_key("k4"));
    let commit = r.commit.unwrap();
    assert_eq!(commit, parent_close.commit.unwrap() + 1);
    assert_eq!(r.diff.len(), 4);
    let after = i8_snapshot(&s, "main");
    for id in [1, 2] {
        let n = Nid(id);
        let old = i8_snap_node(&before, id);
        let new = i8_snap_node(&after, id);
        assert_eq!(i8_pair(new), ("reopened", "none"));
        assert_eq!(new.local, (commit, old.local.1, commit));
        assert_eq!(i8_counter_at(new), 1);
        assert_eq!(
            r.diff[&Key::Node(n, Aspect::Status)],
            (
                i8_pair_value("done", "completed"),
                i8_pair_value("reopened", "none"),
            )
        );
        assert_eq!(
            r.diff[&Key::Node(n, i8_counter())],
            (
                KState::ABSENT,
                KState::Plain(Some(KVal::Value(Value::Counter(1)))),
            )
        );
    }
    assert_eq!(r.statements.len(), 1);
    assert_eq!(r.statements[0].targets, [Nid(1), Nid(2)]);
    let row = i8_snap_node(&after, 1).derived.as_ref().unwrap();
    assert_eq!(
        (row.children_total, row.children_done, row.ready_to_close),
        (1, 0, false)
    );
    assert_eq!(i8_pair(i8_snap_node(&after, 3)), ("open", "none"));
    assert_eq!(s.st.snapshot("main", before.commit), before);
    let c = &s.st.dag.commits[&commit];
    assert_eq!(
        (c.actor.as_str(), c.role.as_str(), c.message.as_str()),
        ("orch", "orchestrator", "Inspect the result")
    );
    let feed = &s.st.feed.rows[feed_before..];
    assert!(!feed.is_empty());
    assert!(feed.iter().all(|row| row.group == Some(commit)));
    let cleared: Vec<_> = r
        .markers
        .iter()
        .filter(|m| m.kind == MKind::Cleared)
        .map(|m| (m.id, m.ref_.as_str(), m.commit))
        .collect();
    assert_eq!(
        cleared,
        [
            (Nid(1), "main", parent_close.commit.unwrap()),
            (Nid(2), "main", child_close.commit.unwrap())
        ]
    );

    i8_refused(&mut s, reopen.clone(), i8_key("k4-fresh"), "E404");
    let e = i8_refused(&mut s, tx(vec![i8_close(1)]), i8_key("k5"), "E404");
    assert!(e.detail.contains("#2"), "{e}");
    s.ok(tx(vec![i8_close(2)]), i8_key("k6"));
    let snap = i8_snapshot(&s, "main");
    let parent = i8_snap_node(&snap, 1);
    assert_eq!(i8_pair(parent), ("reopened", "none"));
    assert!(parent.derived.as_ref().unwrap().ready_to_close);
    s.ok(tx(vec![i8_close(1)]), i8_key("k7"));

    let before_retry = i8_snapshot(&s, "main");
    let runtime = s.st.runtime();
    let feed = s.st.feed.rows.clone();
    let replay = s.ok(reopen, i8_key("k4"));
    assert_eq!(replay.outcome, Outcome::Replayed);
    assert_eq!(
        (replay.commit, replay.diff, replay.markers),
        (r.commit, r.diff, r.markers)
    );
    assert!(replay.statements.is_empty());
    assert_eq!(i8_snapshot(&s, "main"), before_retry);
    assert_eq!(s.st.runtime(), runtime);
    assert_eq!(s.st.feed.rows, feed);
}

#[test]
fn i8_task_create_cannot_synthesize_reopen() {
    let mut s = S::base();
    let e = i8_refused(
        &mut s,
        tx(vec![node(
            "t",
            "task",
            &[("title", t("Task")), ("status", t("reopened"))],
        )]),
        i8_key("bad-create"),
        "E404",
    );
    assert!(e.detail.contains("cannot be created reopened"), "{e}");
    s.ok(i8_create_close_reopen(), i8_key("real-event"));
    assert_eq!(
        i8_pair(i8_snap_node(&i8_snapshot(&s, "main"), 1)),
        ("reopened", "none")
    );
}

#[test]
fn i8_set_cannot_name_reopened_even_if_status_matches() {
    let mut s = i8_closed_tree();
    for (key, field, value) in [
        ("direct", "status", t("reopened")),
        ("false", "done", P::Bool(false)),
        ("open", "status", t("open")),
    ] {
        let e = i8_refused(
            &mut s,
            tx(vec![set(2, &[(field, value)])]),
            i8_key(key),
            "E404",
        );
        if key == "open" {
            assert!(e.detail.contains("reopen moves done -> reopened"), "{e}");
        }
    }
    s.ok(tx(vec![i8_reopen(2)]), i8_key("real"));
    i8_refused(
        &mut s,
        tx(vec![set(2, &[("status", t("reopened"))])]),
        i8_key("same"),
        "E404",
    );
    assert_eq!(
        i8_pair(i8_snap_node(&i8_snapshot(&s, "main"), 2)),
        ("reopened", "none")
    );
}

#[test]
fn i8_reopen_candidate_walk_has_no_fixed_depth_cutoff() {
    let mut s = S::base();
    let mut setup = vec![task("root", "Root"), task("extra", "Extra above root")];
    setup.extend((3..=14).map(|id| {
        let parent = if id == 3 {
            "root".into()
        } else {
            format!("t{}", id - 1)
        };
        child(
            &format!("t{id}"),
            &format!("Task {id}"),
            Target::Var(parent),
        )
    }));
    s.ok(tx(setup), i8_key("deep-tree"));
    s.ok(
        tx((3..=14).rev().chain([1, 2]).map(i8_close).collect()),
        i8_key("close-deep-tree"),
    );
    let mount = i8_move(1, Some(2));
    let event = i8_reopen(14);
    i8_refused(
        &mut s,
        tx(vec![i8_move(1, Some(14)), event.clone()]),
        i8_key("cycle"),
        "E405",
    );
    i8_refused(
        &mut s,
        tx(vec![mount.clone(), event.clone()]),
        i8_key("over-depth"),
        "E405",
    );
    let r = s.ok(
        tx(vec![mount, event, i8_move(1, None)]),
        i8_key("repair-depth"),
    );
    let after = i8_snapshot(&s, "main");
    assert_eq!(r.diff.len(), 28);
    assert_eq!(i8_snap_node(&after, 1).node.parent, None);
    for id in 1..=14 {
        let node = i8_snap_node(&after, id);
        assert_eq!(i8_pair(node), ("reopened", "none"));
        assert_eq!(i8_counter_at(node), 1);
    }
}

#[test]
fn i8_reopen_net_ops_cap_rolls_back_the_candidate() {
    let mut s = i8_closed_tree();
    s.st.cfg.max_ops = 3;
    let e = i8_refused(&mut s, tx(vec![i8_reopen(2)]), i8_key("cap-three"), "E501");
    assert!(e.detail.contains("tx.max-ops"), "{e}");
    s.st.cfg.max_ops = 4;
    let r = s.ok(tx(vec![i8_reopen(2)]), i8_key("cap-four"));
    assert_eq!(r.diff.len(), 4);

    let mut s = i8_closed_tree();
    s.ok(
        tx(vec![Stmt::Set {
            target: Target::Id(Nid(1)),
            fields: vec![],
            incr: vec![("reopen_count".into(), i64::MAX)],
            body: None,
            guard: None,
        }]),
        i8_key("maximum-count"),
    );
    let e = i8_refused(
        &mut s,
        tx(vec![i8_reopen(2)]),
        i8_key("counter-overflow"),
        "bad_value",
    );
    assert!(e.detail.contains("overflow"), "{e}");
}
fn i8_fork(s: &mut S, name: &str, from: &str) {
    s.ok(
        Cmd::BranchCreate {
            name: name.into(),
            from: Some(from.into()),
            kind: None,
        },
        orch(),
    );
}

#[test]
fn i8_reopen_statement_events_fold_to_net_status_and_images() {
    use crate::state::{KState, KVal, Key};
    use crate::value::Value;

    let mut s = i8_tree();
    let child_status = Key::Node(Nid(2), Aspect::Status);
    let child_count = Key::Node(Nid(2), i8_counter());
    let parent_status = Key::Node(Nid(1), Aspect::Status);
    let explicit = i8_snapshot(&s, "main");
    assert_eq!(i8_pair(i8_snap_node(&explicit, 2)), ("open", "none"));
    let observed_close = Stmt::Set {
        target: Target::Id(Nid(2)),
        fields: vec![("title".into(), t("Child"))],
        incr: vec![],
        body: None,
        guard: Some(Guard {
            if_status: Some("done".into()),
            ..Guard::default()
        }),
    };
    let r = s.ok(
        tx(vec![i8_close(2), observed_close, i8_reopen(2)]),
        i8_key("close-reopen"),
    );
    assert_eq!(r.commit.unwrap(), explicit.commit.unwrap() + 1);
    assert_eq!(
        r.diff[&child_status],
        (KState::ABSENT, i8_pair_value("reopened", "none"))
    );
    assert!(!r.diff.contains_key(&parent_status));
    let after = i8_snapshot(&s, "main");
    assert_eq!(i8_pair(i8_snap_node(&after, 2)), ("reopened", "none"));

    let mut s = S::base();
    let r = s.ok(i8_create_close_reopen(), i8_key("create-close-reopen"));
    let state = s.st.dag.state_at(r.commit, &s.st.alloc);
    let image = crate::canon::node_image(&state.schema, &state.nodes[&Nid(1)]);
    assert_eq!(
        image[&Aspect::Status],
        KVal::Status {
            status: "reopened".into(),
            resolution: "none".into(),
        }
    );
    assert_eq!(image[&i8_counter()], KVal::Value(Value::Counter(1)));

    for resolution in ["completed", "rework"] {
        let mut s = i8_tree();
        s.ok(
            tx(vec![
                set(2, &[("status", t("done")), ("resolution", t(resolution))]),
                i8_close(1),
            ]),
            i8_key("initial-close"),
        );
        let r = s.ok(
            tx(vec![i8_reopen(2), i8_close(2)]),
            i8_key("reopen-reclose"),
        );
        assert_eq!(
            r.diff.get(&child_status).cloned(),
            (resolution == "rework").then(|| (
                i8_pair_value("done", "rework"),
                i8_pair_value("done", "completed"),
            ))
        );
        assert_eq!(
            r.diff[&child_count].1,
            KState::Plain(Some(KVal::Value(Value::Counter(1))))
        );
        assert_eq!(
            r.diff.get(&parent_status).map(|p| &p.1),
            Some(&i8_pair_value("reopened", "none"))
        );
        assert_eq!(i8_counter_at(i8_snap_node(&i8_snapshot(&s, "main"), 1)), 1);
    }

    let mut s = i8_tree();
    i8_fork(&mut s, "lane/origin", "main");
    s.ok(tx(vec![i8_close(2), i8_close(1)]), orch_on("lane/origin"));
    i8_fork(&mut s, "lane/holder", "lane/origin");
    let r = s.ok(tx(vec![i8_reopen(2)]), orch_on("lane/origin"));
    assert!(
        r.markers
            .iter()
            .all(|m| m.kind != crate::markers::MKind::Cleared)
    );
    assert!(
        s.st.runtime()
            .exclusions
            .iter()
            .any(|(branch, n, holders)| branch == "main"
                && *n == Nid(2)
                && holders.iter().any(|h| h == "lane/holder"))
    );
}

fn i8_merge(s: &mut S, from: &str, into: &str) {
    s.ok(
        Cmd::Merge {
            src: from.into(),
            into: Some(into.into()),
            policy: None,
            strict: Some(false),
            base: None,
            message: String::new(),
        },
        orch(),
    );
}

#[test]
fn i8_reopen_distinguishes_conflict_key_from_provisional_done() {
    let mut s = i8_tree();
    i8_fork(&mut s, "lane/test", "main");
    i8_fork(&mut s, "lane/other", "main");
    s.ok(tx(vec![i8_close(2), i8_close(1)]), orch_on("lane/test"));
    s.ok(
        tx(vec![i8_close(2), i8_close(1), i8_reopen(1)]),
        orch_on("lane/other"),
    );
    i8_merge(&mut s, "lane/other", "lane/test");
    let before = i8_snapshot(&s, "lane/test");
    let parent = i8_snap_node(&before, 1);
    assert_eq!(i8_pair(parent), ("done", "completed"));
    assert_eq!(parent.node.conflicts[&Aspect::Status].class, "StatusFork");
    let e = i8_refused(
        &mut s,
        tx(vec![i8_reopen(1)]),
        i8_on_key("lane/test", "conflicted-root"),
        "E404",
    );
    assert!(e.detail.contains("#1.status"), "{e}");
    let r = s.ok(
        tx(vec![i8_reopen(2)]),
        i8_on_key("lane/test", "stop-before-conflict"),
    );
    assert_eq!(r.diff.len(), 2);
    let after = i8_snapshot(&s, "lane/test");
    let still_conflicted = i8_snap_node(&after, 1);
    assert_eq!(
        (&still_conflicted.node, still_conflicted.local),
        (&parent.node, parent.local)
    );

    for reopen_ours in [false, true] {
        let mut s = i8_tree();
        i8_fork(&mut s, "lane/test", "main");
        i8_fork(&mut s, "lane/other", "main");
        s.ok(tx(vec![i8_close(2)]), i8_on_key("lane/test", "close-main"));
        s.ok(tx(vec![i8_close(2)]), orch_on("lane/other"));
        let cx = if reopen_ours {
            orch_on("lane/test")
        } else {
            orch_on("lane/other")
        };
        s.ok(tx(vec![i8_reopen(2)]), cx);
        i8_merge(&mut s, "lane/other", "lane/test");
        let before = i8_snapshot(&s, "lane/test");
        let child = i8_snap_node(&before, 2);
        assert_eq!(child.node.conflicts[&Aspect::Status].class, "StatusFork");
        assert_eq!(
            child.node.status,
            if reopen_ours { "reopened" } else { "done" }
        );
        if reopen_ours {
            let e = i8_refused(
                &mut s,
                tx(vec![i8_close(1)]),
                i8_on_key("lane/test", "guard-refused"),
                "E404",
            );
            assert!(e.detail.contains("#2"), "{e}");
        } else {
            s.ok(
                tx(vec![i8_close(1)]),
                i8_on_key("lane/test", "guard-passes"),
            );
            assert_eq!(
                i8_pair(i8_snap_node(&i8_snapshot(&s, "lane/test"), 1)),
                ("done", "completed")
            );
        }
    }
}

fn i8_leaf(reopened: bool) -> S {
    let mut s = S::base();
    s.ok(tx(vec![task("t", "Task")]), i8_key("make-leaf"));
    if reopened {
        s.ok(tx(vec![i8_close(1)]), i8_key("initial-close"));
        let r = s.ok(tx(vec![i8_reopen(1)]), i8_key("initial-reopen"));
        assert_eq!(r.ready, [Nid(1)]);
    }
    s
}

fn i8_claim(s: &mut S, holder: &str, role: &str, start: bool, next: bool) -> Ctx {
    let caller = Ctx {
        agent: Some(holder.into()),
        client: Some("claude".into()),
        ..Ctx::default()
    };
    s.ok(
        Cmd::Claim {
            ids: if next {
                vec![]
            } else {
                vec![Target::Id(Nid(1))]
            },
            next,
            scope: None,
            role: Some(role.into()),
            agent: None,
            ttl: None,
            start,
            run: None,
            session: false,
        },
        caller.clone(),
    );
    let lease = &s.st.leases[&s.st.fence];
    assert_eq!(
        (lease.task, lease.role.as_str(), lease.holder.as_str()),
        (Some(Nid(1)), role, holder)
    );
    assert!(crate::lease::is_live(lease, &s.st.env).is_live());
    Ctx {
        lease: Some(format!("L-{}", lease.id)),
        ..caller
    }
}

fn i8_complete(outcome: &str) -> Cmd {
    Cmd::Complete {
        id: Target::Id(Nid(1)),
        outcome: outcome.into(),
        summary: "Task outcome".into(),
        evidence: vec![],
        move_lease: None,
    }
}

fn i8_release() -> Stmt {
    Stmt::Call {
        proc: "tx.release".into(),
        args: vec![("lease".into(), t("L-2"))],
    }
}

fn i8_files_owned() -> Stmt {
    set(1, &[("files_owned", P::List(vec![t("src/**")]))])
}

#[test]
fn i8_reopened_task_can_set_deferred_or_frozen() {
    for (row, destination) in [("TR-088", "deferred"), ("TR-089", "frozen")] {
        let mut s = S::base();
        s.ok(tx(vec![task("t", "Task")]), i8_key("make-leaf"));
        s.ok(tx(vec![i8_close(1)]), i8_key("initial-close"));

        let closed = i8_snapshot(&s, "main");
        let leaf = i8_snap_node(&closed, 1);
        assert_eq!(leaf.node.status, "done", "{row}: closed status");
        assert_eq!(i8_counter_at(leaf), 0, "{row}: closed reopen count");
        let state = leaf.derived.as_ref().unwrap();
        assert_eq!(
            (state.done, state.unfinished),
            (Some(true), Some(false)),
            "{row}: closed finished state"
        );

        s.ok(tx(vec![i8_reopen(1)]), i8_key("initial-reopen"));
        let before = i8_snapshot(&s, "main");
        let leaf = i8_snap_node(&before, 1);
        assert_eq!(
            leaf.node.status, "reopened",
            "{row}: pre-SET reopened status"
        );
        assert_eq!(i8_counter_at(leaf), 1, "{row}: pre-SET reopen count");
        let state = leaf.derived.as_ref().unwrap();
        assert_eq!(
            (state.done, state.unfinished, state.unblocked),
            (Some(false), Some(true), true),
            "{row}: pre-SET eligibility"
        );

        let reply = s.ok(
            tx(vec![set(1, &[("status", t(destination))])]),
            i8_key("set-side-status"),
        );
        let commit = reply
            .commit
            .unwrap_or_else(|| panic!("{row}: SET must land a commit"));
        let after = i8_snapshot(&s, "main");
        assert_eq!(after.commit, Some(commit), "{row}: SET is the new tip");
        let leaf = i8_snap_node(&after, 1);
        assert_eq!(
            leaf.node.status, destination,
            "{row}: post-SET stored status"
        );
        assert_eq!(i8_counter_at(leaf), 1, "{row}: post-SET reopen count");
        let state = leaf.derived.as_ref().unwrap();
        assert_eq!(
            (state.done, state.unfinished, state.unblocked),
            (Some(false), Some(true), false),
            "{row}: post-SET eligibility"
        );

        let stored = &s.st.dag.commits[&commit];
        if stored.affected_complete {
            assert!(
                stored.affected.contains(&Nid(1)),
                "{row}: complete affected list contains the leaf"
            );
        }
    }
}

#[test]
fn i8_reopened_leaf_supports_claim_start_first_write_and_complete() {
    let mut s = i8_leaf(true);
    let snap = i8_snapshot(&s, "main");
    let row = i8_snap_node(&snap, 1).derived.as_ref().unwrap();
    assert_eq!(
        (row.done, row.unfinished, row.unblocked),
        (Some(false), Some(true), true)
    );
    i8_refused(
        &mut s,
        i8_complete("done"),
        i8_key("missing-task-lease"),
        "E407",
    );

    for (role, next) in [("developer", false), ("tester", true)] {
        let mut s = i8_leaf(true);
        let holder = i8_claim(&mut s, role, role, true, next);
        assert_eq!(
            i8_pair(i8_snap_node(&i8_snapshot(&s, "main"), 1)),
            ("in_progress", "none")
        );
        s.ok(i8_complete("done"), holder.clone());
        i8_refused(
            &mut s,
            i8_complete("done"),
            Ctx {
                key: Some("complete-stale".into()),
                ..holder
            },
            "E407",
        );
    }

    let holder = i8_claim(&mut s, "dev", "developer", false, false);
    assert_eq!(
        i8_pair(i8_snap_node(&i8_snapshot(&s, "main"), 1)),
        ("reopened", "none")
    );
    s.ok(tx(vec![i8_files_owned()]), holder);
    assert_eq!(
        i8_pair(i8_snap_node(&i8_snapshot(&s, "main"), 1)),
        ("in_progress", "none")
    );
    assert_eq!(s.st.leases[&2].files_owned, ["src/**"]);

    for (outcome, resolution) in [
        ("done", "completed"),
        ("failed", "rework"),
        ("abandoned", "wontdo"),
    ] {
        let mut s = i8_leaf(true);
        let holder = i8_claim(&mut s, "tester", "tester", false, true);
        s.ok(i8_complete(outcome), holder);
        assert_eq!(
            i8_pair(i8_snap_node(&i8_snapshot(&s, "main"), 1)),
            ("done", resolution)
        );
        assert_eq!(
            s.st.leases[&2].ended,
            Some(crate::lease::EndReason::Complete)
        );
    }

    let mut s = i8_leaf(true);
    let holder = i8_claim(&mut s, "dev", "developer", false, false);
    s.ok(
        Cmd::TxLq {
            lq: "TX { SET #1.done = true }".into(),
            params: Default::default(),
            message: "Complete through LQ".into(),
            if_targets: None,
        },
        holder,
    );
    assert_eq!(
        i8_pair(i8_snap_node(&i8_snapshot(&s, "main"), 1)),
        ("done", "completed")
    );
    assert_eq!(
        s.st.leases[&2].ended,
        Some(crate::lease::EndReason::Complete)
    );

    let mut s = i8_leaf(true);
    s.ok(
        tx(vec![
            node(
                "v",
                "verdict",
                &[
                    ("title", t("Blocking verdict")),
                    ("outcome", t("fail_fixable")),
                ],
            ),
            Stmt::Link {
                src: Target::Var("v".into()),
                kind: "gates".into(),
                dst: Target::Id(Nid(1)),
                pinned: None,
            },
        ]),
        i8_key("add-gate"),
    );
    let holder = i8_claim(&mut s, "dev", "developer", false, false);
    let e = i8_refused(&mut s, i8_complete("done"), holder, "E404");
    assert!(e.detail.contains("gated by verdict #2"), "{e}");

    let mut s = i8_closed_tree();
    s.ok(tx(vec![i8_reopen(2)]), i8_key("reopen-container"));
    i8_refused(
        &mut s,
        claim_one(1, None),
        Ctx {
            agent: Some("dev".into()),
            ..Ctx::default()
        },
        "E404",
    );
}

#[test]
fn i8_reopened_task_direct_set_done_respects_blocking_verdict() {
    use crate::state::EdgeKey;

    let mut unlinked = i8_leaf(true);
    i8_fixture_write(
        &mut unlinked,
        tx(vec![node(
            "v",
            "verdict",
            &[
                ("title", t("Blocking verdict")),
                ("outcome", t("fail_fixable")),
            ],
        )]),
        "main",
        "direct-close-seed",
    );
    let before = i8_snapshot(&unlinked, "main");
    let target = i8_fixture_id(&before, "Task");
    let verdict = i8_fixture_id(&before, "Blocking verdict");
    let task = i8_snap_node(&before, target.0);
    let verdict_node = &i8_snap_node(&before, verdict.0).node;
    let reopen_count = i8_counter_at(task);
    assert_eq!((i8_pair(task), reopen_count), (("reopened", "none"), 1));
    assert_eq!(
        (
            verdict_node.kind.as_str(),
            verdict_node.status.as_str(),
            verdict_node.text("outcome")
        ),
        ("verdict", "open", Some("fail_fixable"))
    );
    let gate = EdgeKey {
        kind: "gates".into(),
        dst: target,
        disc: None,
    };
    assert!(!verdict_node.out.contains_key(&gate));

    let mut connected = S {
        st: unlinked.st.clone(),
    };
    i8_fixture_write(
        &mut connected,
        tx(vec![link(verdict.0, "gates", target.0)]),
        "main",
        "direct-close-link",
    );
    let connected_before = i8_snapshot(&connected, "main");
    assert_eq!(connected_before.nodes.len(), before.nodes.len());
    assert_eq!(i8_snap_node(&connected_before, target.0).node, task.node);
    let mut connected_verdict = i8_snap_node(&connected_before, verdict.0).node.clone();
    let gate_props = connected_verdict.out.remove(&gate);
    assert_eq!(&connected_verdict, verdict_node);

    let close = tx(vec![i8_close(target.0)]);
    let connected_tip = i8_fixture_tip(&connected, "main");
    let e = i8_refused(
        &mut connected,
        close.clone(),
        i8_key("direct-close-connected"),
        "E404",
    );
    assert!(
        e.detail
            .contains(&format!("{target} is gated by verdict {verdict}")),
        "{e}"
    );
    // Check the saved pre-close edge after the refusal, so omitting it exercises the refusal itself.
    let props = gate_props.expect("ordinary gate with the exact endpoints");
    assert_eq!(
        (props.flagged, props.pinned, props.anchor),
        (false, None, None)
    );
    assert_eq!(i8_fixture_tip(&connected, "main"), connected_tip);
    let refused = i8_snapshot(&connected, "main");
    let task = i8_snap_node(&refused, target.0);
    assert_eq!(
        (i8_pair(task), i8_counter_at(task)),
        (("reopened", "none"), reopen_count)
    );

    let accepted = i8_fixture_write(&mut unlinked, close, "main", "direct-close-unlinked");
    let completed = i8_snapshot(&unlinked, "main");
    let task = i8_snap_node(&completed, target.0);
    assert_eq!(completed.commit, accepted.commit);
    assert_eq!(
        (i8_pair(task), i8_counter_at(task)),
        (("done", "completed"), reopen_count)
    );
    assert_eq!(&i8_snap_node(&completed, verdict.0).node, verdict_node);
}

#[test]
fn i8_reopened_first_write_refuses_task_lease_released_in_same_tx() {
    use crate::err::Kv;

    for (reopened, start) in [(true, false), (true, true), (false, false)] {
        let mut s = i8_leaf(reopened);
        let holder = i8_claim(&mut s, "dev", "developer", start, false);
        let e = i8_refused(
            &mut s,
            tx(vec![i8_release(), i8_files_owned()]),
            Ctx {
                key: Some("release-then-set".into()),
                ..holder.clone()
            },
            "E407",
        );
        assert_eq!(e.exit, 5);
        assert_eq!(e.detail, "lease L-2 is lost");
        assert_eq!(e.get("written"), Some(&Kv::Bool(false)));
        assert!(
            e.keys.contains(&("lease".into(), Kv::Str("L-2".into()))),
            "{e:?}"
        );
        assert!(
            e.keys.contains(&("holder".into(), Kv::Str("dev".into()))),
            "{e:?}"
        );
        assert!(crate::lease::is_live(&s.st.leases[&2], &s.st.env).is_live());
        assert!(s.st.leases[&2].files_owned.is_empty());

        let mut release_only = S { st: s.st.clone() };
        release_only.ok(
            tx(vec![i8_release()]),
            Ctx {
                key: Some("release-only".into()),
                ..holder.clone()
            },
        );
        assert!(release_only.st.leases[&2].ended.is_some());

        let mut patch = holder.clone();
        patch.key = Some("release-then-patch".into());
        i8_refused(
            &mut s,
            tx(vec![
                i8_release(),
                Stmt::Patch {
                    target: Target::Id(Nid(1)),
                    remove: "old".into(),
                    add: "new".into(),
                },
            ]),
            patch,
            "E407",
        );
        s.ok(
            tx(vec![i8_files_owned(), i8_release()]),
            Ctx {
                key: Some("set-then-release".into()),
                ..holder
            },
        );
        let snap = i8_snapshot(&s, "main");
        assert_eq!(i8_pair(i8_snap_node(&snap, 1)), ("in_progress", "none"));
        assert!(s.st.leases[&2].ended.is_some());
        assert_eq!(s.st.leases[&2].files_owned, ["src/**"]);
    }
}

#[test]
fn i8_reopened_edit_retains_independent_session_grant_after_task_release() {
    let mut s = i8_leaf(true);
    i8_claim(&mut s, "orch", "developer", false, false);
    let r = s.ok(
        tx(vec![i8_release(), set(1, &[("title", t("New title"))])]),
        i8_key("session-release-and-edit"),
    );
    let snap = i8_snapshot(&s, "main");
    let node = i8_snap_node(&snap, 1);
    assert_eq!(i8_pair(node), ("reopened", "none"));
    assert_eq!(node.node.text("title"), Some("New title"));
    assert_eq!(i8_counter_at(node), 1);
    assert_eq!(r.diff.len(), 1);
    assert!(s.st.leases[&2].ended.is_some());
    assert!(s.st.leases[&2].files_owned.is_empty());
    assert!(crate::lease::is_live(&s.st.leases[&1], &s.st.env).is_live());
}

#[test]
fn i8_reopened_legacy_doors_and_task_lease_reopen_denial() {
    for role in ["developer", "tester"] {
        let mut s = i8_leaf(false);
        let holder = i8_claim(&mut s, role, role, false, false);
        s.ok(tx(vec![i8_close(1)]), i8_key("privileged-close"));
        i8_refused(&mut s, tx(vec![i8_reopen(1)]), holder, "E406");
    }

    let mut s = i8_closed_tree();
    i8_fork(&mut s, "plan/reopen", "main");
    i8_refused(
        &mut s,
        tx(vec![i8_reopen(2)]),
        i8_on_key("plan/reopen", "plan-mask"),
        "E305",
    );

    // BranchCreate cannot create a tag. Construct a read-only ref at the same tip.
    let at = s.st.dag.live("main").unwrap().tip;
    let id = s.st.next_ref_id;
    s.st.next_ref_id += 1;
    s.st.dag.refs.insert(
        id,
        crate::dag::Ref {
            id,
            name: "tags/v1".into(),
            kind: crate::dag::RefKind::Tag,
            tip: at,
            ref_seq_next: 1,
            fork: at,
            deleted: false,
            message: None,
            pinned: false,
            moves: vec![],
        },
    );
    i8_refused(
        &mut s,
        tx(vec![i8_reopen(2)]),
        i8_on_key("tags/v1", "tag-mask"),
        "E305",
    );

    let mut s = i8_tree();
    s.ok(
        tx(vec![set(2, &[("status", t("cancelled"))]), i8_close(1)]),
        i8_key("cancel-child"),
    );
    s.ok(tx(vec![i8_reopen(2)]), i8_key("reopen-cancelled"));
    let snap = i8_snapshot(&s, "main");
    assert_eq!(i8_pair(i8_snap_node(&snap, 1)), ("done", "completed"));
    assert_eq!(i8_counter_at(i8_snap_node(&snap, 1)), 0);
    assert_eq!(i8_pair(i8_snap_node(&snap, 2)), ("open", "none"));
    assert_eq!(i8_counter_at(i8_snap_node(&snap, 2)), 1);

    let mut s = i8_tree();
    s.ok(
        tx(vec![set(1, &[("status", t("cancelled"))]), i8_close(2)]),
        i8_key("cancel-parent"),
    );
    s.ok(tx(vec![i8_reopen(2)]), i8_key("reopen-completed"));
    let snap = i8_snapshot(&s, "main");
    assert_eq!(i8_pair(i8_snap_node(&snap, 1)), ("cancelled", "none"));
    assert_eq!(i8_counter_at(i8_snap_node(&snap, 1)), 0);
    assert_eq!(i8_pair(i8_snap_node(&snap, 2)), ("reopened", "none"));

    let mut s = S::base();
    s.ok(
        tx(vec![
            node("q", "question", &[("title", t("Question"))]),
            node("n", "note", &[("title", t("Answer"))]),
            node(
                "f",
                "finding",
                &[
                    ("title", t("Finding")),
                    ("failure_scenario", t("Synthetic")),
                    ("f_kind", t("correctness")),
                ],
            ),
        ]),
        i8_key("legacy-setup"),
    );
    s.ok(
        tx(vec![
            link(2, "answers", 1),
            set(1, &[("answer", t("Answer"))]),
            set(1, &[("done", P::Bool(true))]),
            set(3, &[("status", t("confirmed"))]),
        ]),
        i8_key("legacy-doors"),
    );
    s.ok(tx(vec![i8_reopen(1)]), i8_key("reopen-answered"));
    let snap = i8_snapshot(&s, "main");
    assert_eq!(i8_pair(i8_snap_node(&snap, 1)), ("open", "none"));
    assert_eq!(i8_counter_at(i8_snap_node(&snap, 1)), 0);
    s.ok(
        tx(vec![set(1, &[("status", t("dropped"))]), i8_reopen(1)]),
        i8_key("reopen-dropped"),
    );
    s.ok(
        tx(vec![set(1, &[("done", P::Bool(true))])]),
        i8_key("answer-again"),
    );
    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(2)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }]),
        i8_key("delete-last-answer"),
    );
    let snap = i8_snapshot(&s, "main");
    assert_eq!(i8_pair(i8_snap_node(&snap, 1)), ("open", "none"));
    assert_eq!(i8_counter_at(i8_snap_node(&snap, 1)), 0);
    i8_refused(
        &mut s,
        tx(vec![i8_reopen(3)]),
        i8_key("finding-reopen"),
        "E404",
    );
    assert_eq!(
        i8_pair(i8_snap_node(&i8_snapshot(&s, "main"), 3)),
        ("confirmed", "none")
    );
}

/// Independent I8 Question lifecycle, virtual done, and logical-domain observations.
#[test]
fn i8_question_status_independent_fixture() {
    i8_question_fixture::replay();
}

mod i8_question_fixture {
    use super::*;
    use crate::api::SnapNode;
    use crate::state::{Changeset, EdgeKey, EdgeProps, KState, KVal, Key, State};
    use crate::value::Value;
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::path::Path;
    use std::rc::Rc;

    const MAIN: &str = "main";
    const ANSWER: &str = "Synthetic answer";

    struct Phase<'a> {
        label: &'static str,
        pair: I8FixturePair<'a>,
        note_live: bool,
        answer_edge: bool,
        done: bool,
    }

    #[derive(Clone, Copy, Debug)]
    enum Presence {
        Absent,
        Present,
        Zero,
    }

    impl Presence {
        fn parse(word: &str) -> Self {
            match word {
                "absent" => Self::Absent,
                "present" => Self::Present,
                "zero" => Self::Zero,
                _ => panic!("I8Q invalid counter presence {word}"),
            }
        }

        fn check(self, actual: Option<i64>, phase: &str, surface: &str) {
            let matches = match self {
                Self::Absent => actual.is_none(),
                Self::Present => actual.is_some(),
                Self::Zero => actual == Some(0),
            };
            assert!(
                matches,
                "I8Q {phase}: {surface} counter expected {self:?}, found {actual:?}"
            );
        }
    }

    struct Sentinel<'a> {
        role: usize,
        pair: I8FixturePair<'a>,
        count: i64,
    }

    struct Case<'a> {
        phases: [Phase<'a>; 7],
        counter: [Presence; 2],
        sentinels: [Sentinel<'a>; 2],
        domain: [bool; 3],
        invalid: (bool, &'a str),
    }

    fn input() -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/canonical/i8-question-lifecycle-v1.cases");
        let file = File::open(&path).unwrap_or_else(|err| {
            if err.kind() == ErrorKind::NotFound {
                panic!("I8Q_INPUT_ABSENT: pinned independent fixture");
            }
            panic!("I8Q open {}: {err}", path.display())
        });
        let mut bytes = Vec::new();
        file.take(769)
            .read_to_end(&mut bytes)
            .unwrap_or_else(|err| panic!("I8Q read {}: {err}", path.display()));
        assert!(bytes.len() <= 768, "I8Q fixture exceeds 768 bytes");
        assert!(
            bytes
                .iter()
                .all(|b| *b == b'\n' || (b' '..=b'~').contains(b)),
            "I8Q fixture contains non-printable or non-ASCII bytes"
        );
        String::from_utf8(bytes).expect("I8Q printable ASCII")
    }

    fn boolean(word: &str) -> bool {
        match word {
            "true" => true,
            "false" => false,
            _ => panic!("I8Q invalid Boolean {word}"),
        }
    }

    fn verdict(word: &str) -> bool {
        match word {
            "accept" => true,
            "reject" => false,
            _ => panic!("I8Q invalid checker verdict {word}"),
        }
    }

    fn decode(text: &str) -> Case<'_> {
        let mut lines = text
            .strip_suffix('\n')
            .expect("I8Q fixture final LF")
            .split('\n');
        assert_eq!(lines.clone().count(), 15, "I8Q fixture record count");
        assert!(
            lines.clone().all(|line| !line.is_empty()
                && line.len() <= 96
                && !line.starts_with(' ')
                && !line.ends_with(' ')
                && !line.contains("  ")),
            "I8Q invalid record length or spacing"
        );
        assert_eq!(
            lines.next(),
            Some("i8-question-lifecycle-v1"),
            "I8Q fixture version"
        );
        let mut record = |label| {
            let (found, payload) = lines
                .next()
                .unwrap()
                .split_once(' ')
                .expect("I8Q record payload");
            assert_eq!(found, label, "I8Q fixture record label");
            payload
        };
        let phases = [
            "seed",
            "linked",
            "answered",
            "reopened",
            "dropped",
            "reopened-dropped",
            "last-answer",
        ]
        .map(|label| {
            let [phase, status, resolution, live, edge, done] =
                i8_fixture_fields(record("question"));
            assert_eq!(phase, label, "I8Q fixture phase");
            assert!(
                matches!(status, "open" | "answered" | "dropped" | "reopened"),
                "I8Q {label}: invalid status"
            );
            assert!(
                matches!(resolution, "none" | "completed"),
                "I8Q {label}: invalid resolution"
            );
            let note_live = match live {
                "live" => true,
                "tombstone" => false,
                _ => panic!("I8Q {label}: invalid Note liveness {live}"),
            };
            Phase {
                label,
                pair: (status, resolution),
                note_live,
                answer_edge: boolean(edge),
                done: boolean(done),
            }
        });
        let [role, source, canonical] = i8_fixture_fields(record("counter"));
        assert_eq!(role, "Q", "I8Q counter role");
        let counter = [source, canonical].map(Presence::parse);
        let sentinels: [Sentinel<'_>; 2] = std::array::from_fn(|_| {
            let [role, status, resolution, count] = i8_fixture_fields(record("sentinel"));
            let role = match role {
                "P" => 0,
                "T" => 1,
                _ => panic!("I8Q invalid sentinel role {role}"),
            };
            assert!(
                matches!(
                    status,
                    "open" | "in_progress" | "reopened" | "done" | "cancelled"
                ),
                "I8Q invalid Task status"
            );
            assert!(
                matches!(
                    resolution,
                    "none"
                        | "completed"
                        | "wontdo"
                        | "duplicate"
                        | "superseded"
                        | "obsolete"
                        | "rework"
                ),
                "I8Q invalid Task resolution"
            );
            assert!(
                (1..=2).contains(&count.len())
                    && count.bytes().all(|b| b.is_ascii_digit())
                    && (count == "0" || !count.starts_with('0')),
                "I8Q invalid sentinel count"
            );
            Sentinel {
                role,
                pair: (status, resolution),
                count: count.parse().unwrap(),
            }
        });
        assert_ne!(
            sentinels[0].role, sentinels[1].role,
            "I8Q duplicate sentinel role"
        );
        let domain = ["open", "answered", "dropped"].map(|status| {
            let [selector, expected] = i8_fixture_fields(record("domain"));
            assert_eq!(selector, status, "I8Q domain selector");
            verdict(expected)
        });
        let mut invalid = record("invalid").splitn(3, ' ');
        assert_eq!(
            invalid.next(),
            Some("reopened"),
            "I8Q invalid probe selector"
        );
        let accepts = verdict(invalid.next().expect("I8Q invalid probe verdict"));
        let detail = invalid
            .next()
            .and_then(|suffix| suffix.strip_prefix("@Q@: "))
            .expect("I8Q invalid probe requires its Q identity slot and colon");
        assert!(
            !detail.is_empty() && !detail.contains('@'),
            "I8Q invalid probe diagnostic"
        );
        assert!(lines.next().is_none(), "I8Q extra record");
        Case {
            phases,
            counter,
            sentinels,
            domain,
            invalid: (accepts, detail),
        }
    }

    fn stored_counter(value: Option<&Value>, phase: &str) -> Option<i64> {
        match value {
            None => None,
            Some(Value::Counter(count)) => Some(*count),
            other => panic!("I8Q {phase}: unexpected counter value {other:?}"),
        }
    }

    struct Question {
        id: Nid,
        note: Nid,
        edge: EdgeKey,
        tasks: [SnapNode; 2],
        counter: [Presence; 2],
    }

    impl Question {
        fn status_key(&self) -> Key {
            Key::Node(self.id, Aspect::Status)
        }

        fn inspect(&self, s: &S, phase: &Phase<'_>, answer: Option<&str>) -> Rc<State> {
            let label = phase.label;
            let snap = i8_snapshot(s, MAIN);
            let seq = snap.commit.expect("I8Q actual committed Question view");
            let state = s.st.dag.state_at(Some(seq), &s.st.alloc);
            let question = i8_snap_node(&snap, self.id.0);
            let note = i8_snap_node(&snap, self.note.0);
            assert!(
                question.node.live()
                    && question.node.kind == "question"
                    && question.node.parent.is_none()
                    && !question.node.conflicts.contains_key(&Aspect::Status),
                "I8Q {label}: plain live root Question"
            );
            assert_eq!(
                i8_pair(question),
                phase.pair,
                "I8Q {label}: stored Question pair"
            );
            let expected_status = if phase.pair == ("open", "none") {
                KState::ABSENT
            } else {
                i8_pair_value(phase.pair.0, phase.pair.1)
            };
            assert_eq!(
                state.kstate(&self.status_key()),
                expected_status,
                "I8Q {label}: canonical Status"
            );
            assert_eq!(
                (note.node.kind.as_str(), note.node.live()),
                ("note", phase.note_live),
                "I8Q {label}: Note liveness"
            );
            assert_eq!(
                question.node.fields.get("answer"),
                answer.map(|text| Value::Text(text.into())).as_ref(),
                "I8Q {label}: answer text"
            );

            let mut answers = Vec::new();
            for node in snap.nodes.iter().filter(|row| row.node.live()) {
                for (edge, props) in &node.node.out {
                    if edge.kind == "answers" && edge.dst == self.id && !props.flagged {
                        answers.push((node.id, edge, props));
                    }
                }
            }
            if phase.answer_edge {
                assert_eq!(
                    answers,
                    [(self.note, &self.edge, &EdgeProps::default())],
                    "I8Q {label}: exact live answer"
                );
            } else {
                assert!(
                    answers.is_empty(),
                    "I8Q {label}: unexpected live answers {answers:?}"
                );
            }
            let done = question.derived.as_ref().and_then(|row| row.done);
            assert_eq!(done, Some(phase.done), "I8Q {label}: native derived done");

            let source = stored_counter(question.node.fields.get("reopen_count"), label);
            let canonical = match state.kstate(&Key::Node(self.id, i8_counter())) {
                KState::Plain(None) => None,
                KState::Plain(Some(KVal::Value(value))) => stored_counter(Some(&value), label),
                other => panic!("I8Q {label}: invalid canonical counter {other:?}"),
            };
            self.counter[0].check(source, label, "source");
            self.counter[1].check(canonical, label, "canonical");

            for task in &self.tasks {
                assert_eq!(
                    i8_snap_node(&snap, task.id.0),
                    task,
                    "I8Q {label}: unchanged Task {}",
                    task.id
                );
            }
            println!(
                "I8Q {label}: s{seq} {:?}, note live {}, live answers {}, derived done {done:?}, counters {source:?}/{canonical:?}",
                i8_pair(question),
                note.node.live(),
                answers.len()
            );
            state
        }
    }

    fn write(s: &mut S, stmts: Vec<Stmt>, key: &str) -> Reply {
        let prior = i8_fixture_tip(s, MAIN);
        let id = s.st.dag.live(MAIN).unwrap().id;
        let reply = i8_fixture_write(s, tx(stmts), MAIN, key);
        assert_eq!(
            (
                reply.branch.as_deref(),
                reply.rev,
                s.st.dag.live(MAIN).unwrap().id
            ),
            (Some(MAIN), Some(prior.unwrap_or(0)), id),
            "I8Q {key}: ordinary write's actual ref and previous tip"
        );
        reply
    }

    fn changes<const N: usize>(
        s: &S,
        reply: &Reply,
        expected: [(Key, (KState, KState)); N],
        phase: &str,
    ) {
        let expected = Changeset::from(expected);
        assert_eq!(reply.diff, expected, "I8Q {phase}: exact native reply diff");
        let commit = &s.st.dag.commits[&reply.commit.unwrap()];
        assert_eq!(
            commit.changeset, expected,
            "I8Q {phase}: exact stored changeset"
        );
    }

    fn same_checkpoint(s: &S, copy: &S, phase: &str) {
        assert_eq!(
            i8_snapshot(s, MAIN),
            i8_snapshot(copy, MAIN),
            "I8Q {phase}: exact checkpoint snapshot"
        );
        assert_eq!(
            s.st.runtime(),
            copy.st.runtime(),
            "I8Q {phase}: exact checkpoint runtime"
        );
        assert_eq!(
            s.st.dag.commits, copy.st.dag.commits,
            "I8Q {phase}: exact checkpoint commits"
        );
        assert_eq!(
            s.st.feed.rows, copy.st.feed.rows,
            "I8Q {phase}: exact checkpoint feed"
        );
    }

    fn observe_domain(
        s: &S,
        opened: &State,
        answered: &State,
        dropped: &State,
        q: Nid,
        case: &Case<'_>,
    ) {
        for ((label, state), expected) in [
            ("open", opened),
            ("answered", answered),
            ("dropped", dropped),
        ]
        .into_iter()
        .zip(case.domain)
        {
            assert_eq!(
                state.live(q).expect("I8Q legal Question").status,
                label,
                "I8Q {label}: committed domain input"
            );
            let actual = crate::status::i8_status_machine(state);
            assert_eq!(actual.is_ok(), expected, "I8Q domain {label}: {actual:?}");
            println!("I8Q domain {label}: {actual:?}");
        }

        let replay_tip = i8_fixture_tip(s, MAIN);
        let mut probe = opened.clone();
        let original = std::mem::replace(
            &mut probe.nodes.get_mut(&q).unwrap().status,
            "reopened".into(),
        );
        assert_eq!(
            original, "open",
            "I8Q invalid control starts from actual reopened Question"
        );
        assert_eq!(
            probe.nodes[&q].status, "reopened",
            "I8Q invalid Task-only status"
        );
        let result = crate::status::i8_status_machine(&probe);
        probe.nodes.get_mut(&q).unwrap().status = original;
        assert_eq!(
            &probe, opened,
            "I8Q invalid probe changed only the status slot"
        );
        assert_eq!(
            result.is_ok(),
            case.invalid.0,
            "I8Q invalid copied Question domain: {result:?}"
        );
        let detail = result
            .as_ref()
            .expect_err("I8Q copied Question with Task-only status must be rejected");
        assert_eq!(
            detail,
            &format!("{q}: {}", case.invalid.1),
            "I8Q invalid Question domain detail"
        );
        assert_eq!(
            i8_fixture_tip(s, MAIN),
            replay_tip,
            "I8Q logical checks keep live tip"
        );
        assert_eq!(
            s.st.dag.state_at(replay_tip, &s.st.alloc).as_ref(),
            opened,
            "I8Q logical checks keep committed open state"
        );
        println!("I8Q invalid reopened copied Question: {result:?}");
    }

    pub(super) fn replay() {
        let input = input();
        let case = decode(&input);
        let [
            seed,
            linked,
            answered,
            reopened,
            dropped,
            reopened_dropped,
            last_answer,
        ] = &case.phases;

        let mut s = S::base();
        write(
            &mut s,
            vec![
                node("q", "question", &[("title", t("Question Q"))]),
                node("n", "note", &[("title", t("Answer N"))]),
                task("p", "Parent P"),
                child("t", "Child T", Target::Var("p".into())),
            ],
            "i8q-seed",
        );
        let created = i8_snapshot(&s, MAIN);
        let [q, n, p, task] = ["Question Q", "Answer N", "Parent P", "Child T"]
            .map(|title| i8_fixture_id(&created, title));
        write(
            &mut s,
            vec![i8_close(task.0), i8_close(p.0)],
            "i8q-close-tasks",
        );
        let closed = i8_snapshot(&s, MAIN);
        let tasks = [p, task].map(|id| i8_snap_node(&closed, id.0).clone());
        assert_eq!(
            (tasks[0].node.parent, tasks[1].node.parent),
            (None, Some(p)),
            "I8Q actual Task hierarchy"
        );
        for expected in &case.sentinels {
            let actual = &tasks[expected.role];
            assert_eq!(
                i8_fixture_plain(actual),
                expected.pair,
                "I8Q sentinel {}: stored pair",
                actual.id
            );
            assert_eq!(
                i8_counter_at(actual),
                expected.count,
                "I8Q sentinel {}: logical counter",
                actual.id
            );
        }
        let question = Question {
            id: q,
            note: n,
            edge: EdgeKey {
                kind: "answers".into(),
                dst: q,
                disc: None,
            },
            tasks,
            counter: case.counter,
        };
        let seeded = question.inspect(&s, seed, None);
        assert_eq!(
            crate::status::i8_status_machine(&seeded),
            Ok(()),
            "I8Q actual initial open input"
        );
        let status_key = question.status_key();
        let edge_key = Key::Node(n, Aspect::Edge(question.edge.clone()));
        let answer_key = Key::Node(q, Aspect::Field("answer".into()));
        let present_edge = KState::Plain(Some(KVal::Edge(EdgeProps::default())));
        let dropped_status = i8_pair_value("dropped", "none");
        let answered_status = i8_pair_value("answered", "none");

        let saved_seed = S { st: s.st.clone() };
        let mut unlinked = S { st: s.st.clone() };
        same_checkpoint(&s, &unlinked, "unlinked seed fork");
        let reply = write(
            &mut unlinked,
            vec![set(q.0, &[("status", t("dropped"))])],
            "i8q-drop",
        );
        let dropped_state = question.inspect(&unlinked, dropped, None);
        changes(
            &unlinked,
            &reply,
            [(status_key.clone(), (KState::ABSENT, dropped_status.clone()))],
            "dropped",
        );

        let reply = write(&mut unlinked, vec![i8_reopen(q.0)], "i8q-reopen-dropped");
        question.inspect(&unlinked, reopened_dropped, None);
        changes(
            &unlinked,
            &reply,
            [(status_key.clone(), (dropped_status, KState::ABSENT))],
            "reopened-dropped",
        );
        same_checkpoint(&s, &saved_seed, "unlinked copy leaves original seed intact");

        let reply = write(&mut s, vec![link(n.0, "answers", q.0)], "i8q-link");
        question.inspect(&s, linked, None);
        changes(
            &s,
            &reply,
            [(edge_key.clone(), (KState::ABSENT, present_edge.clone()))],
            "linked",
        );

        let reply = write(
            &mut s,
            vec![set(q.0, &[("answer", t(ANSWER))]), i8_close(q.0)],
            "i8q-answer",
        );
        let answered_state = question.inspect(&s, answered, Some(ANSWER));
        changes(
            &s,
            &reply,
            [
                (
                    status_key.clone(),
                    (KState::ABSENT, answered_status.clone()),
                ),
                (
                    answer_key,
                    (
                        KState::ABSENT,
                        KState::Plain(Some(KVal::Value(Value::Text(ANSWER.into())))),
                    ),
                ),
            ],
            "answered",
        );

        let original_answered = S { st: s.st.clone() };
        let mut reopened_copy = S { st: s.st.clone() };
        let mut delete_copy = S { st: s.st.clone() };
        same_checkpoint(&s, &reopened_copy, "answered REOPEN fork");
        same_checkpoint(&s, &delete_copy, "answered DELETE fork");
        let reply = write(
            &mut reopened_copy,
            vec![i8_reopen(q.0)],
            "i8q-reopen-answered",
        );
        let opened_state = question.inspect(&reopened_copy, reopened, Some(ANSWER));
        changes(
            &reopened_copy,
            &reply,
            [(
                status_key.clone(),
                (answered_status.clone(), KState::ABSENT),
            )],
            "reopened",
        );

        let reply = write(
            &mut delete_copy,
            vec![Stmt::Delete {
                target: Target::Id(n),
                policy: None,
                replaced_by: None,
                release: false,
                reason: None,
            }],
            "i8q-delete-answer",
        );
        let deleted_state = question.inspect(&delete_copy, last_answer, Some(ANSWER));
        let deleted_note = KState::Plain(Some(KVal::Deleted {
            kind: "note".into(),
            reason: None,
            replaced_by: None,
        }));
        let note_key = Key::Node(n, Aspect::Existence);
        changes(
            &delete_copy,
            &reply,
            [
                (status_key, (answered_status, KState::ABSENT)),
                (
                    note_key.clone(),
                    (
                        KState::Plain(Some(KVal::Live("note".into()))),
                        deleted_note.clone(),
                    ),
                ),
                (edge_key.clone(), (present_edge.clone(), KState::ABSENT)),
            ],
            "last-answer",
        );
        assert_eq!(
            deleted_state.kstate(&note_key),
            deleted_note,
            "I8Q last-answer: typed tombstone readback"
        );
        assert_eq!(
            deleted_state.kstate(&edge_key),
            KState::ABSENT,
            "I8Q last-answer: removed edge readback"
        );
        assert_eq!(
            opened_state.kstate(&note_key),
            KState::Plain(Some(KVal::Live("note".into()))),
            "I8Q REOPEN copy retains live Note"
        );
        assert_eq!(
            opened_state.kstate(&edge_key),
            present_edge,
            "I8Q REOPEN copy retains edge"
        );
        same_checkpoint(
            &s,
            &original_answered,
            "archived answered input survives both continuations",
        );
        observe_domain(
            &reopened_copy,
            &opened_state,
            &answered_state,
            &dropped_state,
            q,
            &case,
        );
    }
}

#[test]
fn i26_ready_marker_independent_fixture() {
    i26_fixture::replay();
}

mod i26_fixture {
    use super::*;
    use crate::api::{MarkerOut, Snapshot};
    use crate::dag::{Ref, RefKind};
    use crate::err::Kv;
    use crate::lq::eval::{Input, QueryOut, QueryReq, V};
    use crate::markers::{Cause, MKind};
    use crate::state::EdgeKey;
    use std::collections::BTreeSet;
    use std::io::Read;

    const MAIN: &str = "main";
    const ORIGIN: &str = "lane/origin";
    const HOLDER: &str = "lane/holder";
    const AGED: &str = "lane/age";
    const TTL: u64 = 60_000;
    const ADVANCE: u64 = 61_000;

    fn input() -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/canonical/i26-ready-markers-v1.cases");
        let file = std::fs::File::open(&path).unwrap_or_else(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                panic!(
                    "I26_INPUT_ABSENT: pinned independent fixture: {}: {err}",
                    path.display()
                );
            }
            panic!("I26 open {}: {err}", path.display());
        });
        let mut bytes = Vec::new();
        file.take(2049)
            .read_to_end(&mut bytes)
            .unwrap_or_else(|err| panic!("I26 read {}: {err}", path.display()));
        assert!(bytes.len() <= 2048, "I26 fixture exceeds 2048 bytes");
        assert!(
            bytes.iter().all(|b| matches!(b, b'\n' | b' '..=b'~')),
            "I26 fixture contains non-printable or non-ASCII bytes"
        );
        String::from_utf8(bytes).expect("I26 printable ASCII")
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum RefRole {
        Main,
        Origin,
        Holder,
        Aged,
    }

    impl RefRole {
        fn parse(token: &str, scope: &[Self], row: &str) -> Self {
            let role = match token {
                "M" => Self::Main,
                "A" => Self::Origin,
                "B" => Self::Holder,
                "D" => Self::Aged,
                _ => panic!("I26 {row}: unknown ref alias {token}"),
            };
            assert!(
                scope.contains(&role),
                "I26 {row}: ref alias {token} outside store"
            );
            role
        }

        fn name(self) -> &'static str {
            match self {
                Self::Main => MAIN,
                Self::Origin => ORIGIN,
                Self::Holder => HOLDER,
                Self::Aged => AGED,
            }
        }

        fn of(name: &str) -> Self {
            match name {
                MAIN => Self::Main,
                ORIGIN => Self::Origin,
                HOLDER => Self::Holder,
                AGED => Self::Aged,
                _ => panic!("I26 unexpected native ref {name}"),
            }
        }
    }

    const CORE: &[RefRole] = &[RefRole::Main, RefRole::Origin, RefRole::Holder];
    const AGE: &[RefRole] = &[RefRole::Main, RefRole::Aged];

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Caller {
        Ann,
        Bob,
    }

    impl Caller {
        fn parse(token: &str, row: &str) -> Self {
            match token {
                "ann" => Self::Ann,
                "bob" => Self::Bob,
                _ => panic!("I26 {row}: invalid holder {token}"),
            }
        }

        fn ctx(self, branch: &str) -> Ctx {
            let name = match self {
                Self::Ann => "ann",
                Self::Bob => "bob",
            };
            Ctx {
                branch: Some(branch.into()),
                agent: Some(name.into()),
                ..Default::default()
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Ready {
        unblocked: bool,
        settled_elsewhere: bool,
        ready: bool,
    }

    struct MarkerExpected {
        kind: MKind,
        nonlinear: bool,
        holders: Vec<RefRole>,
        active_on: Vec<RefRole>,
    }

    struct LeaseExpected {
        holder: Caller,
        role: &'static str,
        branch: RefRole,
        live: Live,
    }

    struct GrantExpected {
        holder: Caller,
        branch: RefRole,
    }

    enum DetailWord<'a> {
        Literal(&'a str),
        Task,
        Branch(RefRole),
    }

    struct ClaimExpected<'a> {
        outcome: Outcome,
        code: &'a str,
        exit: u8,
        statement: i64,
        written: bool,
        detail: Vec<DetailWord<'a>>,
    }

    struct Rows<'a>(std::str::Split<'a, char>);

    fn boolean(value: &str, field: &str) -> bool {
        match value {
            "true" => true,
            "false" => false,
            _ => panic!("I26 {field}: invalid Boolean {value}"),
        }
    }

    fn decimal(value: &str, field: &str) -> u64 {
        assert!(
            !value.is_empty()
                && (value == "0" || !value.starts_with('0'))
                && value.bytes().all(|b| b.is_ascii_digit()),
            "I26 {field}: noncanonical unsigned decimal {value}"
        );
        value
            .parse()
            .unwrap_or_else(|_| panic!("I26 {field}: unsigned decimal overflow"))
    }

    fn kind(value: &str, row: &str) -> MKind {
        match value {
            "settled" => MKind::Settled,
            "cleared" => MKind::Cleared,
            _ => panic!("I26 {row}: invalid marker kind {value}"),
        }
    }

    fn ref_set(value: &str, scope: &[RefRole], row: &str) -> Vec<RefRole> {
        if value == "-" {
            return Vec::new();
        }
        let refs: Vec<_> = value
            .split(',')
            .map(|v| RefRole::parse(v, scope, row))
            .collect();
        assert!(
            refs.windows(2).all(|pair| pair[0] < pair[1]),
            "I26 {row}: ref set out of order or duplicate"
        );
        refs
    }

    type Vector = Vec<(RefRole, u64)>;

    impl<'a> Rows<'a> {
        fn new(input: &'a str) -> Self {
            let input = input.strip_suffix('\n').expect("I26 fixture final LF");
            let mut rows = input.split('\n');
            assert_eq!(rows.clone().count(), 54, "I26 fixture record count");
            for (index, row) in rows.clone().enumerate() {
                assert!(
                    row.len() <= 128,
                    "I26 record {} exceeds 128 bytes",
                    index + 1
                );
                assert!(
                    !row.is_empty()
                        && !row.starts_with(' ')
                        && !row.ends_with(' ')
                        && !row.contains("  "),
                    "I26 record {} noncanonical spacing",
                    index + 1
                );
            }
            assert_eq!(
                rows.next(),
                Some("i26-ready-markers-v1"),
                "I26 fixture version"
            );
            Self(rows)
        }

        fn suffix(&mut self, selector: &str) -> &'a str {
            let row = self.0.next().expect("I26 missing fixture record");
            row.strip_prefix(selector)
                .and_then(|suffix| suffix.strip_prefix(' '))
                .unwrap_or_else(|| panic!("I26 expected record {selector}, found {row}"))
        }

        fn fields<const N: usize>(&mut self, selector: &str) -> [&'a str; N] {
            self.suffix(selector)
                .split(' ')
                .collect::<Vec<_>>()
                .try_into()
                .unwrap_or_else(|_| panic!("I26 {selector}: expected {N} value fields"))
        }

        fn ready(&mut self, selector: &str) -> Ready {
            let [unblocked, settled_elsewhere, ready] = self.fields(selector);
            Ready {
                unblocked: boolean(unblocked, selector),
                settled_elsewhere: boolean(settled_elsewhere, selector),
                ready: boolean(ready, selector),
            }
        }

        fn flag(&mut self, selector: &str) -> bool {
            let [value] = self.fields(selector);
            boolean(value, selector)
        }

        fn count(&mut self, selector: &str) -> u64 {
            let [value] = self.fields(selector);
            decimal(value, selector)
        }

        fn membership(&mut self, selector: &str) -> bool {
            match self.fields(selector) {
                ["T"] => true,
                ["-"] => false,
                _ => panic!("I26 {selector}: invalid blocking membership"),
            }
        }

        fn refs(&mut self, selector: &str, scope: &[RefRole]) -> Vec<RefRole> {
            let [value] = self.fields(selector);
            ref_set(value, scope, selector)
        }

        fn marker(&mut self, selector: &str, scope: &[RefRole]) -> MarkerExpected {
            let [marker_kind, nonlinear, holders, active_on] = self.fields(selector);
            MarkerExpected {
                kind: kind(marker_kind, selector),
                nonlinear: boolean(nonlinear, selector),
                holders: ref_set(holders, scope, selector),
                active_on: ref_set(active_on, scope, selector),
            }
        }

        fn event(&mut self, selector: &str) -> MKind {
            let [event, task, origin, commit] = self.fields(selector);
            assert_eq!(
                [task, origin, commit],
                ["T", "A", "C"],
                "I26 {selector} key"
            );
            kind(event, selector)
        }

        fn vector(&mut self, selector: &str, scope: &[RefRole]) -> Vector {
            let [value] = self.fields(selector);
            if value == "-" {
                return Vec::new();
            }
            let entries: Vector = value
                .split(',')
                .map(|entry| {
                    let (alias, seq) = entry
                        .split_once(':')
                        .expect("I26 absorbed entry alias and value");
                    (
                        RefRole::parse(alias, scope, selector),
                        decimal(seq, selector),
                    )
                })
                .collect();
            assert!(
                entries.windows(2).all(|pair| pair[0].0 < pair[1].0),
                "I26 {selector}: vector out of order or duplicate"
            );
            entries
        }

        fn lease(&mut self, selector: &str) -> LeaseExpected {
            let [holder, role, branch, live] = self.fields(selector);
            assert_eq!(role, "developer", "I26 {selector}: invalid role");
            LeaseExpected {
                holder: Caller::parse(holder, selector),
                role: "developer",
                branch: RefRole::parse(branch, &[RefRole::Main], selector),
                live: match live {
                    "alive" => Live::Alive,
                    "deadline" => Live::Deadline,
                    _ => panic!("I26 {selector}: invalid lease liveness {live}"),
                },
            }
        }

        fn claim(&mut self, selector: &str, branches: &[RefRole]) -> ClaimExpected<'a> {
            let mut fields = self.suffix(selector).splitn(6, ' ');
            let [outcome, code, exit, metadata, more, detail] = std::array::from_fn(|_| {
                fields
                    .next()
                    .unwrap_or_else(|| panic!("I26 {selector}: incomplete Claim record"))
            });
            assert_eq!(outcome, "refused", "I26 {selector}: invalid outcome");
            assert!(
                matches!(
                    code.as_bytes(),
                    [b'E', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9']
                ),
                "I26 {selector}: invalid E-code"
            );
            let exit = u8::try_from(decimal(exit, selector)).expect("I26 Claim exit overflow");
            let (statement, written) = metadata
                .strip_prefix("statement=")
                .and_then(|v| v.split_once(",written="))
                .expect("I26 Claim metadata shape");
            let statement =
                i64::try_from(decimal(statement, selector)).expect("I26 Claim statement overflow");
            assert_eq!(more, "none", "I26 {selector}: invalid more");
            let detail = detail
                .split(' ')
                .map(|word| match word {
                    "@T@" => DetailWord::Task,
                    "@A@" if branches.contains(&RefRole::Origin) => {
                        DetailWord::Branch(RefRole::Origin)
                    }
                    "@B@" if branches.contains(&RefRole::Holder) => {
                        DetailWord::Branch(RefRole::Holder)
                    }
                    _ if !word.contains('@') => DetailWord::Literal(word),
                    _ => panic!("I26 {selector}: invalid detail placeholder {word}"),
                })
                .collect();
            ClaimExpected {
                outcome: Outcome::Refused,
                code,
                exit,
                statement,
                written: boolean(written, selector),
                detail,
            }
        }
    }

    struct FiniteExpected<'a> {
        ttl: u64,
        anchor: AnchorKind,
        run_scoped: bool,
        granted: LeaseExpected,
        live: [bool; 2],
        refusal: ClaimExpected<'a>,
        advance: u64,
        expired: LeaseExpected,
        after: [bool; 2],
    }

    struct CoreExpected<'a> {
        seed_ready: Ready,
        seed_blocking: bool,
        seed_exclusion: Vec<RefRole>,
        seed_inventory: u64,
        origin_event: MKind,
        origin_seq: u64,
        origin: MarkerExpected,
        origin_vectors: [Vector; 2],
        origin_exclusion: Vec<RefRole>,
        origin_ready: Ready,
        origin_claim: ClaimExpected<'a>,
        forked: MarkerExpected,
        retained: MarkerExpected,
        surviving_clears: u64,
        retained_vectors: [Vector; 3],
        retained_exclusions: [Vec<RefRole>; 2],
        retained_ready: [Ready; 2],
        retained_blocking: bool,
        retained_claim: ClaimExpected<'a>,
        cleared_event: MKind,
        cleared: MarkerExpected,
        cleared_vector: Vector,
        cleared_exclusion: Vec<RefRole>,
        cleared_ready: Ready,
        cleared_blocking: bool,
        grant: GrantExpected,
    }

    struct AgeExpected {
        origin_seq: u64,
        before: MarkerExpected,
        before_vectors: [Vector; 2],
        before_exclusion: Vec<RefRole>,
        advance: u64,
        after: MarkerExpected,
        after_vectors: [Vector; 2],
        after_exclusion: Vec<RefRole>,
    }

    fn decode(
        input: &str,
    ) -> (
        [Ready; 3],
        FiniteExpected<'_>,
        CoreExpected<'_>,
        AgeExpected,
    ) {
        let mut rows = Rows::new(input);
        let controls = [
            rows.ready("ready initial M"),
            rows.ready("ready blocked M"),
            rows.ready("ready gated M"),
        ];
        let [ttl, anchor, run_scoped] = rows.fields("ttl finite");
        assert_eq!(anchor, "none", "I26 ttl finite anchor");
        let finite = FiniteExpected {
            ttl: decimal(ttl, "ttl finite"),
            anchor: AnchorKind::None,
            run_scoped: boolean(run_scoped, "ttl finite run-scoped"),
            granted: rows.lease("lease granted T"),
            live: [
                rows.flag("lease-ready live ann"),
                rows.flag("lease-ready live bob"),
            ],
            refusal: rows.claim("claim lease-live", &[]),
            advance: rows.count("clock-advance lease"),
            expired: rows.lease("lease expired T"),
            after: [
                rows.flag("lease-ready expired ann"),
                rows.flag("lease-ready expired bob"),
            ],
        };
        let core = CoreExpected {
            seed_ready: rows.ready("ready before-hold M"),
            seed_blocking: rows.membership("blocking before-hold M"),
            seed_exclusion: rows.refs("exclusion before-hold M T", CORE),
            seed_inventory: rows.count("inventory before-hold T"),
            origin_event: rows.event("event origin"),
            origin_seq: rows.count("origin-seq C"),
            origin: rows.marker("marker origin T A C", CORE),
            origin_vectors: [
                rows.vector("vector origin M", CORE),
                rows.vector("vector origin A", CORE),
            ],
            origin_exclusion: rows.refs("exclusion origin M T", CORE),
            origin_ready: rows.ready("ready origin M"),
            origin_claim: rows.claim("claim origin", &[RefRole::Origin]),
            forked: rows.marker("marker forked T A C", CORE),
            retained: rows.marker("marker retained T A C", CORE),
            surviving_clears: rows.count("clear-count surviving T A C"),
            retained_vectors: [
                rows.vector("vector retained M", CORE),
                rows.vector("vector retained A", CORE),
                rows.vector("vector retained B", CORE),
            ],
            retained_exclusions: [
                rows.refs("exclusion retained M T", CORE),
                rows.refs("exclusion retained A T", CORE),
            ],
            retained_ready: [
                rows.ready("ready retained M"),
                rows.ready("ready retained A"),
            ],
            retained_blocking: rows.membership("blocking retained M"),
            retained_claim: rows.claim("claim retained", CORE),
            cleared_event: rows.event("event cleared"),
            cleared: rows.marker("marker cleared T A C", CORE),
            cleared_vector: rows.vector("vector cleared B", CORE),
            cleared_exclusion: rows.refs("exclusion cleared M T", CORE),
            cleared_ready: rows.ready("ready cleared M"),
            cleared_blocking: rows.membership("blocking cleared M"),
            grant: {
                let [holder, branch] = rows.fields("grant cleared T");
                GrantExpected {
                    holder: Caller::parse(holder, "grant cleared"),
                    branch: RefRole::parse(branch, CORE, "grant cleared"),
                }
            },
        };
        let age = AgeExpected {
            origin_seq: rows.count("origin-seq K"),
            before: rows.marker("marker age-before T D K", AGE),
            before_vectors: [
                rows.vector("vector age-before M", AGE),
                rows.vector("vector age-before D", AGE),
            ],
            before_exclusion: rows.refs("exclusion age-before M T", AGE),
            advance: rows.count("clock-advance marker"),
            after: rows.marker("marker aged T D K", AGE),
            after_vectors: [
                rows.vector("vector aged M", AGE),
                rows.vector("vector aged D", AGE),
            ],
            after_exclusion: rows.refs("exclusion aged M T", AGE),
        };
        assert_eq!(rows.0.next(), None, "I26 fixture EOF");
        (controls, finite, core, age)
    }

    fn query(s: &S, req: &QueryReq<'_>, ctx: &Ctx, cols: &[&str]) -> QueryOut {
        let out = s.st.query(req, ctx).expect("I26 ordinary tip query");
        let branch = ctx.branch.as_deref().expect("explicit I26 query branch");
        let [view] = out.views.as_slice() else {
            panic!("I26 single native query view: {:?}", out.views)
        };
        assert_eq!(
            (out.exit, view.branch.as_deref(), view.commit),
            (0, Some(branch), i8_fixture_tip(s, branch))
        );
        assert_eq!(out.cols, cols, "I26 native query columns");
        out
    }

    fn readiness(s: &S, task: Nid, ctx: &Ctx) -> (Ready, bool) {
        let text = format!(
            "MATCH (x:task) WHERE x.id = {task} RETURN x.id AS id, x.unblocked AS unblocked, \
             x.settled_elsewhere AS settled_elsewhere, x.ready AS ready, x.claimed AS claimed"
        );
        let out = query(
            s,
            &QueryReq::lq(&text),
            ctx,
            &["id", "unblocked", "settled_elsewhere", "ready", "claimed"],
        );
        let [row] = out.rows.as_slice() else {
            panic!("I26 one readiness row: {:?}", out.rows)
        };
        let [
            V::Node(id),
            V::Bool(unblocked),
            V::Bool(settled_elsewhere),
            V::Bool(ready),
            V::Bool(claimed),
        ] = row.as_slice()
        else {
            panic!("I26 typed readiness row: {row:?}")
        };
        assert_eq!(*id, task, "I26 readiness task");
        (
            Ready {
                unblocked: *unblocked,
                settled_elsewhere: *settled_elsewhere,
                ready: *ready,
            },
            *claimed,
        )
    }

    fn fixed_ready(
        s: &S,
        task: Nid,
        ctx: &Ctx,
        [unblocked, settled_elsewhere, ready, claimed]: [bool; 4],
        phase: &str,
    ) {
        assert_eq!(
            readiness(s, task, ctx),
            (
                Ready {
                    unblocked,
                    settled_elsewhere,
                    ready
                },
                claimed
            ),
            "I26 {phase} native readiness"
        );
    }

    fn expected_ready(s: &S, task: Nid, ctx: &Ctx, expected: Ready, phase: &str) {
        let (actual, claimed) = readiness(s, task, ctx);
        assert_eq!(
            actual.unblocked, expected.unblocked,
            "I26 {phase} unblocked"
        );
        assert_eq!(
            actual.settled_elsewhere, expected.settled_elsewhere,
            "I26 {phase} settled_elsewhere"
        );
        assert_eq!(actual.ready, expected.ready, "I26 {phase} ready");
        assert!(!claimed, "I26 {phase} claimed");
    }

    fn blocking(s: &S, ctx: &Ctx, task: Nid, wanted: bool, phase: &str) {
        let out = query(
            s,
            &QueryReq {
                input: Input::Named("blocking"),
                ..QueryReq::lq("")
            },
            ctx,
            &["t"],
        );
        let expected = if wanted {
            vec![vec![V::Node(task)]]
        } else {
            Vec::new()
        };
        assert_eq!(out.rows, expected, "I26 {phase} named blocking membership");
    }

    fn blockers(s: &S, ctx: &Ctx, blocked: Nid, blocker: Option<(Nid, bool)>, phase: &str) {
        let req = QueryReq {
            input: Input::Named("blockers"),
            params: crate::lq::ctx::Params::new().with("id", P::Int(i64::from(blocked.0))),
            ..QueryReq::lq("")
        };
        let out = query(
            s,
            &req,
            ctx,
            &["blocker", "depth", "via", "reason", "flagged", "elsewhere"],
        );
        let expected: Vec<_> = blocker
            .into_iter()
            .map(|(id, elsewhere)| {
                vec![
                    V::Node(id),
                    V::Int(1),
                    V::Absent,
                    V::text("direct"),
                    V::Bool(false),
                    V::Bool(elsewhere),
                ]
            })
            .collect();
        assert_eq!(out.rows, expected, "I26 {phase} named blockers");
    }

    fn no_task_lease(runtime: &RuntimeSnap) {
        assert!(
            runtime.leases.iter().all(|row| row.lease.task.is_none()),
            "I26 task lease inventory"
        );
    }

    fn no_exclusion(runtime: &RuntimeSnap) {
        assert!(
            runtime.exclusions.is_empty() && runtime.markers.is_empty(),
            "I26 marker and exclusion inventories"
        );
    }

    fn plain(snap: &Snapshot, task: Nid, gated: bool, open_blockers: u32) {
        let node = i8_snap_node(snap, task.0);
        let derived = node.derived.as_ref().expect("I26 live task");
        assert_eq!(
            (node.node.kind.as_str(), i8_pair(node), derived.done),
            ("task", ("open", "none"), Some(false))
        );
        assert!(
            !node.node.fields.contains_key("defer_until"),
            "I26 no defer"
        );
        assert_eq!(
            (derived.gated, derived.open_blockers, derived.unblocked),
            (gated, open_blockers, open_blockers == 0)
        );
    }

    fn edge(kind: &str, dst: Nid) -> EdgeKey {
        EdgeKey {
            kind: kind.into(),
            dst,
            disc: None,
        }
    }

    fn ordinary_grant(s: &mut S, task: Nid, actor: &Ctx) -> LeaseSnap {
        let before = i8_snapshot(s, MAIN);
        let pre = s.st.runtime();
        let reply = s.ok(claim_one(task.0, Some("1m")), actor.clone());
        assert_eq!(
            (reply.outcome, reply.exit, reply.branch.as_deref()),
            (Outcome::Ok, 0, Some(MAIN))
        );
        assert!(
            reply.commit == before.commit
                && reply.rev_new.is_none()
                && reply.diff.is_empty()
                && reply.markers.is_empty()
        );
        let [grant] = reply.yields.as_slice() else {
            panic!("I26 single native Claim yield: {:?}", reply.yields)
        };
        assert_eq!(grant.proc, "tx.claim");
        let [values] = grant.rows.as_slice() else {
            panic!("I26 single native grant row: {:?}", grant.rows)
        };
        let (name, lease_id) = &values[0];
        assert_eq!(name, "lease");
        let id = lease_id
            .strip_prefix("L-")
            .expect("I26 minted lease identifier")
            .parse::<u64>()
            .expect("I26 minted lease ordinal");
        assert!(
            !pre.leases.iter().any(|entry| entry.lease.id == id),
            "I26 fresh grant"
        );
        let runtime = boot_lease_runtime(s);
        let row = boot_lease_row(&runtime, task, id);
        let lease = &row.lease;
        assert_eq!(
            (lease.kind, lease.task, lease.token, row.live),
            (crate::lease::LeaseKind::Task, Some(task), id, Live::Alive)
        );
        assert_eq!(
            (
                lease.branch.as_str(),
                lease.holder.as_str(),
                lease.role.as_str()
            ),
            (MAIN, actor.agent.as_deref().unwrap(), "developer")
        );
        assert_eq!(
            (
                lease.anchor,
                lease.ttl_ms,
                lease.session_role,
                lease.run_scoped
            ),
            (AnchorKind::None, TTL, false, false)
        );
        assert_eq!(
            (&lease.session, lease.run, lease.bound, lease.root_session),
            (&None, None, None, None)
        );
        let expires = lease.expires;
        let values: Vec<_> = values
            .iter()
            .map(|(key, value)| (key.as_str(), value.clone()))
            .collect();
        assert_eq!(
            values,
            [
                ("lease", format!("L-{id}")),
                ("token", lease.token.to_string()),
                ("branch", lease.branch.clone()),
                (
                    "expires",
                    format!("{}/{}/{}", expires.wall, expires.boot_hash, expires.boot_ns)
                ),
                ("task", task.to_string()),
                ("role", lease.role.clone()),
                ("holder", lease.holder.clone()),
                ("anchor", lease.anchor.name().into()),
                ("run", "null".into()),
                ("reused", "false".into()),
            ],
            "I26 native grant yield and Runtime row"
        );
        assert_eq!(
            runtime
                .leases
                .iter()
                .filter(|row| row.lease.task.is_some())
                .count(),
            1
        );
        assert_eq!(
            i8_snapshot(s, MAIN),
            before,
            "I26 Claim leaves main versioned state and tip unchanged"
        );
        row.clone()
    }

    fn claim_copy(s: &S, task: Nid, actor: &Ctx) -> LeaseSnap {
        let mut copy = S { st: s.st.clone() };
        ordinary_grant(&mut copy, task, actor)
    }

    fn refused(s: &mut S, cmd: Cmd, actor: &Ctx, detail: &str) -> Reply {
        let before = (i8_snapshot(s, MAIN), s.st.runtime(), s.st.feed.rows.clone());
        let reply = s.run(cmd, actor.clone());
        let error = reply.error.as_ref().expect("I26 typed refusal");
        assert_eq!(
            (reply.outcome, reply.exit, error.code.as_str(), error.exit),
            (Outcome::Refused, 6, "E404", 6)
        );
        assert_eq!(
            error.keys,
            [
                ("statement".into(), Kv::Int(1)),
                ("written".into(), Kv::Bool(false))
            ]
        );
        assert!(
            error.more.is_none(),
            "I26 absent refusal detail lines and help"
        );
        assert_eq!(error.detail, detail, "I26 native guard diagnostic");
        assert!(reply.branch.is_none(), "I26 refusal branch must be absent");
        assert!(reply.rev.is_none(), "I26 refusal rev must be absent");
        assert!(reply.commit.is_none(), "I26 refusal commit must be absent");
        assert!(
            reply.rev_new.is_none(),
            "I26 refusal rev_new must be absent"
        );
        assert!(reply.key.is_none(), "I26 refusal key must be absent");
        assert!(reply.lease.is_none(), "I26 refusal lease must be absent");
        assert!(
            reply.targets.is_none(),
            "I26 refusal targets must be absent"
        );
        assert_eq!(reply.data, Data::None, "I26 refusal data");
        assert!(reply.statements.is_empty(), "I26 refusal statements");
        assert!(reply.ready.is_empty(), "I26 refusal affected.ready");
        assert!(reply.other.is_empty(), "I26 refusal affected.other");
        assert!(reply.diff.is_empty(), "I26 refusal diff");
        assert!(reply.yields.is_empty(), "I26 refusal yields");
        assert!(reply.warnings.is_empty(), "I26 refusal warnings");
        assert!(reply.markers.is_empty(), "I26 refusal markers");
        assert!(reply.hints.is_empty(), "I26 refusal hints");
        assert_eq!(
            (i8_snapshot(s, MAIN), s.st.runtime(), s.st.feed.rows.clone()),
            before,
            "I26 refusal preserves graph, runtime and feed"
        );
        reply
    }

    fn fixture_claim(
        reply: &Reply,
        expected: &ClaimExpected<'_>,
        task: Nid,
        runtime: &RuntimeSnap,
        phase: &str,
    ) {
        let error = reply.error.as_ref().expect("I26 Claim refusal");
        assert_eq!(
            (reply.outcome, reply.exit, error.code.as_str(), error.exit),
            (
                expected.outcome,
                expected.exit,
                expected.code,
                expected.exit
            ),
            "I26 {phase} Claim outcome"
        );
        assert_eq!(
            error.keys,
            [
                ("statement".into(), Kv::Int(expected.statement)),
                ("written".into(), Kv::Bool(expected.written))
            ],
            "I26 {phase} Claim metadata"
        );
        let task = task.to_string();
        let detail = expected
            .detail
            .iter()
            .map(|word| match word {
                DetailWord::Literal(text) => *text,
                DetailWord::Task => &task,
                DetailWord::Branch(role) => &native_ref(runtime, role.name()).name,
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(error.detail, detail, "I26 {phase} Claim detail");
    }

    fn controls([initial, blocked, gated]: [Ready; 3]) {
        let actor = Caller::Bob.ctx(MAIN);
        let mut structural = S::base();
        i8_fixture_write(
            &mut structural,
            tx(vec![task("t", "Target"), task("p", "Predecessor")]),
            MAIN,
            "i26-blocks-seed",
        );
        let before = i8_snapshot(&structural, MAIN);
        let target = i8_fixture_id(&before, "Target");
        let predecessor = i8_fixture_id(&before, "Predecessor");
        plain(&before, target, false, 0);
        plain(&before, predecessor, false, 0);
        assert!(i8_snap_node(&before, predecessor.0).node.out.is_empty());
        expected_ready(&structural, target, &actor, initial, "initial,M");
        blocking(&structural, &actor, target, false, "structural seed");
        blockers(&structural, &actor, target, None, "structural seed");
        no_task_lease(&structural.st.runtime());
        no_exclusion(&structural.st.runtime());
        claim_copy(&structural, target, &actor);

        i8_fixture_write(
            &mut structural,
            tx(vec![link(predecessor.0, "blocks", target.0)]),
            MAIN,
            "i26-blocks-link",
        );
        let after = i8_snapshot(&structural, MAIN);
        matched_edge(&before, &after, predecessor, "blocks", target);
        plain(&after, target, false, 1);
        assert!(
            i8_snap_node(&after, predecessor.0)
                .derived
                .as_ref()
                .unwrap()
                .is_blocker
        );
        expected_ready(&structural, target, &actor, blocked, "blocked,M");
        blocking(&structural, &actor, predecessor, true, "structural edge");
        blockers(
            &structural,
            &actor,
            target,
            Some((predecessor, false)),
            "structural edge",
        );
        no_task_lease(&structural.st.runtime());
        no_exclusion(&structural.st.runtime());
        refused(
            &mut structural,
            claim_one(target.0, Some("1m")),
            &actor,
            &format!("{target} is not unblocked on {MAIN}"),
        );

        let mut ungated = S::base();
        i8_fixture_write(
            &mut ungated,
            tx(vec![
                task("t", "Target"),
                node(
                    "v",
                    "verdict",
                    &[("title", t("Review")), ("outcome", t("fail_fixable"))],
                ),
            ]),
            MAIN,
            "i26-gates-seed",
        );
        let before = i8_snapshot(&ungated, MAIN);
        let target = i8_fixture_id(&before, "Target");
        let verdict = i8_fixture_id(&before, "Review");
        let mut connected = S {
            st: ungated.st.clone(),
        };
        i8_fixture_write(
            &mut connected,
            tx(vec![link(verdict.0, "gates", target.0)]),
            MAIN,
            "i26-gates-link",
        );
        let after = i8_snapshot(&connected, MAIN);
        matched_edge(&before, &after, verdict, "gates", target);
        let v = i8_snap_node(&after, verdict.0);
        assert_eq!(
            (
                v.node.kind.as_str(),
                v.node.status.as_str(),
                v.node.text("outcome")
            ),
            ("verdict", "open", Some("fail_fixable"))
        );
        plain(&before, target, false, 0);
        plain(&after, target, true, 0);
        let baseline = readiness(&ungated, target, &actor);
        assert_eq!(
            readiness(&connected, target, &actor),
            baseline,
            "I26 gate preserves native readiness"
        );
        fixed_ready(
            &ungated,
            target,
            &actor,
            [true, false, true, false],
            "ungated",
        );
        expected_ready(&connected, target, &actor, gated, "gated,M");
        for s in [&ungated, &connected] {
            blocking(s, &actor, target, false, "gate comparison");
            blockers(s, &actor, target, None, "gate comparison");
            no_task_lease(&s.st.runtime());
            no_exclusion(&s.st.runtime());
            claim_copy(s, target, &actor);
        }
        let close = tx(vec![i8_close(target.0)]);
        refused(
            &mut connected,
            close.clone(),
            &i8_key("i26-gated-close"),
            &format!("{target} is gated by verdict {verdict}"),
        );
        let accepted = i8_fixture_write(&mut ungated, close, MAIN, "i26-ungated-close");
        let completed = i8_snapshot(&ungated, MAIN);
        let n = i8_snap_node(&completed, target.0);
        assert_eq!(
            (
                i8_pair(n),
                n.derived.as_ref().unwrap().done,
                completed.commit
            ),
            (("done", "completed"), Some(true), accepted.commit)
        );
        assert_eq!(accepted.markers.len(), 1);
        assert_eq!(
            (
                accepted.markers[0].kind,
                accepted.markers[0].id,
                accepted.markers[0].ref_.as_str(),
                Some(accepted.markers[0].commit)
            ),
            (MKind::Settled, target, MAIN, completed.commit)
        );
        let runtime = ungated.st.runtime();
        assert!(runtime.exclusions.is_empty());
        no_task_lease(&runtime);
    }

    fn matched_edge(before: &Snapshot, after: &Snapshot, src: Nid, kind: &str, dst: Nid) {
        assert_eq!(before.nodes.len(), 2);
        assert_eq!(after.nodes.len(), before.nodes.len());
        let target = i8_snap_node(after, dst.0);
        assert_eq!(target.node, i8_snap_node(before, dst.0).node);
        let mut source = i8_snap_node(after, src.0).node.clone();
        let props = source
            .out
            .remove(&edge(kind, dst))
            .expect("I26 stored control edge with exact endpoints");
        assert_eq!(
            (props.flagged, props.pinned, props.anchor),
            (false, None, None)
        );
        assert_eq!(
            source,
            i8_snap_node(before, src.0).node,
            "I26 link only changes the source edge"
        );
    }

    fn advance(s: &mut S, expected: u64, phase: &str) -> (Stamp, Stamp) {
        let before = s.st.env.now();
        let boot_no = s.st.env.boot_no;
        let reply = s.ok(
            Cmd::EnvClock(EnvClock {
                advance_ms: Some(ADVANCE),
                ..Default::default()
            }),
            Ctx::default(),
        );
        let after = s.st.env.now();
        let Data::Clock(wall, known, ordinal, hash, monotonic) = reply.data else {
            panic!("I26 {phase}: native clock result");
        };
        assert_eq!(
            (reply.outcome, reply.exit, known, ordinal, hash),
            (Outcome::Ok, 0, true, boot_no, before.boot_hash)
        );
        assert_ne!(hash, 0, "I26 {phase} known boot identity");
        assert_eq!(
            (wall as u64, ordinal, hash, monotonic),
            (after.wall, s.st.env.boot_no, after.boot_hash, after.boot_ns)
        );
        assert_eq!(
            after.boot_ns - before.boot_ns,
            ADVANCE * 1_000_000,
            "I26 measured monotonic advance"
        );
        assert_eq!(
            after.wall - before.wall,
            expected,
            "I26 {phase} measured wall advance"
        );
        (before, after)
    }

    fn lease_expected(actual: &LeaseSnap, target: Nid, expected: &LeaseExpected, phase: &str) {
        let lease = &actual.lease;
        assert_eq!(
            (
                lease.task,
                Caller::parse(&lease.holder, phase),
                lease.role.as_str(),
                RefRole::of(&lease.branch),
                actual.live
            ),
            (
                Some(target),
                expected.holder,
                expected.role,
                expected.branch,
                expected.live
            ),
            "I26 {phase} observed lease"
        );
    }

    fn finite(expected: &FiniteExpected<'_>) {
        let [ann, bob] = [Caller::Ann.ctx(MAIN), Caller::Bob.ctx(MAIN)];
        let mut s = S::base();
        i8_fixture_write(
            &mut s,
            tx(vec![task("t", "Finite task")]),
            MAIN,
            "i26-finite-seed",
        );
        let main = i8_snapshot(&s, MAIN);
        let target = i8_fixture_id(&main, "Finite task");
        plain(&main, target, false, 0);
        no_task_lease(&s.st.runtime());
        no_exclusion(&s.st.runtime());
        for actor in [&ann, &bob] {
            fixed_ready(&s, target, actor, [true, false, true, false], "finite seed");
        }

        let grant = ordinary_grant(&mut s, target, &ann);
        let before = boot_lease_runtime(&mut s);
        no_exclusion(&before);
        lease_expected(&grant, target, &expected.granted, "lease granted");
        let lease = &grant.lease;
        assert_eq!(
            (lease.ttl_ms, lease.anchor, lease.run_scoped),
            (expected.ttl, expected.anchor, expected.run_scoped),
            "I26 finite TTL"
        );
        let sample = s.st.env.now();
        assert_eq!(
            lease.expires,
            Stamp {
                wall: sample.wall + TTL,
                boot_hash: sample.boot_hash,
                boot_ns: sample.boot_ns + TTL * 1_000_000,
            },
            "I26 original finite deadline"
        );
        for (actor, ready) in [(&ann, expected.live[0]), (&bob, expected.live[1])] {
            fixed_ready(&s, target, actor, [true, false, ready, true], "lease live");
        }
        let refused = refused(
            &mut s,
            claim_one(target.0, Some("1m")),
            &bob,
            &format!("{target} is leased by ann"),
        );
        fixture_claim(&refused, &expected.refusal, target, &before, "lease-live");

        let feed = s.st.feed.rows.clone();
        let (start, end) = advance(&mut s, expected.advance, "lease");
        let after = boot_lease_runtime(&mut s);
        let expired = boot_lease_row(&after, target, lease.id);
        assert_eq!(
            (&expired.lease, expired.live),
            (lease, Live::Deadline),
            "I26 same unended lease with derived deadline"
        );
        lease_expected(expired, target, &expected.expired, "lease expired");
        let deadline = lease.expires;
        assert_eq!(
            (start.boot_hash, end.boot_hash),
            (deadline.boot_hash, deadline.boot_hash)
        );
        assert!(start.wall < deadline.wall && deadline.wall < end.wall);
        assert!(start.boot_ns < deadline.boot_ns && deadline.boot_ns < end.boot_ns);
        assert_eq!(
            (after.counters, &after.refs),
            (before.counters, &before.refs)
        );
        assert_eq!(i8_snapshot(&s, MAIN), main);
        assert_eq!(s.st.feed.rows, feed);
        no_exclusion(&after);
        for (actor, ready) in [(&ann, expected.after[0]), (&bob, expected.after[1])] {
            fixed_ready(
                &s,
                target,
                actor,
                [true, false, ready, false],
                "lease expired",
            );
        }
        assert_ne!(
            claim_copy(&s, target, &bob).lease.id,
            lease.id,
            "I26 fresh grant after expiry"
        );
        assert_eq!(
            s.st.runtime(),
            *after,
            "I26 copied Claim preserves the expired checkpoint"
        );
    }

    fn native_ref<'a>(runtime: &'a RuntimeSnap, name: &str) -> &'a Ref {
        runtime
            .refs
            .iter()
            .find(|r| r.name == name && !r.deleted)
            .unwrap_or_else(|| panic!("I26 missing native ref {name}"))
    }

    fn sorted_roles(names: &[String], phase: &str) -> Vec<RefRole> {
        let mut roles: Vec<_> = names.iter().map(|name| RefRole::of(name)).collect();
        roles.sort_unstable();
        assert!(
            roles.windows(2).all(|pair| pair[0] != pair[1]),
            "I26 {phase} duplicate native ref"
        );
        roles
    }

    fn vector(runtime: &RuntimeSnap, branch: &str) -> Vector {
        let mut by_role: Vector = runtime.absorbed[&native_ref(runtime, branch).id]
            .iter()
            .map(|(id, seq)| {
                let r = runtime
                    .refs
                    .iter()
                    .find(|r| r.id == *id)
                    .expect("I26 native absorbed ref ID");
                (RefRole::of(&r.name), *seq)
            })
            .collect();
        by_role.sort_unstable();
        by_role
    }

    fn exclusion(
        runtime: &RuntimeSnap,
        task: Nid,
        branch: &str,
        expected: &[RefRole],
        phase: &str,
    ) {
        let keys: Vec<_> = runtime
            .exclusions
            .iter()
            .filter(|(r, t, _)| r == branch && *t == task)
            .collect();
        if let [(_, _, holders)] = keys.as_slice() {
            assert!(
                !holders.is_empty(),
                "I26 {phase} empty native exclusion row"
            );
            assert_eq!(
                sorted_roles(holders, phase),
                expected,
                "I26 {phase} definition exclusion"
            );
        } else {
            assert!(
                keys.is_empty(),
                "I26 {phase} duplicate native exclusion row"
            );
            assert!(
                expected.is_empty(),
                "I26 {phase} missing native exclusion {expected:?}"
            );
        }
    }

    fn definition(runtime: &RuntimeSnap, task: Nid, raw_holders: &[&str], phase: &str) {
        if raw_holders.is_empty() {
            assert!(
                runtime.exclusions.is_empty(),
                "I26 {phase} unexpected DAG exclusions {:?}",
                runtime.exclusions
            );
        } else {
            let [(branch, id, actual)] = runtime.exclusions.as_slice() else {
                panic!(
                    "I26 {phase} single native DAG exclusion: {:?}",
                    runtime.exclusions
                );
            };
            assert_eq!(
                (branch.as_str(), *id),
                (MAIN, task),
                "I26 {phase} native DAG key"
            );
            assert_eq!(actual, raw_holders, "I26 {phase} raw DAG holder order");
        }
    }

    fn fork(s: &mut S, name: &str, from: &str, key: &str) -> Ref {
        let source = i8_fixture_tip(s, from).expect("I26 live fork source");
        let reply = s.ok(
            Cmd::BranchCreate {
                name: name.into(),
                from: Some(from.into()),
                kind: None,
            },
            i8_on_key(from, key),
        );
        let runtime = boot_lease_runtime(s);
        let actual = native_ref(&runtime, name);
        assert_eq!(
            (
                reply.outcome,
                reply.exit,
                reply.branch.as_deref(),
                reply.rev,
                reply.commit
            ),
            (
                Outcome::Ok,
                0,
                Some(actual.name.as_str()),
                Some(source),
                None
            )
        );
        assert_eq!(
            (actual.kind, actual.fork, actual.tip),
            (RefKind::Work, Some(source), Some(source))
        );
        assert_eq!(
            reply.data,
            Data::BranchCreate(actual.name.clone(), actual.id, actual.kind, actual.fork)
        );
        assert!(
            reply.markers.is_empty(),
            "I26 fork holder bookkeeping must not be public: {:?}",
            reply.markers
        );
        actual.clone()
    }

    struct Origin {
        task: Nid,
        branch: Ref,
        commit: u64,
        ref_seq: u64,
    }

    impl Origin {
        fn from_close(s: &S, task: Nid, branch: &Ref, reply: &Reply, expected_seq: u64) -> Self {
            let commit = reply.commit.expect("I26 Work completion landed");
            let actual = &s.st.dag.commits[&commit];
            let after = i8_snapshot(s, &branch.name);
            let r = s.st.dag.live(&branch.name).unwrap();
            assert_eq!(
                (actual.seq, actual.ref_id, actual.parents.as_slice()),
                (commit, branch.id, branch.tip.as_slice())
            );
            assert_eq!(
                (r.kind, r.fork, after.commit),
                (RefKind::Work, branch.fork, Some(commit))
            );
            assert_eq!(i8_pair(i8_snap_node(&after, task.0)), ("done", "completed"));
            assert_eq!(
                actual.ref_seq, expected_seq,
                "I26 independently stored Work origin sequence"
            );
            Self {
                task,
                branch: r.clone(),
                commit,
                ref_seq: actual.ref_seq,
            }
        }

        fn key(&self) -> (Nid, u32, u64) {
            (self.task, self.branch.id, self.commit)
        }

        fn event(&self, reply: &Reply, kind: MKind, phase: &str) {
            assert_eq!(
                reply.markers,
                [MarkerOut {
                    kind,
                    id: self.task,
                    ref_: self.branch.name.clone(),
                    commit: self.commit,
                    outcome: None,
                    cause: Cause::Ops,
                }],
                "I26 {phase} native marker event"
            );
        }

        fn marker<'a>(
            &self,
            runtime: &'a RuntimeSnap,
            expected: &MarkerExpected,
            phase: &str,
            reply: &Reply,
        ) -> &'a crate::api::MarkerSnap {
            let rows: Vec<_> = runtime
                .markers
                .iter()
                .filter(|row| row.marker.key.0 == self.task)
                .collect();
            let [row] = rows.as_slice() else {
                panic!(
                    "I26 {phase} complete target marker inventory: {rows:?}; reply markers {:?}",
                    reply.markers
                )
            };
            assert_eq!(
                runtime.markers.len(),
                rows.len(),
                "I26 {phase} unrelated marker rows"
            );
            assert_eq!(
                (row.marker.key, &row.ref_),
                (self.key(), &self.branch.name),
                "I26 {phase} marker identity"
            );
            assert_eq!(
                row.marker.ref_seq, self.ref_seq,
                "I26 {phase} carried marker ref_seq"
            );
            assert_eq!(
                row.marker.kind, expected.kind,
                "I26 {phase} marker kind; actual reply markers {:?}; maintained row {row:?}",
                reply.markers
            );
            assert_eq!(
                row.marker.nonlinear, expected.nonlinear,
                "I26 {phase} marker nonlinear"
            );
            assert_eq!(row.marker.status, Some("done"), "I26 {phase} marker status");
            assert_eq!(
                (row.marker.actor.as_deref(), row.marker.outcome.as_deref()),
                (None, None),
                "I26 {phase} ordinary SET marker metadata"
            );
            let cause = if phase == "forked" {
                Cause::Fork
            } else {
                Cause::Ops
            };
            assert_eq!(row.marker.cause, cause, "I26 {phase} marker cause");
            assert!(
                row.holders.windows(2).all(|pair| pair[0] < pair[1]),
                "I26 {phase} raw bytewise cache holder order"
            );
            assert!(
                row.active_on.windows(2).all(|pair| pair[0] < pair[1]),
                "I26 {phase} raw bytewise cache active_on order"
            );
            let raw_ids: BTreeSet<_> = row
                .holders
                .iter()
                .map(|name| native_ref(runtime, name).id)
                .collect();
            assert_eq!(
                row.marker.holders, raw_ids,
                "I26 {phase} raw runtime holder IDs"
            );
            assert_eq!(
                sorted_roles(&row.holders, phase),
                expected.holders,
                "I26 {phase} maintained holder set"
            );
            assert_eq!(
                row.marker.active(),
                !row.holders.is_empty(),
                "I26 {phase} maintained marker activity"
            );
            assert_eq!(
                sorted_roles(&row.active_on, phase),
                expected.active_on,
                "I26 {phase} cache active_on; actual native DAG exclusions {:?}",
                runtime.exclusions
            );
            row
        }
    }

    fn ancestry(s: &S, runtime: &RuntimeSnap, branch: &str, tip: u64, ancestors: &[u64]) {
        let reference = native_ref(runtime, branch);
        assert_eq!(reference.tip, Some(tip), "I26 {branch} runtime tip");
        assert_eq!(
            s.st.dag.live(branch),
            Some(reference),
            "I26 {branch} stored ref"
        );
        assert_eq!(
            s.st.dag.ancestors(reference.tip),
            ancestors.iter().copied().collect::<BTreeSet<_>>(),
            "I26 {branch} actual DAG ancestry"
        );
    }

    fn active_on_agrees(s: &S, runtime: &RuntimeSnap, row: &crate::api::MarkerSnap) {
        for reference in &runtime.refs {
            let native = runtime
                .exclusions
                .iter()
                .any(|(branch, task, _)| branch == &reference.name && *task == row.marker.key.0);
            let (flags, _) = readiness(s, row.marker.key.0, &Caller::Bob.ctx(&reference.name));
            assert_eq!(
                row.active_on.contains(&reference.name),
                native,
                "I26 {} cache versus DAG",
                reference.name
            );
            assert_eq!(
                flags.settled_elsewhere, native,
                "I26 {} native settled_elsewhere versus DAG",
                reference.name
            );
        }
    }

    fn reopen(s: &mut S, origin: &Origin, branch: &str, key: &str) -> Reply {
        let reply = i8_fixture_write(s, tx(vec![i8_reopen(origin.task.0)]), branch, key);
        let after = i8_snapshot(s, branch);
        let commit = &s.st.dag.commits[&reply.commit.unwrap()];
        assert_eq!(commit.parents, [origin.commit]);
        let actual = i8_snap_node(&after, origin.task.0);
        assert_eq!(i8_pair(actual), ("reopened", "none"));
        assert_eq!(i8_counter_at(actual), 1);
        reply
    }

    struct CoreSeed {
        main: Snapshot,
        reference: Ref,
        target: Nid,
        dependent: Nid,
        control_task: Nid,
    }

    impl CoreSeed {
        fn verify(&self, s: &S, runtime: &RuntimeSnap, suppressed: bool, phase: &str) {
            let actual = i8_snapshot(s, MAIN);
            assert_eq!(actual, self.main, "I26 {phase} full main Snapshot");
            assert_eq!(
                native_ref(runtime, MAIN),
                &self.reference,
                "I26 {phase} unchanged main ref"
            );
            no_task_lease(runtime);
            let actor = Caller::Bob.ctx(MAIN);
            fixed_ready(
                s,
                self.target,
                &actor,
                [true, suppressed, !suppressed, false],
                phase,
            );
            fixed_ready(
                s,
                self.dependent,
                &actor,
                [false, false, false, false],
                phase,
            );
            fixed_ready(
                s,
                self.control_task,
                &actor,
                [true, false, true, false],
                phase,
            );
            blockers(
                s,
                &actor,
                self.dependent,
                Some((self.target, suppressed)),
                phase,
            );
            blocking(s, &actor, self.target, !suppressed, phase);
        }
    }

    fn core(expected: &CoreExpected<'_>) {
        let actor = Caller::Bob.ctx(MAIN);
        let mut s = S::base();
        i8_fixture_write(
            &mut s,
            tx(vec![
                task("t", "Target"),
                task("p", "Dependent"),
                task("c", "Independent control"),
                Stmt::Link {
                    src: Target::Var("t".into()),
                    kind: "blocks".into(),
                    dst: Target::Var("p".into()),
                    pinned: None,
                },
            ]),
            MAIN,
            "i26-core-seed",
        );
        let main = i8_snapshot(&s, MAIN);
        let target = i8_fixture_id(&main, "Target");
        let dependent = i8_fixture_id(&main, "Dependent");
        let control_task = i8_fixture_id(&main, "Independent control");
        let seed_seq = main.commit.unwrap();
        plain(&main, target, false, 0);
        plain(&main, dependent, false, 1);
        plain(&main, control_task, false, 0);
        let t = i8_snap_node(&main, target.0);
        assert!(t.derived.as_ref().unwrap().is_blocker);
        assert_eq!(t.node.out.len(), 1);
        let stored = &t.node.out[&edge("blocks", dependent)];
        assert_eq!(
            (stored.flagged, stored.pinned, &stored.anchor),
            (false, None, &None)
        );
        assert!(i8_snap_node(&main, dependent.0).node.out.is_empty());
        assert!(i8_snap_node(&main, control_task.0).node.out.is_empty());
        assert_eq!(main.nodes.len(), 3);

        let runtime = boot_lease_runtime(&mut s);
        let seed = CoreSeed {
            main,
            reference: native_ref(&runtime, MAIN).clone(),
            target,
            dependent,
            control_task,
        };
        seed.verify(&s, &runtime, false, "before-hold");
        expected_ready(&s, target, &actor, expected.seed_ready, "before-hold,M");
        blocking(&s, &actor, target, expected.seed_blocking, "before-hold,M");
        no_exclusion(&runtime);
        exclusion(
            &runtime,
            target,
            MAIN,
            &expected.seed_exclusion,
            "before-hold,M",
        );
        assert_eq!(
            runtime
                .markers
                .iter()
                .filter(|row| row.marker.key.0 == target)
                .count() as u64,
            expected.seed_inventory,
            "I26 before-hold target marker inventory"
        );
        claim_copy(&s, target, &actor);

        let a = fork(&mut s, ORIGIN, MAIN, "i26-core-fork-origin");
        assert_eq!(a.fork, Some(seed_seq));
        assert_eq!(i8_snapshot(&s, ORIGIN).nodes, seed.main.nodes);
        let close = i8_fixture_write(
            &mut s,
            tx(vec![i8_close(target.0)]),
            ORIGIN,
            "i26-core-close",
        );
        let origin = Origin::from_close(&s, target, &a, &close, expected.origin_seq);
        origin.event(&close, expected.origin_event, "origin");
        let closed_a = i8_snapshot(&s, ORIGIN);
        let runtime = boot_lease_runtime(&mut s);
        seed.verify(&s, &runtime, true, "origin");
        ancestry(&s, &runtime, MAIN, seed_seq, &[seed_seq]);
        ancestry(
            &s,
            &runtime,
            ORIGIN,
            origin.commit,
            &[seed_seq, origin.commit],
        );
        definition(&runtime, target, &[ORIGIN], "origin");
        exclusion(
            &runtime,
            target,
            MAIN,
            &expected.origin_exclusion,
            "origin,M",
        );
        assert_eq!(
            vector(&runtime, MAIN),
            expected.origin_vectors[0],
            "I26 origin,M vector"
        );
        assert_eq!(
            vector(&runtime, ORIGIN),
            expected.origin_vectors[1],
            "I26 origin,A vector"
        );
        assert!(
            !runtime.absorbed[&seed.reference.id].contains_key(&a.id),
            "I26 main has no origin entry"
        );
        expected_ready(&s, target, &actor, expected.origin_ready, "origin,M");
        let marker = origin.marker(&runtime, &expected.origin, "origin", &close);
        active_on_agrees(&s, &runtime, marker);
        let first = refused(
            &mut s,
            claim_one(target.0, Some("1m")),
            &actor,
            &format!("{target} is done on {}", origin.branch.name),
        );
        fixture_claim(&first, &expected.origin_claim, target, &runtime, "origin");

        let b = fork(&mut s, HOLDER, ORIGIN, "i26-core-fork-holder");
        let closed_b = i8_snapshot(&s, HOLDER);
        assert_eq!(closed_b.nodes, closed_a.nodes);
        assert_eq!(closed_b.commit, closed_a.commit);
        assert_eq!(i8_snapshot(&s, ORIGIN), closed_a);
        let runtime = boot_lease_runtime(&mut s);
        seed.verify(&s, &runtime, true, "forked");
        ancestry(
            &s,
            &runtime,
            ORIGIN,
            origin.commit,
            &[seed_seq, origin.commit],
        );
        ancestry(
            &s,
            &runtime,
            HOLDER,
            origin.commit,
            &[seed_seq, origin.commit],
        );
        assert_eq!(
            vector(&runtime, HOLDER),
            vector(&runtime, ORIGIN),
            "I26 fork inherits origin vector"
        );
        definition(&runtime, target, &[ORIGIN, HOLDER], "forked");
        let marker = origin.marker(&runtime, &expected.forked, "forked", &close);
        assert_eq!(
            marker.holders,
            [HOLDER, ORIGIN],
            "I26 forked raw cache holder order"
        );
        active_on_agrees(&s, &runtime, marker);

        let first_reopen = reopen(&mut s, &origin, ORIGIN, "i26-core-reopen-origin");
        let a_reopened = first_reopen.commit.unwrap();
        let open_a = i8_snapshot(&s, ORIGIN);
        assert_eq!(
            i8_snapshot(&s, HOLDER),
            closed_b,
            "I26 surviving Work branch stays closed"
        );
        let runtime = boot_lease_runtime(&mut s);
        seed.verify(&s, &runtime, true, "retained");
        ancestry(&s, &runtime, MAIN, seed_seq, &[seed_seq]);
        ancestry(
            &s,
            &runtime,
            ORIGIN,
            a_reopened,
            &[seed_seq, origin.commit, a_reopened],
        );
        ancestry(
            &s,
            &runtime,
            HOLDER,
            origin.commit,
            &[seed_seq, origin.commit],
        );
        definition(&runtime, target, &[HOLDER], "retained");
        for (i, branch) in [MAIN, ORIGIN].into_iter().enumerate() {
            exclusion(
                &runtime,
                target,
                branch,
                &expected.retained_exclusions[i],
                "retained",
            );
            expected_ready(
                &s,
                target,
                &Caller::Bob.ctx(branch),
                expected.retained_ready[i],
                if branch == MAIN {
                    "retained,M"
                } else {
                    "retained,A"
                },
            );
        }
        fixed_ready(
            &s,
            target,
            &Caller::Bob.ctx(ORIGIN),
            [true, false, true, false],
            "retained reopened origin",
        );
        blocking(&s, &actor, target, expected.retained_blocking, "retained,M");
        for (branch, wanted) in [MAIN, ORIGIN, HOLDER]
            .into_iter()
            .zip(&expected.retained_vectors)
        {
            assert_eq!(
                vector(&runtime, branch),
                *wanted,
                "I26 retained {branch} vector"
            );
        }
        assert!(!runtime.absorbed[&seed.reference.id].contains_key(&a.id));
        assert_eq!(runtime.absorbed[&a.id][&a.id], origin.ref_seq + 1);
        assert_eq!(runtime.absorbed[&b.id][&a.id], origin.ref_seq);
        // Keep the independent DAG and READY observations above both maintained-cache checks.
        let marker = origin.marker(&runtime, &expected.retained, "retained", &first_reopen);
        active_on_agrees(&s, &runtime, marker);
        let clears = first_reopen
            .markers
            .iter()
            .filter(|m| {
                (m.kind, m.id, m.ref_.as_str(), m.commit)
                    == (
                        MKind::Cleared,
                        target,
                        origin.branch.name.as_str(),
                        origin.commit,
                    )
            })
            .count();
        assert_eq!(
            clears as u64, expected.surviving_clears,
            "I26 surviving clear-count"
        );
        assert!(
            first_reopen.markers.is_empty(),
            "I26 retained public marker inventory"
        );
        let second = refused(
            &mut s,
            claim_one(target.0, Some("1m")),
            &actor,
            &format!("{target} is done on {}", b.name),
        );
        fixture_claim(
            &second,
            &expected.retained_claim,
            target,
            &runtime,
            "retained",
        );

        let last_reopen = reopen(&mut s, &origin, HOLDER, "i26-core-reopen-holder");
        let b_reopened = last_reopen.commit.unwrap();
        origin.event(&last_reopen, expected.cleared_event, "cleared");
        assert_eq!(i8_snapshot(&s, ORIGIN), open_a);
        let runtime = boot_lease_runtime(&mut s);
        seed.verify(&s, &runtime, false, "cleared");
        ancestry(&s, &runtime, MAIN, seed_seq, &[seed_seq]);
        ancestry(
            &s,
            &runtime,
            ORIGIN,
            a_reopened,
            &[seed_seq, origin.commit, a_reopened],
        );
        ancestry(
            &s,
            &runtime,
            HOLDER,
            b_reopened,
            &[seed_seq, origin.commit, b_reopened],
        );
        definition(&runtime, target, &[], "cleared");
        exclusion(
            &runtime,
            target,
            MAIN,
            &expected.cleared_exclusion,
            "cleared,M",
        );
        assert_eq!(
            vector(&runtime, HOLDER),
            expected.cleared_vector,
            "I26 cleared,B vector"
        );
        assert_eq!(
            vector(&runtime, MAIN),
            expected.retained_vectors[0],
            "I26 cleared main vector unchanged"
        );
        assert_eq!(
            vector(&runtime, ORIGIN),
            expected.retained_vectors[1],
            "I26 cleared origin vector unchanged"
        );
        assert!(!runtime.absorbed[&seed.reference.id].contains_key(&a.id));
        assert_eq!(runtime.absorbed[&b.id][&a.id], origin.ref_seq);
        assert_eq!(
            runtime.absorbed[&b.id][&b.id],
            s.st.dag.commits[&b_reopened].ref_seq
        );
        let marker = origin.marker(&runtime, &expected.cleared, "cleared", &last_reopen);
        active_on_agrees(&s, &runtime, marker);
        expected_ready(&s, target, &actor, expected.cleared_ready, "cleared,M");
        blocking(&s, &actor, target, expected.cleared_blocking, "cleared,M");
        let grant = claim_copy(&s, target, &actor);
        assert_eq!(
            (
                grant.lease.task,
                Caller::parse(&grant.lease.holder, "cleared grant"),
                RefRole::of(&grant.lease.branch)
            ),
            (Some(target), expected.grant.holder, expected.grant.branch),
            "I26 cleared native grant"
        );
        assert_eq!(
            s.st.runtime(),
            *runtime,
            "I26 matched Claim leaves core Runtime unchanged"
        );
        assert_eq!(i8_snapshot(&s, MAIN), seed.main);
    }

    fn aged(expected: &AgeExpected) {
        let actor = Caller::Bob.ctx(MAIN);
        let mut s = S::base();
        i8_fixture_write(
            &mut s,
            tx(vec![task("t", "Aged marker task")]),
            MAIN,
            "i26-age-seed",
        );
        let main = i8_snapshot(&s, MAIN);
        let target = i8_fixture_id(&main, "Aged marker task");
        plain(&main, target, false, 0);
        fixed_ready(&s, target, &actor, [true, false, true, false], "age seed");
        no_task_lease(&s.st.runtime());
        no_exclusion(&s.st.runtime());

        let a = fork(&mut s, AGED, MAIN, "i26-age-fork");
        let close = i8_fixture_write(&mut s, tx(vec![i8_close(target.0)]), AGED, "i26-age-close");
        let origin = Origin::from_close(&s, target, &a, &close, expected.origin_seq);
        origin.event(&close, MKind::Settled, "age-before");
        let before = boot_lease_runtime(&mut s);
        let work = i8_snapshot(&s, AGED);
        let seq = main.commit.unwrap();
        ancestry(&s, &before, MAIN, seq, &[seq]);
        ancestry(&s, &before, AGED, origin.commit, &[seq, origin.commit]);
        definition(&before, target, &[AGED], "age-before");
        exclusion(
            &before,
            target,
            MAIN,
            &expected.before_exclusion,
            "age-before,M",
        );
        let marker = origin.marker(&before, &expected.before, "age-before", &close);
        active_on_agrees(&s, &before, marker);
        assert_eq!(
            vector(&before, MAIN),
            expected.before_vectors[0],
            "I26 age-before,M vector"
        );
        assert_eq!(
            vector(&before, AGED),
            expected.before_vectors[1],
            "I26 age-before,D vector"
        );
        assert!(!before.absorbed[&native_ref(&before, MAIN).id].contains_key(&a.id));
        assert_eq!(before.absorbed[&a.id][&a.id], origin.ref_seq);
        no_task_lease(&before);
        fixed_ready(
            &s,
            target,
            &actor,
            [true, true, false, false],
            "age before clock",
        );
        assert_eq!(i8_snapshot(&s, MAIN), main);

        let feed = s.st.feed.rows.clone();
        advance(&mut s, expected.advance, "marker");
        let after = boot_lease_runtime(&mut s);
        definition(&after, target, &[AGED], "aged");
        exclusion(&after, target, MAIN, &expected.after_exclusion, "aged,M");
        let marker = origin.marker(&after, &expected.after, "aged", &close);
        active_on_agrees(&s, &after, marker);
        assert_eq!(
            vector(&after, MAIN),
            expected.after_vectors[0],
            "I26 aged,M vector"
        );
        assert_eq!(
            vector(&after, AGED),
            expected.after_vectors[1],
            "I26 aged,D vector"
        );
        assert_eq!(
            after, before,
            "I26 marker, vectors, exclusions and refs persist across age"
        );
        assert_eq!(i8_snapshot(&s, MAIN), main);
        assert_eq!(i8_snapshot(&s, AGED), work);
        assert_eq!(s.st.feed.rows, feed);
        no_task_lease(&after);
        fixed_ready(&s, target, &actor, [true, true, false, false], "aged");
    }

    pub(super) fn replay() {
        let input = input();
        let (contrast, lease, markers, age) = decode(&input);
        controls(contrast);
        finite(&lease);
        core(&markers);
        aged(&age);
    }
}
