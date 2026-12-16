//! Random streams through the Store API ([60 §3.13] GT18's shape on the model): after every command every live head
//! satisfies I12 ([F13 §3.3]: I2, I4, I5′, I6, I7, I8, I11), a refusal writes nothing, the allocation stays a bijection
//! (I1, I35′), every commit's `affected` holds `D(c)` (I42′), the fold of every commit's net changeset equals its
//! candidate (checked as each commit is appended), and the marker cache equals I26′'s definition (MC-7).

use super::*;
use crate::api::AllocTable;
use crate::clock::EnvClock;
use crate::dag::{Ref, RefKind};
use crate::links::Landing;
use crate::state::{Creator, Tomb};
use crate::value::Uid;
use proptest::prelude::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
enum Op {
    Create(usize, Option<u32>),
    Status(u32, usize),
    Done(u32),
    Link(u32, usize, u32),
    Unlink(u32, usize, u32),
    Move(u32, Option<u32>),
    Reopen(u32),
    Delete(u32, usize, Option<u32>, bool),
    Claim(u32),
    Complete(u32, usize),
    Branch(usize),
    Switch(usize),
    DropBranch(usize),
    Clock(u64),
}

const KINDS: [&str; 5] = ["task", "note", "question", "decision", "verdict"];
const STATUSES: [&str; 8] = [
    "open",
    "in_progress",
    "done",
    "cancelled",
    "deferred",
    "answered",
    "accepted",
    "superseded",
];
const EDGES: [&str; 6] = [
    "blocks",
    "gates",
    "relates",
    "answers",
    "supersedes",
    "derived_from",
];
const LANES: [&str; 3] = ["main", "lane/a", "lane/b"];
const OUTCOMES: [&str; 3] = ["done", "failed", "abandoned"];

fn op() -> impl Strategy<Value = Op> {
    let id = 1u32..9;
    prop_oneof![
        3 => (0..KINDS.len(), proptest::option::of(id.clone())).prop_map(|(k, p)| Op::Create(k, p)),
        1 => (id.clone(), 0..STATUSES.len()).prop_map(|(n, s)| Op::Status(n, s)),
        1 => id.clone().prop_map(Op::Done),
        2 => (id.clone(), 0..EDGES.len(), id.clone()).prop_map(|(a, k, b)| Op::Link(a, k, b)),
        1 => (id.clone(), 0..EDGES.len(), id.clone()).prop_map(|(a, k, b)| Op::Unlink(a, k, b)),
        1 => (id.clone(), proptest::option::of(id.clone())).prop_map(|(n, p)| Op::Move(n, p)),
        1 => id.clone().prop_map(Op::Reopen),
        1 => (id.clone(), 0..3usize, proptest::option::of(id.clone()), any::<bool>()).prop_map(|(n, p, y, r)| Op::Delete(n, p, y, r)),
        1 => id.clone().prop_map(Op::Claim),
        1 => (id, 0..OUTCOMES.len()).prop_map(|(n, o)| Op::Complete(n, o)),
        1 => (1..3usize).prop_map(Op::Branch),
        1 => (0..3usize).prop_map(Op::Switch),
        1 => (1..3usize).prop_map(Op::DropBranch),
        1 => (0u64..120_000).prop_map(Op::Clock),
    ]
}

/// What a refusal must leave unchanged: counters, live leases, refs and idempotency entries.
type Print = (u64, u32, u64, usize, Vec<(u32, Option<u64>, bool)>, usize);

/// The fingerprint of a store.
fn fingerprint(s: &Store) -> Print {
    (
        s.commit_seq,
        s.next_id,
        s.fence,
        s.leases.values().filter(|l| l.ended.is_none()).count(),
        s.dag
            .refs
            .values()
            .map(|r| (r.id, r.tip, r.deleted))
            .collect(),
        s.idem.entries.len(),
    )
}

fn check(s: &Store) -> Result<(), TestCaseError> {
    for r in s.dag.live_refs() {
        let st = s.dag.state_at(r.tip, &s.alloc);
        if let Err(e) = crate::inv::i12_heads_valid(&st) {
            return Err(TestCaseError::fail(format!("I12 on {}: {e}", r.name)));
        }
    }
    prop_assert_eq!(
        s.alloc.rows.len(),
        s.alloc.uidx.len(),
        "I1: #N and uid are a bijection"
    );
    prop_assert_eq!(s.alloc.rows.len() as u32 + 1, s.next_id);
    // MC-7: the marker cache and the absorbed vectors equal their definitions.
    if let Err(e) = crate::markers::agrees_with_definition(
        &s.dag,
        &s.alloc,
        s.alloc.rows.keys().copied().collect::<Vec<_>>(),
        &s.markers,
    ) {
        return Err(TestCaseError::fail(e));
    }
    Ok(())
}

#[test]
fn i12_detects_an_invalid_non_selected_branch_head() {
    use crate::dag::{Commit, RefKind};
    use crate::state::{Aspect, KState, Key};

    let mut s = S::base();
    let create = s.ok(tx(vec![task("task", "main title")]), orch());
    assert_eq!(create.branch.as_deref(), Some("main"));
    for name in ["lane/a", "lane/b"] {
        s.ok(
            Cmd::BranchCreate {
                name: name.into(),
                from: Some("main".into()),
                kind: None,
            },
            orch(),
        );
        s.ok(tx(vec![set(1, &[("title", t(name))])]), orch_on(name));
    }
    let [main, lane_a, lane_b] = LANES.map(|name| {
        let branch = s.st.dag.live(name).unwrap();
        assert_eq!(branch.kind, RefKind::Work);
        branch.tip.unwrap()
    });
    assert!(main != lane_a && main != lane_b && lane_a != lane_b);
    check(&s.st).unwrap();

    // Insert the bad title edit without remembering a candidate so check must fold it from the DAG.
    let branch = s.st.dag.live("lane/b").unwrap();
    let lane_b_id = branch.id;
    let parent = s.st.dag.state_at(Some(lane_b), &s.st.alloc);
    let title = Key::Node(Nid(1), Aspect::Field("title".into()));
    let before = parent.kstate(&title);
    let bad_tip = s.st.commit_seq + 1;
    s.st.dag.insert(Commit::new(
        bad_tip,
        lane_b_id,
        branch.ref_seq_next,
        "ordinary",
        vec![lane_b],
        s.st.dag.commits[&lane_b].hlc + 1,
        [(title, (before, KState::ABSENT))].into(),
    ));
    s.st.dag.live_mut("lane/b").unwrap().tip = Some(bad_tip);
    // The title edit leaves marker facts alone; only the tip's absorbed vector changes.
    let vector = s.st.dag.absorbed(Some(bad_tip));
    let prior_vector = s.st.markers.absorbed.insert(lane_b_id, vector).unwrap();
    for (name, tip) in [("main", main), ("lane/a", lane_a)] {
        let branch = s.st.dag.live(name).unwrap();
        assert_eq!(branch.tip, Some(tip));
        let state = s.st.dag.state_at(branch.tip, &s.st.alloc);
        crate::inv::i12_heads_valid(&state).unwrap();
    }

    let invalid = check(&s.st);
    s.st.dag.live_mut("lane/b").unwrap().tip = Some(lane_b);
    s.st.markers.absorbed.insert(lane_b_id, prior_vector);
    check(&s.st).unwrap();
    let failure = invalid.expect_err("check accepted the invalid lane/b tip");
    let TestCaseError::Fail(reason) = failure else {
        panic!("expected a failure for lane/b");
    };
    assert_eq!(
        reason.message(),
        "I12 on lane/b: #1: the required field title is absent"
    );
}

/// The random streams: every case keeps the invariants and the op expectations; over all cases at least a quarter
/// of the writes land, so a model that refuses valid writes fails.
#[test]
fn random_streams_keep_the_invariants() {
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
        cases: 48,
        ..ProptestConfig::default()
    });
    let totals = std::cell::Cell::new((0usize, 0usize));
    let result = runner.run(&proptest::collection::vec(op(), 1..28), |ops| {
        stream(ops, &totals)
    });
    if let Err(e) = result {
        panic!("{e}");
    }
    let (ran, accepted) = totals.get();
    assert!(
        accepted * 4 >= ran,
        "only {accepted} of {ran} writes were accepted"
    );
}

