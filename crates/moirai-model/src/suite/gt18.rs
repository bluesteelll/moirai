//! GT18's I26′ oracle on the model ([60 §3.13]; [RULES/state-definition] §6, `door-coverage`; [F13 §4.2] MC-7):
//! random histories over five refs of three kinds, through completions, status writes, reopens, deletes, forks, branch
//! deletions and backward ref moves (`undo`, `op restore`), comparing after every command the marker cache and the
//! maintained absorbed vectors with their definitions ([PLAN §6.2] R12). The result `markers` of a command are the
//! listed entries of its group ([API §10.8]).
//!
//! The PR tier checks at least 10,000 complete histories (WP-94). The `nightly` and `exit` tiers each run 2,048
//! histories. All tiers use separate fixed seeds ([PLAN §2.1]).
//!
//! Each history runs twice. Without a fold, every command's listed markers must be exactly the entries the
//! definition's holder sets imply (a `settled` or `deleted` entry when a hold origin gains its first live holder, a
//! `cleared` entry when it loses its last; ME-001 to ME-007). With the checkpoint fold of ME-012 run after every
//! command, the `Marker` records (their entries in order), every row's contents and the change feed equal those
//! without it (ME-012, ME-013; open point 17 decided (a), spec sync 2b S2B-M-19; [LQ/std §2.15] "Ties").

use super::*;
use crate::api::MarkerOut;
use crate::coord::{Oracle, closed, view_kind};
use crate::dag::{MoveReason, RefKind};
use crate::markers::{Cause, Group, MKind, agrees_with_definition};
use proptest::prelude::*;
use proptest::test_runner::{RngAlgorithm, TestRng, TestRunner};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

const REFS: [&str; 5] = ["main", "lane/a", "lane/b", "lane/c", "plan/p"];
const PLAN: usize = 4;
const STATUSES: [&str; 4] = ["done", "cancelled", "open", "in_progress"];
const TASKS: u32 = 4;

/// The orchestrator without a default key, so a repeated operation runs again instead of replaying ([API §7.1]).
fn admin() -> Ctx {
    Ctx {
        no_dedupe: true,
        ..orch()
    }
}

/// [`admin`] on a branch.
fn admin_on(r: &str) -> Ctx {
    Ctx {
        no_dedupe: true,
        ..orch_on(r)
    }
}

#[derive(Clone, Debug)]
enum G {
    Complete(u32, usize),
    Status(u32, usize, usize),
    Reopen(u32, usize),
    Rm(u32, usize),
    /// An ordinary field write (`priority`), which changes no hold (ME-010) but moves the ref on (ME-011).
    Set(u32, usize, i64),
    Fork(usize, usize),
    Drop(usize),
    Undo(usize),
    Restore(usize, usize),
}

fn g() -> impl Strategy<Value = G> {
    let n = 1..=TASKS;
    let r = 0..REFS.len();
    prop_oneof![
        3 => (n.clone(), r.clone()).prop_map(|(n, r)| G::Complete(n, r)),
        2 => (n.clone(), r.clone(), 0..STATUSES.len()).prop_map(|(n, r, s)| G::Status(n, r, s)),
        2 => (n.clone(), r.clone()).prop_map(|(n, r)| G::Reopen(n, r)),
        1 => (n.clone(), r.clone()).prop_map(|(n, r)| G::Rm(n, r)),
        2 => (n.clone(), r.clone(), 0..4i64).prop_map(|(n, r, p)| G::Set(n, r, p)),
        2 => (1..REFS.len(), r.clone()).prop_map(|(a, b)| G::Fork(a, b)),
        1 => (1..REFS.len()).prop_map(G::Drop),
        1 => r.clone().prop_map(G::Undo),
        1 => (r, 1..4usize).prop_map(|(r, k)| G::Restore(r, k)),
        // `plan/p` diverges only by existence and ordinary writes (status is masked there, I33′): weight its deletes,
        // undos and forks so a lane holds a `plan/p` origin that the plan ref then leaves (ME-011 on any ref kind).
        2 => n.clone().prop_map(|n| G::Rm(n, PLAN)),
        2 => (n, 0..4i64).prop_map(|(n, p)| G::Set(n, PLAN, p)),
        2 => Just(G::Undo(PLAN)),
        2 => (1..PLAN).prop_map(|a| G::Fork(a, PLAN)),
    ]
}