fn stream(ops: Vec<Op>, totals: &std::cell::Cell<(usize, usize)>) -> Result<(), TestCaseError> {
    {
        let mut s = S::base();
        // Nodes #1 to #8 of mixed kinds, so the random ops meet allocated ids.
        let seed: Vec<Stmt> = [
            "task", "task", "task", "question", "decision", "verdict", "note", "task",
        ]
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let mut f = vec![("title", t(&format!("n{i}")))];
            if *k == "verdict" {
                f.push(("outcome", t("fail_fixable")));
            }
            node(&format!("s{i}"), k, &f)
        })
        .collect();
        s.ok(tx(seed), orch());
        let mut on = 0usize;
        let mut leases: std::collections::BTreeMap<u32, String> = std::collections::BTreeMap::new();
        let (mut ran, mut accepted) = (0usize, 0usize);
        for o in ops {
            let branch = LANES[on].to_string();
            let before = fingerprint(&s.st);
            // What the op must do, where it is decided without the model: a create without a parent by the
            // orchestrator is accepted; a `relates` edge joins any two distinct live nodes; a self-edge is E405.
            let tip_state =
                s.st.dag
                    .state_at(s.st.dag.live(&branch).and_then(|r| r.tip), &s.st.alloc);
            let live = |n: u32| tip_state.live(Nid(n)).is_some();
            let expect_ok = match o {
                Op::Create(_, None) => true,
                Op::Link(a, 2, b) => a != b && live(a) && live(b),
                _ => false,
            };
            let expect_e405 = matches!(o, Op::Link(a, 2, b) if a == b && live(a));
            drop(tip_state);
            let writes = !matches!(o, Op::Clock(_));
            let shown = format!("{o:?}");
            let (cmd, ctx) = match o {
                Op::Create(k, p) => {
                    let mut fields = vec![("title".to_string(), t("n"))];
                    match KINDS[k] {
                        "verdict" => fields.push(("outcome".into(), t("fail_fixable"))),
                        "question" => fields.push(("answer".into(), t("yes"))),
                        _ => {}
                    }
                    (
                        tx(vec![Stmt::Create {
                            name: None,
                            kind: KINDS[k].into(),
                            fields,
                            body: None,
                            under: p.map(|p| Target::Id(Nid(p))),
                            position: None,
                            edges_out: vec![],
                            edges_in: vec![],
                        }]),
                        orch_on(&branch),
                    )
                }
                Op::Status(n, st) => (
                    tx(vec![set(n, &[("status", t(STATUSES[st]))])]),
                    orch_on(&branch),
                ),
                Op::Done(n) => (
                    tx(vec![set(n, &[("done", P::Bool(true))])]),
                    orch_on(&branch),
                ),
                Op::Link(a, k, b) => (tx(vec![link(a, EDGES[k], b)]), orch_on(&branch)),
                Op::Unlink(a, k, b) => (
                    tx(vec![Stmt::Unlink {
                        src: Target::Id(Nid(a)),
                        kind: EDGES[k].into(),
                        dst: Target::Id(Nid(b)),
                    }]),
                    orch_on(&branch),
                ),
                Op::Move(n, p) => (
                    tx(vec![Stmt::Move {
                        target: Target::Id(Nid(n)),
                        under: p.map(|p| Target::Id(Nid(p))),
                        position: None,
                    }]),
                    orch_on(&branch),
                ),
                Op::Reopen(n) => (
                    tx(vec![Stmt::Reopen {
                        target: Target::Id(Nid(n)),
                        reason: "again".into(),
                    }]),
                    orch_on(&branch),
                ),
                Op::Delete(n, p, y, release) => (
                    tx(vec![Stmt::Delete {
                        target: Target::Id(Nid(n)),
                        policy: [
                            None,
                            Some("cascade".to_string()),
                            Some("reparent".to_string()),
                        ][p]
                            .clone(),
                        replaced_by: y.map(|y| Target::Id(Nid(y))),
                        release,
                        reason: Some("r".into()),
                    }]),
                    orch_on(&branch),
                ),
                Op::Claim(n) => (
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
                    },
                    orch_on(&branch),
                ),
                Op::Complete(n, o) => match leases.get(&n) {
                    Some(l) => (
                        Cmd::Complete {
                            id: Target::Id(Nid(n)),
                            outcome: OUTCOMES[o].into(),
                            summary: "s".into(),
                            evidence: vec![],
                            move_lease: None,
                        },
                        Ctx {
                            lease: Some(l.clone()),
                            ..Default::default()
                        },
                    ),
                    None => continue,
                },
                Op::Branch(l) => (
                    Cmd::BranchCreate {
                        name: LANES[l].into(),
                        from: Some("main".into()),
                        kind: None,
                    },
                    orch(),
                ),
                Op::Switch(l) => {
                    if s.st.dag.live(LANES[l]).is_some() {
                        on = l;
                    }
                    continue;
                }
                Op::DropBranch(l) => {
                    if on == l {
                        on = 0;
                    }
                    (
                        Cmd::BranchDelete {
                            name: LANES[l].into(),
                            force: true,
                        },
                        orch(),
                    )
                }
                Op::Clock(ms) => (
                    Cmd::EnvClock(EnvClock {
                        advance_ms: Some(ms),
                        ..Default::default()
                    }),
                    Ctx::default(),
                ),
            };
            let r = s.run(cmd, ctx);
            if writes {
                ran += 1;
                if r.outcome != Outcome::Refused {
                    accepted += 1;
                }
            }
            if expect_ok {
                // The same op on another branch under the same default key is E408 ([API §7.4] row 5).
                let e408 = r.error.as_ref().is_some_and(|e| e.code == "E408");
                prop_assert!(
                    r.outcome != Outcome::Refused || e408,
                    "{} was refused: {:?}",
                    shown,
                    r.error
                );
            }
            if expect_e405 {
                prop_assert_eq!(
                    r.error.as_ref().map(|e| e.code.as_str()),
                    Some("E405"),
                    "{}",
                    shown
                );
            }
            if r.outcome == Outcome::Refused {
                prop_assert_eq!(
                    &before,
                    &fingerprint(&s.st),
                    "a refusal wrote: {:?}",
                    r.error
                );
            } else if let Some(y) = r.yields.iter().find(|y| y.proc == "tx.claim") {
                for row in &y.rows {
                    let lease = row
                        .iter()
                        .find(|(k, _)| k == "lease")
                        .map(|(_, v)| v.clone());
                    let task = row
                        .iter()
                        .find(|(k, _)| k == "task")
                        .map(|(_, v)| v.clone());
                    if let (Some(l), Some(t)) = (lease, task)
                        && let Some(Target::Id(n)) = crate::tx::parse_node(&t)
                    {
                        leases.insert(n.0, l);
                    }
                }
            }
            if let Some(seq) = r.rev_new.filter(|_| r.outcome == Outcome::Ok) {
                let c = &s.st.dag.commits[&seq];
                let parent = s.st.dag.state_at(c.parents.first().copied(), &s.st.alloc);
                let child = s.st.dag.state_at(Some(seq), &s.st.alloc);
                // The cached state of the new commit is the fold of every changeset from the root.
                prop_assert!(
                    *child == s.st.dag.state_from_scratch(Some(seq), &s.st.alloc),
                    "the fold of s{} differs",
                    seq
                );
                // I42′ against an oracle of its own: every node whose open-blocker count or container flag changed,
                // computed here by hand from the edges, is in the commit's affected list.
                if c.affected_complete {
                    for (n, before) in naive(&parent) {
                        let after = naive(&child).get(&n).copied();
                        if Some(before) != after {
                            prop_assert!(
                                c.affected.contains(&n),
                                "{} changed but is not in affected",
                                n
                            );
                        }
                    }
                    for n in naive(&child).keys() {
                        if !naive(&parent).contains_key(n) {
                            prop_assert!(
                                c.affected.contains(n),
                                "{} became live but is not in affected",
                                n
                            );
                        }
                    }
                }
            }
            check(&s.st)?;
        }
        let (r0, a0) = totals.get();
        totals.set((r0 + ran, a0 + accepted));
    }
    Ok(())
}

/// A hand-written oracle of two `P_F15` values of every live node, independent of [`crate::derived`]: the number of
/// `blocks` in-edges from a flagged edge, a live unfinished task or a live question with no live `answers` in-edge
/// from a live decision or note ([RULES/state-definition] BT-001 to BT-004), and whether a live node has it as its
/// parent.
fn naive(st: &crate::state::State) -> std::collections::BTreeMap<Nid, (u32, bool)> {
    let answered = |q: Nid| {
        st.nodes.iter().any(|(m, x)| {
            x.live()
                && (x.kind == "decision" || x.kind == "note")
                && x.out.keys().any(|k| k.kind == "answers" && k.dst == q)
                && *m != q
        })
    };
    let mut out = std::collections::BTreeMap::new();
    for (n, x) in &st.nodes {
        if !x.live() {
            continue;
        }
        let mut blockers = 0;
        for (m, y) in &st.nodes {
            for (k, p) in &y.out {
                if k.kind != "blocks" || k.dst != *n {
                    continue;
                }
                let open = p.flagged
                    || (y.live()
                        && ((y.kind == "task" && y.status != "done" && y.status != "cancelled")
                            || (y.kind == "question" && !answered(*m))));
                if open {
                    blockers += 1;
                }
            }
        }
        let container = st.nodes.values().any(|y| y.live() && y.parent == Some(*n));
        out.insert(*n, (blockers, container));
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// F13-I1 independent fixture witness (WP-92)
// ---------------------------------------------------------------------------------------------------------------

const I1P_EXPECTED_SHA256: &str =
    "8779086efa7f85359b365f43175f8f8ec0b991352de5620b899b1ded2b149e6c";
const I1P_BYTES: usize = 7935;
const I1P_LINES: usize = 217;
const I1P_MAX_LINE: usize = 172;
const I1P_FIXTURE_NAME: &str = "fixtures/canonical/i1-ids-unique-v1.cases";
const I1P_CASES: [(&str, usize, usize); 9] = [
    ("alloc-sequence", 2, 0),
    ("branch-distinct-n", 2, 0),
    ("delete-no-reuse", 4, 0),
    ("known-derived-reuse", 2, 0),
    ("unmerged-lanes-derived", 3, 0),
    ("uid-distinct-mapping", 3, 0),
    ("domain-duplicate-uid", 2, 1),
    ("domain-reused-n", 3, 2),
    ("domain-derived-realloc", 2, 1),
];

type I1pResult<T> = Result<T, String>;
type I1pState = BTreeMap<Nid, (Uid, bool)>;

struct I1pFixture {
    cases: Vec<I1pCase>,
}

struct I1pCase {
    id: String,
    commits: Vec<I1pCommit>,
    expect: Vec<I1pExpect>,
    store: I1pStore,
    heads: Vec<I1pHead>,
    mutants: Vec<I1pMutant>,
    verdict: I1pVerdict,
}

struct I1pCommit {
    label: String,
    refname: String,
    parent: String,
    ops: Vec<I1pOp>,
}

enum I1pOp {
    Create {
        uid: Uid,
        kind: String,
        derivation: String,
    },
    Delete {
        nid: Nid,
    },
}

struct I1pExpect {
    label: String,
    next_id: u32,
    binds: Vec<(Nid, Uid)>,
}

struct I1pStore {
    next_id: u32,
    alloc: Vec<(Nid, Uid)>,
    uidx: Vec<(Uid, Nid)>,
}

struct I1pHead {
    refname: String,
    label: String,
    entries: Vec<(Nid, Uid, bool)>,
}

struct I1pMutant {
    id: String,
    next_id: u32,
    alloc: Vec<(Nid, Uid)>,
    uidx: Vec<(Uid, Nid)>,
}

struct I1pVerdict {
    legal: String,
    mutants: Vec<(String, String)>,
}

struct I1pCommitSim {
    binds: Vec<(Nid, Uid)>,
    next_id: u32,
}

struct I1pParsedCommits {
    commits: Vec<I1pCommit>,
    sim: Vec<I1pCommitSim>,
    states: BTreeMap<String, I1pState>,
    ref_order: Vec<String>,
    ref_tip_label: BTreeMap<String, String>,
    final_next_id: u32,
    final_alloc: BTreeMap<Nid, Uid>,
    final_uidx: BTreeMap<Uid, Nid>,
}

fn i1p_check<T>(case_id: &str, line_no: usize, r: I1pResult<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("I1 fixture (case {case_id}, line {line_no}): {e}"),
    }
}

fn i1p_tokens(line: &str) -> I1pResult<Vec<&str>> {
    let toks: Vec<&str> = line.split(' ').collect();
    if toks.iter().any(|t| t.is_empty()) {
        return Err(format!("empty token or double space in {line:?}"));
    }
    Ok(toks)
}

fn i1p_num(t: &str) -> I1pResult<u32> {
    let b = t.as_bytes();
    if b.is_empty() || b.len() > 2 || b[0] == b'0' || !b.iter().all(u8::is_ascii_digit) {
        return Err(format!("bad number {t:?}"));
    }
    let n = t.parse::<u32>().map_err(|_| format!("bad number {t:?}"))?;
    if !(1..=99).contains(&n) {
        return Err(format!("number {t:?} outside 1..=99"));
    }
    Ok(n)
}

fn i1p_nid(t: &str) -> I1pResult<Nid> {
    let Some(rest) = t.strip_prefix('#') else {
        return Err(format!("bad #N {t:?}"));
    };
    Ok(Nid(i1p_num(rest)?))
}

fn i1p_hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

fn i1p_uid(t: &str) -> I1pResult<Uid> {
    let b = t.as_bytes();
    if b.len() != 32 {
        return Err(format!("bad uid {t:?}"));
    }
    let mut out = [0u8; 16];
    let (pairs, _) = b.as_chunks::<2>();
    for (slot, pair) in out.iter_mut().zip(pairs) {
        let hi = i1p_hex_val(pair[0]).ok_or_else(|| format!("bad uid {t:?}"))?;
        let lo = i1p_hex_val(pair[1]).ok_or_else(|| format!("bad uid {t:?}"))?;
        *slot = (hi << 4) | lo;
    }
    Ok(Uid(out))
}

fn i1p_label(t: &str) -> I1pResult<()> {
    let b = t.as_bytes();
    if b.is_empty() || b.len() > 8 || !b[0].is_ascii_lowercase() {
        return Err(format!("bad label {t:?}"));
    }
    if !b[1..]
        .iter()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    {
        return Err(format!("bad label {t:?}"));
    }
    Ok(())
}

fn i1p_ref(t: &str) -> I1pResult<()> {
    let b = t.as_bytes();
    if b.is_empty() || b.len() > 12 || !b[0].is_ascii_lowercase() {
        return Err(format!("bad ref {t:?}"));
    }
    if !b[1..]
        .iter()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'/' || *c == b'-')
    {
        return Err(format!("bad ref {t:?}"));
    }
    if !matches!(t, "main" | "lane/a" | "lane/b") {
        return Err(format!("unknown ref {t:?}"));
    }
    Ok(())
}

fn i1p_kind(t: &str) -> I1pResult<()> {
    if matches!(t, "task" | "area" | "artifact") {
        Ok(())
    } else {
        Err(format!("bad kind {t:?}"))
    }
}

fn i1p_derivation(t: &str) -> I1pResult<()> {
    if matches!(t, "random" | "root" | "file") {
        Ok(())
    } else {
        Err(format!("bad derivation {t:?}"))
    }
}

fn i1p_mutant_id(t: &str) -> I1pResult<()> {
    let b = t.as_bytes();
    if b.is_empty() || b.len() > 4 || !b[0].is_ascii_lowercase() {
        return Err(format!("bad mutant id {t:?}"));
    }
    if !b[1..]
        .iter()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    {
        return Err(format!("bad mutant id {t:?}"));
    }
    Ok(())
}

fn i1p_bind_token(t: &str) -> I1pResult<(Nid, Uid)> {
    let mut it = t.split('=');
    let Some(a) = it.next() else {
        return Err(format!("bad binding {t:?}"));
    };
    let Some(b) = it.next() else {
        return Err(format!("bad binding {t:?}"));
    };
    if it.next().is_some() {
        return Err(format!("bad binding {t:?}"));
    }
    Ok((i1p_nid(a)?, i1p_uid(b)?))
}

fn i1p_uidx_token(t: &str) -> I1pResult<(Uid, Nid)> {
    let mut it = t.split('=');
    let Some(a) = it.next() else {
        return Err(format!("bad uidx binding {t:?}"));
    };
    let Some(b) = it.next() else {
        return Err(format!("bad uidx binding {t:?}"));
    };
    if it.next().is_some() {
        return Err(format!("bad uidx binding {t:?}"));
    }
    Ok((i1p_uid(a)?, i1p_nid(b)?))
}

fn i1p_bind_list(tokens: &[&str]) -> I1pResult<Vec<(Nid, Uid)>> {
    if tokens.is_empty() {
        return Err("empty binding list".into());
    }
    if tokens.len() == 1 && tokens[0] == "-" {
        return Ok(Vec::new());
    }
    if tokens.contains(&"-") {
        return Err("'-' mixed with bindings".into());
    }
    tokens.iter().map(|t| i1p_bind_token(t)).collect()
}

fn i1p_uidx_list(tokens: &[&str]) -> I1pResult<Vec<(Uid, Nid)>> {
    if tokens.is_empty() {
        return Err("empty uidx binding list".into());
    }
    if tokens.len() == 1 && tokens[0] == "-" {
        return Ok(Vec::new());
    }
    if tokens.contains(&"-") {
        return Err("'-' mixed with uidx bindings".into());
    }
    tokens.iter().map(|t| i1p_uidx_token(t)).collect()
}