/// The holder sets by definition: every closed hold (`#N`, origin) of a live work ref, with its hold value and the
/// refs that hold it ([RULES/state-definition] MF-006).
fn def_holders(s: &S) -> BTreeMap<(Nid, u64), (&'static str, BTreeSet<String>)> {
    let mut o = Oracle::new(&s.st.dag, &s.st.alloc);
    let mut out: BTreeMap<(Nid, u64), (&'static str, BTreeSet<String>)> = BTreeMap::new();
    for x in s.st.dag.live_refs().filter(|x| view_kind(x.kind).0) {
        let Some(t) = x.tip else { continue };
        for n in (1..=TASKS).map(Nid) {
            let h = o.hold_at(t, n);
            if closed(h) {
                let origin = o.origin(t, n);
                out.entry((n, origin))
                    .or_insert((h, BTreeSet::new()))
                    .1
                    .insert(x.name.clone());
            }
        }
    }
    out
}

/// The listed entries the definition implies between two holder-set snapshots: `settled` or `deleted` for an origin
/// that gains its first holder (ME-001, ME-003, ME-006, ME-007), `cleared` for one that loses its last (ME-004 to
/// ME-006), as (kind, `#N`, origin commit), sorted.
fn implied(
    before: &BTreeMap<(Nid, u64), (&'static str, BTreeSet<String>)>,
    after: &BTreeMap<(Nid, u64), (&'static str, BTreeSet<String>)>,
) -> Vec<(MKind, Nid, u64)> {
    let mut v = Vec::new();
    for (k, (h, _)) in after {
        if !before.contains_key(k) {
            let kind = if *h == "deleted" {
                MKind::Deleted
            } else {
                MKind::Settled
            };
            v.push((kind, k.0, k.1));
        }
    }
    for k in before.keys() {
        if !after.contains_key(k) {
            v.push((MKind::Cleared, k.0, k.1));
        }
    }
    v.sort();
    v
}

fn listed(m: &[MarkerOut]) -> Vec<(MKind, Nid, u64)> {
    let mut v: Vec<_> = m.iter().map(|x| (x.kind, x.id, x.commit)).collect();
    v.sort();
    v
}

/// A store with tasks #1 to #4 on `main` and every lane forked from it.
fn start() -> S {
    let mut s = S::base();
    s.ok(
        tx((1..=TASKS)
            .map(|i| task(&format!("t{i}"), &format!("task {i}")))
            .collect()),
        admin(),
    );
    for r in &REFS[1..] {
        fork(&mut s, r, "main");
    }
    s
}

/// `branch -D` of a ref.
fn drop_ref(s: &mut S, name: &str) -> Reply {
    s.ok(
        Cmd::BranchDelete {
            name: name.into(),
            force: true,
        },
        admin(),
    )
}

/// Creates `name` from `from` (a `plan/*` name makes a plan ref).
fn create(s: &mut S, name: &str, from: &str) -> Reply {
    s.run(
        Cmd::BranchCreate {
            name: name.into(),
            from: Some(from.into()),
            kind: name.starts_with("plan/").then_some(RefKind::Plan),
        },
        admin(),
    )
}

/// Creates `name` from `from`, deleting a live ref of that name first; the reply of the create.
fn fork(s: &mut S, name: &str, from: &str) -> Reply {
    if s.st.dag.live(name).is_some() {
        drop_ref(s, name);
    }
    create(s, name, from)
}

fn claim_cmd(n: u32) -> Cmd {
    Cmd::Claim {
        ids: vec![Target::Id(Nid(n))],
        next: false,
        scope: None,
        role: None,
        agent: None,
        ttl: None,
        start: false,
        run: None,
        session: false,
    }
}

fn complete_cmd(n: u32) -> Cmd {
    Cmd::Complete {
        id: Target::Id(Nid(n)),
        outcome: "done".into(),
        summary: "s".into(),
        evidence: vec![],
        move_lease: None,
    }
}

fn lease_ctx(lease: String) -> Ctx {
    Ctx {
        lease: Some(lease),
        no_dedupe: true,
        ..Default::default()
    }
}

/// The lease a claim's reply names; `None` when the claim was refused.
fn lease_of(c: &Reply) -> Option<String> {
    Some(
        c.yields
            .first()?
            .rows
            .first()?
            .iter()
            .find(|(k, _)| k == "lease")?
            .1
            .clone(),
    )
}

/// Claims `#n` on `r` and completes it; `None` when the claim is refused (not ready there).
fn complete(s: &mut S, n: u32, r: &str) -> Option<Reply> {
    let c = s.run(claim_cmd(n), admin_on(r));
    let lease = lease_of(&c)?;
    Some(s.run(complete_cmd(n), lease_ctx(lease)))
}

/// Runs one command of a history and compares its listed markers with the definition (without a fold), then folds
/// (with one) and compares the cache's answers and vectors with the definition.
fn checked(
    s: &mut S,
    fold: bool,
    what: &str,
    f: impl FnOnce(&mut S) -> Vec<MarkerOut>,
) -> Result<(), TestCaseError> {
    let before = (!fold).then(|| def_holders(s));
    let got = f(s);
    if let Some(before) = before {
        let want = implied(&before, &def_holders(s));
        if listed(&got) != want {
            return Err(TestCaseError::fail(format!(
                "{what}: listed {:?}, the definition implies {want:?}",
                listed(&got)
            )));
        }
    }
    if fold {
        s.st.markers.fold_inert(&s.st.dag);
    }
    agrees_with_definition(&s.st.dag, &s.st.alloc, (1..=TASKS).map(Nid), &s.st.markers)
        .map_err(|e| TestCaseError::fail(format!("after {what}: {e}")))
}

fn history(ops: Vec<G>, fold: bool) -> Result<S, TestCaseError> {
    let mut s = start();
    for o in ops {
        let live = |s: &S, i: usize| s.st.dag.live(REFS[i]).is_some();
        let what = format!("{o:?}");
        match o {
            G::Complete(n, r) if live(&s, r) => {
                let claim = claim_cmd(n);
                let mut lease = None;
                checked(&mut s, fold, &what, |s| {
                    let c = s.run(claim, admin_on(REFS[r]));
                    lease = lease_of(&c);
                    c.markers
                })?;
                if let Some(l) = lease {
                    checked(&mut s, fold, &what, |s| {
                        s.run(complete_cmd(n), lease_ctx(l)).markers
                    })?;
                }
            }
            G::Status(n, r, st) if live(&s, r) => {
                checked(&mut s, fold, &what, |s| {
                    s.run(
                        tx(vec![set(n, &[("status", t(STATUSES[st]))])]),
                        admin_on(REFS[r]),
                    )
                    .markers
                })?;
            }
            G::Reopen(n, r) if live(&s, r) => {
                checked(&mut s, fold, &what, |s| {
                    s.run(
                        tx(vec![Stmt::Reopen {
                            target: Target::Id(Nid(n)),
                            reason: "again".into(),
                        }]),
                        admin_on(REFS[r]),
                    )
                    .markers
                })?;
            }
            G::Rm(n, r) if live(&s, r) => {
                checked(&mut s, fold, &what, |s| {
                    s.run(
                        tx(vec![Stmt::Delete {
                            target: Target::Id(Nid(n)),
                            policy: None,
                            replaced_by: None,
                            release: true,
                            reason: Some("r".into()),
                        }]),
                        admin_on(REFS[r]),
                    )
                    .markers
                })?;
            }
            G::Set(n, r, p) if live(&s, r) => {
                checked(&mut s, fold, &what, |s| {
                    let r = s.run(
                        tx(vec![set(n, &[("priority", t(&format!("P{p}")))])]),
                        admin_on(REFS[r]),
                    );
                    assert!(
                        r.error.is_none()
                            || r.error.as_ref().is_some_and(|e| e.code == "not_found"),
                        "a priority write is refused only for a deleted task: {:?}",
                        r.error
                    );
                    r.markers
                })?;
            }
            G::Fork(a, b) if a != b && live(&s, b) => {
                if live(&s, a) {
                    checked(&mut s, fold, &what, |s| drop_ref(s, REFS[a]).markers)?;
                }
                checked(&mut s, fold, &what, |s| create(s, REFS[a], REFS[b]).markers)?;
            }
            G::Drop(a) if live(&s, a) => {
                checked(&mut s, fold, &what, |s| drop_ref(s, REFS[a]).markers)?;
            }
            G::Undo(r) if live(&s, r) => {
                let tip = s.st.dag.live(REFS[r]).and_then(|x| x.tip);
                if let Some(p) = tip.and_then(|t| s.st.dag.commits[&t].parents.first().copied()) {
                    checked(&mut s, fold, &what, |s| {
                        s.st.move_ref(REFS[r], Some(p), MoveReason::Undo, "orch")
                    })?;
                }
            }
            G::Restore(r, k) if live(&s, r) => {
                let olds: Vec<Option<u64>> =
                    s.st.dag
                        .live(REFS[r])
                        .map(|x| x.moves.iter().rev().map(|m| m.old).collect())
                        .unwrap_or_default();
                if let Some(Some(target)) = olds.get(k - 1).copied() {
                    checked(&mut s, fold, &what, |s| {
                        s.st.move_ref(REFS[r], Some(target), MoveReason::OpRestore, "orch")
                    })?;
                }
            }
            _ => continue,
        }
    }
    Ok(s)
}

/// The marker rows of both sections by identity: ME-012's move changes only where a row lies.
fn all_rows(s: &S) -> BTreeMap<crate::markers::MKey, crate::markers::Marker> {
    s.st.markers.rows().map(|m| (m.key, m.clone())).collect()
}

/// Runs a history without and with the checkpoint fold between commands and requires the same `Marker` records,
/// their entries in the same order, the same rows and the same change feed: the fold changes only a row's storage
/// layer and reaches no record ([RULES/state-definition] ME-012, ME-013, open point 17 decided (a)), and the feed
/// lists a record's entries in its order ([LQ/std §2.15] "Ties"), which no class-I choice may change ([API §2.5]
/// DT-2).
fn same_with_fold(ops: Vec<G>) -> Result<(), TestCaseError> {
    let plain = history(ops.clone(), false)?;
    let folded = history(ops, true)?;
    prop_assert_eq!(
        plain.st.markers.records(),
        folded.st.markers.records(),
        "the records differ with the fold"
    );
    prop_assert_eq!(
        all_rows(&plain),
        all_rows(&folded),
        "the rows differ with the fold"
    );
    prop_assert_eq!(
        &plain.st.feed.rows,
        &folded.st.feed.rows,
        "the change feed differs with the fold"
    );
    Ok(())
}

/// Builds the deterministic runner for the selected tier ([PLAN §2.1]). The default PR tier verifies its history floor
/// after the run. Nothing is persisted: a minimised failure becomes a named unit test.
fn runner(seed_tag: u8, cases: u32) -> TestRunner {
    let mut seed = *b"moirai-model/gt18/proptest-seed1";
    seed[31] ^= seed_tag;
    TestRunner::new_with_rng(
        ProptestConfig {
            cases,
            max_shrink_iters: 4096,
            failure_persistence: None,
            ..ProptestConfig::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, &seed),
    )
}

/// GT18's oracle on the model, without and with the checkpoint fold between commands; with the fold after every
/// command the `Marker` records, every row's contents and the change feed equal those without it
/// ([RULES/state-definition] ME-012, ME-013, open point 17 decided (a)).
#[test]
fn the_marker_cache_equals_the_definition() {
    const PR_SEED_TAG: u8 = 1;
    const PR_HISTORY_FLOOR: u32 = 10_000;

    let (seed_tag, cases) = match std::env::var("MOIRAI_TEST_TIER").as_deref() {
        Ok("nightly") => (2, 2048),
        Ok("exit") => (3, 2048),
        _ => (PR_SEED_TAG, 10_000),
    };
    let completed = Cell::new(0u32);
    if let Err(e) = runner(seed_tag, cases).run(&proptest::collection::vec(g(), 1..24), |ops| {
        same_with_fold(ops)?;
        completed.set(completed.get() + 1);
        Ok(())
    }) {
        panic!("{e}");
    }
    if seed_tag == PR_SEED_TAG {
        let observed = completed.get();
        let minimum = PR_HISTORY_FLOOR;
        assert!(
            observed >= minimum,
            "GT18 I26′ PR histories checked: observed {observed}, minimum {minimum}"
        );
        println!("GT18 I26′ PR histories checked: observed {observed}, minimum {minimum}");
    }
}

/// ADV-C-9, the property's minimised failure: `plan/p` deletes `#2` and `#1` with lanes forked after each, moves on,
/// and `op restore` moves it back before both deletions; `branch -D lane/b` clears `#1`'s marker, which the fold then
/// moves to `MARKERS_OLD`, while `#2`'s stays in `MARKERS`. The next `rm #1` on `plan/p` flags both markers nonlinear
/// (ME-011) in one record, whose entries come in identity order, `#1` then `#2`, whichever section holds each row.
#[test]
fn a_commit_flags_nonlinear_markers_in_identity_order_whichever_section_holds_them() {
    let ops = vec![
        G::Rm(2, PLAN),
        G::Fork(3, PLAN),
        G::Rm(1, PLAN),
        G::Fork(2, PLAN),
        G::Set(3, PLAN, 0),
        G::Restore(PLAN, 3),
        G::Drop(2),
        G::Rm(1, PLAN),
    ];
    same_with_fold(ops.clone()).unwrap();
    let s = history(ops, true).unwrap();
    let tip =
        s.st.dag
            .live(REFS[PLAN])
            .and_then(|x| x.tip)
            .expect("a tip");
    let flagged: Vec<(u8, Nid)> =
        s.st.markers
            .group(Group::Commit(tip))
            .iter()
            .map(|e| (e.mkind, e.key.0))
            .collect();
    assert_eq!(flagged, [(5, Nid(1)), (5, Nid(2))]);
}

/// ME-005 with the fold, where the order is listed: `main` completes `#1` and reopens it after `lane/a` forks, every
/// other ref is forked again, so `#1`'s marker, held by `lane/a` alone, is absorbed everywhere and the fold moves it
/// to `MARKERS_OLD`; `lane/a` then completes `#2`. `branch -D lane/a` clears both markers in one record, `#1` then
/// `#2`, and the change feed lists them in that order with or without the fold ([LQ/std §2.15] "Ties").
#[test]
fn a_branch_deletion_clears_in_identity_order_whichever_section_holds_them() {
    let ops = vec![
        G::Complete(1, 0),
        G::Fork(1, 0),
        G::Reopen(1, 0),
        G::Fork(2, 0),
        G::Fork(3, 0),
        G::Fork(4, 0),
        G::Complete(2, 1),
        G::Drop(1),
    ];
    same_with_fold(ops.clone()).unwrap();
    let s = history(ops, true).unwrap();
    let cleared: Vec<Option<Nid>> =
        s.st.feed
            .rows
            .iter()
            .filter(|c| c.op == "cleared")
            .map(|c| c.node)
            .collect();
    assert_eq!(cleared, [Some(Nid(1)), Some(Nid(2))]);
}

/// The reviewer's case of ME-011 on a plan ref, as a fixed history: `rm #1` on `plan/p`, a lane forked from it, `undo`
/// on `plan/p`, then `rm #2` there. The lane holds a `deleted` origin on `plan/p` that `plan/p` no longer contains.
#[test]
fn a_plan_ref_that_diverges_flags_the_markers_it_originated() {
    let ops = vec![
        G::Rm(1, PLAN),
        G::Fork(2, PLAN),
        G::Undo(PLAN),
        G::Rm(2, PLAN),
        G::Fork(3, PLAN),
    ];
    for fold in [false, true] {
        history(ops.clone(), fold).unwrap();
    }
}

/// The reviewer's case of ME-013 with a fold: `cleared` rows move to `MARKERS_OLD`, and an `undo` that makes the
/// origin ref hold again re-emits the marker, so it excludes again ([RULES/state-definition] SX-003).
#[test]
fn a_folded_cleared_marker_is_re_emitted_when_held_again() {
    let ops = vec![G::Complete(1, 1), G::Reopen(1, 1), G::Undo(1)];
    history(ops, true).unwrap();
}

/// ME-013 for an absorbed row: `main` completes `#1` and every other ref is forked from it, so the fold moves the
/// active marker to `MARKERS_OLD`; `undo` on `main` then leaves the origin while the lanes still hold it, and a fork of
/// `plan/p` from before the completion lacks it too: each revives the row, so `#1` is excluded there.
#[test]
fn an_absorbed_marker_returns_when_a_ref_leaves_its_origin() {
    let mut ops = vec![G::Complete(1, 0)];
    ops.extend((1..REFS.len()).map(|a| G::Fork(a, 0)));
    ops.push(G::Undo(0));
    history(ops.clone(), true).unwrap();
    history(ops, false).unwrap();
    let mut s = start();
    let before = s.st.dag.live("main").unwrap().tip.unwrap();
    complete(&mut s, 1, "main").expect("ready on main");
    for r in &REFS[1..] {
        fork(&mut s, r, "main");
    }
    s.st.markers.fold_inert(&s.st.dag);
    assert_eq!(s.st.markers.old.len(), 1, "the absorbed marker is inert");
    // A fork from the commit before the completion: the new ref lacks the origin that the lanes hold.
    drop_ref(&mut s, "plan/p");
    let r = s.run(
        Cmd::BranchCreate {
            name: "plan/p".into(),
            from: Some(format!("s{before}")),
            kind: Some(RefKind::Plan),
        },
        admin(),
    );
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert!(s.st.markers.old.is_empty(), "ME-013 revives the row");
    let plan = s.st.dag.live("plan/p").unwrap().clone();
    assert!(s.st.markers.excluded(&s.st.dag, &plan, Nid(1)));
    agrees_with_definition(&s.st.dag, &s.st.alloc, (1..=TASKS).map(Nid), &s.st.markers).unwrap();
}

fn row(s: &S, n: u32) -> Vec<crate::api::MarkerSnap> {
    s.st.marker_rows()
        .into_iter()
        .filter(|m| m.marker.key.0 == Nid(n))
        .collect()
}

/// A completion writes the `settled` marker with the lease holder and the outcome (ME-001, MF-009); a fork joins its
/// holders (ME-007) without a listed entry; a reopen on the origin ref leaves them (ME-004) and the fork keeps the
/// marker active; `branch -D` of the last holder clears it (ME-005) with cause `branch-delete`.
#[test]
fn markers_follow_holds_through_the_doors() {
    let mut s = start();
    let r = complete(&mut s, 1, "lane/a").expect("ready on lane/a");
    assert_eq!(r.markers.len(), 1, "{:?}", r.markers);
    let m = &r.markers[0];
    assert_eq!(
        (m.kind, m.id, m.ref_.as_str(), m.cause, m.outcome.as_deref()),
        (MKind::Settled, Nid(1), "lane/a", Cause::Ops, Some("done"))
    );
    let origin = m.commit;
    let rows = row(&s, 1);
    assert_eq!(rows[0].marker.actor.as_deref(), Some("orch"));
    assert_eq!(rows[0].holders, ["lane/a"]);
    assert!(rows[0].active_on.contains(&"main".to_string()));
    assert!(!rows[0].active_on.contains(&"lane/a".to_string()));
    // A fork of lane/a joins the holder set: a holders entry, not listed.
    let f = fork(&mut s, "lane/b", "lane/a");
    assert!(f.markers.is_empty(), "{:?}", f.markers);
    assert_eq!(row(&s, 1)[0].holders, ["lane/a", "lane/b"]);
    // Reopen on lane/a: lane/a leaves; lane/b still holds, so no cleared entry and #1 stays excluded on main.
    let re = s.ok(
        tx(vec![Stmt::Reopen {
            target: Target::Id(Nid(1)),
            reason: "again".into(),
        }]),
        admin_on("lane/a"),
    );
    assert!(re.markers.is_empty(), "{:?}", re.markers);
    let main = s.st.dag.live("main").unwrap().clone();
    assert!(s.st.markers.excluded(&s.st.dag, &main, Nid(1)));
    // branch -D lane/b: the last holder leaves and the marker is cleared.
    let keyed = Ctx {
        key: Some("drop-b".into()),
        ..orch()
    };
    let d = s.ok(
        Cmd::BranchDelete {
            name: "lane/b".into(),
            force: true,
        },
        keyed.clone(),
    );
    assert_eq!(d.markers.len(), 1);
    assert_eq!(
        (d.markers[0].kind, d.markers[0].cause, d.markers[0].commit),
        (MKind::Cleared, Cause::BranchDelete, origin)
    );
    assert!(!s.st.markers.excluded(&s.st.dag, &main, Nid(1)));
    // A replay of the delete rebuilds its markers from its group ([API §7.5]).
    let again = s.run(
        Cmd::BranchDelete {
            name: "lane/b".into(),
            force: true,
        },
        keyed,
    );
    assert_eq!(again.outcome, Outcome::Replayed);
    assert_eq!(again.markers, d.markers);
}

/// The runtime snapshot's `exclusions` list pairs of a live ref and a task only ([API §15.7]): a note created and
/// deleted on a lane is held `deleted` there and absent on `main`, yet it is not a task, so no pair names it.
#[test]
fn runtime_exclusions_name_tasks_only() {
    let mut s = start();
    s.ok(
        tx(vec![node("n", "note", &[("title", t("scratch"))])]),
        admin_on("lane/a"),
    );
    let note = Nid(TASKS + 1);
    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(note),
            policy: None,
            replaced_by: None,
            release: false,
            reason: Some("r".into()),
        }]),
        admin_on("lane/a"),
    );
    complete(&mut s, 1, "lane/a").expect("ready on lane/a");
    let mut o = Oracle::new(&s.st.dag, &s.st.alloc);
    assert!(
        o.i26p_excluded("main", note),
        "the definition holds the note deleted elsewhere"
    );
    let ex = s.st.runtime().exclusions;
    assert!(ex.iter().all(|(_, n, _)| *n != note), "{ex:?}");
    assert!(
        ex.contains(&("main".into(), Nid(1), vec!["lane/a".into()])),
        "{ex:?}"
    );
}