fn i1p_head_entries(tokens: &[&str]) -> I1pResult<Vec<(Nid, Uid, bool)>> {
    if tokens.is_empty() {
        return Err("empty heads entries".into());
    }
    if tokens.len() == 1 && tokens[0] == "-" {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut prev: Option<Nid> = None;
    for t in tokens {
        if *t == "-" {
            return Err("'-' mixed with head entries".into());
        }
        let (body, live) = match t.strip_suffix(":deleted") {
            Some(body) => (body, false),
            None => (*t, true),
        };
        let (nid, uid) = i1p_bind_token(body)?;
        if let Some(p) = prev
            && nid <= p
        {
            return Err(format!("head entries not ascending at {t:?}"));
        }
        prev = Some(nid);
        out.push((nid, uid, live));
    }
    Ok(out)
}

fn i1p_ascending_nid(list: &[(Nid, Uid)], what: &str) -> I1pResult<()> {
    for pair in list.windows(2) {
        if pair[0].0 >= pair[1].0 {
            return Err(format!("{what}: #N not strictly ascending"));
        }
    }
    Ok(())
}

fn i1p_ascending_uid(list: &[(Uid, Nid)], what: &str) -> I1pResult<()> {
    for pair in list.windows(2) {
        if pair[0].0 >= pair[1].0 {
            return Err(format!("{what}: uid not strictly ascending"));
        }
    }
    Ok(())
}

fn i1p_parse_commit(line: &str) -> I1pResult<I1pCommit> {
    let toks = i1p_tokens(line)?;
    if toks.len() < 4 {
        return Err(format!("short commit record {line:?}"));
    }
    let label = toks[0].to_string();
    i1p_label(&label)?;
    if label == "base" {
        return Err("commit label base is reserved".into());
    }
    let refname = toks[1].to_string();
    i1p_ref(&refname)?;
    let parent = toks[2].to_string();
    i1p_label(&parent)?;
    let mut ops = Vec::new();
    let mut i = 3usize;
    while i < toks.len() {
        match toks[i] {
            "create" => {
                if i + 4 > toks.len() {
                    return Err(format!("incomplete create op in {line:?}"));
                }
                let uid = i1p_uid(toks[i + 1])?;
                i1p_kind(toks[i + 2])?;
                i1p_derivation(toks[i + 3])?;
                ops.push(I1pOp::Create {
                    uid,
                    kind: toks[i + 2].to_string(),
                    derivation: toks[i + 3].to_string(),
                });
                i += 4;
            }
            "delete" => {
                if i + 2 > toks.len() {
                    return Err(format!("incomplete delete op in {line:?}"));
                }
                let nid = i1p_nid(toks[i + 1])?;
                ops.push(I1pOp::Delete { nid });
                i += 2;
            }
            other => return Err(format!("unknown op keyword {other:?}")),
        }
    }
    if ops.is_empty() {
        return Err(format!("commit record has no ops: {line:?}"));
    }
    Ok(I1pCommit {
        label,
        refname,
        parent,
        ops,
    })
}

fn i1p_add_ref(store: &mut Store, name: &str, at: Option<u64>) {
    let id = store.next_ref_id;
    store.next_ref_id += 1;
    store.dag.refs.insert(
        id,
        Ref {
            id,
            name: name.to_string(),
            kind: RefKind::Work,
            tip: at,
            ref_seq_next: 1,
            fork: at,
            deleted: false,
            message: None,
            pinned: false,
            moves: Vec::new(),
        },
    );
}

fn i1p_parse_commits(case_id: &str, lines: &[&str], block_line_no: usize) -> I1pParsedCommits {
    let mut commits = Vec::new();
    let mut sim = Vec::new();
    let mut states: BTreeMap<String, I1pState> = BTreeMap::new();
    let mut seen: Vec<String> = Vec::new();
    let mut ref_tip_label: BTreeMap<String, String> = BTreeMap::new();
    ref_tip_label.insert("main".into(), "base".into());
    let mut ref_order: Vec<String> = Vec::new();
    let mut store_next = 1u32;
    let mut store_alloc: BTreeMap<Nid, Uid> = BTreeMap::new();
    let mut store_uidx: BTreeMap<Uid, Nid> = BTreeMap::new();
    for (i, line) in lines.iter().enumerate() {
        let line_no = block_line_no + 1 + i;
        let commit = i1p_check(case_id, line_no, i1p_parse_commit(line));
        if seen.contains(&commit.label) {
            panic!(
                "I1 fixture case {case_id}, line {line_no}: duplicate commit label {}",
                commit.label
            );
        }
        if let Some(tip_label) = ref_tip_label.get(&commit.refname) {
            if commit.parent != *tip_label {
                panic!(
                    "I1 fixture case {case_id}, line {line_no}: commit {} on ref {} has parent {}, not the ref's tip {tip_label}",
                    commit.label, commit.refname, commit.parent
                );
            }
        } else {
            if commit.parent != "base" && !seen.contains(&commit.parent) {
                panic!(
                    "I1 fixture case {case_id}, line {line_no}: unresolved parent {}",
                    commit.parent
                );
            }
            if commit.refname != "main" {
                ref_order.push(commit.refname.clone());
            }
        }
        let mut state: I1pState = if commit.parent == "base" {
            BTreeMap::new()
        } else {
            states.get(&commit.parent).cloned().unwrap_or_else(|| {
                panic!(
                    "I1 fixture case {case_id}, line {line_no}: unresolved parent {}",
                    commit.parent
                )
            })
        };
        let mut new_alloc: BTreeMap<Nid, Uid> = BTreeMap::new();
        let mut cand_next = store_next;
        let mut binds: Vec<(Nid, Uid)> = Vec::new();
        for op in &commit.ops {
            match op {
                I1pOp::Create {
                    uid, derivation, ..
                } => {
                    let known =
                        store_uidx.contains_key(uid) || new_alloc.values().any(|x| x == uid);
                    if derivation == "random" && known {
                        panic!(
                            "I1 fixture case {case_id}, line {line_no}: create of known uid {} with derivation random",
                            uid.hex()
                        );
                    }
                    let nid = if let Some(n) = store_uidx.get(uid) {
                        *n
                    } else if let Some((n, _)) = new_alloc.iter().find(|(_, x)| *x == uid) {
                        *n
                    } else {
                        if cand_next == u32::MAX {
                            panic!("I1 fixture case {case_id}, line {line_no}: id space exhausted");
                        }
                        let n = Nid(cand_next);
                        cand_next += 1;
                        new_alloc.insert(n, *uid);
                        n
                    };
                    binds.push((nid, *uid));
                    state.insert(nid, (*uid, true));
                }
                I1pOp::Delete { nid } => {
                    let Some(entry) = state.get_mut(nid) else {
                        panic!(
                            "I1 fixture case {case_id}, line {line_no}: delete of missing {nid}"
                        );
                    };
                    if !entry.1 {
                        panic!(
                            "I1 fixture case {case_id}, line {line_no}: delete of deleted {nid}"
                        );
                    }
                    entry.1 = false;
                }
            }
        }
        for (n, u) in &new_alloc {
            store_alloc.insert(*n, *u);
            store_uidx.insert(*u, *n);
        }
        store_next = cand_next;
        seen.push(commit.label.clone());
        ref_tip_label.insert(commit.refname.clone(), commit.label.clone());
        states.insert(commit.label.clone(), state);
        sim.push(I1pCommitSim {
            binds,
            next_id: store_next,
        });
        commits.push(commit);
    }
    I1pParsedCommits {
        commits,
        sim,
        states,
        ref_order,
        ref_tip_label,
        final_next_id: store_next,
        final_alloc: store_alloc,
        final_uidx: store_uidx,
    }
}

fn i1p_parse_expect_line(
    line: &str,
    commit: &I1pCommit,
    sim: &I1pCommitSim,
) -> I1pResult<I1pExpect> {
    let toks = i1p_tokens(line)?;
    if toks.len() < 4 {
        return Err(format!("short %% expect record {line:?}"));
    }
    i1p_label(toks[0])?;
    if toks[1] != "next-id" {
        return Err(format!("expected 'next-id', got {:?}", toks[1]));
    }
    let next_id = i1p_num(toks[2])?;
    let binds = i1p_bind_list(&toks[3..])?;
    if toks[0] != commit.label {
        return Err(format!(
            "expect label {} is not commit label {}",
            toks[0], commit.label
        ));
    }
    if next_id != sim.next_id {
        return Err(format!(
            "expect next-id {next_id} != simulated {}",
            sim.next_id
        ));
    }
    if binds != sim.binds {
        return Err(format!(
            "expect binds [{}] != simulated [{}]",
            i1p_fmt_binds(&binds),
            i1p_fmt_binds(&sim.binds)
        ));
    }
    Ok(I1pExpect {
        label: toks[0].to_string(),
        next_id,
        binds,
    })
}

fn i1p_parse_expect(
    case_id: &str,
    lines: &[&str],
    block_line_no: usize,
    parsed: &I1pParsedCommits,
) -> Vec<I1pExpect> {
    if lines.len() != parsed.commits.len() {
        panic!(
            "I1 fixture case {case_id}, line {block_line_no}: %% expect has {} records for {} commits",
            lines.len(),
            parsed.commits.len()
        );
    }
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let line_no = block_line_no + 1 + i;
        let e = i1p_check(
            case_id,
            line_no,
            i1p_parse_expect_line(line, &parsed.commits[i], &parsed.sim[i]),
        );
        out.push(e);
    }
    out
}

fn i1p_alloc_row(toks: &[&str], seen_uidx: bool, last_nid: Option<Nid>) -> I1pResult<(Nid, Uid)> {
    if toks.len() != 3 {
        return Err(format!("alloc record needs 'alloc <#N> <uid>': {toks:?}"));
    }
    if seen_uidx {
        return Err("alloc record after a uidx record".into());
    }
    let nid = i1p_nid(toks[1])?;
    let uid = i1p_uid(toks[2])?;
    if let Some(last) = last_nid
        && nid <= last
    {
        return Err(format!("alloc rows not strictly ascending at {nid}"));
    }
    Ok((nid, uid))
}

fn i1p_uidx_row(toks: &[&str], last_uid: Option<Uid>) -> I1pResult<(Uid, Nid)> {
    if toks.len() != 3 {
        return Err(format!("uidx record needs 'uidx <uid> <#N>': {toks:?}"));
    }
    let uid = i1p_uid(toks[1])?;
    let nid = i1p_nid(toks[2])?;
    if let Some(last) = last_uid
        && uid <= last
    {
        return Err(format!("uidx rows not strictly ascending at {}", uid.hex()));
    }
    Ok((uid, nid))
}

fn i1p_parse_store(
    case_id: &str,
    lines: &[&str],
    block_line_no: usize,
    parsed: &I1pParsedCommits,
) -> I1pStore {
    let first_no = block_line_no + 1;
    let first = i1p_check(case_id, first_no, i1p_tokens(lines[0]));
    if first.len() != 2 || first[0] != "next-id" {
        panic!(
            "I1 fixture case {case_id}, line {first_no}: first %% store line must be 'next-id <n>'"
        );
    }
    let next_id = i1p_check(case_id, first_no, i1p_num(first[1]));
    let mut alloc = Vec::new();
    let mut uidx = Vec::new();
    let mut seen_uidx = false;
    for (i, line) in lines.iter().enumerate().skip(1) {
        let line_no = block_line_no + 1 + i;
        let toks = i1p_check(case_id, line_no, i1p_tokens(line));
        if toks.is_empty() {
            panic!("I1 fixture case {case_id}, line {line_no}: empty store record");
        }
        match toks[0] {
            "alloc" => {
                let last = alloc.last().map(|x: &(Nid, Uid)| x.0);
                let row = i1p_check(case_id, line_no, i1p_alloc_row(&toks, seen_uidx, last));
                alloc.push(row);
            }
            "uidx" => {
                let last = uidx.last().map(|x: &(Uid, Nid)| x.0);
                let row = i1p_check(case_id, line_no, i1p_uidx_row(&toks, last));
                uidx.push(row);
                seen_uidx = true;
            }
            other => panic!(
                "I1 fixture case {case_id}, line {line_no}: unknown %% store record {other:?}"
            ),
        }
    }
    if next_id != parsed.final_next_id {
        panic!(
            "I1 fixture case {case_id}, line {first_no}: %% store next-id {next_id} != simulated {}",
            parsed.final_next_id
        );
    }
    let expected_alloc: Vec<(Nid, Uid)> =
        parsed.final_alloc.iter().map(|(n, u)| (*n, *u)).collect();
    if alloc != expected_alloc {
        panic!(
            "I1 fixture case {case_id}, line {block_line_no}: %% store alloc [{}] != simulated [{}]",
            i1p_fmt_binds(&alloc),
            i1p_fmt_binds(&expected_alloc)
        );
    }
    let expected_uidx: Vec<(Uid, Nid)> = parsed.final_uidx.iter().map(|(u, n)| (*u, *n)).collect();
    if uidx != expected_uidx {
        panic!(
            "I1 fixture case {case_id}, line {block_line_no}: %% store uidx [{}] != simulated [{}]",
            i1p_fmt_uidx(&uidx),
            i1p_fmt_uidx(&expected_uidx)
        );
    }
    I1pStore {
        next_id,
        alloc,
        uidx,
    }
}

fn i1p_parse_head_line(
    line: &str,
    expected_ref: &str,
    expected_label: &str,
    state: &I1pState,
) -> I1pResult<I1pHead> {
    let toks = i1p_tokens(line)?;
    if toks.len() < 3 {
        return Err(format!("short %% heads record {line:?}"));
    }
    i1p_ref(toks[0])?;
    if toks[0] != expected_ref {
        return Err(format!(
            "heads ref {} is not expected {}",
            toks[0], expected_ref
        ));
    }
    i1p_label(toks[1])?;
    if toks[1] != expected_label {
        return Err(format!(
            "heads label {} is not the ref tip {}",
            toks[1], expected_label
        ));
    }
    let entries = i1p_head_entries(&toks[2..])?;
    let simulated: Vec<(Nid, Uid, bool)> =
        state.iter().map(|(n, (u, live))| (*n, *u, *live)).collect();
    if entries != simulated {
        return Err(format!(
            "heads entries [{}] != simulated [{}]",
            i1p_fmt_head_entries(&entries),
            i1p_fmt_head_entries(&simulated)
        ));
    }
    Ok(I1pHead {
        refname: toks[0].to_string(),
        label: toks[1].to_string(),
        entries,
    })
}

fn i1p_parse_heads(
    case_id: &str,
    lines: &[&str],
    block_line_no: usize,
    parsed: &I1pParsedCommits,
) -> Vec<I1pHead> {
    let mut expected_refs = vec!["main".to_string()];
    expected_refs.extend(parsed.ref_order.iter().cloned());
    if lines.len() != expected_refs.len() {
        panic!(
            "I1 fixture case {case_id}, line {block_line_no}: %% heads has {} records for {} refs",
            lines.len(),
            expected_refs.len()
        );
    }
    let mut heads = Vec::new();
    let empty: I1pState = BTreeMap::new();
    for (i, line) in lines.iter().enumerate() {
        let line_no = block_line_no + 1 + i;
        let refname = &expected_refs[i];
        let label = parsed
            .ref_tip_label
            .get(refname)
            .unwrap_or_else(|| panic!("I1 fixture case {case_id}: no tip label for ref {refname}"))
            .clone();
        let state = if label == "base" {
            &empty
        } else {
            parsed.states.get(&label).unwrap_or_else(|| {
                panic!("I1 fixture case {case_id}: no state for head label {label}")
            })
        };
        let head = i1p_check(
            case_id,
            line_no,
            i1p_parse_head_line(line, refname, &label, state),
        );
        heads.push(head);
    }
    heads
}

fn i1p_parse_mutant_line(line: &str) -> I1pResult<I1pMutant> {
    let toks = i1p_tokens(line)?;
    if toks.len() < 8 {
        return Err(format!("short mutant record {line:?}"));
    }
    i1p_mutant_id(toks[0])?;
    if toks[1] != "bind" {
        return Err(format!("expected 'bind', got {:?}", toks[1]));
    }
    if toks[2] != "next-id" {
        return Err(format!("expected 'next-id', got {:?}", toks[2]));
    }
    let next_id = i1p_num(toks[3])?;
    if toks[4] != "alloc" {
        return Err(format!("expected 'alloc', got {:?}", toks[4]));
    }
    let uidx_pos: Vec<usize> = toks
        .iter()
        .enumerate()
        .skip(5)
        .filter(|(_, t)| **t == "uidx")
        .map(|(i, _)| i)
        .collect();
    if uidx_pos.len() != 1 {
        return Err(format!("mutant record needs one 'uidx' keyword: {line:?}"));
    }
    let up = uidx_pos[0];
    if up == 5 {
        return Err(format!("mutant record has no alloc bindings: {line:?}"));
    }
    if up + 1 >= toks.len() {
        return Err(format!("mutant record has no uidx bindings: {line:?}"));
    }
    let alloc = i1p_bind_list(&toks[5..up])?;
    i1p_ascending_nid(&alloc, "mutant alloc")?;
    let uidx = i1p_uidx_list(&toks[up + 1..])?;
    i1p_ascending_uid(&uidx, "mutant uidx")?;
    Ok(I1pMutant {
        id: toks[0].to_string(),
        next_id,
        alloc,
        uidx,
    })
}

fn i1p_parse_mutants(
    case_id: &str,
    lines: &[&str],
    block_line_no: usize,
    expected: usize,
) -> Vec<I1pMutant> {
    if lines.len() == 1 && lines[0] == "none" {
        if expected != 0 {
            panic!(
                "I1 fixture case {case_id}, line {}: %% mutants says none, table expects {expected}",
                block_line_no + 1
            );
        }
        return Vec::new();
    }
    if expected == 0 {
        panic!(
            "I1 fixture case {case_id}, line {}: %% mutants must be 'none'",
            block_line_no + 1
        );
    }
    if lines.len() != expected {
        panic!(
            "I1 fixture case {case_id}, line {block_line_no}: %% mutants has {} records, table expects {expected}",
            lines.len()
        );
    }
    let mut mutants: Vec<I1pMutant> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let line_no = block_line_no + 1 + i;
        let m = i1p_check(case_id, line_no, i1p_parse_mutant_line(line));
        if mutants.iter().any(|x| x.id == m.id) {
            panic!(
                "I1 fixture case {case_id}, line {line_no}: duplicate mutant id {}",
                m.id
            );
        }
        mutants.push(m);
    }
    mutants
}