/// ME-011: after `undo` moves lane/a off a marker's origin, the next commit on lane/a flags the marker nonlinear, and
/// the exact test (AB-002) keeps `main` excluded after it merges nothing ([RULES/state-definition] S12).
#[test]
fn a_diverged_ref_flags_its_markers_nonlinear() {
    let mut s = start();
    complete(&mut s, 1, "lane/a").expect("ready");
    fork(&mut s, "lane/b", "lane/a");
    let tip = s.st.dag.live("lane/a").unwrap().tip.unwrap();
    // The completion is the claim-free commit of `complete`; undo steps back over it.
    let parent = s.st.dag.commits[&tip].parents[0];
    let moved =
        s.st.move_ref("lane/a", Some(parent), MoveReason::Undo, "orch");
    assert!(
        moved.is_empty(),
        "lane/b still holds: holders only ({moved:?})"
    );
    s.ok(
        tx(vec![set(2, &[("priority", P::Int(1))])]),
        admin_on("lane/a"),
    );
    assert!(row(&s, 1)[0].marker.nonlinear, "ME-011");
    agrees_with_definition(&s.st.dag, &s.st.alloc, (1..=TASKS).map(Nid), &s.st.markers).unwrap();
}

/// ME-005 with three markers, the middle one in `MARKERS` and the outer two in `MARKERS_OLD`: `main` completes #1 and
/// #3, `lane/a` forks, `main` reopens both and every other ref forks again, so both markers, held by `lane/a` alone,
/// are absorbed everywhere and the fold moves them to `MARKERS_OLD`; `lane/a` then completes #2. `branch -D lane/a`
/// clears #1, #2 and #3 in identity order, with or without the fold ([LQ/std §2.15] "Ties"; ME-012).
#[test]
fn a_branch_deletion_clears_three_markers_in_identity_order_across_both_sections() {
    let ops = vec![
        G::Complete(1, 0),
        G::Complete(3, 0),
        G::Fork(1, 0),
        G::Reopen(1, 0),
        G::Reopen(3, 0),
        G::Fork(2, 0),
        G::Fork(3, 0),
        G::Fork(4, 0),
        G::Complete(2, 1),
        G::Drop(1),
    ];
    same_with_fold(ops.clone()).unwrap();
    let s = history(ops, true).unwrap();
    let cleared: Vec<Option<Nid>> =
        s.st.feed
            .rows
            .iter()
            .filter(|c| c.op == "cleared")
            .map(|c| c.node)
            .collect();
    assert_eq!(cleared, [Some(Nid(1)), Some(Nid(2)), Some(Nid(3))]);
}

/// The origin commit's `id16` of a marker identity ([F01 §6.6]): the first 16 bytes of its commit id.
fn id16(s: &S, k: &crate::markers::MKey) -> [u8; 16] {
    let mut a = [0u8; 16];
    a.copy_from_slice(&s.st.dag.commits[&k.2].id[..16]);
    a
}

/// u29 F-4, W3D-SF-4 ([F05 §9.5] "Entry order"; [F11 §7]): ME-011's `nonlinear` entries are written ascending by
/// identity, (`#N`, origin `ref_id`, origin commit's `id16` bytewise). `main` completes #1 (c1), reopens it, completes it
/// again (c3), is moved back before c1 by three `undo`s, and lands a priority write, which flags both main-landed markers
/// of #1 in one record: a tie on (`#N`, `ref_id`). Eight variants of the first two writes change the commit ids; in
/// each the two entries follow `id16`, and in at least one the commit seq orders them otherwise, so the test tells the
/// two orders apart (R-85 ruling 13).
#[test]
fn nonlinear_ties_on_one_ref_follow_the_origin_commits_id16() {
    let (mut seen, mut differ) = (0, 0);
    for v in 0..8i64 {
        let ops = vec![
            G::Set(2, 0, v % 4),
            G::Set(3, 0, v / 4),
            G::Complete(1, 0),
            G::Reopen(1, 0),
            G::Complete(1, 0),
            G::Undo(0),
            G::Undo(0),
            G::Undo(0),
            G::Set(4, 0, 1),
        ];
        let s = history(ops, false).unwrap();
        let tip = s.st.dag.live(REFS[0]).and_then(|x| x.tip).expect("a tip");
        let keys: Vec<crate::markers::MKey> =
            s.st.markers
                .group(Group::Commit(tip))
                .iter()
                .filter(|e| e.mkind == 5 && e.key.0 == Nid(1))
                .map(|e| e.key)
                .collect();
        assert_eq!(keys.len(), 2, "variant {v}: two nonlinear markers of #1");
        seen += 1;
        assert_eq!(keys[0].1, keys[1].1, "variant {v}: a tie on the ref");
        let mut by_id16 = keys.clone();
        by_id16.sort_by_key(|k| (k.0, k.1, id16(&s, k)));
        assert_eq!(keys, by_id16, "variant {v}: the entries follow id16");
        let mut by_seq = keys.clone();
        by_seq.sort();
        if by_seq != by_id16 {
            differ += 1;
        }
    }
    assert_eq!(seen, 8);
    assert!(differ > 0, "no variant where seq and id16 order differ");
}