fn i1p_parse_verdict(
    case_id: &str,
    lines: &[&str],
    block_line_no: usize,
    mutants: &[I1pMutant],
) -> I1pVerdict {
    if lines.len() != mutants.len() + 1 {
        panic!(
            "I1 fixture case {case_id}, line {block_line_no}: %% verdict has {} lines for {} mutants",
            lines.len(),
            mutants.len()
        );
    }
    let first_no = block_line_no + 1;
    let first = i1p_check(case_id, first_no, i1p_tokens(lines[0]));
    if first.len() != 2 || first[0] != "legal" || first[1] != "accept" {
        panic!(
            "I1 fixture case {case_id}, line {first_no}: first %% verdict line must be 'legal accept', got {:?}",
            lines[0]
        );
    }
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate().skip(1) {
        let line_no = block_line_no + 1 + i;
        let toks = i1p_check(case_id, line_no, i1p_tokens(line));
        if toks.len() != 2 {
            panic!(
                "I1 fixture case {case_id}, line {line_no}: verdict line needs 2 tokens: {line:?}"
            );
        }
        let expected_id = &mutants[i - 1].id;
        if toks[0] != expected_id {
            panic!(
                "I1 fixture case {case_id}, line {line_no}: verdict mutant id {} != {expected_id}",
                toks[0]
            );
        }
        if !matches!(toks[1], "accept" | "reject") {
            panic!(
                "I1 fixture case {case_id}, line {line_no}: verdict token {:?} is neither accept nor reject",
                toks[1]
            );
        }
        out.push((toks[0].to_string(), toks[1].to_string()));
    }
    I1pVerdict {
        legal: first[1].to_string(),
        mutants: out,
    }
}

fn i1p_block<'a>(
    lines: &[&'a str],
    pos: &mut usize,
    case_id: &str,
    directive: &str,
) -> (usize, Vec<&'a str>) {
    let line_no = *pos + 1;
    if *pos >= lines.len() {
        panic!("I1 fixture case {case_id}: missing {directive}");
    }
    if lines[*pos] != directive {
        panic!(
            "I1 fixture case {case_id}, line {line_no}: expected '{directive}', got '{}'",
            lines[*pos]
        );
    }
    *pos += 1;
    let mut block = Vec::new();
    while *pos < lines.len() && !lines[*pos].starts_with("%% ") {
        block.push(lines[*pos]);
        *pos += 1;
    }
    if block.is_empty() {
        panic!("I1 fixture case {case_id}, line {line_no}: empty block {directive}");
    }
    (line_no, block)
}

fn i1p_parse(src: &str) -> I1pFixture {
    let lines: Vec<&str> = src.lines().collect();
    if lines.first().copied() != Some("# schema i1-ids-unique-v1") {
        panic!("I1 fixture line 1: bad header {:?}", lines.first());
    }
    let mut pos = 1usize;
    let mut cases = Vec::new();
    for &(case_id, n_commits, n_mutants) in I1P_CASES.iter() {
        if pos >= lines.len() {
            panic!("I1 fixture: missing case {case_id}");
        }
        let hdr_no = pos + 1;
        let hdr = lines[pos];
        let toks = i1p_check(case_id, hdr_no, i1p_tokens(hdr));
        if toks.len() != 3 || toks[0] != "%%" || toks[1] != "case" || toks[2] != case_id {
            panic!("I1 fixture line {hdr_no}: expected '%% case {case_id}', got {hdr:?}");
        }
        pos += 1;
        let mut sources = 0usize;
        while pos < lines.len() && lines[pos].starts_with("%% source ") {
            let rest = &lines[pos]["%% source ".len()..];
            if rest.is_empty() || rest.starts_with(' ') {
                panic!(
                    "I1 fixture case {case_id}, line {}: empty or space-led %% source text",
                    pos + 1
                );
            }
            sources += 1;
            pos += 1;
        }
        if sources == 0 {
            panic!(
                "I1 fixture case {case_id}, line {}: missing %% source",
                pos + 1
            );
        }
        let (commits_hdr_no, commit_lines) = i1p_block(&lines, &mut pos, case_id, "%% commits");
        if commit_lines.len() != n_commits {
            panic!(
                "I1 fixture case {case_id}, line {commits_hdr_no}: %% commits has {} records, table expects {n_commits}",
                commit_lines.len()
            );
        }
        let parsed_commits = i1p_parse_commits(case_id, &commit_lines, commits_hdr_no);
        let (expect_hdr_no, expect_lines) = i1p_block(&lines, &mut pos, case_id, "%% expect");
        let expect = i1p_parse_expect(case_id, &expect_lines, expect_hdr_no, &parsed_commits);
        let (store_hdr_no, store_lines) = i1p_block(&lines, &mut pos, case_id, "%% store");
        let store = i1p_parse_store(case_id, &store_lines, store_hdr_no, &parsed_commits);
        let (heads_hdr_no, heads_lines) = i1p_block(&lines, &mut pos, case_id, "%% heads");
        let heads = i1p_parse_heads(case_id, &heads_lines, heads_hdr_no, &parsed_commits);
        let (mutants_hdr_no, mutant_lines) = i1p_block(&lines, &mut pos, case_id, "%% mutants");
        let mutants = i1p_parse_mutants(case_id, &mutant_lines, mutants_hdr_no, n_mutants);
        let (verdict_hdr_no, verdict_lines) = i1p_block(&lines, &mut pos, case_id, "%% verdict");
        let verdict = i1p_parse_verdict(case_id, &verdict_lines, verdict_hdr_no, &mutants);
        if pos >= lines.len() || lines[pos] != "%% end" {
            panic!(
                "I1 fixture case {case_id}, line {}: missing '%% end'",
                pos + 1
            );
        }
        pos += 1;
        cases.push(I1pCase {
            id: case_id.to_string(),
            commits: parsed_commits.commits,
            expect,
            store,
            heads,
            mutants,
            verdict,
        });
    }
    if pos != lines.len() {
        panic!(
            "I1 fixture line {}: trailing line {:?}",
            pos + 1,
            lines[pos]
        );
    }
    I1pFixture { cases }
}