/// R-87 item 7 ([F05 §9.5] "Entry order"; ME-004, ME-001): for a commit landing, a node's leaving entry comes before its
/// joining entry. `lane/a` completes #1 (origin c), `main` takes it by a merge (ME-002) and deletes #1 (commit d): d's
/// record holds main's leaving entry for (#1, `lane/a`, c) before the entry that writes (#1, `main`, d) (ME-001).
/// `main`'s `ref_id` is below `lane/a`'s, so identity order would put the second first; the two orders differ here.
#[test]
fn a_landing_writes_a_nodes_leaving_entry_before_its_joining_entry() {
    let mut s = start();
    complete(&mut s, 1, "lane/a").expect("a lease");
    s.ok(
        Cmd::Merge {
            src: "lane/a".into(),
            into: Some("main".into()),
            policy: None,
            strict: None,
            base: None,
            message: String::new(),
        },
        admin(),
    );
    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(1)),
            policy: None,
            replaced_by: None,
            release: true,
            reason: Some("r".into()),
        }]),
        admin(),
    );
    let main = s.st.dag.live("main").expect("main");
    let lane = s.st.dag.live("lane/a").expect("lane/a");
    let d = main.tip.expect("d");
    let c = lane.tip.expect("c");
    let keys: Vec<crate::markers::MKey> =
        s.st.markers
            .group(Group::Commit(d))
            .iter()
            .filter(|e| e.key.0 == Nid(1) && e.mkind != 5)
            .map(|e| e.key)
            .collect();
    let (leaving, joining) = ((Nid(1), lane.id, c), (Nid(1), main.id, d));
    let mut by_identity = vec![leaving, joining];
    by_identity.sort_by_key(|k| (k.0, k.1, id16(&s, k)));
    assert_eq!(by_identity, vec![joining, leaving], "the two orders differ");
    assert_eq!(keys, vec![leaving, joining], "ME-004 before ME-001");
}