fn i1p_read_fixture() -> Vec<u8> {
    use sha2::{Digest, Sha256};
    use std::fs::File;
    use std::io::{ErrorKind, Read};

    const PROBE_BYTES: usize = I1P_BYTES + 1;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../")
        .join(I1P_FIXTURE_NAME);
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!("I1P_INPUT_ABSENT: File::open {I1P_FIXTURE_NAME}: {error}");
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take(PROBE_BYTES as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert!(
        bytes.len() <= I1P_BYTES,
        "I1 fixture exceeds {I1P_BYTES} bytes"
    );
    assert_eq!(bytes.len(), I1P_BYTES, "I1 fixture length");
    let digest = Sha256::digest(&bytes);
    assert_eq!(
        crate::value::hex(&digest[..]),
        I1P_EXPECTED_SHA256,
        "I1 fixture digest"
    );
    bytes
}

fn i1p_check_framing(bytes: &[u8]) -> String {
    assert_eq!(bytes.len(), I1P_BYTES, "I1 fixture length");
    assert_eq!(
        bytes.last(),
        Some(&b'\n'),
        "I1 fixture requires terminal LF"
    );
    assert!(
        bytes
            .iter()
            .all(|b| *b == b'\n' || (0x20..=0x7e).contains(b)),
        "I1 fixture requires printable ASCII and LF"
    );
    let cr = bytes.iter().filter(|b| **b == b'\r').count();
    assert_eq!(cr, 0, "I1 fixture has no CR");
    let lf = bytes.iter().filter(|b| **b == b'\n').count();
    assert_eq!(lf, I1P_LINES, "I1 fixture line count");
    let parts: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
    assert_eq!(parts.len(), I1P_LINES + 1, "I1 fixture LF lines");
    assert!(
        parts.last().is_some_and(|p| p.is_empty()),
        "I1 fixture ends after the final LF"
    );
    for (i, raw) in parts[..I1P_LINES].iter().enumerate() {
        let line: &[u8] = raw;
        let line_no = i + 1;
        assert!(!line.is_empty(), "I1 fixture line {line_no}: blank line");
        assert!(
            line.len() <= I1P_MAX_LINE,
            "I1 fixture line {line_no}: over {I1P_MAX_LINE} bytes"
        );
        assert!(line[0] != b' ', "I1 fixture line {line_no}: leading space");
        assert!(
            line[line.len() - 1] != b' ',
            "I1 fixture line {line_no}: trailing space"
        );
        if line.starts_with(&b"%% source "[..]) {
            let rest = &line["%% source ".len()..];
            assert!(
                !rest.is_empty() && rest[0] != b' ',
                "I1 fixture line {line_no}: empty or space-led source text"
            );
        } else {
            assert!(
                !line.windows(2).any(|w| w[0] == b' ' && w[1] == b' '),
                "I1 fixture line {line_no}: double space"
            );
        }
    }
    assert_eq!(
        parts[0],
        &b"# schema i1-ids-unique-v1"[..],
        "I1 fixture header"
    );
    String::from_utf8(bytes.to_vec()).expect("I1 fixture is ASCII")
}

fn i1p_fmt_binds(binds: &[(Nid, Uid)]) -> String {
    if binds.is_empty() {
        return "-".into();
    }
    binds
        .iter()
        .map(|(n, u)| format!("{n}={}", u.hex()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn i1p_fmt_uidx(binds: &[(Uid, Nid)]) -> String {
    if binds.is_empty() {
        return "-".into();
    }
    binds
        .iter()
        .map(|(u, n)| format!("{}={n}", u.hex()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn i1p_fmt_head_entries(entries: &[(Nid, Uid, bool)]) -> String {
    if entries.is_empty() {
        return "-".into();
    }
    entries
        .iter()
        .map(|(n, u, live)| format!("{n}={}{}", u.hex(), if *live { "" } else { ":deleted" }))
        .collect::<Vec<_>>()
        .join(" ")
}

fn i1p_seed_store() -> Store {
    let s = S::base();
    let st = s.st;
    assert!(
        st.dag.live("main").is_some_and(|r| r.tip.is_none()),
        "I1 witness: main is live at base"
    );
    assert_eq!(st.next_id, 1, "I1 witness: fresh store next_id is 1");
    assert!(st.alloc.rows.is_empty(), "I1 witness: fresh ALLOC is empty");
    assert!(st.alloc.uidx.is_empty(), "I1 witness: fresh UIDX is empty");
    assert!(
        st.alloc.uids.is_empty(),
        "I1 witness: fresh allocation mirror is empty"
    );
    assert!(
        st.dag.state_at(None, &st.alloc).nodes.is_empty(),
        "I1 witness: base state is empty"
    );
    assert_eq!(st.commit_seq, 0, "I1 witness: fresh store has no commits");
    st
}

fn i1p_assert_expect(
    store: &Store,
    case_id: &str,
    commit: &I1pCommit,
    binds: &[(Nid, Uid)],
    expect: &I1pExpect,
) {
    assert_eq!(
        expect.label, commit.label,
        "I1 witness case {case_id}: commit {} expect label {}",
        commit.label, expect.label
    );
    assert_eq!(
        binds,
        expect.binds.as_slice(),
        "I1 witness case {case_id}: commit {}: binds actual [{}] expected [{}]",
        commit.label,
        i1p_fmt_binds(binds),
        i1p_fmt_binds(&expect.binds)
    );
    assert_eq!(
        store.next_id, expect.next_id,
        "I1 witness case {case_id}: commit {}: next-id actual {} expected {}",
        commit.label, store.next_id, expect.next_id
    );
}

fn i1p_land_commit(
    store: &mut Store,
    case: &I1pCase,
    commit: &I1pCommit,
    expect: &I1pExpect,
    tip: Option<u64>,
) -> u64 {
    let ctx = orch_on(&commit.refname);
    let caller = store.resolve(&ctx, false).unwrap_or_else(|error| {
        panic!(
            "I1 witness case {}: commit {}: resolve {}: {error}",
            case.id, commit.label, commit.refname
        )
    });
    let mut cand = store.file_cand(&caller, tip);
    let mut binds: Vec<(Nid, Uid)> = Vec::new();
    for op in &commit.ops {
        match op {
            I1pOp::Create {
                uid,
                kind,
                derivation,
            } => {
                let known = store.alloc.uidx.contains_key(uid)
                    || cand.new_alloc.values().any(|(u, _)| u == uid);
                if derivation == "random" {
                    assert!(
                        !known,
                        "I1 witness case {}: commit {}: random create of known uid {}",
                        case.id,
                        commit.label,
                        uid.hex()
                    );
                }
                let nid = cand
                    .create(&store.alloc.uidx, *uid, kind)
                    .unwrap_or_else(|error| {
                        panic!(
                            "I1 witness case {}: commit {}: create refused: {error}",
                            case.id, commit.label
                        )
                    });
                binds.push((nid, *uid));
            }
            I1pOp::Delete { nid } => {
                let node = cand.st.nodes.get_mut(nid).unwrap_or_else(|| {
                    panic!(
                        "I1 witness case {}: commit {}: delete of missing {nid}",
                        case.id, commit.label
                    )
                });
                assert!(
                    node.live(),
                    "I1 witness case {}: commit {}: delete of deleted {nid}",
                    case.id,
                    commit.label
                );
                node.tomb = Some(Tomb {
                    reason: None,
                    replaced_by: None,
                });
            }
        }
    }
    let landing = Landing {
        caller: &caller,
        ctx: &ctx,
        key: None,
        payload: [0u8; 16],
        cmd: "FileAdd",
        origin: "file-verb",
        sym: "add".into(),
        yields: Vec::new(),
    };
    let (reply, seq) = store
        .land_file(landing, cand, tip, "", 0)
        .unwrap_or_else(|error| {
            panic!(
                "I1 witness case {}: commit {}: land_file refused: {error}",
                case.id, commit.label
            )
        });
    let seq = seq.unwrap_or_else(|| {
        panic!(
            "I1 witness case {}: commit {}: empty changeset produced no commit",
            case.id, commit.label
        )
    });
    assert_eq!(
        reply.branch.as_deref(),
        Some(commit.refname.as_str()),
        "I1 witness case {}: commit {}: landed branch",
        case.id,
        commit.label
    );
    assert_eq!(
        store.dag.live(&commit.refname).map(|r| r.tip),
        Some(Some(seq)),
        "I1 witness case {}: commit {}: ref tip after landing",
        case.id,
        commit.label
    );
    i1p_assert_expect(store, &case.id, commit, &binds, expect);
    seq
}

fn i1p_assert_heads(store: &Store, case: &I1pCase, labels: &BTreeMap<String, Option<u64>>) {
    let live_refs: Vec<String> = store.dag.live_refs().map(|r| r.name.clone()).collect();
    let expected_refs: Vec<String> = case.heads.iter().map(|h| h.refname.clone()).collect();
    assert_eq!(
        live_refs, expected_refs,
        "I1 witness case {}: live refs actual {live_refs:?} expected {expected_refs:?}",
        case.id
    );
    for head in &case.heads {
        let r = store.dag.live(&head.refname).unwrap_or_else(|| {
            panic!(
                "I1 witness case {}: head ref {} is not live",
                case.id, head.refname
            )
        });
        let expected_tip = *labels.get(&head.label).unwrap_or_else(|| {
            panic!(
                "I1 witness case {}: head {} names unknown label {}",
                case.id, head.refname, head.label
            )
        });
        assert_eq!(
            r.tip, expected_tip,
            "I1 witness case {}: head {} tip {:?} expected {:?} (label {})",
            case.id, head.refname, r.tip, expected_tip, head.label
        );
        let state = store.dag.state_at(r.tip, &store.alloc);
        let actual: Vec<(Nid, Uid, bool)> = state
            .nodes
            .iter()
            .map(|(n, node)| (*n, node.uid, node.live()))
            .collect();
        assert_eq!(
            actual,
            head.entries,
            "I1 witness case {}: head {} entries actual [{}] expected [{}]",
            case.id,
            head.refname,
            i1p_fmt_head_entries(&actual),
            i1p_fmt_head_entries(&head.entries)
        );
    }
}

fn i1p_run_case(case: &I1pCase) -> Store {
    let mut store = i1p_seed_store();
    let mut labels: BTreeMap<String, Option<u64>> = BTreeMap::new();
    labels.insert("base".into(), None);
    let mut ref_tip_label: BTreeMap<String, String> = BTreeMap::new();
    ref_tip_label.insert("main".into(), "base".into());
    for (ci, commit) in case.commits.iter().enumerate() {
        let parent_tip = *labels.get(&commit.parent).unwrap_or_else(|| {
            panic!(
                "I1 witness case {}: commit {}: unresolved parent {}",
                case.id, commit.label, commit.parent
            )
        });
        if let Some(tip_label) = ref_tip_label.get(&commit.refname) {
            assert_eq!(
                tip_label, &commit.parent,
                "I1 witness case {}: commit {} on {} must follow {}",
                case.id, commit.label, commit.refname, tip_label
            );
        } else {
            assert!(
                store.dag.live(&commit.refname).is_none(),
                "I1 witness case {}: ref {} already exists",
                case.id,
                commit.refname
            );
            i1p_add_ref(&mut store, &commit.refname, parent_tip);
        }
        let tip = store
            .dag
            .live(&commit.refname)
            .unwrap_or_else(|| {
                panic!(
                    "I1 witness case {}: ref {} is missing",
                    case.id, commit.refname
                )
            })
            .tip;
        assert_eq!(
            tip, parent_tip,
            "I1 witness case {}: commit {}: ref {} tip {:?} != parent {:?}",
            case.id, commit.label, commit.refname, tip, parent_tip
        );
        let seq = i1p_land_commit(&mut store, case, commit, &case.expect[ci], tip);
        labels.insert(commit.label.clone(), Some(seq));
        ref_tip_label.insert(commit.refname.clone(), commit.label.clone());
    }
    i1p_assert_heads(&store, case, &labels);
    store
}

fn i1p_assert_store(store: &Store, case: &I1pCase) {
    assert_eq!(
        store.next_id, case.store.next_id,
        "I1 witness case {}: final next-id actual {} expected {}",
        case.id, store.next_id, case.store.next_id
    );
    let actual_alloc: Vec<(Nid, Uid)> = store
        .alloc
        .rows
        .iter()
        .map(|(n, (u, ..))| (*n, *u))
        .collect();
    assert_eq!(
        actual_alloc,
        case.store.alloc,
        "I1 witness case {}: ALLOC actual [{}] expected [{}]",
        case.id,
        i1p_fmt_binds(&actual_alloc),
        i1p_fmt_binds(&case.store.alloc)
    );
    let actual_uidx: Vec<(Uid, Nid)> = store.alloc.uidx.iter().map(|(u, n)| (*u, *n)).collect();
    assert_eq!(
        actual_uidx,
        case.store.uidx,
        "I1 witness case {}: UIDX actual [{}] expected [{}]",
        case.id,
        i1p_fmt_uidx(&actual_uidx),
        i1p_fmt_uidx(&case.store.uidx)
    );
}

fn i1p_mutant_copy(store: &Store, mutant: &I1pMutant) -> Store {
    let mut copy = store.clone();
    copy.next_id = mutant.next_id;
    copy.alloc = AllocTable {
        rows: mutant
            .alloc
            .iter()
            .map(|(n, u)| (*n, (*u, Creator::default(), String::new(), 0)))
            .collect(),
        uidx: mutant.uidx.iter().map(|(u, n)| (*u, *n)).collect(),
        uids: mutant.alloc.iter().map(|(n, u)| (*n, *u)).collect(),
    };
    copy
}

fn i1p_assert_verdict(store: &Store, case: &I1pCase) {
    let legal = crate::inv::i1_ids_unique(&store.alloc, store.next_id);
    match case.verdict.legal.as_str() {
        "accept" => assert!(
            legal.is_ok(),
            "I1 witness case {}: legal store rejected by i1_ids_unique",
            case.id
        ),
        "reject" => assert!(
            legal.is_err(),
            "I1 witness case {}: legal store accepted by i1_ids_unique",
            case.id
        ),
        other => panic!(
            "I1 witness case {}: unknown legal verdict token {other}",
            case.id
        ),
    }
    let mut verdicts = case.verdict.mutants.iter();
    for mutant in &case.mutants {
        let (mid, token) = verdicts.next().unwrap_or_else(|| {
            panic!(
                "I1 witness case {}: missing verdict for mutant {}",
                case.id, mutant.id
            )
        });
        assert_eq!(
            mid, &mutant.id,
            "I1 witness case {}: verdict mutant id {mid} != {}",
            case.id, mutant.id
        );
        let copy = i1p_mutant_copy(store, mutant);
        let result = crate::inv::i1_ids_unique(&copy.alloc, copy.next_id);
        match token.as_str() {
            "accept" => assert!(
                result.is_ok(),
                "I1 witness case {}: mutant {} expected accept, predicate rejected",
                case.id,
                mutant.id
            ),
            "reject" => assert!(
                result.is_err(),
                "I1 witness case {}: mutant {} expected reject, predicate accepted",
                case.id,
                mutant.id
            ),
            other => panic!(
                "I1 witness case {}: mutant {}: unknown verdict token {other}",
                case.id, mutant.id
            ),
        }
    }
    assert!(
        verdicts.next().is_none(),
        "I1 witness case {}: extra verdict lines",
        case.id
    );
}

fn i1p_controls() {
    // (a) legal allocation tables in memory: the empty table and a small table built and landed by the model itself.
    let empty = AllocTable::default();
    assert!(
        crate::inv::i1_ids_unique(&empty, 1).is_ok(),
        "I1 controls: i1_ids_unique accepts an empty table at next-id 1"
    );

    // (c) the seed-store conditions are asserted by i1p_seed_store().
    let mut store = i1p_seed_store();
    let ctx = orch_on("main");
    let caller = store.resolve(&ctx, false).unwrap_or_else(|error| {
        panic!("I1 controls: resolve main: {error}");
    });
    let tip = store
        .dag
        .live("main")
        .expect("I1 controls: main is live at base")
        .tip;
    let mut cand = store.file_cand(&caller, tip);
    let u1 = Uid([0x11; 16]);
    let u2 = Uid([0x22; 16]);
    let n1 = cand
        .create(&store.alloc.uidx, u1, "task")
        .unwrap_or_else(|error| panic!("I1 controls: create 1: {error}"));
    let n2 = cand
        .create(&store.alloc.uidx, u2, "area")
        .unwrap_or_else(|error| panic!("I1 controls: create 2: {error}"));
    assert_ne!(n1, n2, "I1 controls: two fresh uids get distinct #N");
    let landing = Landing {
        caller: &caller,
        ctx: &ctx,
        key: None,
        payload: [0u8; 16],
        cmd: "FileAdd",
        origin: "file-verb",
        sym: "add".into(),
        yields: Vec::new(),
    };
    let (_reply, seq) = store
        .land_file(landing, cand, tip, "", 0)
        .unwrap_or_else(|error| panic!("I1 controls: land_file: {error}"));
    assert!(seq.is_some(), "I1 controls: the legal table lands a commit");
    assert_eq!(store.alloc.rows.len(), 2, "I1 controls: two ALLOC rows");
    assert_eq!(store.alloc.uidx.len(), 2, "I1 controls: two UIDX rows");
    assert!(
        crate::inv::i1_ids_unique(&store.alloc, store.next_id).is_ok(),
        "I1 controls: i1_ids_unique accepts the landed legal table"
    );

    // (b) violated bindings rejected in memory; only is_err() is asserted.
    let shared_uid = Uid([0x33; 16]);
    let mut rows = BTreeMap::new();
    rows.insert(Nid(1), (shared_uid, Creator::default(), String::new(), 0));
    rows.insert(Nid(2), (shared_uid, Creator::default(), String::new(), 0));
    let mut uidx = BTreeMap::new();
    uidx.insert(shared_uid, Nid(1));
    let mut uids = BTreeMap::new();
    uids.insert(Nid(1), shared_uid);
    uids.insert(Nid(2), shared_uid);
    let shared = AllocTable { rows, uidx, uids };
    assert!(
        crate::inv::i1_ids_unique(&shared, 3).is_err(),
        "I1 controls: two #N sharing one uid are rejected"
    );

    let mispointed_uid = Uid([0x44; 16]);
    let mut rows = BTreeMap::new();
    rows.insert(
        Nid(1),
        (mispointed_uid, Creator::default(), String::new(), 0),
    );
    let mut uidx = BTreeMap::new();
    uidx.insert(mispointed_uid, Nid(2));
    let mut uids = BTreeMap::new();
    uids.insert(Nid(1), mispointed_uid);
    let mispointed = AllocTable { rows, uidx, uids };
    assert!(
        crate::inv::i1_ids_unique(&mispointed, 3).is_err(),
        "I1 controls: a UIDX row pointing at another #N is rejected"
    );

    let at_uid = Uid([0x55; 16]);
    let mut rows = BTreeMap::new();
    rows.insert(Nid(1), (at_uid, Creator::default(), String::new(), 0));
    let mut uidx = BTreeMap::new();
    uidx.insert(at_uid, Nid(1));
    let mut uids = BTreeMap::new();
    uids.insert(Nid(1), at_uid);
    let at_next_id = AllocTable { rows, uidx, uids };
    assert!(
        crate::inv::i1_ids_unique(&at_next_id, 1).is_err(),
        "I1 controls: a #N at next-id is rejected"
    );

    let beyond_uid = Uid([0x66; 16]);
    let mut rows = BTreeMap::new();
    rows.insert(Nid(3), (beyond_uid, Creator::default(), String::new(), 0));
    let mut uidx = BTreeMap::new();
    uidx.insert(beyond_uid, Nid(3));
    let mut uids = BTreeMap::new();
    uids.insert(Nid(3), beyond_uid);
    let beyond_next_id = AllocTable { rows, uidx, uids };
    assert!(
        crate::inv::i1_ids_unique(&beyond_next_id, 2).is_err(),
        "I1 controls: a #N beyond next-id is rejected"
    );

    // (d) literal in-memory parser controls: one record that parses and one the parser rejects.
    let good = "ctl1 main base create 00112233445566778899aabbccddeeff task random";
    assert!(
        i1p_parse_commit(good).is_ok(),
        "I1 controls: parser accepts a legal commit record"
    );
    let bad = "ctl1 main base create 00112233445566778899aabbccddeeff task bogus";
    assert!(
        i1p_parse_commit(bad).is_err(),
        "I1 controls: parser rejects an illegal commit record"
    );
}

#[test]
fn i1_ids_unique_independent_fixture() {
    i1p_controls();
    let bytes = i1p_read_fixture();
    let text = i1p_check_framing(&bytes);
    let fixture = i1p_parse(&text);
    assert_eq!(
        fixture.cases.len(),
        I1P_CASES.len(),
        "I1 witness: case count"
    );
    for case in &fixture.cases {
        let store = i1p_run_case(case);
        i1p_assert_store(&store, case);
        i1p_assert_verdict(&store, case);
    }
}
