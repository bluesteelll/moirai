//! The refusals and records of the write path against their tables: the code-specific keys of [LQ/errors §5.7] and
//! [F19 §10.3], `IF TIP` ([API §9.1]), message normalisation ([F07 §5]), `Init`'s configuration ([API §8.1];
//! [CFG §7.6]), the lease records' `claimed_hlc` and `root_session` ([F11 §6]; [API §10.1]), the order of the role and
//! invariant checks (WR-009 to WR-011) and the context resolution's warnings (CX-7).

use super::*;
use crate::api::{
    Data, Door, Meta, QueryInput, RuntimeSnap, SnapNode, Snapshot, normalize_message,
};
use crate::dag::{Commit, MoveReason, Provenance, Ref, RefKind, RefMove};
use crate::derived::Index;
use crate::err::Kv;
use crate::links::{EnvGitCommit, EnvHead};
use crate::lq::ctx::{Params, Value as P};
use crate::lq::eval::view::{Ev, ViewKind};
use crate::lq::eval::{Ablations, Mode, V, at_rev};
use crate::markers::MKind;
use crate::r4::tree::TreeOp;
use crate::state::{Aspect, EdgeKey, EdgeProps, KState, KVal, Key, State, Tomb};
use crate::value::{Algo, Uid, Value, blake3_128};

fn code(r: &Reply) -> Option<&str> {
    r.error.as_ref().map(|e| e.code.as_str())
}

fn keys(r: &Reply) -> Vec<&str> {
    r.error.as_ref().map(|e| e.key_names()).unwrap_or_default()
}

/// #1 `A` with its child #2 `B`, and #3 `C`, in commit 1.
fn base_block(s: &mut S) {
    s.ok(
        tx(vec![
            task("a", "A"),
            child("b", "B", Target::Var("a".into())),
            task("c", "C"),
        ]),
        orch(),
    );
}

/// d0 through d12 form a chain at depths 0 through 12. Outer is its own root.
pub(super) fn i4_depth_twelve_forest() -> (S, [Nid; 13], Nid) {
    let mut s = S::base();
    let mut stmts = vec![task("d0", "d0")];
    for depth in 1..=12 {
        let name = format!("d{depth}");
        stmts.push(child(&name, &name, Target::Var(format!("d{}", depth - 1))));
    }
    stmts.push(task("outer", "outer"));
    s.ok(tx(stmts), orch());

    let chain = std::array::from_fn(|depth| Nid(depth as u32 + 1));
    let outer = Nid(14);
    let view = i4_view(&mut s, "main");
    assert_eq!(view.nodes.len(), chain.len() + 1);
    let parent_of = |id| {
        let node = &view.nodes.iter().find(|row| row.id == id).unwrap().node;
        assert!(node.live());
        node.parent
    };
    assert_eq!(parent_of(outer), None);
    assert_eq!(parent_of(chain[0]), None);
    for pair in chain.windows(2) {
        assert_eq!(parent_of(pair[1]), Some(pair[0]), "parent of {}", pair[1]);
    }
    (s, chain, outer)
}

fn i4_view(s: &mut S, branch: &str) -> Box<Snapshot> {
    let reply = s.ok(
        Cmd::State {
            ref_: Some(branch.into()),
            at: None,
            parts: None,
        },
        orch(),
    );
    let Data::State(view) = reply.data else {
        panic!("expected a snapshot for {branch}");
    };
    view
}

fn i4_fork(s: &mut S, branch: &str) -> Ctx {
    let reply = s.ok(
        Cmd::BranchCreate {
            name: branch.into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    let Data::BranchCreate(_, _, RefKind::Work, Some(_)) = reply.data else {
        panic!("expected a work ref for the I4 probe");
    };
    orch_on(branch)
}

// The typed creation maps to CREATE and SET body, shifting the following LQ statement number.
fn i4_create_with_body() -> Stmt {
    Stmt::Create {
        name: Some("extra".into()),
        kind: "task".into(),
        fields: vec![("title".into(), t("independent root"))],
        body: Some("ordinary body text".into()),
        under: None,
        position: None,
        edges_out: vec![],
        edges_in: vec![],
    }
}

fn i4_move_refusal_detail(s: &mut S, branch: &str, command: Cmd, ctx: Ctx) -> String {
    let before = i4_view(s, branch);
    let live_ref = s.st.dag.live(branch).unwrap().clone();
    let counters = (s.st.commit_seq, s.st.next_id);

    let reply = s.refused(command, ctx, "E405");
    assert_eq!((reply.exit, reply.commit, reply.rev_new), (6, None, None));
    assert!(reply.diff.is_empty());
    let error = reply.error.unwrap();
    assert_eq!(error.exit, 6);
    assert_eq!(
        error.keys,
        vec![
            ("statement".into(), Kv::Int(3)),
            ("written".into(), Kv::Bool(false)),
        ]
    );
    assert_eq!(i4_view(s, branch), before);
    assert_eq!(s.st.dag.live(branch), Some(&live_ref));
    assert_eq!((s.st.commit_seq, s.st.next_id), counters);
    error.detail
}

/// [F13] EP-W4 and I4: a later detach cannot repair a Create that first makes depth 13.
#[test]
fn i4_create_refuses_before_later_detach() {
    let (mut s, chain, _) = i4_depth_twelve_forest();
    let deep = i4_fork(&mut s, "lane/deep");
    let shallow = i4_fork(&mut s, "lane/shallow");
    let create_then_detach = |parent| {
        tx(vec![
            Stmt::Create {
                name: Some("new".into()),
                kind: "task".into(),
                fields: vec![("title".into(), t("new root"))],
                body: None,
                under: Some(Target::Id(parent)),
                position: None,
                edges_out: vec![],
                edges_in: vec![],
            },
            Stmt::Move {
                target: Target::Var("new".into()),
                under: None,
                position: None,
            },
        ])
    };

    let before = i4_view(&mut s, "lane/deep");
    let new_id = Nid(s.st.next_id);
    let landed = s.ok(create_then_detach(chain[11]), shallow);
    let mut after = i4_view(&mut s, "lane/shallow");
    assert_eq!(
        after.commit,
        Some(landed.commit.expect("the new root lands"))
    );
    let new_index = after.nodes.iter().position(|row| row.id == new_id).unwrap();
    let root = after.nodes.remove(new_index).node;
    assert!(root.live());
    assert_eq!((root.parent, root.order), (None, None));
    assert_eq!(root.fields["title"], Value::Text("new root".into()));
    assert_eq!(after.nodes, before.nodes);

    let next_id = s.st.next_id;
    let commit_seq = s.st.commit_seq;
    let reply = s.refused(create_then_detach(chain[12]), deep, "E405");
    assert_eq!((reply.exit, reply.commit), (6, None));
    assert_eq!((s.st.commit_seq, s.st.next_id), (commit_seq, next_id));
    assert_eq!(i4_view(&mut s, "lane/deep"), before);
}

/// [F13] EP-W4 and I4: a later detach cannot repair a Move that first makes depth 13.
#[test]
fn i4_move_refuses_before_later_detach() {
    let (mut s, chain, outer) = i4_depth_twelve_forest();
    let work = i4_fork(&mut s, "lane/depth");
    let move_outer = |parent: Option<Nid>| Stmt::Move {
        target: Target::Id(outer),
        under: parent.map(Target::Id),
        position: None,
    };
    let move_then_detach = |parent| tx(vec![move_outer(Some(parent)), move_outer(None)]);

    let before = i4_view(&mut s, "lane/depth");
    let commit_seq = s.st.commit_seq;
    let legal = s.ok(move_then_detach(chain[11]), work.clone());
    assert_eq!((legal.outcome, legal.exit), (Outcome::Ok, 0));
    assert_eq!(s.st.commit_seq, commit_seq);
    assert_eq!(i4_view(&mut s, "lane/depth"), before);

    let immediate = i4_move_refusal_detail(
        &mut s,
        "lane/depth",
        tx(vec![
            i4_create_with_body(),
            move_outer(Some(chain[12])),
            move_outer(None),
        ]),
        work,
    );

    let deferred = i4_fork(&mut s, "lane/deferred-depth");
    let attached = Nid(s.st.next_id);
    s.ok(
        tx(vec![child("attached", "attached child", Target::Id(outer))]),
        deferred.clone(),
    );
    let view = i4_view(&mut s, "lane/deferred-depth");
    let attached_node = &view
        .nodes
        .iter()
        .find(|row| row.id == attached)
        .unwrap()
        .node;
    assert!(attached_node.live());
    assert_eq!(attached_node.parent, Some(outer));

    let deferred = i4_move_refusal_detail(
        &mut s,
        "lane/deferred-depth",
        tx(vec![move_outer(Some(chain[11])), i4_create_with_body()]),
        deferred,
    );
    let depth = "statement 3: forest depth 12 (I4) would be violated";
    assert_eq!(
        (immediate.as_str(), deferred.as_str()),
        (depth, depth),
        "immediate and deferred parent-depth primaries"
    );
}

#[test]
fn i4_move_reports_parent_cycle() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("root", "root"),
            child("child", "child", Target::Var("root".into())),
        ]),
        orch(),
    );
    let work = i4_fork(&mut s, "lane/parent-cycle");
    let view = i4_view(&mut s, "lane/parent-cycle");
    let root = Nid(1);
    let child = Nid(2);
    assert_eq!(view.nodes.len(), 2);
    let parent_of = |id| {
        let node = &view.nodes.iter().find(|row| row.id == id).unwrap().node;
        assert!(node.live());
        node.parent
    };
    assert_eq!(parent_of(root), None);
    assert_eq!(parent_of(child), Some(root));

    let detail = i4_move_refusal_detail(
        &mut s,
        "lane/parent-cycle",
        tx(vec![
            i4_create_with_body(),
            Stmt::Move {
                target: Target::Id(root),
                under: Some(Target::Id(child)),
                position: None,
            },
        ]),
        work,
    );
    assert_eq!(
        detail,
        "statement 3: forest without cycles (I4) would be violated"
    );
}

#[test]
fn derived_rows_cache_matches_current_tip_after_child_finishes() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("parent", "Parent"),
            child("child", "Child", Target::Var("parent".into())),
        ]),
        orch(),
    );
    let parent = Nid(1);
    let child = Nid(2);
    let claim = s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(child)],
            next: false,
            scope: None,
            role: None,
            agent: None,
            ttl: None,
            start: false,
            run: None,
            session: false,
        },
        orch(),
    );
    let lease = claim.yields[0].rows[0]
        .iter()
        .find(|(key, _)| key == "lease")
        .expect("the child claim grants a lease")
        .1
        .clone();

    let before_tip = s.st.dag.live("main").unwrap().tip.unwrap();
    let before_state = s.st.dag.state_from_scratch(Some(before_tip), &s.st.alloc);
    let parent_before = before_state
        .live(parent)
        .expect("live parent before completion");
    assert_eq!(parent_before.status, "open");
    assert!(!parent_before.fields.contains_key("done"));
    let child_before = before_state
        .live(child)
        .expect("live child before completion");
    assert_eq!(child_before.status, "open");
    let before =
        s.st.rows
            .get(&before_tip)
            .expect("cached rows before completion");
    let parent_before = &before[&parent];
    assert_eq!(parent_before.children_total, 1);
    assert_eq!(parent_before.children_done, 0);
    assert!(!parent_before.ready_to_close);

    let completion = s.ok(
        Cmd::Complete {
            id: Target::Id(child),
            outcome: "done".into(),
            summary: "Finished the child task".into(),
            evidence: vec![],
            move_lease: None,
        },
        Ctx {
            lease: Some(lease),
            ..Default::default()
        },
    );
    let tip = completion
        .commit
        .expect("child completion creates a commit");
    assert!(tip > before_tip);
    assert_eq!(s.st.dag.live("main").unwrap().tip, Some(tip));
    let commit = &s.st.dag.commits[&tip];
    assert_eq!(commit.parents.as_slice(), &[before_tip]);

    let state = s.st.dag.state_from_scratch(Some(tip), &s.st.alloc);
    let child_after = state.live(child).expect("live child after completion");
    assert_eq!(child_after.status, "done");
    assert_eq!(child_after.resolution, "completed");
    let child_status = Key::Node(child, Aspect::Status);
    let before_status = before_state.kstate(&child_status);
    let after_status = state.kstate(&child_status);
    assert_ne!(before_status, after_status);
    assert_eq!(
        commit.changeset.get(&child_status),
        Some(&(before_status, after_status)),
        "child completion must record the replayed child status transition"
    );

    let parent_after = state.live(parent).expect("live parent after completion");
    assert_eq!(parent_after.status, "open");
    assert!(!parent_after.fields.contains_key("done"));

    let cached =
        s.st.rows
            .get(&tip)
            .expect("cached rows at the new tip")
            .as_ref();
    let parent_after = &cached[&parent];
    assert_eq!(
        parent_after.children_done, 1,
        "completed children at the new tip"
    );
    assert!(parent_after.ready_to_close);

    assert_eq!(cached, &crate::derived::recompute_all(&state));
    assert!(
        !commit
            .changeset
            .contains_key(&Key::Node(parent, Aspect::Status)),
        "child completion must not record a parent status key"
    );
    assert!(
        !commit
            .changeset
            .contains_key(&Key::Node(parent, Aspect::Field("done".into()))),
        "child completion must not record a parent done field key"
    );
}

/// [F13 §3.2] I5′: the direct parent completes a three-task cycle in an ordinary write.
#[test]
fn i5_a_direct_parent_completes_an_ordinary_precedence_cycle() {
    let (parent, leaf, blocker, verdict) = (Nid(1), Nid(2), Nid(3), Nid(4));
    let mut attached = S::base();
    attached.ok(
        tx(vec![
            task("p", "Parent"),
            child("d", "Leaf", Target::Var("p".into())),
            task("x", "Blocker"),
            node(
                "v",
                "verdict",
                &[("title", t("Review")), ("outcome", t("fail_fixable"))],
            ),
        ]),
        orch(),
    );
    attached.ok(
        tx(vec![
            link(verdict.0, "gates", parent.0),
            link(parent.0, "blocks", blocker.0),
        ]),
        orch(),
    );

    let snapshot = |s: &S| s.st.snapshot("main", s.st.dag.live("main").unwrap().tip);
    let assert_graph = |view: &Snapshot, leaf_parent, closing: bool| {
        assert_eq!(view.nodes.len(), 4);
        for (id, kind, under, edge) in [
            (parent, "task", None, Some(("blocks", blocker))),
            (leaf, "task", leaf_parent, None),
            (blocker, "task", None, closing.then_some(("blocks", leaf))),
            (verdict, "verdict", None, Some(("gates", parent))),
        ] {
            let node = &view.nodes.iter().find(|row| row.id == id).unwrap().node;
            assert!(node.live(), "{id} in the committed graph");
            assert_eq!(node.kind, kind, "{id} kind");
            assert_eq!(node.parent, under, "{id} parent");
            assert_eq!(node.out.len(), usize::from(edge.is_some()), "{id} links");
            if let Some((kind, dst)) = edge {
                assert_eq!(
                    node.out.get(&EdgeKey {
                        kind: kind.into(),
                        dst,
                        disc: None,
                    }),
                    Some(&EdgeProps::default()),
                    "{id} {kind} {dst}"
                );
            }
        }
    };
    let before = snapshot(&attached);
    let before_ref = attached.st.dag.live("main").unwrap().clone();
    // Both block targets are leaves, so neither block contributes implied edges.
    assert_graph(&before, Some(parent), false);

    let closing_block = || tx(vec![link(blocker.0, "blocks", leaf.0)]);
    let mut detached = S {
        st: attached.st.clone(),
    };
    assert_eq!(snapshot(&detached), before);
    let moved = detached.ok(
        tx(vec![Stmt::Move {
            target: Target::Id(leaf),
            under: None,
            position: None,
        }]),
        orch(),
    );
    let detached_before = snapshot(&detached);
    let moved_tip = moved.commit.unwrap();
    assert_eq!((moved.outcome, moved.exit), (Outcome::Ok, 0));
    assert_eq!(moved.rev, before.commit);
    assert!(Some(moved_tip) > before.commit);
    assert_eq!(detached_before.commit, Some(moved_tip));
    assert!(moved.diff.keys().eq([&Key::Node(leaf, Aspect::Hierarchy)]));
    assert_graph(&detached_before, None, false);

    let landed = detached.ok(closing_block(), orch());
    let after = snapshot(&detached);
    let landed_tip = landed.commit.unwrap();
    assert_eq!((landed.outcome, landed.exit), (Outcome::Ok, 0));
    assert_eq!(landed.rev, Some(moved_tip));
    assert!(landed_tip > moved_tip);
    assert_eq!(landed.rev_new, Some(landed_tip));
    assert_eq!(after.commit, Some(landed_tip));
    let closing_edge = Key::Node(
        blocker,
        Aspect::Edge(EdgeKey {
            kind: "blocks".into(),
            dst: leaf,
            disc: None,
        }),
    );
    assert!(landed.diff.keys().eq([&closing_edge]));
    assert_graph(&after, None, true);

    let refusal = attached.run(closing_block(), orch());
    assert_eq!(
        refusal.outcome,
        Outcome::Refused,
        "attached write after the detached control committed at s{landed_tip}: exit={}, commit={:?}",
        refusal.exit,
        refusal.commit
    );
    assert_eq!(refusal.exit, 6);
    assert_eq!((refusal.commit, refusal.rev_new), (None, None));
    let error = refusal.error.unwrap();
    assert_eq!(error.code, "E405");
    assert_eq!(error.get("statement"), Some(&Kv::Int(1)));
    assert_eq!(error.get("written"), Some(&Kv::Bool(false)));

    let uid = |id| {
        before
            .nodes
            .iter()
            .find(|row| row.id == id)
            .unwrap()
            .node
            .uid
    };
    let (src, kind, dst) = [
        (leaf, "parent", parent),
        (parent, "blocks", blocker),
        (blocker, "blocks", leaf),
    ]
    .into_iter()
    .min_by_key(|&(src, kind, dst)| (uid(src), kind, uid(dst)))
    .unwrap();
    assert_eq!(
        error.detail,
        format!("Cycle: {src} {kind} {dst} closes a cycle of the precedence graph (I5′)")
    );
    assert_eq!(*attached.st.dag.live("main").unwrap(), before_ref);
    assert_eq!(snapshot(&attached), before);
}

#[test]
fn i5_subtree_move_rederives_descendant_blockers() {
    use crate::api::{SnapNode, Snapshot};

    fn read_main(s: &mut S) -> Box<Snapshot> {
        let reply = s.ok(
            Cmd::State {
                ref_: Some("main".into()),
                at: None,
                parts: None,
            },
            Ctx::default(),
        );
        let Data::State(snapshot) = reply.data else {
            panic!("expected a State snapshot");
        };
        snapshot
    }

    fn observed(snapshot: &Snapshot, id: u32) -> &SnapNode {
        snapshot.nodes.iter().find(|n| n.id == Nid(id)).unwrap()
    }

    let mut s = S::base();
    let (parent, child_id, subtree, descendant) = (1, 2, 3, 4);
    s.ok(
        tx(vec![
            task("p", "Parent"),
            child("c", "Remaining child", Target::Var("p".into())),
            child("b", "Moved subtree", Target::Var("p".into())),
            child("x", "Descendant", Target::Var("b".into())),
        ]),
        orch(),
    );
    // X is inside P's subtree, so X blocks P without an inherited edge to C.
    s.ok(
        tx(vec![
            link(descendant, "blocks", parent),
            link(child_id, "blocks", descendant),
        ]),
        orch(),
    );
    let before = read_main(&mut s);
    let p_before = observed(&before, parent);
    let c_before = observed(&before, child_id);
    let b_before = observed(&before, subtree);
    let x_before = observed(&before, descendant);
    assert_eq!(
        (
            c_before.node.parent,
            b_before.node.parent,
            x_before.node.parent
        ),
        (Some(Nid(parent)), Some(Nid(parent)), Some(Nid(subtree)))
    );
    let blocks = |node: &SnapNode, dst| {
        node.node
            .out
            .keys()
            .any(|k| k.kind == "blocks" && k.dst == Nid(dst))
    };
    assert!(blocks(x_before, parent));
    assert!(blocks(c_before, descendant));
    assert_eq!(p_before.derived.as_ref().unwrap().open_blockers_exo, 0);
    assert!(!c_before.derived.as_ref().unwrap().blocked);

    let move_to_root = || {
        tx(vec![Stmt::Move {
            target: Target::Id(Nid(subtree)),
            under: None,
            position: None,
        }])
    };
    // Moving B out makes X block C by inheritance, while C still blocks X.
    let refusal = s.refused(move_to_root(), orch(), "E405");
    assert!(
        refusal
            .error
            .unwrap()
            .detail
            .contains("precedence graph (I5′)"),
        "expected the precedence cycle refusal"
    );
    assert_eq!(
        read_main(&mut s),
        before,
        "refused subtree move preserves the observed tip, hierarchy and links"
    );

    let unlink = s.ok(
        tx(vec![Stmt::Unlink {
            src: Target::Id(Nid(child_id)),
            kind: "blocks".into(),
            dst: Target::Id(Nid(descendant)),
        }]),
        orch(),
    );
    let moved = s.ok(move_to_root(), orch());
    let after = read_main(&mut s);
    let p_after = observed(&after, parent);
    let c_after = observed(&after, child_id);
    let b_after = observed(&after, subtree);
    let x_after = observed(&after, descendant);
    assert!(after.commit > unlink.commit);
    assert_eq!(after.commit, moved.commit);
    assert_eq!(
        (
            c_after.node.parent,
            b_after.node.parent,
            x_after.node.parent
        ),
        (Some(Nid(parent)), None, Some(Nid(subtree))),
        "the committed move keeps X under B"
    );
    assert_eq!(x_after.node.out, x_before.node.out);
    assert!(!blocks(c_after, descendant));
    assert_eq!(p_after.derived.as_ref().unwrap().open_blockers_exo, 1);
    let c_derived = c_after.derived.as_ref().unwrap();
    assert_eq!(c_derived.open_blockers, 0);
    assert!(c_derived.blocked, "C inherits X's blocker after the move");
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum I5Role {
    P,
    C,
    B,
    X,
}

impl I5Role {
    const ALL: [Self; 4] = [Self::P, Self::C, Self::B, Self::X];
    const TITLES: [&str; 4] = ["Parent", "Remaining child", "Moved subtree", "Descendant"];
}

const I5_NONLEAF: &str = "I5 non-leaf fixture";
const I5_DEEP_LINK: &str = "I5 deep-link fixture";

struct I5Record<'a> {
    fixture: &'static str,
    line: usize,
    tokens: Vec<&'a str>,
}

impl<'a> I5Record<'a> {
    fn new(fixture: &'static str, line: usize, text: &'a str) -> Self {
        assert!(
            !text.is_empty() && text.len() <= 64,
            "{fixture} line {line}: expected 1–64 bytes"
        );
        let tokens: Vec<_> = text.split(' ').collect();
        assert!(
            tokens.iter().all(|token| !token.is_empty()),
            "{fixture} line {line}: expected single spaces between fields"
        );
        Self {
            fixture,
            line,
            tokens,
        }
    }

    fn tail(&self, prefix: &[&str]) -> &[&'a str] {
        assert!(
            self.tokens.starts_with(prefix),
            "{} line {}: expected prefix {prefix:?}",
            self.fixture,
            self.line
        );
        &self.tokens[prefix.len()..]
    }

    fn fields<const N: usize>(&self, prefix: &[&str]) -> [&'a str; N] {
        self.tail(prefix).try_into().unwrap_or_else(|_| {
            panic!(
                "{} line {}: expected {N} fields after {prefix:?}",
                self.fixture, self.line
            )
        })
    }

    fn role(&self, field: &str, token: &str) -> I5Role {
        match token {
            "P" => I5Role::P,
            "C" => I5Role::C,
            "B" => I5Role::B,
            "X" => I5Role::X,
            _ => panic!(
                "I5 non-leaf fixture line {} {field}: invalid role {token:?}",
                self.line
            ),
        }
    }

    fn parent(&self, field: &str, token: &str) -> Option<I5Role> {
        (token != "-").then(|| self.role(field, token))
    }

    fn number(&self, field: &str, token: &str) -> u8 {
        assert!(
            (token == "0" || !token.starts_with('0')) && token.bytes().all(|b| b.is_ascii_digit()),
            "{} line {} {field}: invalid decimal {token:?}",
            self.fixture,
            self.line
        );
        token.parse().unwrap_or_else(|_| {
            panic!(
                "{} line {} {field}: expected a number in 0–255",
                self.fixture, self.line
            )
        })
    }

    fn boolean(&self, field: &str, token: &str) -> bool {
        match token {
            "true" => true,
            "false" => false,
            _ => panic!(
                "{} line {} {field}: invalid Boolean {token:?}",
                self.fixture, self.line
            ),
        }
    }

    fn literal(&self, field: &str, token: &str, expected: &str) {
        assert_eq!(
            token, expected,
            "{} line {} {field}",
            self.fixture, self.line
        );
    }
}

struct I5Projection {
    parents: [Option<I5Role>; 4],
    blocks: Vec<(I5Role, I5Role)>,
    blockers: [(u8, u8, bool); 3],
}

impl I5Projection {
    fn parse(phase: &str, records: [&I5Record<'_>; 3]) -> Self {
        let [parents, blocks, blockers] = records;
        let parent_slots = parents.fields::<4>(&[phase, "parents"]);
        let parents = std::array::from_fn(|i| {
            parents.parent(
                ["P parent", "C parent", "B parent", "X parent"][i],
                parent_slots[i],
            )
        });
        let edges: Vec<_> = blocks
            .tail(&[phase, "blocks"])
            .iter()
            .map(|pair| {
                let (src, dst) = pair.split_once(':').unwrap_or_else(|| {
                    panic!(
                        "I5 non-leaf fixture line {} blocks: expected src:dst in {pair:?}",
                        blocks.line
                    )
                });
                (
                    blocks.role("block source", src),
                    blocks.role("block destination", dst),
                )
            })
            .collect();
        assert!(
            edges.windows(2).all(|pair| pair[0] < pair[1]),
            "I5 non-leaf fixture line {} blocks: expected unique pairs in P, C, B, X order",
            blocks.line
        );
        let triples = blockers.fields::<9>(&[phase, "blockers"]);
        let blockers = std::array::from_fn(|i| {
            let role = ["P", "C", "X"][i];
            let j = 3 * i;
            (
                blockers.number(&format!("{role} direct blockers"), triples[j]),
                blockers.number(&format!("{role} exogenous blockers"), triples[j + 1]),
                blockers.boolean(&format!("{role} blocked"), triples[j + 2]),
            )
        });
        Self {
            parents,
            blocks: edges,
            blockers,
        }
    }

    fn assert_matches(&self, phase: &str, snapshot: &Snapshot, bindings: &I5Bindings) {
        use I5Role::{C, P, X};

        let nodes = bindings.nodes(snapshot);
        let mut blocks = Vec::new();
        for (role, row) in I5Role::ALL.into_iter().zip(nodes) {
            assert_eq!(
                row.node.parent.map(|id| bindings.role(id)),
                self.parents[role as usize],
                "{phase} {role:?} parent"
            );
            for (edge, props) in &row.node.out {
                assert_eq!(edge.kind, "blocks", "{phase} {role:?} edge kind");
                assert_eq!(edge.disc, None, "{phase} {role:?} blocks discriminator");
                assert_eq!(
                    *props,
                    EdgeProps::default(),
                    "{phase} {role:?} blocks properties"
                );
                blocks.push((role, bindings.role(edge.dst)));
            }
        }
        blocks.sort_unstable();
        assert_eq!(blocks, self.blocks, "{phase} stored blocks");
        for (role, (direct, exogenous, blocked)) in [P, C, X].into_iter().zip(self.blockers) {
            let row = nodes[role as usize]
                .derived
                .as_ref()
                .expect("live Task derived row");
            assert_eq!(
                row.open_blockers,
                u32::from(direct),
                "{phase} {role:?} direct blockers"
            );
            assert_eq!(
                row.open_blockers_exo,
                u32::from(exogenous),
                "{phase} {role:?} exogenous blockers"
            );
            assert_eq!(row.blocked, blocked, "{phase} {role:?} blocked");
        }
    }
}

struct I5Advance {
    global: u8,
    next_ref: u8,
}

impl I5Advance {
    fn parse(record: &I5Record<'_>, global: &str, next_ref: &str) -> Self {
        Self {
            global: record.number("global sequence delta", global),
            next_ref: record.number("next ref sequence delta", next_ref),
        }
    }

    fn assert_matches(&self, phase: &str, before: &I5View, after: &I5View) {
        assert_eq!(
            after
                .runtime
                .counters
                .0
                .checked_sub(before.runtime.counters.0),
            Some(u64::from(self.global)),
            "{phase} global sequence delta"
        );
        assert_eq!(
            after
                .main()
                .ref_seq_next
                .checked_sub(before.main().ref_seq_next),
            Some(u64::from(self.next_ref)),
            "{phase} next ref sequence delta"
        );
    }
}

struct I5Refusal {
    code: String,
    exit: u8,
    statement: u8,
    written: bool,
    advance: I5Advance,
}

impl I5Refusal {
    fn parse(phase: &str, record: &I5Record<'_>) -> Self {
        let [
            code,
            exit,
            statement,
            written,
            rule,
            commit,
            global,
            next_ref,
        ] = record.fields(&[phase]);
        assert!(
            code.len() == 4
                && code.starts_with('E')
                && code.as_bytes()[1..].iter().all(u8::is_ascii_digit),
            "{} line {} error code: expected E and three digits",
            record.fixture,
            record.line
        );
        record.literal("rule", rule, "acyclic-precedence");
        record.literal("commit", commit, "no-commit");
        let statement = record.number("statement", statement);
        assert!(
            statement > 0,
            "{} line {} statement: expected a positive ordinal",
            record.fixture,
            record.line
        );
        Self {
            code: code.into(),
            exit: record.number("exit", exit),
            statement,
            written: record.boolean("written", written),
            advance: I5Advance::parse(record, global, next_ref),
        }
    }

    fn assert_matches(&self, phase: &str, reply: &Reply) {
        assert_eq!(
            reply.outcome,
            Outcome::Refused,
            "{phase}: exit={}, commit={:?}",
            reply.exit,
            reply.commit
        );
        assert_eq!(reply.exit, self.exit, "refusal exit");
        let error = reply.error.as_ref().expect("typed I5′ refusal");
        assert_eq!(error.code, self.code, "refusal code");
        assert_eq!(
            error.get("statement"),
            Some(&Kv::Int(i64::from(self.statement)))
        );
        assert_eq!(error.get("written"), Some(&Kv::Bool(self.written)));
        assert!(
            error.detail.starts_with("Cycle: ")
                && error
                    .detail
                    .ends_with(" closes a cycle of the precedence graph (I5′)"),
            "ordinary acyclic-precedence rule: {}",
            error.detail
        );
        assert_eq!((reply.commit, reply.rev_new), (None, None), "no-commit");
        assert!(reply.diff.is_empty(), "refusal diff");
    }
}

struct I5Landing {
    outcome: Outcome,
    kind: &'static str,
    exit: u8,
    advance: I5Advance,
}

impl I5Landing {
    fn parse(phase: &str, record: &I5Record<'_>) -> Self {
        let [outcome, kind, exit, global, next_ref] = record.fields(&[phase]);
        record.literal("outcome", outcome, "ok");
        record.literal("commit kind", kind, "ordinary");
        Self {
            outcome: Outcome::Ok,
            kind: "ordinary",
            exit: record.number("exit", exit),
            advance: I5Advance::parse(record, global, next_ref),
        }
    }

    fn assert_matches<'a>(
        &self,
        phase: &str,
        reply: &Reply,
        before: &I5View,
        after: &'a I5View,
    ) -> &'a Commit {
        assert_eq!(
            reply.outcome, self.outcome,
            "{phase} outcome: {:?}",
            reply.error
        );
        assert_eq!(reply.exit, self.exit, "{phase} exit");
        assert_eq!(reply.error, None, "{phase} error");
        let previous = before.snapshot.commit.expect("previous main commit");
        assert_eq!(reply.rev, Some(previous), "{phase} previous reply tip");
        assert_eq!(
            before.main().tip,
            Some(previous),
            "{phase} previous main tip"
        );

        assert_eq!(
            after.commits.len(),
            before.commits.len() + 1,
            "{phase} one History append"
        );
        let (commit, earlier) = after.commits.split_last().unwrap();
        assert_eq!(earlier, before.commits, "{phase} earlier commits");
        assert_eq!(after.moves, before.moves, "{phase} History noncommit moves");
        assert_eq!(
            after.runtime.moves, before.runtime.moves,
            "{phase} Runtime noncommit moves"
        );
        assert_eq!(commit.kind, self.kind, "{phase} commit kind");
        assert_eq!(commit.provenance, Provenance::Local, "{phase} provenance");
        assert_eq!(commit.parents, [previous], "{phase} commit parent");
        assert_eq!(
            commit.seq, after.runtime.counters.0,
            "{phase} global sequence"
        );
        assert_eq!(
            commit.ref_seq,
            before.main().ref_seq_next,
            "{phase} commit ref sequence"
        );

        let tip = Some(commit.seq);
        assert_eq!(reply.commit, tip, "{phase} reply commit");
        assert_eq!(reply.rev_new, tip, "{phase} new reply tip");
        assert_eq!(after.snapshot.commit, tip, "{phase} State tip");
        let main = after.main();
        assert_eq!(main.tip, tip, "{phase} main ref tip");
        assert_eq!(main.id, before.main().id, "{phase} main ref identity");
        assert_eq!(commit.ref_id, main.id, "{phase} commit ref identity");

        let (last_move, earlier_moves) = main.moves.split_last().expect("commit reflog entry");
        assert_eq!(
            earlier_moves,
            before.main().moves,
            "{phase} one reflog append"
        );
        assert_eq!(
            last_move.reason,
            MoveReason::Commit,
            "{phase} reflog reason"
        );
        assert_eq!(
            (last_move.old, last_move.new),
            (Some(previous), tip),
            "{phase} reflog tips"
        );
        self.advance.assert_matches(phase, before, after);
        commit
    }
}

struct I5ParentDelta {
    node: I5Role,
    old: Option<I5Role>,
    new: Option<I5Role>,
}

struct I5Fixture {
    checkpoint: I5Projection,
    refusal: I5Refusal,
    unlink: I5Landing,
    unlinked: I5Projection,
    relocate: I5Landing,
    moved: I5Projection,
    delta: I5ParentDelta,
}

fn read_i5_fixture(name: &str, fixture: &str, max_bytes: usize, absent: &str) -> String {
    use std::fs::File;
    use std::io::{ErrorKind, Read};

    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/canonical")
        .join(name);
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!("{absent}: {}", path.display());
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert!(
        bytes.len() <= max_bytes,
        "{fixture} exceeds {max_bytes} bytes"
    );
    assert_eq!(bytes.last(), Some(&b'\n'), "{fixture} requires final LF");
    assert!(
        bytes
            .iter()
            .all(|b| *b == b'\n' || (b' '..=b'~').contains(b)),
        "{fixture} requires printable ASCII and LF"
    );
    String::from_utf8(bytes).expect("validated printable ASCII")
}

fn i5_records<'a>(fixture: &'static str, text: &'a str) -> Vec<I5Record<'a>> {
    text.split_terminator('\n')
        .enumerate()
        .map(|(i, line)| I5Record::new(fixture, i + 1, line))
        .collect()
}

impl I5Fixture {
    fn read() -> Self {
        let text = read_i5_fixture(
            "i5-nonleaf-move-v1.cases",
            I5_NONLEAF,
            512,
            "I5_NONLEAF_INPUT_ABSENT",
        );
        let records = i5_records(I5_NONLEAF, &text);
        let [
            version,
            cp_parents,
            cp_blocks,
            cp_blockers,
            refusal,
            unlink,
            ul_parents,
            ul_blocks,
            ul_blockers,
            relocate,
            mv_parents,
            mv_blocks,
            mv_blockers,
            delta,
        ] = records.as_slice()
        else {
            panic!(
                "I5 non-leaf fixture: expected 14 records, got {}",
                records.len()
            );
        };
        let [] = version.fields(&["i5-nonleaf-move-v1"]);
        let checkpoint = I5Projection::parse("checkpoint", [cp_parents, cp_blocks, cp_blockers]);
        let refusal = I5Refusal::parse("refusal", refusal);
        let unlink = I5Landing::parse("unlink", unlink);
        let unlinked = I5Projection::parse("unlinked", [ul_parents, ul_blocks, ul_blockers]);
        let relocate = I5Landing::parse("move", relocate);
        let moved = I5Projection::parse("moved", [mv_parents, mv_blocks, mv_blockers]);
        let [family, node, old, new] = delta.fields(&["moved", "delta"]);
        delta.literal("key family", family, "parent");
        let delta = I5ParentDelta {
            node: delta.role("changed task", node),
            old: delta.parent("old parent", old),
            new: delta.parent("new parent", new),
        };
        Self {
            checkpoint,
            refusal,
            unlink,
            unlinked,
            relocate,
            moved,
            delta,
        }
    }
}

struct I5Bindings([(Nid, Uid); 4]);

impl I5Bindings {
    fn bind(snapshot: &Snapshot) -> Self {
        Self::bind_titles(snapshot, I5Role::TITLES)
    }

    fn bind_titles(snapshot: &Snapshot, titles: [&str; 4]) -> Self {
        let entries = titles.map(|title| {
            let title_value = Value::Text(title.into());
            let row = snapshot
                .nodes
                .iter()
                .find(|row| row.node.fields.get("title") == Some(&title_value))
                .unwrap_or_else(|| panic!("missing Task titled {title:?}"));
            (row.id, row.node.uid)
        });
        for (i, (id, uid)) in entries.iter().enumerate() {
            assert!(
                entries[..i]
                    .iter()
                    .all(|(other_id, other_uid)| id != other_id && uid != other_uid)
            );
        }
        Self(entries)
    }

    fn id(&self, role: I5Role) -> Nid {
        self.0[role as usize].0
    }

    fn role(&self, id: Nid) -> I5Role {
        I5Role::ALL
            .into_iter()
            .find(|&role| self.id(role) == id)
            .unwrap_or_else(|| panic!("unbound Task identity {id}"))
    }

    fn nodes<'a>(&self, snapshot: &'a Snapshot) -> [&'a SnapNode; 4] {
        self.node_rows(snapshot, ["P", "C", "B", "X"])
    }

    fn node_rows<'a>(&self, snapshot: &'a Snapshot, roles: [&str; 4]) -> [&'a SnapNode; 4] {
        assert_eq!(snapshot.nodes.len(), 4, "four live bound Tasks");
        std::array::from_fn(|i| {
            let role = roles[i];
            let (id, uid) = self.0[i];
            let row = snapshot
                .nodes
                .iter()
                .find(|row| row.id == id)
                .unwrap_or_else(|| panic!("missing {role} at {id}"));
            assert_eq!(row.node.uid, uid, "{role} UID");
            assert!(row.node.live(), "{role} is live");
            assert_eq!(row.node.kind, "task", "{role} kind");
            assert_eq!(row.node.status, "open", "{role} status");
            assert_eq!(row.node.order, None, "{role} order");
            row
        })
    }

    fn move_to_root(&self) -> Cmd {
        tx(vec![Stmt::Move {
            target: Target::Id(self.id(I5Role::B)),
            under: None,
            position: None,
        }])
    }
}

struct I5View {
    snapshot: Box<Snapshot>,
    runtime: Box<RuntimeSnap>,
    commits: Vec<Commit>,
    moves: Vec<(String, RefMove, u64)>,
}

impl I5View {
    fn read(s: &mut S) -> Self {
        let Data::State(snapshot) = s
            .ok(
                Cmd::State {
                    ref_: Some("main".into()),
                    at: None,
                    parts: None,
                },
                Ctx::default(),
            )
            .data
        else {
            panic!("expected main State");
        };
        let Data::Runtime(runtime) = s.ok(Cmd::Runtime, Ctx::default()).data else {
            panic!("expected Runtime");
        };
        let Data::History(commits, moves) = s
            .ok(
                Cmd::History {
                    ref_: None,
                    since_seq: 0,
                },
                Ctx::default(),
            )
            .data
        else {
            panic!("expected global History");
        };
        Self {
            snapshot,
            runtime,
            commits,
            moves,
        }
    }

    fn assert_unchanged(&self, phase: &str, after: &Self) {
        assert_eq!(after.snapshot, self.snapshot, "{phase} preserves State");
        assert_eq!(after.runtime, self.runtime, "{phase} preserves Runtime");
        assert_eq!(
            after.commits, self.commits,
            "{phase} preserves History commits"
        );
        assert_eq!(after.moves, self.moves, "{phase} preserves History moves");
        assert_eq!(
            after.main().tip,
            self.snapshot.commit,
            "{phase} preserves main tip"
        );
    }

    fn main(&self) -> &Ref {
        let main = self
            .runtime
            .refs
            .iter()
            .find(|row| row.name == "main" && !row.deleted)
            .expect("live main ref");
        assert_eq!(main.kind, RefKind::Work, "main ref kind");
        main
    }
}

fn i5_task(name: &str, title: &str, parent: Option<&str>) -> Stmt {
    Stmt::Create {
        name: Some(name.into()),
        kind: "task".into(),
        fields: vec![("title".into(), t(title))],
        body: None,
        under: parent.map(|name| Target::Var(name.into())),
        position: None,
        edges_out: vec![],
        edges_in: vec![],
    }
}

fn i5_nonleaf_checkpoint() -> (S, I5Bindings, I5View) {
    use I5Role::{C, P, X};

    let mut s = S::base();
    let [p, c, b, x] = I5Role::TITLES;
    let created = s.ok(
        tx(vec![
            i5_task("p", p, None),
            i5_task("c", c, Some("p")),
            i5_task("b", b, Some("p")),
            i5_task("x", x, Some("b")),
        ]),
        orch(),
    );
    let before_links = I5View::read(&mut s);
    assert_eq!(created.outcome, Outcome::Ok, "four Tasks created");
    assert_eq!(
        before_links.snapshot.commit,
        Some(created.commit.expect("creation commit"))
    );
    let bindings = I5Bindings::bind(&before_links.snapshot);
    let [p, c, b, x] = bindings.nodes(&before_links.snapshot);
    assert_eq!(
        [p.node.parent, c.node.parent, b.node.parent, x.node.parent],
        [None, Some(p.id), Some(p.id), Some(b.id)],
        "fixed unordered Task recipe"
    );

    let linked = s.ok(
        tx(vec![
            link(bindings.id(X).0, "blocks", bindings.id(P).0),
            link(bindings.id(C).0, "blocks", bindings.id(X).0),
        ]),
        orch(),
    );
    let checkpoint = I5View::read(&mut s);
    I5Landing {
        outcome: Outcome::Ok,
        kind: "ordinary",
        exit: 0,
        advance: I5Advance {
            global: 1,
            next_ref: 1,
        },
    }
    .assert_matches("checkpoint setup", &linked, &before_links, &checkpoint);
    (s, bindings, checkpoint)
}

/// VO-3's ordinary write rule ([F13 §5, VO-3]) discards a move that violates I5′.
#[test]
fn i5_nonleaf_move_refuses_reclassified_cycle() {
    let fixture = I5Fixture::read();
    let (mut s, bindings, checkpoint) = i5_nonleaf_checkpoint();
    fixture
        .checkpoint
        .assert_matches("checkpoint", &checkpoint.snapshot, &bindings);

    let refusal = s.run(bindings.move_to_root(), orch());
    fixture
        .refusal
        .assert_matches("detach with the return path", &refusal);
    let after = I5View::read(&mut s);
    fixture
        .refusal
        .advance
        .assert_matches("refusal", &checkpoint, &after);
    checkpoint.assert_unchanged("refusal", &after);
    fixture
        .checkpoint
        .assert_matches("refused move", &after.snapshot, &bindings);
}

#[test]
fn i5_nonleaf_move_lands_after_return_path_unlink() {
    use I5Role::{B, C, P, X};

    let fixture = I5Fixture::read();
    let (mut s, bindings, checkpoint) = i5_nonleaf_checkpoint();
    fixture
        .checkpoint
        .assert_matches("checkpoint", &checkpoint.snapshot, &bindings);

    let [_, child, _, descendant] = bindings.nodes(&checkpoint.snapshot);
    let return_edge = EdgeKey {
        kind: "blocks".into(),
        dst: descendant.id,
        disc: None,
    };
    let retained_edge = EdgeKey {
        kind: "blocks".into(),
        dst: bindings.id(P),
        disc: None,
    };
    let original_props = descendant
        .node
        .out
        .get(&retained_edge)
        .expect("checkpoint X blocks P");
    let unlink = s.run(
        tx(vec![Stmt::Unlink {
            src: Target::Id(child.id),
            kind: "blocks".into(),
            dst: Target::Id(descendant.id),
        }]),
        orch(),
    );
    let unlinked = I5View::read(&mut s);
    let commit = fixture
        .unlink
        .assert_matches("unlink", &unlink, &checkpoint, &unlinked);
    fixture
        .unlinked
        .assert_matches("unlinked", &unlinked.snapshot, &bindings);

    let mut expected = bindings
        .nodes(&checkpoint.snapshot)
        .map(|row| row.node.clone());
    let removed = expected[C as usize]
        .out
        .remove(&return_edge)
        .expect("checkpoint C blocks X");
    let edge_key = Key::Node(child.id, Aspect::Edge(return_edge.clone()));
    assert_eq!(
        commit.changeset, unlink.diff,
        "unlink changeset and reply diff"
    );
    assert_eq!(commit.changeset.len(), 1, "sole unlink changeset entry");
    assert_eq!(
        commit.changeset.get(&edge_key),
        Some(&(KState::Plain(Some(KVal::Edge(removed))), KState::ABSENT)),
        "unlink removes the original C blocks X"
    );
    let unlinked_nodes = bindings.nodes(&unlinked.snapshot);
    assert_eq!(
        unlinked_nodes.map(|row| &row.node),
        expected.each_ref(),
        "unlinked stored nodes"
    );
    assert_eq!(
        unlinked.snapshot.schema, checkpoint.snapshot.schema,
        "unlink schema"
    );

    let moved = s.run(bindings.move_to_root(), orch());
    let after = I5View::read(&mut s);
    let commit = fixture
        .relocate
        .assert_matches("move", &moved, &unlinked, &after);
    fixture
        .moved
        .assert_matches("moved", &after.snapshot, &bindings);

    let moved_nodes = bindings.nodes(&after.snapshot);
    assert_eq!(
        moved_nodes[X as usize].node.out.get(&retained_edge),
        Some(original_props),
        "original X blocks P"
    );
    assert!(
        !moved_nodes[C as usize].node.out.contains_key(&return_edge),
        "C blocks X stays absent"
    );

    assert_eq!(
        commit.changeset, moved.diff,
        "move changeset and reply diff"
    );
    assert_eq!(commit.changeset.len(), 1, "sole move changeset entry");
    let (key, (old, new)) = commit.changeset.first_key_value().unwrap();
    let moved_id = bindings.id(B);
    assert_eq!(
        *key,
        Key::Node(moved_id, Aspect::Hierarchy),
        "committed hierarchy key"
    );
    assert_eq!(
        *key,
        Key::Node(bindings.id(fixture.delta.node), Aspect::Hierarchy),
        "moved delta key"
    );
    let KState::Plain(Some(KVal::Hierarchy { parent, order })) = old else {
        panic!("move must replace the plain hierarchy of B: {old:?}");
    };
    assert_eq!(*parent, Some(bindings.id(P)), "B's old parent");
    assert_eq!(*order, None, "B's old order");
    assert_eq!(*new, KState::ABSENT, "B has no parent or order at root");
    assert_eq!(
        *parent, unlinked_nodes[B as usize].node.parent,
        "move before image"
    );
    assert_eq!(
        moved_nodes[B as usize].node.parent, None,
        "move after image"
    );
    assert_eq!(
        parent.map(|id| bindings.role(id)),
        fixture.delta.old,
        "moved delta old parent"
    );
    assert_eq!(
        moved_nodes[B as usize]
            .node
            .parent
            .map(|id| bindings.role(id)),
        fixture.delta.new,
        "moved delta new parent"
    );

    expected[B as usize].parent = None;
    assert_eq!(
        moved_nodes.map(|row| &row.node),
        expected.each_ref(),
        "only B's stored parent changes"
    );
    assert_eq!(
        after.snapshot.schema, unlinked.snapshot.schema,
        "move schema"
    );
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum I5DeepRole {
    P,
    C,
    D,
    X,
}

impl I5DeepRole {
    const ALL: [Self; 4] = [Self::P, Self::C, Self::D, Self::X];
    const LABELS: [&str; 4] = ["P", "C", "D", "X"];
    const TITLES: [&str; 4] = ["Container", "Child", "Grandchild", "External blocker"];

    fn parse(record: &I5Record<'_>, token: &str) -> Self {
        match token {
            "P" => Self::P,
            "C" => Self::C,
            "D" => Self::D,
            "X" => Self::X,
            _ => panic!(
                "{I5_DEEP_LINK} line {}: invalid role {token:?}",
                record.line
            ),
        }
    }
}

type I5DeepPair = (I5DeepRole, I5DeepRole);

fn i5_deep_pair(record: &I5Record<'_>, token: &str) -> I5DeepPair {
    let (src, dst) = token.split_once(':').unwrap_or_else(|| {
        panic!(
            "{I5_DEEP_LINK} line {}: expected src:dst in {token:?}",
            record.line
        )
    });
    (
        I5DeepRole::parse(record, src),
        I5DeepRole::parse(record, dst),
    )
}

fn i5_deep_pairs(record: &I5Record<'_>, prefix: &[&str]) -> Vec<I5DeepPair> {
    let tokens = record.tail(prefix);
    if tokens == ["-"] {
        return Vec::new();
    }
    assert!(
        !tokens.is_empty() && tokens.windows(2).all(|pair| pair[0] < pair[1]),
        "{I5_DEEP_LINK} line {}: expected unique pairs in ASCII order or a single dash",
        record.line
    );
    let mut pairs: Vec<_> = tokens
        .iter()
        .map(|token| i5_deep_pair(record, token))
        .collect();
    pairs.sort_unstable();
    pairs
}

struct I5DeepProjection {
    blocks: Vec<I5DeepPair>,
    precedence: Vec<I5DeepPair>,
    blockers: [(u8, u8, bool); 4],
}

impl I5DeepProjection {
    fn parse(phase: &str, records: [&I5Record<'_>; 3]) -> Self {
        let [blocks, precedence, blockers] = records;
        let triples = blockers.fields::<12>(&[phase, "blockers"]);
        Self {
            blocks: i5_deep_pairs(blocks, &[phase, "blocks"]),
            precedence: i5_deep_pairs(precedence, &[phase, "precedence"]),
            blockers: std::array::from_fn(|i| {
                let role = I5DeepRole::LABELS[i];
                let j = 3 * i;
                (
                    blockers.number(&format!("{role} direct blockers"), triples[j]),
                    blockers.number(&format!("{role} exogenous blockers"), triples[j + 1]),
                    blockers.boolean(&format!("{role} blocked"), triples[j + 2]),
                )
            }),
        }
    }
}

struct I5DeepFixture {
    parents: [Option<I5DeepRole>; 4],
    clear: I5DeepProjection,
    own_refusal: I5Refusal,
    return_link: I5Landing,
    checkpoint: I5DeepProjection,
    deep_refusal: I5Refusal,
    unlink: I5Landing,
    link: I5Landing,
    landed: I5DeepProjection,
    landed_delta: I5DeepPair,
}

impl I5DeepFixture {
    fn read() -> Self {
        let text = read_i5_fixture(
            "i5-deep-link-v1.cases",
            I5_DEEP_LINK,
            640,
            "I5_DEEP_LINK_INPUT_ABSENT",
        );
        let records = i5_records(I5_DEEP_LINK, &text);
        let [
            version,
            parents,
            clear_blocks,
            clear_precedence,
            clear_blockers,
            own_refusal,
            return_link,
            checkpoint_blocks,
            checkpoint_precedence,
            checkpoint_blockers,
            deep_refusal,
            unlink,
            link,
            landed_blocks,
            landed_precedence,
            landed_blockers,
            delta,
        ] = records.as_slice()
        else {
            panic!("{I5_DEEP_LINK}: expected 17 records, got {}", records.len());
        };
        let [] = version.fields(&["i5-deep-link-v1"]);
        let [kind, pair, old, new] = delta.fields(&["landed", "delta"]);
        delta.literal("edge kind", kind, "blocks");
        delta.literal("old state", old, "absent");
        delta.literal("new state", new, "unflagged");
        Self {
            parents: parents
                .fields::<4>(&["parents"])
                .map(|token| (token != "-").then(|| I5DeepRole::parse(parents, token))),
            clear: I5DeepProjection::parse(
                "clear",
                [clear_blocks, clear_precedence, clear_blockers],
            ),
            own_refusal: I5Refusal::parse("own-refusal", own_refusal),
            return_link: I5Landing::parse("return-link", return_link),
            checkpoint: I5DeepProjection::parse(
                "checkpoint",
                [
                    checkpoint_blocks,
                    checkpoint_precedence,
                    checkpoint_blockers,
                ],
            ),
            deep_refusal: I5Refusal::parse("deep-refusal", deep_refusal),
            unlink: I5Landing::parse("unlink", unlink),
            link: I5Landing::parse("link", link),
            landed: I5DeepProjection::parse(
                "landed",
                [landed_blocks, landed_precedence, landed_blockers],
            ),
            landed_delta: i5_deep_pair(delta, pair),
        }
    }

    fn assert_view(
        &self,
        phase: &str,
        expected: &I5DeepProjection,
        s: &S,
        bindings: &I5DeepBindings,
        view: &I5View,
    ) {
        let mut blocks = Vec::new();
        for (i, row) in bindings.nodes(&view.snapshot).iter().enumerate() {
            let role = I5DeepRole::ALL[i];
            assert_eq!(
                row.node.parent.map(|id| bindings.role(id)),
                self.parents[i],
                "{phase} {role:?} parent"
            );
            for (edge, props) in &row.node.out {
                assert_eq!(edge.kind, "blocks", "{phase} {role:?} edge kind");
                assert_eq!(edge.disc, None, "{phase} {role:?} blocks discriminator");
                assert_eq!(
                    *props,
                    EdgeProps::default(),
                    "{phase} {role:?} blocks properties"
                );
                blocks.push((role, bindings.role(edge.dst)));
            }
            let actual = row.derived.as_ref().expect("live Task derived row");
            let (direct, exogenous, blocked) = expected.blockers[i];
            assert_eq!(
                (
                    actual.open_blockers,
                    actual.open_blockers_exo,
                    actual.blocked
                ),
                (u32::from(direct), u32::from(exogenous), blocked),
                "{phase} {role:?} blocker state"
            );
        }
        blocks.sort_unstable();
        assert_eq!(blocks, expected.blocks, "{phase} stored blocks");

        assert_eq!(
            view.snapshot.commit,
            view.main().tip,
            "{phase} State and main ref tips"
        );
        let state = s.st.dag.state_at(view.snapshot.commit, &s.st.alloc);
        let mut pairs: Vec<_> =
            crate::derived::precedence_edges(&crate::derived::Index::new(&state))
                .into_iter()
                .map(|(src, dst, _)| (bindings.role(src), bindings.role(dst)))
                .collect();
        pairs.sort_unstable();
        pairs.dedup();
        assert_eq!(pairs, expected.precedence, "{phase} precedence endpoints");
    }

    fn start(&self) -> (S, I5DeepBindings, I5View) {
        let mut s = S::base();
        let [p, c, d, x] = I5DeepRole::TITLES;
        let created = s.ok(
            tx(vec![
                i5_task("p", p, None),
                i5_task("c", c, Some("p")),
                i5_task("d", d, Some("c")),
                i5_task("x", x, None),
            ]),
            orch(),
        );
        let clear = I5View::read(&mut s);
        assert_eq!(
            clear.snapshot.commit,
            Some(created.commit.expect("creation commit"))
        );
        let bindings = I5DeepBindings(I5Bindings::bind_titles(&clear.snapshot, I5DeepRole::TITLES));
        self.assert_view("clear", &self.clear, &s, &bindings, &clear);
        (s, bindings, clear)
    }

    fn checkpoint(&self) -> (S, I5DeepBindings, I5View) {
        use I5DeepRole::{D, X};

        let (mut s, bindings, clear) = self.start();
        let reply = s.run(bindings.link(D, X), orch());
        let checkpoint = I5View::read(&mut s);
        let commit = self
            .return_link
            .assert_matches("return link", &reply, &clear, &checkpoint);
        bindings.assert_block_change(
            "return link",
            &reply,
            commit,
            &clear,
            &checkpoint,
            I5DeepBlockChange::Add(D, X),
        );
        self.assert_view("checkpoint", &self.checkpoint, &s, &bindings, &checkpoint);
        (s, bindings, checkpoint)
    }
}

struct I5DeepBindings(I5Bindings);

enum I5DeepBlockChange {
    Add(I5DeepRole, I5DeepRole),
    Remove(I5DeepRole, I5DeepRole),
}

impl I5DeepBindings {
    fn id(&self, role: I5DeepRole) -> Nid {
        self.0.0[role as usize].0
    }

    fn role(&self, id: Nid) -> I5DeepRole {
        I5DeepRole::ALL
            .into_iter()
            .find(|&role| self.id(role) == id)
            .unwrap_or_else(|| panic!("unbound deep-link Task identity {id}"))
    }

    fn nodes<'a>(&self, snapshot: &'a Snapshot) -> [&'a SnapNode; 4] {
        self.0.node_rows(snapshot, I5DeepRole::LABELS)
    }

    fn link(&self, src: I5DeepRole, dst: I5DeepRole) -> Cmd {
        tx(vec![link(self.id(src).0, "blocks", self.id(dst).0)])
    }

    fn external_link(&self) -> Cmd {
        self.link(I5DeepRole::X, I5DeepRole::P)
    }

    fn assert_block_change(
        &self,
        phase: &str,
        reply: &Reply,
        commit: &Commit,
        before: &I5View,
        after: &I5View,
        change: I5DeepBlockChange,
    ) {
        let (I5DeepBlockChange::Add(src, dst) | I5DeepBlockChange::Remove(src, dst)) = change;
        let edge = EdgeKey {
            kind: "blocks".into(),
            dst: self.id(dst),
            disc: None,
        };
        let key = Key::Node(self.id(src), Aspect::Edge(edge.clone()));
        let mut expected = self.nodes(&before.snapshot).map(|row| row.node.clone());
        let outgoing = &mut expected[src as usize].out;
        let (old, new) = match change {
            I5DeepBlockChange::Add(..) => {
                let props = EdgeProps::default();
                assert!(
                    outgoing.insert(edge, props.clone()).is_none(),
                    "{phase} block was absent"
                );
                (KState::ABSENT, KState::Plain(Some(KVal::Edge(props))))
            }
            I5DeepBlockChange::Remove(..) => {
                let props = outgoing.remove(&edge).expect("committed return block");
                (KState::Plain(Some(KVal::Edge(props))), KState::ABSENT)
            }
        };
        assert_eq!(
            commit.changeset, reply.diff,
            "{phase} changeset and reply diff"
        );
        assert_eq!(commit.changeset.len(), 1, "{phase} sole graph delta");
        assert_eq!(
            commit.changeset.get(&key),
            Some(&(old, new)),
            "{phase} block delta"
        );
        assert_eq!(
            self.nodes(&after.snapshot).map(|row| &row.node),
            expected.each_ref(),
            "{phase} stored Task nodes"
        );
        assert_eq!(
            after.snapshot.schema, before.snapshot.schema,
            "{phase} schema"
        );
    }
}

/// The ordinary prohibition and the parent arcs are separate observations ([F13 §3.2]).
#[test]
fn i5_deep_link_refuses_own_descendant() {
    let fixture = I5DeepFixture::read();
    let (mut s, bindings, clear) = fixture.start();
    let reply = s.run(bindings.link(I5DeepRole::P, I5DeepRole::D), orch());
    let phase = "block an own descendant";
    fixture.own_refusal.assert_matches(phase, &reply);
    let after = I5View::read(&mut s);
    fixture
        .own_refusal
        .advance
        .assert_matches(phase, &clear, &after);
    clear.assert_unchanged(phase, &after);
    fixture.assert_view(phase, &fixture.clear, &s, &bindings, &after);
}

/// The external link closes its cycle only through the inherited arc to the grandchild.
#[test]
fn i5_deep_link_refuses_cycle_through_grandchild() {
    let fixture = I5DeepFixture::read();
    let (mut s, bindings, checkpoint) = fixture.checkpoint();
    let reply = s.run(bindings.external_link(), orch());
    let phase = "external link with a grandchild return path";
    fixture.deep_refusal.assert_matches(phase, &reply);
    let after = I5View::read(&mut s);
    fixture
        .deep_refusal
        .advance
        .assert_matches(phase, &checkpoint, &after);
    checkpoint.assert_unchanged(phase, &after);
    fixture.assert_view(phase, &fixture.checkpoint, &s, &bindings, &after);
}

#[test]
fn i5_deep_link_lands_and_blocks_grandchild() {
    use I5DeepRole::{D, P, X};

    let fixture = I5DeepFixture::read();
    let (mut s, bindings, checkpoint) = fixture.checkpoint();
    let reply = s.run(
        tx(vec![Stmt::Unlink {
            src: Target::Id(bindings.id(D)),
            kind: "blocks".into(),
            dst: Target::Id(bindings.id(X)),
        }]),
        orch(),
    );
    let unlinked = I5View::read(&mut s);
    let commit = fixture
        .unlink
        .assert_matches("unlink", &reply, &checkpoint, &unlinked);
    bindings.assert_block_change(
        "unlink",
        &reply,
        commit,
        &checkpoint,
        &unlinked,
        I5DeepBlockChange::Remove(D, X),
    );
    fixture.assert_view("unlinked", &fixture.clear, &s, &bindings, &unlinked);

    let reply = s.run(bindings.external_link(), orch());
    let landed = I5View::read(&mut s);
    let commit = fixture
        .link
        .assert_matches("external link", &reply, &unlinked, &landed);
    assert_eq!(fixture.landed_delta, (X, P), "external link fixture key");
    let (src, dst) = fixture.landed_delta;
    bindings.assert_block_change(
        "external link",
        &reply,
        commit,
        &unlinked,
        &landed,
        I5DeepBlockChange::Add(src, dst),
    );
    fixture.assert_view("landed", &fixture.landed, &s, &bindings, &landed);
}

/// EG-002, EF-002 and DS-002: CASCADE deletes the target and its live descendants.
#[test]
fn cascade_delete_reaches_nested_descendants_only() {
    let mut s = S::base();
    let (parent, deleted, sibling, x, z, y, control) = (1, 2, 3, 4, 5, 6, 7);
    s.ok(
        tx(vec![
            task("p", "Parent"),
            child("d", "Delete target", Target::Var("p".into())),
            child("s", "Sibling", Target::Var("p".into())),
            child("x", "Child X", Target::Var("d".into())),
            child("z", "Child Z", Target::Var("d".into())),
            child("y", "Nested leaf", Target::Var("x".into())),
            child("c", "Control leaf", Target::Var("s".into())),
        ]),
        orch(),
    );
    let setup = s.ok(tx(vec![link(sibling, "relates", control)]), orch());

    let before = repoint_snapshot(&mut s);
    assert_eq!(before.commit, Some(setup.commit.expect("setup commits")));
    assert_eq!(before.nodes.len(), 7);
    for (id, expected_parent) in [
        (parent, None),
        (deleted, Some(parent)),
        (sibling, Some(parent)),
        (x, Some(deleted)),
        (z, Some(deleted)),
        (y, Some(x)),
        (control, Some(sibling)),
    ] {
        let node = &repoint_node(&before, id).node;
        assert!(node.live(), "Task #{id} starts live");
        assert_eq!(node.kind, "task");
        assert_eq!(node.parent, expected_parent.map(Nid), "parent of #{id}");
    }
    let has_relation = |src, dst| {
        repoint_node(&before, src)
            .node
            .out
            .keys()
            .any(|edge| edge.kind == "relates" && edge.dst == Nid(dst))
    };
    assert!(
        has_relation(sibling, control) || has_relation(control, sibling),
        "control subtree starts with S related to its leaf"
    );

    let deletion = s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(deleted)),
            policy: Some("cascade".into()),
            replaced_by: None,
            release: false,
            reason: None,
        }]),
        orch(),
    );
    let commit = deletion.commit.expect("CASCADE deletion commits");
    assert_ne!(before.commit, Some(commit));
    let after = repoint_snapshot(&mut s);
    assert_eq!(after.commit, Some(commit));
    assert_eq!(after.nodes.len(), before.nodes.len());
    let mut tombstones: Vec<_> = after
        .nodes
        .iter()
        .filter(|node| node.node.tomb.is_some())
        .map(|node| node.id)
        .collect();
    tombstones.sort_unstable();
    assert_eq!(
        tombstones,
        [deleted, x, z, y].map(Nid),
        "CASCADE must tombstone D, X, Z and nested leaf Y"
    );

    for id in [parent, sibling, control] {
        let original = &repoint_node(&before, id).node;
        let survivor = &repoint_node(&after, id).node;
        assert!(survivor.live(), "control Task #{id} survives");
        assert_eq!(survivor.uid, original.uid);
        assert_eq!(survivor.parent, original.parent);
    }
    for id in [sibling, control] {
        assert_eq!(
            repoint_node(&after, id).node.out,
            repoint_node(&before, id).node.out
        );
    }
}

/// EG-003, EA-009 and EF-003: REPARENT retains ordered subtrees and re-derives their blockers.
#[test]
fn reparent_delete_preserves_subtrees_and_recomputes_inherited_blockers() {
    let mut s = S::base();
    let (parent, deleted, x, z, leaf, source) = (1, 2, 3, 4, 5, 6);
    s.ok(
        tx(vec![
            task("p", "Parent"),
            child("d", "Deleted", Target::Var("p".into())),
            child("x", "Child X", Target::Var("d".into())),
            child("z", "Child Z", Target::Var("d".into())),
            child("y", "Leaf", Target::Var("x".into())),
            task("s", "External blocker"),
        ]),
        orch(),
    );
    s.ok(
        tx(vec![
            Stmt::Move {
                target: Target::Id(Nid(z)),
                under: Some(Target::Id(Nid(deleted))),
                position: Some(Position::First),
            },
            link(source, "blocks", deleted),
        ]),
        orch(),
    );

    let ordered = |first: &SnapNode, second: &SnapNode| matches!((&first.node.order, &second.node.order), (Some(x), Some(z)) if x < z);
    let before = repoint_snapshot(&mut s);
    let d_before = repoint_node(&before, deleted);
    let x_before = repoint_node(&before, x);
    let z_before = repoint_node(&before, z);
    let y_before = repoint_node(&before, leaf);
    let s_before = repoint_node(&before, source);
    assert_eq!(repoint_node(&before, parent).node.parent, None);
    assert_eq!(d_before.node.parent, Some(Nid(parent)));
    assert_eq!(x_before.node.parent, Some(Nid(deleted)));
    assert_eq!(z_before.node.parent, Some(Nid(deleted)));
    assert_eq!(y_before.node.parent, Some(Nid(x)));
    assert_eq!(s_before.node.parent, None);
    assert!(x_before.id < z_before.id, "X has the lower node ID");
    assert!(ordered(z_before, x_before), "Z starts before X under D");
    assert!(s_before.node.live() && s_before.node.out.contains_key(&blocks_key(deleted)));
    assert_eq!(d_before.derived.as_ref().unwrap().open_blockers_exo, 1);
    let y_before = y_before.derived.as_ref().expect("Y is a live leaf");
    assert_eq!(y_before.depth, 3);
    assert_eq!(y_before.open_blockers, 0);
    assert!(y_before.blocked, "Y inherits D's blocker");

    let deletion = s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(deleted)),
            policy: Some("reparent".into()),
            replaced_by: None,
            release: false,
            reason: None,
        }]),
        orch(),
    );
    let commit = deletion.commit.expect("REPARENT deletion commits");
    let after = repoint_snapshot(&mut s);
    assert_eq!(after.commit, Some(commit));
    assert!(repoint_node(&after, deleted).node.tomb.is_some());

    let x_after = repoint_node(&after, x);
    let z_after = repoint_node(&after, z);
    let y_after = repoint_node(&after, leaf);
    let s_after = repoint_node(&after, source);
    assert!(x_after.node.live() && z_after.node.live());
    assert_eq!(x_after.node.parent, Some(Nid(parent)));
    assert_eq!(z_after.node.parent, Some(Nid(parent)));
    assert!(ordered(z_after, x_after), "Z still precedes X under P");
    assert_eq!(y_after.node.parent, Some(Nid(x)));
    assert!(s_after.node.live() && !s_after.node.out.contains_key(&blocks_key(deleted)));

    let y_after = y_after.derived.as_ref().expect("Y is still a live leaf");
    assert_eq!(y_after.depth, y_before.depth - 1);
    assert_eq!(y_after.open_blockers, 0);
    assert!(!y_after.blocked, "Y loses D's inherited blocker");
    assert!(y_after.unblocked, "Y becomes unblocked after REPARENT");
}

const REPOINT_REASON: &str = "replace blocker";

fn repoint_blockers(existing_key: bool) -> S {
    let mut s = S::base();
    s.ok(
        tx(vec![task("a", "A"), task("b", "B"), task("c", "C")]),
        orch(),
    );
    let mut links = vec![link(1, "blocks", 2)];
    if existing_key {
        links.push(link(3, "blocks", 2));
    }
    s.ok(tx(links), orch());
    s
}

fn delete_with_replacement(target: u32, replacement: u32) -> Stmt {
    Stmt::Delete {
        target: Target::Id(Nid(target)),
        policy: None,
        replaced_by: Some(Target::Id(Nid(replacement))),
        release: false,
        reason: Some(REPOINT_REASON.into()),
    }
}

fn repoint_snapshot(s: &mut S) -> Box<Snapshot> {
    let Data::State(snapshot) = s
        .ok(
            Cmd::State {
                ref_: Some("main".into()),
                at: None,
                parts: None,
            },
            Ctx::default(),
        )
        .data
    else {
        panic!("expected a State snapshot");
    };
    snapshot
}

fn repoint_node(snapshot: &Snapshot, id: u32) -> &SnapNode {
    snapshot
        .nodes
        .iter()
        .find(|node| node.id == Nid(id))
        .unwrap()
}

fn blocks_key(dst: u32) -> EdgeKey {
    EdgeKey {
        kind: "blocks".into(),
        dst: Nid(dst),
        disc: None,
    }
}

fn assert_repoint_cycle_refuses_whole_tx(deleted: u32, survivor: u32) {
    use crate::api::MarkerSnap;

    fn markers(s: &mut S) -> Vec<MarkerSnap> {
        let Data::Runtime(runtime) = s.ok(Cmd::Runtime, Ctx::default()).data else {
            panic!("expected a Runtime snapshot");
        };
        runtime.markers
    }

    let mut s = repoint_blockers(false);
    let before = repoint_snapshot(&mut s);
    let sequence = s.st.commit_seq;
    let markers_before = markers(&mut s);
    let feed_before = s.st.feed.rows.clone();
    let a = repoint_node(&before, 1);
    let b = repoint_node(&before, 2);
    let c = repoint_node(&before, 3);
    assert!(a.node.live() && b.node.live());
    assert_eq!(a.node.out, [(blocks_key(2), EdgeProps::default())].into());
    assert!(b.node.out.is_empty() && c.node.out.is_empty());
    let b_row = b.derived.as_ref().unwrap();
    assert_eq!(b_row.open_blockers, 1);
    assert!(!b_row.unblocked);
    assert_eq!(c.node.fields.get("title"), Some(&Value::Text("C".into())));
    assert!(!c.derived.as_ref().unwrap().is_blocker);

    let refusal = s.refused(
        tx(vec![
            set(3, &[("title", t("Edited C"))]),
            delete_with_replacement(deleted, survivor),
        ]),
        orch(),
        "E405",
    );
    assert_eq!(refusal.exit, 6);
    let error = refusal.error.unwrap();
    let survivor = Nid(survivor);
    assert_eq!(
        error.detail,
        format!("Cycle: {survivor} blocks {survivor} closes a cycle of the precedence graph (I5′)")
    );
    assert_eq!(error.get("statement"), Some(&Kv::Int(2)));
    assert_eq!(error.get("written"), Some(&Kv::Bool(false)));
    assert_eq!((refusal.commit, refusal.rev_new), (None, None));
    assert!(refusal.diff.is_empty());
    assert!(refusal.ready.is_empty());
    assert!(refusal.other.is_empty());
    assert!(refusal.markers.is_empty());
    assert_eq!(repoint_snapshot(&mut s), before);
    assert_eq!(s.st.commit_seq, sequence);
    assert_eq!(markers(&mut s), markers_before);
    assert_eq!(s.st.feed.rows, feed_before);
}

#[test]
fn delete_repoint_source_cycle_refuses_whole_tx() {
    assert_repoint_cycle_refuses_whole_tx(1, 2);
}

#[test]
fn delete_repoint_destination_cycle_refuses_whole_tx() {
    assert_repoint_cycle_refuses_whole_tx(2, 1);
}

fn assert_repoint_commit(
    s: &S,
    before: &Snapshot,
    after: &Snapshot,
    reply: &Reply,
    replacement: u32,
) -> u64 {
    let commit = before.commit.unwrap() + 1;
    assert_eq!(reply.outcome, Outcome::Ok);
    assert_eq!(reply.commit, Some(commit));
    assert_eq!(reply.rev_new, Some(commit));
    assert_eq!(after.commit, Some(commit));
    assert_eq!(s.st.commit_seq, commit);
    assert_eq!(
        repoint_node(after, 1).node.tomb,
        Some(Tomb {
            reason: Some(REPOINT_REASON.into()),
            replaced_by: Some(Nid(replacement)),
        })
    );
    let [marker] = reply.markers.as_slice() else {
        panic!("expected one deleted marker: {:?}", reply.markers);
    };
    assert_eq!(
        (marker.kind, marker.id, marker.ref_.as_str(), marker.commit),
        (MKind::Deleted, Nid(1), "main", commit)
    );
    let folded = s.st.dag.state_from_scratch(Some(commit), &s.st.alloc);
    assert_eq!(folded.nodes.len(), after.nodes.len());
    for node in &after.nodes {
        assert_eq!(folded.nodes[&node.id].tomb, node.node.tomb);
        assert_eq!(folded.nodes[&node.id].out, node.node.out);
    }
    commit
}

fn assert_repoint_edge_changes(s: &S, reply: &Reply, commit: u64, added: bool) {
    let edge = KState::Plain(Some(KVal::Edge(EdgeProps::default())));
    let mut expected = vec![(
        Key::Node(Nid(1), Aspect::Edge(blocks_key(2))),
        (edge.clone(), KState::ABSENT),
    )];
    let mut feed_expected = vec![(Some(Nid(1)), "-", "BLOCKS")];
    if added {
        expected.push((
            Key::Node(Nid(3), Aspect::Edge(blocks_key(2))),
            (KState::ABSENT, edge),
        ));
        feed_expected.push((Some(Nid(3)), "+", "BLOCKS"));
    }
    let edge_diff: Vec<_> = reply
        .diff
        .iter()
        .filter(|(key, _)| matches!(key, Key::Node(_, Aspect::Edge(_))))
        .map(|(key, values)| (key.clone(), values.clone()))
        .collect();
    assert_eq!(edge_diff, expected);
    let edge_feed: Vec<_> =
        s.st.feed
            .rows
            .iter()
            .filter(|row| row.commit == Some(commit) && row.aspect == "edge")
            .map(|row| (row.node, row.op.as_str(), row.name.as_str()))
            .collect();
    assert_eq!(edge_feed, feed_expected);
}

#[test]
fn delete_repoint_blocker_preserves_distinct_and_existing_keys() {
    for existing_key in [false, true] {
        let mut s = repoint_blockers(existing_key);
        let before = repoint_snapshot(&mut s);
        let reply = s.ok(
            tx(vec![
                set(3, &[("title", t("Edited C"))]),
                delete_with_replacement(1, 3),
            ]),
            orch(),
        );
        let after = repoint_snapshot(&mut s);
        let commit = assert_repoint_commit(&s, &before, &after, &reply, 3);
        let a = repoint_node(&after, 1);
        let b = repoint_node(&after, 2);
        let c = repoint_node(&after, 3);
        assert!(a.node.out.is_empty() && b.node.out.is_empty());
        assert_eq!(c.node.out, [(blocks_key(2), EdgeProps::default())].into());
        let b_before = repoint_node(&before, 2).derived.as_ref().unwrap();
        let b_after = b.derived.as_ref().unwrap();
        assert_eq!(b_after.open_blockers, 1);
        assert!(b_after.blocked && !b_after.unblocked);
        assert_eq!(
            c.node.fields.get("title"),
            Some(&Value::Text("Edited C".into()))
        );
        assert!(c.derived.as_ref().unwrap().is_blocker);
        if existing_key {
            assert_eq!(b_before.open_blockers, 2);
        } else {
            assert_eq!(b_after, b_before);
            assert!(
                !repoint_node(&before, 3)
                    .derived
                    .as_ref()
                    .unwrap()
                    .is_blocker
            );
            assert!(s.st.dag.commits[&commit].affected.contains(&Nid(3)));
            assert!(reply.other.contains(&Nid(3)));
        }
        assert_repoint_edge_changes(&s, &reply, commit, !existing_key);
    }
}

#[test]
fn delete_repoint_cycle_can_be_removed_before_deferred_check() {
    let mut s = repoint_blockers(false);
    let before = repoint_snapshot(&mut s);
    let reply = s.ok(
        tx(vec![
            delete_with_replacement(1, 2),
            Stmt::Unlink {
                src: Target::Id(Nid(2)),
                kind: "blocks".into(),
                dst: Target::Id(Nid(2)),
            },
        ]),
        orch(),
    );
    let after = repoint_snapshot(&mut s);
    let commit = assert_repoint_commit(&s, &before, &after, &reply, 2);
    assert!(after.nodes.iter().all(|node| node.node.out.is_empty()));
    let b = repoint_node(&after, 2).derived.as_ref().unwrap();
    assert_eq!(b.open_blockers, 0);
    assert!(b.unblocked);
    assert_repoint_edge_changes(&s, &reply, commit, false);
}

#[test]
fn if_tip_refuses_a_moved_tip() {
    let mut s = S::base();
    base_block(&mut s);
    let tip = s.st.dag.live("main").unwrap().tip;
    s.ok(tx(vec![set(3, &[("title", t("C2"))])]), orch());
    let stale = Ctx {
        if_tip: tip,
        ..orch()
    };
    let r = s.refused(tx(vec![set(3, &[("title", t("C3"))])]), stale, "E402");
    assert_eq!(r.exit, 4);
    let e = r.error.unwrap();
    assert_eq!(
        e.key_names(),
        vec!["statement", "tip", "expected_tip", "targets", "written"]
    );
    assert_eq!(e.get("statement"), Some(&Kv::Null));
    assert_eq!(e.get("expected_tip"), Some(&Kv::Commit(tip.unwrap())));
    assert_eq!(e.get("tip"), Some(&Kv::Commit(2)));
    let fresh = Ctx {
        if_tip: Some(2),
        ..orch()
    };
    assert_eq!(
        s.ok(tx(vec![set(3, &[("title", t("C3"))])]), fresh).rev_new,
        Some(3)
    );
}

/// [F07 §5.4]'s examples.
#[test]
fn messages_normalise_by_f07() {
    for (m, want) in [
        (
            "fix lock\r\n\r\nsee #12  \r\n\r\n\r\n",
            Some("fix lock\n\nsee #12"),
        ),
        ("a\rb\t\n", Some("a\nb")),
        ("\n\nsubject", Some("\n\nsubject")),
        (" \t\n", Some("")),
        ("done\n\nKlotho-Ref: main", None),
        (
            "done\n\nnote\nKlotho-Ref: main",
            Some("done\n\nnote\nKlotho-Ref: main"),
        ),
        ("Klotho-Ref: main", None),
        ("a\0b", None),
    ] {
        match (normalize_message(m), want) {
            (Ok(n), Some(w)) => assert_eq!(n, w, "{m:?}"),
            (Err(e), None) => assert_eq!((e.code.as_str(), e.exit), ("bad_value", 2), "{m:?}"),
            (got, want) => panic!("{m:?}: {got:?}, want {want:?}"),
        }
    }
    assert!(normalize_message(&"x".repeat(65_536)).is_err());
    let mut s = S::base();
    let r = s.ok(
        Cmd::Tx {
            stmts: vec![task("a", "A")],
            message: "fix lock\r\n\r\nsee #12  \r\n\r\n".into(),
        },
        orch(),
    );
    assert_eq!(
        s.st.dag.commits[&r.rev_new.unwrap()].message,
        "fix lock\n\nsee #12"
    );
    let seq = s.st.commit_seq;
    s.refused(
        Cmd::Tx {
            stmts: vec![task("b", "B")],
            message: "done\n\nKlotho-Ref: main".into(),
        },
        orch(),
        "bad_value",
    );
    assert_eq!(s.st.commit_seq, seq, "nothing written");
}

#[test]
fn refusal_keys_follow_lq_errors_5_7() {
    let mut s = S::base();
    base_block(&mut s);
    // E404 in the second statement: the statement index is the block's.
    let r = s.refused(
        tx(vec![
            set(3, &[("title", t("x"))]),
            set(1, &[("status", t("done"))]),
        ]),
        orch(),
        "E404",
    );
    assert_eq!(keys(&r), vec!["statement", "written"]);
    let e = r.error.unwrap();
    assert_eq!(e.get("statement"), Some(&Kv::Int(2)));
    assert_eq!(e.get("written"), Some(&Kv::Bool(false)));
    // E401 from a guard: the bound, the count and the current node with the commit that changed it.
    let r = s.refused(
        tx(vec![crate::tx::Stmt::Set {
            target: Target::Id(Nid(2)),
            fields: vec![("title".into(), t("y"))],
            incr: vec![],
            body: None,
            guard: Some(crate::tx::Guard {
                if_status: Some("done".into()),
                ..Default::default()
            }),
        }]),
        orch(),
        "E401",
    );
    assert_eq!(
        keys(&r),
        vec!["statement", "expect", "matched", "current", "written"]
    );
    let e = r.error.unwrap();
    let Some(Kv::List(cur)) = e.get("current") else {
        panic!("current is a list")
    };
    assert_eq!(cur[0].member("id"), Some(&Kv::Node(Nid(2))));
    assert_eq!(
        cur[0].member("changed_by").and_then(|c| c.member("commit")),
        Some(&Kv::Commit(1))
    );
    // E407 with a lease that does not exist.
    let r = s.refused(
        tx(vec![set(3, &[("title", t("z"))])]),
        Ctx {
            lease: Some("L-9".into()),
            ..Default::default()
        },
        "E407",
    );
    assert_eq!(keys(&r), vec!["lease", "holder", "written"]);
    // E406 carries no key of its own besides the statement: no `rule`, no `row`.
    let r = s.refused(tx(vec![task("x", "x")]), Ctx::default(), "E406");
    assert_eq!(keys(&r), vec!["statement", "written"]);
    // A failure inside a data-level create names the LQ statement of its part: `CREATE … UNDER #1` (1), then the
    // `MOVE` of its position (2), whose sibling #3 is not a child of #1 (E404, [API §9.5]).
    let r = s.refused(
        tx(vec![crate::tx::Stmt::Create {
            name: Some("q".into()),
            kind: "task".into(),
            fields: vec![("title".into(), t("q"))],
            body: None,
            under: Some(Target::Id(Nid(1))),
            position: Some(crate::tx::Position::Before(Target::Id(Nid(3)))),
            edges_out: vec![],
            edges_in: vec![],
        }]),
        orch(),
        "E404",
    );
    assert_eq!(r.error.unwrap().get("statement"), Some(&Kv::Int(2)));
    // A deferred validator names the block's last statement.
    let r = s.refused(
        tx(vec![set(3, &[("title", t("w"))]), link(1, "blocks", 2)]),
        orch(),
        "E405",
    );
    assert_eq!(r.error.unwrap().get("statement"), Some(&Kv::Int(2)));
    // usage names its argument.
    let r = s.refused(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(3))],
            next: false,
            scope: None,
            role: None,
            agent: None,
            ttl: Some(t("99999999999999999w")),
            start: false,
            run: None,
            session: false,
        },
        orch(),
        "usage",
    );
    assert_eq!(
        r.error.unwrap().get("argument"),
        Some(&Kv::Str("ttl".into()))
    );
}

/// EG-019 (DP-006): deleting the destination of a crossing `runs_in` edge is restricted.
#[test]
fn deleting_a_lane_with_an_inbound_runs_in_edge_is_refused_without_writes() {
    fn snapshot(s: &mut S) -> Box<Snapshot> {
        let Data::State(state) = s
            .ok(
                Cmd::State {
                    ref_: Some("main".into()),
                    at: None,
                    parts: None,
                },
                orch(),
            )
            .data
        else {
            panic!("expected a main snapshot");
        };
        state
    }

    fn at(snap: &Snapshot, id: Nid) -> &SnapNode {
        snap.nodes.iter().find(|row| row.id == id).unwrap()
    }

    for linked in [false, true] {
        let mut s = S::base();
        let create = s.ok(
            tx(vec![node("lane", "lane", &[("title", t("lane"))])]),
            orch(),
        );
        let [lane] = create.statements[0].targets.as_slice() else {
            panic!("expected a single lane");
        };
        let lane = *lane;
        let open = s.ok(
            Cmd::RunOpen {
                name: "run".into(),
                fields: linked
                    .then(|| ("lane".into(), t("lane")))
                    .into_iter()
                    .collect(),
            },
            orch(),
        );
        let Data::RunOpen(run, _) = open.data else {
            panic!("expected a run");
        };
        let before = snapshot(&mut s);
        assert_eq!(before.commit, open.commit);
        assert_eq!(before.nodes.len(), 2);
        let lane_node = &at(&before, lane).node;
        assert!(lane_node.live());
        assert_eq!(lane_node.kind, "lane");
        assert_eq!(lane_node.parent, None);
        assert!(lane_node.out.is_empty());
        let run_node = &at(&before, run).node;
        assert!(run_node.live());
        assert_eq!(run_node.kind, "run");
        assert_eq!(run_node.status, "running");
        assert_eq!(run_node.parent, None);
        let edge = EdgeKey {
            kind: "runs_in".into(),
            dst: lane,
            disc: None,
        };
        let expected = linked
            .then(|| (edge, EdgeProps::default()))
            .into_iter()
            .collect();
        assert_eq!(run_node.out, expected, "runs_in setup (linked={linked})");

        let delete = tx(vec![Stmt::Delete {
            target: Target::Id(lane),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }]);
        if !linked {
            let reply = s.ok(delete, orch());
            assert_eq!(reply.outcome, Outcome::Ok);
            assert_eq!(reply.commit, before.commit.map(|seq| seq + 1));
            let after = snapshot(&mut s);
            assert_eq!(after.commit, reply.commit);
            assert!(at(&after, lane).node.tomb.is_some());
            assert_eq!(&at(&after, run).node, run_node);
            continue;
        }

        let runtime = s.ok(Cmd::Runtime, orch()).data;
        let feed = s.st.feed.rows.clone();
        let reply = s.run(delete, orch());
        assert_eq!(
            code(&reply),
            Some("E409"),
            "EG-019 linked delete refusal, got {:?}",
            reply.outcome
        );
        assert_eq!(reply.outcome, Outcome::Refused);
        assert_eq!(reply.exit, 6);
        let error = reply.error.unwrap();
        let impact = format!("{run} runs_in {lane}");
        assert_eq!(
            error.detail.split_once(": ").map(|(_, edges)| edges),
            Some(impact.as_str())
        );
        assert_eq!(error.get("written"), Some(&Kv::Bool(false)));
        assert_eq!((reply.commit, reply.rev_new), (None, None));
        assert!(reply.diff.is_empty() && reply.markers.is_empty());
        assert_eq!(snapshot(&mut s), before);
        assert_eq!(s.ok(Cmd::Runtime, orch()).data, runtime);
        assert_eq!(s.st.feed.rows, feed);
    }
}

/// EG-020: deleting the source of a crossing `runs_in` edge drops it without notifying the lane.
#[test]
fn deleting_a_run_drops_runs_in_without_notifying_the_lane() {
    fn at(snapshot: &Snapshot, id: Nid) -> &SnapNode {
        snapshot.nodes.iter().find(|row| row.id == id).unwrap()
    }

    let main_snapshot = |s: &S| s.st.snapshot("main", s.st.dag.live("main").unwrap().tip);
    let derived_rows = |snapshot: &Snapshot| {
        snapshot
            .nodes
            .iter()
            .filter_map(|row| row.derived.clone().map(|derived| (row.id, derived)))
            .collect()
    };

    for (case, lane_arg) in [("unlinked", None), ("linked", Some(t("lane")))] {
        let linked = lane_arg.is_some();
        let mut s = S::base();
        let create = s.ok(
            tx(vec![node("lane", "lane", &[("title", t("lane"))])]),
            orch(),
        );
        let [lane] = create.statements[0].targets.as_slice() else {
            panic!("expected a single lane");
        };
        let lane = *lane;
        let open = s.ok(
            Cmd::RunOpen {
                name: "run".into(),
                fields: lane_arg
                    .into_iter()
                    .map(|name| ("lane".into(), name))
                    .collect(),
            },
            orch(),
        );
        let Data::RunOpen(run, _) = open.data else {
            panic!("expected a run");
        };
        let before = main_snapshot(&s);
        assert_eq!(before.commit, open.commit, "{case}: run open is the tip");
        assert_eq!(s.st.dag.live("main").unwrap().kind, RefKind::Work);
        assert_eq!(s.st.dag.refs.len(), 1, "{case}: only main");
        assert_eq!(before.nodes.len(), 2, "{case}: only the lane and run");
        let lane_before = at(&before, lane);
        assert!(lane_before.node.live() && lane_before.derived.is_some());
        assert_eq!(lane_before.node.kind, "lane");
        assert_eq!(lane_before.node.parent, None);
        assert!(lane_before.node.out.is_empty());
        let run_before = &at(&before, run).node;
        assert!(run_before.live());
        assert_eq!(
            (run_before.kind.as_str(), run_before.status.as_str()),
            ("run", "running")
        );
        assert_eq!(run_before.parent, None);
        let edge = EdgeKey {
            kind: "runs_in".into(),
            dst: lane,
            disc: None,
        };
        let expected = linked
            .then(|| (edge, EdgeProps::default()))
            .into_iter()
            .collect();
        assert_eq!(run_before.out, expected, "{case}: runs_in setup");

        let leases = s.st.leases.clone();
        assert_eq!(
            leases.len(),
            1,
            "{case}: only the orchestrator session lease"
        );
        let session = leases.values().next().unwrap();
        assert!(session.session_role);
        assert_eq!((session.task, session.run), (None, None));
        let deleted = s.ok(
            tx(vec![Stmt::Delete {
                target: Target::Id(run),
                policy: None,
                replaced_by: None,
                release: false,
                reason: None,
            }]),
            orch(),
        );
        assert_eq!((deleted.outcome, deleted.exit), (Outcome::Ok, 0), "{case}");
        let commit = before.commit.unwrap() + 1;
        assert_eq!(deleted.commit, Some(commit), "{case}: fresh delete commit");
        let [marker] = deleted.markers.as_slice() else {
            panic!("{case}: expected one deleted marker");
        };
        assert_eq!(
            (marker.kind, marker.id, marker.ref_.as_str(), marker.commit),
            (MKind::Deleted, run, "main", commit),
            "{case}: delete marker"
        );

        let after = main_snapshot(&s);
        assert_eq!(
            after.commit,
            Some(commit),
            "{case}: delete commit is the tip"
        );
        assert_eq!(after.nodes.len(), 2, "{case}: target and survivor");
        let run_after = &at(&after, run).node;
        assert!(run_after.tomb.is_some(), "{case}: run tombstone");
        assert!(run_after.out.is_empty(), "{case}: crossing edge is gone");
        assert_eq!(
            at(&after, lane),
            lane_before,
            "{case}: surviving lane and P_F15"
        );
        assert_eq!(s.st.leases, leases, "{case}: leases");

        // Structural cleanup could remove the edge even if delete policy explicitly notified the lane.
        let derived = crate::derived::affected(&derived_rows(&before), &derived_rows(&after));
        assert_eq!(
            derived.into_iter().collect::<Vec<_>>(),
            [run],
            "{case}: derived-only changes"
        );
        let stored = &s.st.dag.commits[&commit];
        assert!(stored.affected_complete, "{case}: affected is complete");
        assert_eq!(stored.affected, [run], "{case}: stored affected list");

        let mut has_run_existence = false;
        for row in
            s.st.feed.rows.iter().filter(|row| {
                row.commit == Some(commit) && matches!(row.op.as_str(), "+" | "-" | "~")
            })
        {
            has_run_existence |= row.node == Some(run) && row.aspect == "existence";
            assert_eq!(
                row.affected,
                [run],
                "{case}: feed affected list for {:?} {} {}",
                row.node,
                row.aspect,
                row.name
            );
        }
        assert!(has_run_existence, "{case}: run existence key in feed");
    }
}

#[test]
fn a_delete_under_a_lease_names_the_leases() {
    let mut s = S::base();
    base_block(&mut s);
    s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(3))],
            next: false,
            scope: None,
            role: None,
            agent: Some("dev".into()),
            ttl: Some(t("10m")),
            start: false,
            run: None,
            session: false,
        },
        orch(),
    );
    let r = s.refused(
        tx(vec![crate::tx::Stmt::Delete {
            target: Target::Id(Nid(3)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }]),
        orch(),
        "E409",
    );
    assert_eq!(keys(&r), vec!["statement", "leases", "written"]);
    let e = r.error.unwrap();
    let Some(Kv::List(ls)) = e.get("leases") else {
        panic!("leases is a list")
    };
    assert_eq!(ls[0].member("id"), Some(&Kv::Str("L-2".into())));
    assert_eq!(ls[0].member("holder"), Some(&Kv::Str("dev".into())));
    assert_eq!(ls[0].member("node"), Some(&Kv::Node(Nid(3))));
    // A root-node refusal of the same block would come first (DP-010 before DP-005); here the lease case is the
    // first precondition that fails, before the references.
}

#[test]
fn init_refuses_what_it_cannot_validate() {
    for (params, want) in [
        (vec!["no.such.key=1"], "config_key"),
        (vec!["lease.ttl-default=1ms"], "config_value"),
        (vec!["store.log-extent-bytes=64KiB"], "config_value"),
        (vec!["default-branch=dev"], "config_value"),
    ] {
        let mut st = crate::api::Store::new();
        let r = st.run(
            &Cmd::Init {
                seed: 1,
                params: params.iter().map(|p| p.to_string()).collect(),
                default_branch: None,
                tree: None,
            },
            &Ctx::default(),
        );
        assert_eq!(code(&r), Some(want), "{params:?}");
        assert_eq!(r.exit, 2);
        assert!(st.inited.is_none(), "nothing created");
    }
    let mut st = crate::api::Store::new();
    let r = st.run(
        &Cmd::Init {
            seed: 1,
            params: vec![
                "store.log-extent-bytes=64KiB".into(),
                "store.commit.inline-max-bytes=4KiB".into(),
                "lease.ttl-default=900s".into(),
            ],
            default_branch: Some("lane/dev".into()),
            tree: None,
        },
        &Ctx::default(),
    );
    let Data::Init(_, init, config) = r.data else {
        panic!("{:?}", r.error)
    };
    assert_eq!(init["store.log-extent-bytes"], 1 << 16);
    assert_eq!(config["lease.ttl-default"], "15m");
    assert_eq!(config["default-branch"], "lane/dev");
    assert!(!config.contains_key("store.log-extent-bytes"));
}

/// `Init` designates an exact, registered non-Git root and writes one durable directory head.
#[test]
fn init_designates_explicit_non_git_tree() {
    use crate::api::RuntimeSnap;
    use crate::clock::{EnvClock, Hlc};
    use crate::heads::{Head, HeadKind, Target as HeadTarget};
    use crate::links::{EnvGitCommit, EnvHead};
    use crate::r4::settle::{Designated, writer_tree};
    use crate::r4::tree::TreeOp;

    const ROOT: &str = "D:/work";
    const WALL_MS: i64 = 12_345;
    let registered = |root: &str| {
        let mut s = S { st: Store::new() };
        s.ok(
            Cmd::EnvClock(EnvClock {
                set_wall_ms: Some(WALL_MS),
                ..EnvClock::default()
            }),
            Ctx::default(),
        );
        let tree = s.ok(
            Cmd::EnvTree {
                tree: root.into(),
                volume: None,
                caps: None,
                ops: vec![TreeOp::Mkdir {
                    path: "child".into(),
                    case_sensitive: None,
                }],
            },
            Ctx::default(),
        );
        assert!(matches!(tree.data, Data::Tree(t) if t.tree == root && t.dirs == 1));
        s
    };
    let init = |s: &mut S, tree: Option<&str>| {
        s.ok(
            Cmd::Init {
                seed: 42,
                params: vec![],
                default_branch: None,
                tree: tree.map(str::to_string),
            },
            Ctx::default(),
        )
    };
    let runtime = |s: &mut S| -> Box<RuntimeSnap> {
        let Data::Runtime(runtime) = s.ok(Cmd::Runtime, Ctx::default()).data else {
            panic!("expected a runtime snapshot");
        };
        runtime
    };
    let state = |s: &mut S| {
        let Data::State(state) = s
            .ok(
                Cmd::State {
                    ref_: Some("main".into()),
                    at: None,
                    parts: None,
                },
                Ctx::default(),
            )
            .data
        else {
            panic!("expected a versioned snapshot");
        };
        state
    };

    let mut omitted = registered(ROOT);
    let omitted_clock = omitted.st.hlc;
    let omitted_reply = init(&mut omitted, None);
    assert_eq!(
        omitted.st.hlc, omitted_clock,
        "omitted tree leaves HLC unchanged"
    );
    let omitted_runtime = runtime(&mut omitted);
    assert!(omitted_runtime.heads.is_empty());
    assert!(omitted.st.designation().is_empty());
    let omitted_state = state(&mut omitted);

    let mut explicit = registered(ROOT);
    let clock_before = explicit.st.hlc;
    let wall_before = explicit.st.env.wall_ms;
    assert_eq!(clock_before, Hlc::default());
    assert_eq!(wall_before, WALL_MS);
    let expected_hlc = ((wall_before as u64) << 16).max(clock_before.seq + 1);
    let explicit_reply = init(&mut explicit, Some(r"d:\work\"));
    let initial = runtime(&mut explicit);
    assert_eq!(initial.heads.len(), 1, "initial directory designation");
    assert_eq!(
        initial.heads[0],
        Head {
            kind: HeadKind::Directory,
            key: ROOT.into(),
            target: HeadTarget::Ref("main".into()),
            designated: true,
            expected_ref: None,
            base: None,
            hlc: expected_hlc,
        },
    );
    assert!(expected_hlc > clock_before.seq);
    assert_eq!(
        explicit.st.hlc.seq, expected_hlc,
        "directory head advances the HLC sequence"
    );
    assert_eq!(explicit.st.hlc.commit, clock_before.commit);
    let designation = explicit.st.designation();
    assert_eq!(
        designation,
        vec![Designated {
            branch: "main".into(),
            tree: ROOT.into(),
            expected_ref: None,
            base: None,
        }]
    );
    assert!(writer_tree(
        "main",
        ROOT,
        &designation,
        &explicit.st.files.git
    ));

    assert_eq!(explicit_reply, omitted_reply);
    assert_eq!(
        (
            explicit_reply.exit,
            explicit_reply.branch.as_deref(),
            explicit_reply.rev
        ),
        (0, Some("main"), Some(0))
    );
    assert!(matches!(explicit_reply.data, Data::Init(..)));
    assert_eq!(initial.counters, (0, 1, 1, 0, 1));
    assert_eq!(initial.counters, omitted_runtime.counters);
    assert_eq!(initial.refs, omitted_runtime.refs);
    let [main] = initial.refs.as_slice() else {
        panic!("expected one initial ref");
    };
    assert_eq!(
        (main.id, main.name.as_str(), main.kind, main.tip),
        (0, "main", RefKind::Work, None)
    );
    let explicit_state = state(&mut explicit);
    assert_eq!(explicit_state, omitted_state);
    assert_eq!(explicit_state.commit, None);
    assert!(explicit_state.nodes.is_empty());
    assert!(explicit_state.schema.is_empty());

    for (root, tree) in [(ROOT, "D:/work/child"), ("/", ""), ("D:/", "d:")] {
        let mut other = registered(root);
        assert_eq!(init(&mut other, Some(tree)), omitted_reply);
        assert!(
            runtime(&mut other).heads.is_empty(),
            "ineligible Init tree {tree:?}"
        );
    }

    let mut git = registered(ROOT);
    let commit = "01".repeat(20);
    let branch = "refs/heads/main";
    let association = git.ok(
        Cmd::EnvGit {
            repo: "example".into(),
            algo: Some(crate::value::Algo::Sha1),
            commits: vec![EnvGitCommit {
                id: format!("sha1:{commit}"),
                parents: vec![],
                committer_time: 12,
                author_time: 12,
                tree: vec![],
            }],
            refs: vec![(branch.into(), Some(format!("sha1:{commit}")))],
            heads: vec![(ROOT.into(), EnvHead::Ref(branch.into()))],
        },
        Ctx::default(),
    );
    assert_eq!(association.data, Data::Git("example".into(), 1));
    let (repo, head) = git
        .st
        .files
        .git
        .of_tree(ROOT)
        .expect("registered Git association");
    assert_eq!(head, &crate::r4::git::Head::Ref(branch.into()));
    assert_eq!(repo.refs[branch], commit);
    assert!(repo.commits.contains_key(&commit));
    assert_eq!(init(&mut git, Some(ROOT)), omitted_reply);
    assert!(
        runtime(&mut git)
            .heads
            .iter()
            .all(|head| head.kind != HeadKind::Directory || head.key != ROOT),
        "Git-associated root has no ordinary directory head"
    );
}

/// A bulk claim with `start`: the commit takes the first HLC, each lease's `Lease` record the next, in grant order
/// ([F11 §6] field 36); a Codex holder's lease carries its root session ([API §10.1]).
#[test]
fn leases_record_their_own_hlc_and_root_session() {
    let mut s = S::base();
    s.ok(tx(vec![task("a", "A"), task("b", "B")]), orch());
    let r = s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(1)), Target::Id(Nid(2))],
            next: false,
            scope: None,
            role: None,
            agent: Some("dev".into()),
            ttl: None,
            start: true,
            run: None,
            session: false,
        },
        orch(),
    );
    let commit_hlc = s.st.dag.commits[&r.rev_new.unwrap()].append_hlc;
    let (h2, h3) = (s.st.leases[&2].claimed_hlc, s.st.leases[&3].claimed_hlc);
    assert!(commit_hlc < h2 && h2 < h3, "{commit_hlc} {h2} {h3}");
    let rt = s.st.runtime();
    assert_eq!(
        rt.leases
            .iter()
            .find(|l| l.lease.id == 3)
            .unwrap()
            .lease
            .claimed_hlc,
        h3
    );
    s.ok(tx(vec![task("c", "C")]), orch());
    let codex = Ctx {
        door: Door::Mcp,
        meta: Some(Meta {
            thread_id: Some("T1".into()),
            session_id: Some("S0".into()),
            sandbox_cwd: None,
        }),
        ..Default::default()
    };
    s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(3))],
            next: false,
            scope: None,
            role: None,
            agent: None,
            ttl: None,
            start: false,
            run: None,
            session: false,
        },
        codex,
    );
    let l =
        s.st.leases
            .values()
            .find(|l| l.task == Some(Nid(3)))
            .unwrap();
    assert_eq!(l.holder, "codex:T1");
    assert_eq!(l.root_session, Some(blake3_128(&[b"codex:S0"])));
    assert_eq!(s.st.leases[&2].root_session, None);
}

// spec: [F13 §3.6] I43′
#[test]
fn append_hlc_follows_global_seq_under_wall_steps() {
    use crate::canon::i43p_append_hlc_monotone;
    use crate::clock::EnvClock;

    assert!(
        i43p_append_hlc_monotone([]),
        "empty append_hlc sequence is monotone"
    );
    assert!(i43p_append_hlc_monotone([8]), "one append_hlc is monotone");
    assert!(
        i43p_append_hlc_monotone([4, 4, 9]),
        "equal append_hlc values may precede a rise"
    );
    assert!(
        !i43p_append_hlc_monotone([4, 9, 8]),
        "later append_hlc descent must fail"
    );
    println!("I43 control rejected a later append_hlc descent");
    assert!(
        !i43p_append_hlc_monotone([9, 4, 8]),
        "first append_hlc descent must fail"
    );

    const WALL_MS: i64 = 1_790_000_010_000;
    const LANE: &str = "lane/clock";
    let mut s = S::base();
    let seed = s
        .ok(tx(vec![task("seed", "Seed")]), orch())
        .rev_new
        .unwrap();
    let main_id = s.st.dag.commits[&seed].ref_id;
    let lane = s.ok(
        Cmd::BranchCreate {
            name: "clock".into(),
            from: None,
            kind: None,
        },
        orch(),
    );
    let Data::BranchCreate(lane_name, lane_id, _, Some(fork)) = lane.data else {
        panic!("expected a writable lane forked from the seed commit");
    };
    assert_eq!((lane_name.as_str(), fork), (LANE, seed));
    assert_ne!(lane_id, main_id);

    let cases = [
        ("forward", "main", main_id, WALL_MS, true),
        ("equal", LANE, lane_id, WALL_MS, false),
        ("backward", "main", main_id, WALL_MS - 1_000, false),
        ("forward again", LANE, lane_id, WALL_MS + 1_000, true),
    ];
    let mut previous_append_hlc = s.st.dag.commits[&seed].append_hlc;
    let mut last_measured_seq = seed;
    for (index, (case, branch, ref_id, wall, forward)) in cases.into_iter().enumerate() {
        let injection = if forward {
            Some(EnvClock {
                set_wall_ms: Some(wall),
                ..Default::default()
            })
        } else if wall < WALL_MS {
            Some(EnvClock {
                step_ms: Some(-1_000),
                ..Default::default()
            })
        } else {
            None
        };
        if let Some(injection) = injection {
            s.ok(Cmd::EnvClock(injection), Ctx::default());
        }
        assert_eq!(s.st.env.wall_ms, wall, "{case}: injected wall");
        let high_water = s.st.hlc.seq.max(s.st.hlc.commit);
        let wall_hlc = (wall as u64) << 16;
        let reply = s.ok(
            tx(vec![task(&format!("clock{index}"), case)]),
            Ctx {
                no_dedupe: true,
                ..orch_on(branch)
            },
        );
        assert_eq!(reply.outcome, Outcome::Ok);
        let seq = reply.rev_new.expect("a distinct task appends a commit");
        assert_eq!(seq, seed + index as u64 + 1, "{case}: global sequence");
        let stored = &s.st.dag.commits[&seq];
        assert_eq!((stored.seq, stored.ref_id), (seq, ref_id), "{case}: commit");
        let expected = if forward {
            assert!(wall_hlc > high_water, "{case}: wall must lead the HLC");
            wall_hlc
        } else {
            high_water + 1
        };
        assert_eq!(stored.append_hlc, expected, "{case}: stored append_hlc");
        assert!(
            stored.append_hlc > previous_append_hlc,
            "{case}: append order"
        );
        previous_append_hlc = stored.append_hlc;
        last_measured_seq = seq;
    }
    let append_hlcs =
        s.st.dag
            .commits
            .range(seed..=last_measured_seq)
            .map(|(_, commit)| commit.append_hlc);
    assert!(
        i43p_append_hlc_monotone(append_hlcs),
        "stored append_hlc must be monotone in global sequence order"
    );
}

const I43P_WALL_MS: i64 = 1_790_000_010_000;

struct I43pRow {
    lane: &'static str,
    wall_ms: i64,
    seq_delta: u64,
    append_hlc: (u64, u16),
}

fn i43p_input() -> [I43pRow; 4] {
    use std::fs::File;
    use std::io::{ErrorKind, Read};

    const MAX_BYTES: usize = 170;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/canonical/i43-append-hlc-v1.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!("I43P_INPUT_ABSENT: pinned independent fixture");
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert!(
        bytes.len() <= MAX_BYTES,
        "I43 fixture exceeds its byte limit"
    );
    assert_eq!(
        bytes.last(),
        Some(&b'\n'),
        "I43 fixture requires terminal LF"
    );
    assert!(
        bytes
            .iter()
            .all(|b| *b == b'\n' || (b' '..=b'~').contains(b)),
        "I43 fixture requires printable ASCII and LF"
    );
    let input = std::str::from_utf8(&bytes).expect("I43 fixture decoding");
    let mut lines = input.lines();
    assert_eq!(
        lines.next(),
        Some("i43-append-hlc-v1"),
        "I43 fixture header"
    );

    let inputs = [
        ("A", "main", I43P_WALL_MS),
        ("B", "lane/clock", I43P_WALL_MS),
        ("A", "main", I43P_WALL_MS - 1),
        ("B", "lane/clock", I43P_WALL_MS + 1),
    ];
    let rows = std::array::from_fn(|index| {
        let row = index + 1;
        let line = lines
            .next()
            .unwrap_or_else(|| panic!("missing I43 row {row}"));
        assert!(
            !line.is_empty() && line.len() <= 37,
            "I43 row {row}: line length"
        );
        let fields: Vec<_> = line.split(' ').collect();
        let [branch, wall, delta, physical, counter] = fields.as_slice() else {
            panic!("I43 row {row}: expected five single-space-delimited fields");
        };
        let ms = |token: &str| {
            assert!(
                token.len() == 13
                    && !token.starts_with('0')
                    && token.bytes().all(|b| b.is_ascii_digit()),
                "I43 row {row}: invalid milliseconds {token:?}"
            );
            token.parse::<u64>().expect("I43 milliseconds fit in u64")
        };
        let (expected_branch, lane, expected_wall) = inputs[index];
        let wall_ms = ms(wall) as i64;
        assert_eq!(
            (*branch, wall_ms),
            (expected_branch, expected_wall),
            "I43 row {row}: input"
        );
        assert!(
            matches!(delta.as_bytes(), [b'1'..=b'9']),
            "I43 row {row}: invalid sequence delta"
        );
        let seq_delta = delta.parse::<u64>().expect("I43 sequence delta is a digit");
        assert!(
            (*counter == "0" || !counter.starts_with('0'))
                && counter.bytes().all(|b| b.is_ascii_digit()),
            "I43 row {row}: invalid counter {counter:?}"
        );
        let counter = counter
            .parse::<u16>()
            .unwrap_or_else(|_| panic!("I43 row {row}: counter must fit in u16"));
        I43pRow {
            lane,
            wall_ms,
            seq_delta,
            append_hlc: (ms(physical), counter),
        }
    });
    assert!(lines.next().is_none(), "trailing I43 fixture records");
    rows
}

/// Replay the independent I43′ local append-clock case using ordinary Store commands.
#[test]
fn i43p_append_hlc_independent_fixture() {
    use crate::clock::EnvClock;

    const LANE: &str = "lane/clock";
    let rows = i43p_input();
    let mut s = S::base();
    let cli = |branch| Ctx {
        no_dedupe: true,
        ..orch_on(branch)
    };
    let reply = s.run(tx(vec![task("seed", "I43 seed")]), cli("main"));
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Ok, 0),
        "I43 seed: {reply:?}"
    );
    let seed = reply.commit.expect("I43 seed appends a commit");
    assert_eq!(reply.rev_new, Some(seed), "I43 seed reply");
    assert_eq!(s.st.commit_seq, seed, "I43 seed sequence");
    let main = s.st.dag.live("main").expect("I43 main ref");
    assert_eq!(main.tip, Some(seed), "I43 main seed tip");
    let main_id = main.id;
    assert_eq!(s.st.dag.commits[&seed].ref_id, main_id, "I43 seed ref ID");
    let seeded = s.st.dag.state_at(Some(seed), &s.st.alloc);
    let mut nodes = seeded.nodes.iter();
    let (&nid, node) = nodes.next().expect("I43 seed creates a task");
    assert!(
        nodes.next().is_none() && node.live(),
        "I43 seed has one live node"
    );
    assert_eq!(
        (node.kind.as_str(), node.status.as_str()),
        ("task", "open"),
        "I43 seed node"
    );

    let fork = s.run(
        Cmd::BranchCreate {
            name: LANE.into(),
            from: Some("main".into()),
            kind: None,
        },
        cli("main"),
    );
    assert_eq!(
        (fork.outcome, fork.exit),
        (Outcome::Ok, 0),
        "I43 fork: {fork:?}"
    );
    let Data::BranchCreate(name, lane_id, RefKind::Work, Some(fork_seq)) = fork.data else {
        panic!("I43 lane fork: {fork:?}");
    };
    assert_eq!((name.as_str(), fork_seq), (LANE, seed), "I43 fork reply");
    let lane = s.st.dag.live(LANE).expect("I43 lane ref");
    assert_eq!(
        (lane.id, lane.fork, lane.tip),
        (lane_id, Some(seed), Some(seed)),
        "I43 stored fork"
    );
    assert_ne!(lane_id, main_id, "I43 distinct refs");
    assert_eq!(
        s.st.dag.live("main").unwrap().tip,
        Some(seed),
        "I43 main tip after fork"
    );
    assert_eq!(s.st.commit_seq, seed, "I43 fork does not append a commit");
    assert!(
        s.st.hlc.seq.max(s.st.hlc.commit) < ((I43P_WALL_MS as u64) << 16),
        "I43 setup clocks precede first wall input"
    );

    let key = Key::Node(nid, Aspect::Field("title".into()));
    let mut previous_append = s.st.dag.commits[&seed].append_hlc;
    for (index, row) in rows.into_iter().enumerate() {
        let step = index + 1;
        let branch = row.lane;
        let (peer, ref_id) = if branch == "main" {
            (LANE, main_id)
        } else {
            ("main", lane_id)
        };
        let before_seq = s.st.commit_seq;
        let before_maxima = (s.st.hlc.seq, s.st.hlc.commit);
        let before_tip =
            s.st.dag
                .live(branch)
                .and_then(|r| r.tip)
                .expect("I43 prior destination tip");
        let peer_tip =
            s.st.dag
                .live(peer)
                .and_then(|r| r.tip)
                .expect("I43 prior other tip");
        let clock = s.run(
            Cmd::EnvClock(EnvClock {
                set_wall_ms: Some(row.wall_ms),
                ..Default::default()
            }),
            Ctx::default(),
        );
        assert_eq!(
            (clock.outcome, clock.exit),
            (Outcome::Ok, 0),
            "I43 row {step}: clock: {clock:?}"
        );
        let Data::Clock(wall, ..) = clock.data else {
            panic!("I43 row {step}: expected native clock result");
        };
        assert_eq!(
            (wall, s.st.env.wall_ms),
            (row.wall_ms, row.wall_ms),
            "I43 row {step}: wall"
        );
        assert_eq!(
            s.st.commit_seq, before_seq,
            "I43 row {step}: clock commit sequence"
        );
        assert_eq!(
            (s.st.hlc.seq, s.st.hlc.commit),
            before_maxima,
            "I43 row {step}: clock maxima"
        );

        let title = format!("I43 title {step}");
        let reply = s.run(tx(vec![set(nid.0, &[("title", t(&title))])]), cli(branch));
        assert_eq!(
            (reply.outcome, reply.exit),
            (Outcome::Ok, 0),
            "I43 row {step}: edit: {reply:?}"
        );
        let seq = reply
            .commit
            .unwrap_or_else(|| panic!("I43 row {step}: missing edit commit"));
        assert_eq!(reply.rev_new, Some(seq), "I43 row {step}: edit reply");
        let stored = &s.st.dag.commits[&seq];
        assert_eq!(
            (stored.seq, s.st.commit_seq),
            (seq, seq),
            "I43 row {step}: appended sequence"
        );
        assert_eq!(
            stored.seq,
            before_seq + 1,
            "I43 row {step}: one new global commit"
        );
        assert_eq!(
            stored.seq,
            seed + row.seq_delta,
            "I43 row {step}: fixture sequence delta"
        );
        assert_eq!(stored.ref_id, ref_id, "I43 row {step}: commit ref ID");
        assert_eq!(
            stored.parents,
            [before_tip],
            "I43 row {step}: destination parent"
        );
        assert_eq!(
            s.st.dag.live(branch).unwrap().tip,
            Some(seq),
            "I43 row {step}: destination tip"
        );
        assert_eq!(
            s.st.dag.live(peer).unwrap().tip,
            Some(peer_tip),
            "I43 row {step}: other tip"
        );
        let state = s.st.dag.state_at(Some(seq), &s.st.alloc);
        assert_eq!(
            state.kstate(&key),
            KState::Plain(Some(KVal::Value(Value::Text(title)))),
            "I43 row {step}: edited title"
        );

        let actual = (stored.append_hlc >> 16, stored.append_hlc as u16);
        assert_eq!(
            actual, row.append_hlc,
            "I43 row {step} {branch}, ref {ref_id}, seq {seq}: stored append_hlc"
        );
        assert!(
            stored.append_hlc > previous_append,
            "I43 row {step}: strict append order"
        );
        assert_eq!(stored.hlc, stored.append_hlc, "I43 row {step}: local HLC");
        assert_eq!(
            (s.st.hlc.seq, s.st.hlc.commit),
            (stored.append_hlc, stored.append_hlc),
            "I43 row {step}: maxima"
        );
        previous_append = stored.append_hlc;
        println!("I43 row {step} {branch}, ref {ref_id}, seq {seq}: stored append_hlc {actual:?}");
    }
}

/// [API §9.1]: a counter assigned is E103; WR-009's role check on the created node precedes WR-011's invariants.
#[test]
fn counters_and_the_order_of_checks() {
    let mut s = S::base();
    s.refused(
        tx(vec![node(
            "a",
            "task",
            &[("title", t("A")), ("reopen_count", P::Int(3))],
        )]),
        orch(),
        "E103",
    );
    // A task without its title (I11, deferred) created by an unleased caller (no role-create row): E406 first.
    s.refused(tx(vec![node("x", "task", &[])]), Ctx::default(), "E406");
    // The same block by the orchestrator fails only I11.
    s.refused(tx(vec![node("x", "task", &[])]), orch(), "E405");
}

/// GD-005 (I13): an `addresses` edge added in the same block counts as added by the block's actor.
#[test]
fn a_review_guard_reads_edges_the_block_adds() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            node(
                "f",
                "finding",
                &[
                    ("title", t("slow")),
                    ("failure_scenario", t("x")),
                    ("f_kind", t("perf")),
                ],
            ),
            task("t", "fix it"),
        ]),
        orch(),
    );
    s.ok(tx(vec![set(1, &[("status", t("confirmed"))])]), orch());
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
            role: Some("code-reviewer".into()),
            agent: Some("rev".into()),
            ttl: Some(t("run")),
            start: false,
            run: Some("r1".into()),
            session: false,
        },
        orch(),
    );
    s.ok(
        tx(vec![node(
            "v",
            "verdict",
            &[
                ("title", t("review")),
                ("role", t("code-reviewer")),
                ("outcome", t("pass")),
            ],
        )]),
        Ctx {
            lease: Some("L-2".into()),
            client: Some("claude".into()),
            ..Default::default()
        },
    );
    s.ok(tx(vec![link(4, "verifies", 1)]), orch());
    let r = s.ok(
        tx(vec![
            link(2, "addresses", 1),
            set(1, &[("status", t("fixed"))]),
        ]),
        orch(),
    );
    let st = s.st.dag.state_at(r.rev_new, &s.st.alloc);
    assert_eq!(st.nodes[&Nid(1)].status, "fixed");
}

/// GD-005 (I13): the writer of committed `addresses` evidence must differ from the review verdict's creator.
#[test]
fn a_finding_cannot_be_fixed_by_its_own_reviewer() {
    use crate::clock::EnvSlots;
    use crate::dag::ViewHistory;
    use crate::state::State;
    use crate::status::History;

    let finding = Nid(1);
    let task_id = Nid(2);
    let verdict_id = Nid(4);
    let addresses = EdgeKey {
        kind: "addresses".into(),
        dst: finding,
        disc: None,
    };
    let verifies = EdgeKey {
        kind: "verifies".into(),
        ..addresses.clone()
    };
    let edge_writer = "edge-writer";
    let assert_evidence = |st: &State, history: ViewHistory<'_>, reviewer, same_actor| {
        let task = st.live(task_id).unwrap();
        let verdict = st.live(verdict_id).unwrap();
        assert_eq!(st.live(finding).unwrap().creator.actor, "orch");
        assert_eq!(task.creator.actor, "orch");
        assert!(!task.out[&addresses].flagged);
        assert!(!verdict.out[&verifies].flagged);
        assert_eq!(verdict.kind, "verdict");
        assert_eq!(verdict.text("role"), Some("code-reviewer"));
        assert_eq!(verdict.creator.actor, reviewer);
        assert_eq!(verdict.creator.role, "code-reviewer");
        let addresses_actor = history.edge_actor(task_id, &addresses).unwrap();
        assert_eq!(addresses_actor, edge_writer);
        assert_eq!(
            history.edge_actor(verdict_id, &verifies).as_deref(),
            Some(edge_writer)
        );
        assert_eq!(addresses_actor == verdict.creator.actor, same_actor);
    };

    for (reviewer, same_actor) in [(edge_writer, true), ("rev", false)] {
        let mut s = S::base();
        s.ok(
            tx(vec![
                node(
                    "f",
                    "finding",
                    &[
                        ("title", t("slow")),
                        ("failure_scenario", t("x")),
                        ("f_kind", t("perf")),
                    ],
                ),
                task("t", "fix it"),
            ]),
            orch(),
        );
        s.ok(tx(vec![set(1, &[("status", t("confirmed"))])]), orch());
        s.ok(
            Cmd::RunOpen {
                name: "r1".into(),
                fields: vec![],
            },
            orch(),
        );
        let claim = s.ok(
            Cmd::Claim {
                ids: vec![],
                next: false,
                scope: None,
                role: Some("code-reviewer".into()),
                agent: Some(reviewer.into()),
                ttl: Some(t("run")),
                start: false,
                run: Some("r1".into()),
                session: false,
            },
            orch(),
        );
        let lease = claim.yields[0].rows[0]
            .iter()
            .find(|(key, _)| key == "lease")
            .expect("the code reviewer claim grants a lease")
            .1
            .clone();
        s.ok(
            tx(vec![node(
                "v",
                "verdict",
                &[
                    ("title", t("review")),
                    ("role", t("code-reviewer")),
                    ("outcome", t("pass")),
                ],
            )]),
            Ctx {
                lease: Some(lease),
                ..orch()
            },
        );
        s.ok(
            Cmd::EnvSlots(EnvSlots {
                hold: vec!["claude:s2".into()],
                ..Default::default()
            }),
            Ctx::default(),
        );
        let mut edge_session = Ctx {
            agent: Some(edge_writer.into()),
            ..Default::default()
        };
        edge_session.env.insert("CLAUDECODE".into(), "1".into());
        edge_session
            .env
            .insert("CLAUDE_CODE_SESSION_ID".into(), "s2".into());
        let claim = s.ok(
            Cmd::Claim {
                ids: vec![],
                next: false,
                scope: None,
                role: Some("orchestrator".into()),
                agent: None,
                ttl: None,
                start: false,
                run: None,
                session: true,
            },
            edge_session,
        );
        let lease = claim.yields[0].rows[0]
            .iter()
            .find(|(key, _)| key == "lease")
            .expect("the second orchestrator claim grants a lease")
            .1
            .clone();
        let evidence = s.ok(
            tx(vec![link(4, "verifies", 1), link(2, "addresses", 1)]),
            Ctx {
                lease: Some(lease),
                ..orch()
            },
        );
        let before_tip = s.st.dag.live("main").unwrap().tip;
        assert_eq!(before_tip, evidence.rev_new);
        let commit = &s.st.dag.commits[&before_tip.unwrap()];
        assert_eq!(commit.actor, edge_writer);
        assert_eq!(commit.actor_src, "lease");
        assert_eq!(commit.role, "orchestrator");
        let before = s.st.dag.state_at(before_tip, &s.st.alloc);
        assert_eq!(before.live(finding).unwrap().status, "confirmed");
        assert_evidence(&before, s.st.dag.history(before_tip), reviewer, same_actor);

        let fix = tx(vec![set(1, &[("status", t("fixed"))])]);
        let (expected_tip, expected_status) = if same_actor {
            let refused = s.refused(fix, orch(), "E404");
            assert_eq!(refused.exit, 6);
            assert_eq!(refused.rev_new, None);
            let error = refused.error.unwrap();
            assert_eq!(error.get("statement"), Some(&Kv::Int(1)));
            assert_eq!(error.get("written"), Some(&Kv::Bool(false)));
            (before_tip, "confirmed")
        } else {
            let fixed = s.ok(fix, orch());
            assert_eq!(fixed.outcome, Outcome::Ok);
            assert!(fixed.rev_new > before_tip);
            let commit = &s.st.dag.commits[&fixed.rev_new.unwrap()];
            assert_eq!(commit.actor, "orch");
            assert_eq!(commit.actor_src, "lease");
            assert_eq!(commit.role, "orchestrator");
            (fixed.rev_new, "fixed")
        };
        let after_tip = s.st.dag.live("main").unwrap().tip;
        assert_eq!(after_tip, expected_tip);
        let after = s.st.dag.state_at(after_tip, &s.st.alloc);
        assert_eq!(after.live(finding).unwrap().status, expected_status);
        assert_evidence(&after, s.st.dag.history(after_tip), reviewer, same_actor);
    }
}

/// [LQ/std §7.2] `tx.remember`: a verdict's `DERIVED_FROM` edges go to the findings it is about.
#[test]
fn remember_writes_a_verdicts_derived_from_edges() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            node(
                "f",
                "finding",
                &[("title", t("f")), ("failure_scenario", t("x"))],
            ),
            task("t", "t"),
        ]),
        orch(),
    );
    let r = s.ok(
        Cmd::Mutation {
            name: "tx.remember".into(),
            params: vec![
                ("kind".into(), t("verdict")),
                ("title".into(), t("review")),
                ("text".into(), t("looks fine")),
                (
                    "fields".into(),
                    P::List(vec![t("outcome=pass"), t("role=code-reviewer")]),
                ),
                ("about".into(), P::List(vec![t("#1"), t("#2")])),
            ],
            message: String::new(),
            move_lease: None,
        },
        orch(),
    );
    let st = s.st.dag.state_at(r.rev_new, &s.st.alloc);
    let v = &st.nodes[&Nid(3)];
    let edges: Vec<(&str, u32)> = v.out.keys().map(|k| (k.kind.as_str(), k.dst.0)).collect();
    assert!(edges.contains(&("about", 1)) && edges.contains(&("about", 2)));
    assert!(edges.contains(&("derived_from", 1)));
    assert!(!edges.contains(&("derived_from", 2)), "#2 is a task");
    assert_eq!(
        r.statements.len(),
        5,
        "CREATE, SET body, two ABOUT, one DERIVED_FROM"
    );
}

/// §4.3 row 7: a staging ref takes only `RESOLVE`.
#[test]
fn a_staging_ref_takes_only_resolve() {
    let mut s = S::base();
    base_block(&mut s);
    let tip = s.st.dag.live("main").unwrap().tip;
    let id = s.st.next_ref_id;
    s.st.next_ref_id += 1;
    s.st.dag.refs.insert(
        id,
        Ref {
            id,
            name: "merge/lane.a/main".into(),
            kind: RefKind::Merge,
            tip,
            ref_seq_next: 1,
            fork: tip,
            deleted: false,
            message: None,
            pinned: false,
            moves: Vec::new(),
        },
    );
    s.refused(
        tx(vec![set(3, &[("title", t("x"))])]),
        orch_on("merge/lane.a/main"),
        "E305",
    );
    s.refused(
        tx(vec![crate::tx::Stmt::Resolve {
            key: "#3.title".into(),
            take: crate::tx::Take::Ours,
        }]),
        orch_on("merge/lane.a/main"),
        "not_found",
    );
}

/// [F13] I41′: two concurrent staging refs coexist with a clean sync of a third lane.
#[test]
fn i41_staged_syncs_are_isolated_by_lane() {
    const X_STAGE: &str = "merge/lane/x/from/main";
    const Y_STAGE: &str = "merge/lane/y/from/main";

    let live_tip = |s: &S, name: &str| {
        s.st.dag
            .live(name)
            .and_then(|r| r.tip)
            .unwrap_or_else(|| panic!("{name} must have a live tip"))
    };
    let lane_tips = |s: &S| ["main", "lane/x", "lane/y", "lane/z"].map(|lane| live_tip(s, lane));
    let fresh_on = |lane| Ctx {
        no_dedupe: true,
        ..orch_on(lane)
    };
    let move_under = |node, parent| Stmt::Move {
        target: Target::Id(Nid(node)),
        under: Some(Target::Id(Nid(parent))),
        position: None,
    };
    let sync = |lane: &str| Cmd::Sync {
        lane: Some(lane.into()),
        check: false,
    };

    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "Task A"),
            task("b", "Task B"),
            task("c", "Task C"),
            task("d", "Task D"),
        ]),
        orch(),
    );
    let fork = live_tip(&s, "main");
    for name in ["x", "y", "z"] {
        s.ok(
            Cmd::BranchCreate {
                name: name.into(),
                from: Some("main".into()),
                kind: None,
            },
            orch(),
        );
    }
    assert_eq!(lane_tips(&s), [fork; 4]);

    // Each work lane and main has a forest. Combining the opposing edges
    // produces separate hierarchy cycles for x and y.
    s.ok(tx(vec![move_under(2, 1)]), fresh_on("lane/x"));
    s.ok(tx(vec![move_under(4, 3)]), fresh_on("lane/y"));
    s.ok(
        tx(vec![move_under(1, 2), move_under(3, 4)]),
        fresh_on("main"),
    );
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(4))])]),
        fresh_on("lane/z"),
    );
    let before = lane_tips(&s);
    let [main_tip, x_tip, y_tip, z_tip] = before;
    assert_ne!(main_tip, fork);
    assert_ne!(z_tip, fork);
    assert_ne!(z_tip, main_tip);

    let pairs = [
        ("lane/x", X_STAGE, "#1.parent"),
        ("lane/y", Y_STAGE, "#3.parent"),
    ];
    let [x_stage_tip, y_stage_tip] = pairs.map(|(lane, name, key)| {
        let reply = s.run(sync(lane), fresh_on(lane));
        assert_eq!(reply.outcome, Outcome::Staged, "{lane}: {:?}", reply.error);
        let Data::Merge(data) = reply.data else {
            panic!("{lane} must return staged sync data");
        };
        assert_eq!(
            (data.outcome, data.src.as_str(), data.into.as_str()),
            ("staged", "main", lane)
        );
        assert_eq!(data.staging_ref.as_deref(), Some(name));
        assert!(data.conflicts.is_empty(), "{lane}: {:?}", data.conflicts);
        assert_eq!(data.violations.len(), 1, "{lane}: {:?}", data.violations);
        let violation = &data.violations[0];
        assert_eq!(
            (violation.key.as_str(), violation.class.as_str()),
            (key, "HierarchyCycle"),
        );

        let staging = s.st.dag.live(name).expect("a live staging ref");
        assert_eq!(staging.kind, RefKind::Merge, "{name}");
        let tip = staging.tip.expect("a staged commit");
        assert_eq!(reply.commit, Some(tip), "{name}: staged reply commit");
        assert_eq!(s.st.dag.commits[&tip].kind, "sync", "{name}");
        assert_eq!(
            lane_tips(&s),
            before,
            "{lane}: staging moved an original tip"
        );
        tip
    });
    assert_ne!(x_stage_tip, y_stage_tip);
    assert_eq!(
        live_tip(&s, X_STAGE),
        x_stage_tip,
        "staging y must preserve x's staging tip"
    );

    for (lane, name, _) in pairs {
        let reply = s.refused(sync(lane), fresh_on(lane), "staging_exists");
        assert_eq!(
            reply.error.unwrap().get("staging_ref"),
            Some(&Kv::Str(name.into())),
            "{lane}: a retry must name its own staging ref"
        );
        assert_eq!(
            lane_tips(&s),
            before,
            "{lane}: refusal moved an original tip"
        );
        assert_eq!(
            live_tip(&s, X_STAGE),
            x_stage_tip,
            "{lane}: x after refusal"
        );
        assert_eq!(
            live_tip(&s, Y_STAGE),
            y_stage_tip,
            "{lane}: y after refusal"
        );
    }

    let reply = s.run(sync("lane/z"), fresh_on("lane/z"));
    assert_eq!(reply.outcome, Outcome::Ok, "{:?}", reply.error);
    let Data::Merge(data) = reply.data else {
        panic!("lane/z must return landed sync data");
    };
    assert_eq!(
        (data.outcome, data.src.as_str(), data.into.as_str()),
        ("landed", "main", "lane/z"),
    );
    assert!(
        data.conflicts.is_empty() && data.violations.is_empty(),
        "{data:?}"
    );
    assert!(data.staging_ref.is_none(), "{data:?}");
    let z_landed = live_tip(&s, "lane/z");
    assert_ne!(z_landed, z_tip);
    assert_eq!(
        reply.commit,
        Some(z_landed),
        "landed z reply must name the live z tip"
    );
    let commit = &s.st.dag.commits[&z_landed];
    assert_eq!(commit.kind, "sync");
    assert_eq!(commit.sync_base, Some(main_tip));
    assert!(s.st.dag.live("merge/lane/z/from/main").is_none());
    assert_eq!(lane_tips(&s), [main_tip, x_tip, y_tip, z_landed]);
    assert_eq!(live_tip(&s, X_STAGE), x_stage_tip, "x after z sync");
    assert_eq!(live_tip(&s, Y_STAGE), y_stage_tip, "y after z sync");
}

/// CX-7: two harnesses' variables give no session identity and a warning only when the detection step decides the
/// client; family-W results carry the warning.
#[test]
fn two_harnesses_warn_when_detection_decides() {
    let s = S::base();
    let mut two = Ctx::default();
    two.env.insert("CLAUDECODE".into(), "1".into());
    two.env.insert("CLAUDE_CODE_SESSION_ID".into(), "s7".into());
    two.env.insert("CODEX_THREAD_ID".into(), "T2".into());
    let c = s.st.resolve(&two, false).unwrap();
    assert_eq!((c.client, c.session.clone()), ("generic", None));
    assert!(c.warnings.contains(&"two_harnesses".to_string()));
    let named = Ctx {
        client: Some("claude".into()),
        ..two.clone()
    };
    let c = s.st.resolve(&named, false).unwrap();
    assert_eq!(c.client, "claude");
    assert!(c.session.is_some(), "the detection step did not decide");
    assert!(c.warnings.is_empty());
    let mut s = S::base();
    s.ok(tx(vec![task("a", "A")]), orch());
    let r = s.ok(
        Cmd::BranchCreate {
            name: "w".into(),
            from: None,
            kind: None,
        },
        Ctx {
            lease: Some("L-1".into()),
            ..two
        },
    );
    assert!(r.warnings.contains(&"two_harnesses".to_string()));
}

#[test]
fn observations_show_moves_parts_and_views() {
    let mut s = S::base();
    base_block(&mut s);
    s.ok(
        Cmd::BranchCreate {
            name: "a".into(),
            from: None,
            kind: None,
        },
        orch(),
    );
    let r = s.ok(
        Cmd::History {
            ref_: None,
            since_seq: 0,
        },
        Ctx::default(),
    );
    let Data::History(commits, moves) = r.data else {
        panic!()
    };
    assert_eq!(commits.len(), 1);
    assert_eq!(moves.len(), 1);
    assert_eq!(moves[0].0, "lane/a");
    assert_eq!(
        moves[0].2, 1,
        "after_seq: the newest commit appended before it"
    );
    // A move before commit `since_seq` is not listed ([API §15.8]).
    let r = s.ok(
        Cmd::History {
            ref_: None,
            since_seq: 2,
        },
        Ctx::default(),
    );
    let Data::History(_, later) = r.data else {
        panic!()
    };
    assert!(later.is_empty());
    assert_eq!(s.st.runtime().moves.len(), 1);
    let r = s.ok(
        Cmd::State {
            ref_: None,
            at: Some(1),
            parts: Some(vec!["derived".into()]),
        },
        Ctx::default(),
    );
    let Data::State(snap) = r.data else { panic!() };
    assert_eq!((snap.ref_.clone(), snap.commit), (None, Some(1)));
    assert_eq!(snap.parts, [false, false, true]);
    s.refused(
        Cmd::Maintain {
            op: "promote".into(),
            ref_: None,
        },
        orch(),
        "usage",
    );
    s.ok(
        Cmd::Maintain {
            op: "promote".into(),
            ref_: Some("lane/a".into()),
        },
        orch(),
    );
}

/// EG-024, EG-027, EG-028, EG-030: a plain delete restricts the destination and drops the source's crossing edge.
#[test]
fn plain_delete_restricts_targets_and_drops_structural_sources() {
    let snapshot = |s: &S| s.st.snapshot("main", s.st.dag.live("main").unwrap().tip);
    let delete = |id| {
        tx(vec![Stmt::Delete {
            target: Target::Id(id),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }])
    };
    for (kind, destination_kind) in [("scoped_to", "area"), ("duplicate_of", "note")] {
        let mut s = S::base();
        let created = s.ok(
            tx(vec![
                node("source", "note", &[("title", t("Source"))]),
                node(
                    "destination",
                    destination_kind,
                    &[("title", t("Destination"))],
                ),
            ]),
            orch(),
        );
        let source = created.statements[0].targets[0];
        let destination = created.statements[1].targets[0];
        assert_ne!(source, destination);
        let linked = s.ok(tx(vec![link(source.0, kind, destination.0)]), orch());
        let before = snapshot(&s);
        assert_eq!(before.commit, linked.commit);
        assert_eq!(before.nodes.len(), 2);
        let source_before = repoint_node(&before, source.0);
        let destination_before = repoint_node(&before, destination.0);
        assert!(source_before.node.live() && destination_before.node.live());
        assert_eq!(source_before.node.kind, "note");
        assert_eq!(destination_before.node.kind, destination_kind);
        assert!(destination_before.node.out.is_empty());
        let edge = EdgeKey {
            kind: kind.into(),
            dst: destination,
            disc: None,
        };
        assert_eq!(
            source_before.node.out,
            [(edge, EdgeProps::default())].into()
        );

        let runtime = s.ok(Cmd::Runtime, orch()).data;
        let feed = s.st.feed.rows.clone();
        let sequence = s.st.commit_seq;
        let refusal = s.run(delete(destination), orch());
        assert_eq!(
            code(&refusal),
            Some("E409"),
            "{kind}: plain destination delete returned {:?}",
            refusal.outcome
        );
        assert_eq!((refusal.outcome, refusal.exit), (Outcome::Refused, 6));
        let error = refusal.error.unwrap();
        let impact = format!("{source} {kind} {destination}");
        assert_eq!(
            error.detail.split_once(": ").map(|(_, edges)| edges),
            Some(impact.as_str())
        );
        assert_eq!(error.get("written"), Some(&Kv::Bool(false)));
        assert_eq!((refusal.commit, refusal.rev_new), (None, None));
        assert!(refusal.diff.is_empty() && refusal.markers.is_empty());
        assert!(refusal.ready.is_empty() && refusal.other.is_empty());
        assert_eq!(snapshot(&s), before);
        assert_eq!(s.st.commit_seq, sequence);
        assert_eq!(s.ok(Cmd::Runtime, orch()).data, runtime);
        assert_eq!(s.st.feed.rows, feed);

        let deleted = s.ok(delete(source), orch());
        let commit = sequence + 1;
        let after = snapshot(&s);
        assert_eq!(
            (deleted.commit, deleted.rev_new, after.commit),
            (Some(commit), Some(commit), Some(commit))
        );
        assert_eq!(after.nodes.len(), 2);
        let source_after = repoint_node(&after, source.0);
        assert!(source_after.node.tomb.is_some(), "{kind}: source tombstone");
        assert_eq!(
            source_after.node.out,
            Default::default(),
            "{kind}: crossing edge on source tombstone"
        );
        assert!(source_after.derived.is_none());
        assert_eq!(repoint_node(&after, destination.0), destination_before);
        let stored = &s.st.dag.commits[&commit];
        assert!(stored.affected_complete, "{kind}: affected is complete");
        assert_eq!(stored.affected, [source], "{kind}: only source is affected");
        assert!(deleted.ready.is_empty(), "{kind}: no node becomes ready");

        let deleted = s.ok(delete(destination), orch());
        let after = snapshot(&s);
        assert_eq!(after.commit, deleted.commit);
        assert!(repoint_node(&after, destination.0).node.tomb.is_some());
    }
}

/// TB-005, F08 §3.5: the tombstone keeps the deleting commit as its local revision.
#[test]
fn ordinary_tombstone_retains_deleting_commit() {
    let mut s = S::base();
    let created = s.ok(
        tx(vec![
            node("target", "note", &[("title", t("Target"))]),
            node("other", "note", &[("title", t("Other"))]),
        ]),
        orch(),
    );
    let target = created.statements[0].targets[0];
    let other = created.statements[1].targets[0];
    assert_ne!(target, other);
    let delete_seq = created.commit.expect("create commit") + 1;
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
    assert_eq!(
        (deleted.commit, deleted.rev_new),
        (Some(delete_seq), Some(delete_seq))
    );
    let delete_id = s.st.dag.commits[&delete_seq].id;

    let later = s.ok(
        tx(vec![set(other.0, &[("title", t("Revised other"))])]),
        orch(),
    );
    let later_tip = later.commit.expect("unrelated write commit");
    assert!(later_tip > delete_seq);
    let tip = s.st.dag.live("main").expect("main branch").tip;
    assert_eq!(tip, Some(later_tip));
    let snapshot = s.st.snapshot("main", tip);
    let tombstone = snapshot
        .nodes
        .iter()
        .find(|node| node.id == target)
        .expect("target tombstone");
    assert!(tombstone.node.tomb.is_some());

    let (rev, _, updated) = tombstone.local;
    assert_eq!(
        rev, delete_seq,
        "TB-005: tombstone rev is the deleting sequence"
    );
    assert_eq!(
        updated, delete_seq,
        "TB-005: tombstone updated is the deleting sequence"
    );
    assert_eq!(
        s.st.dag.commits[&rev].id, delete_id,
        "TB-005: tombstone deleting commit ID"
    );
}

/// `POLICY REASSIGN` ([API §9.2]; [RULES/delete-policy-matrix] DO-005, EG-025, EG-026; spec sync 2b S2B-F-57): an
/// area's inbound `scoped_to` edges move to its parent area; with no parent area the delete is refused like the plain
/// restrict, and nothing is written.
#[test]
fn policy_reassign_moves_scoped_to_to_the_parent_area() {
    let mut s = S::base();
    let area = |name: &str, under: Option<&str>| Stmt::Create {
        name: Some(name.into()),
        kind: "area".into(),
        fields: vec![("title".into(), P::Text(name.into()))],
        body: None,
        under: under.map(|u| Target::Var(u.into())),
        position: under.map(|_| crate::tx::Position::Last),
        edges_out: vec![],
        edges_in: vec![],
    };
    s.ok(
        tx(vec![
            area("top", None),
            area("sub", Some("top")),
            node("n", "note", &[("title", P::Text("scoped".into()))]),
        ]),
        orch(),
    );
    s.ok(tx(vec![link(3, "scoped_to", 2)]), orch());
    let del = |n: u32, policy: Option<&str>| {
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(n)),
            policy: policy.map(str::to_string),
            replaced_by: None,
            release: false,
            reason: None,
        }])
    };
    // The plain restrict refuses: a `scoped_to` edge references the area.
    s.refused(del(2, None), orch(), "E409");
    s.ok(del(2, Some("reassign")), orch());
    let main_tip = |s: &S| s.st.dag.live("main").expect("main is live").tip;
    let scope_state = |s: &S, tip| {
        let st = s.st.dag.state_at(tip, &s.st.alloc);
        let note = &st.nodes[&Nid(3)];
        let outgoing: Vec<_> = note
            .out
            .keys()
            .map(|edge| (edge.kind.clone(), edge.dst))
            .collect();
        (
            st.nodes[&Nid(1)].live(),
            st.nodes[&Nid(2)].live(),
            note.live(),
            outgoing,
        )
    };
    let before_tip = main_tip(&s);
    let before_scope = scope_state(&s, before_tip);
    assert_eq!(
        before_scope,
        (true, false, true, vec![("scoped_to".to_string(), Nid(1))]),
        "EG-025: the child is deleted and the live note retains its scope on the live root"
    );

    // EG-026: #1 has no parent area to reassign to.
    let r = s.refused(del(1, Some("reassign")), orch(), "E409");
    let error = r.error.expect("the root Area deletion was refused");
    let written = error
        .keys
        .iter()
        .find_map(|(key, value)| (key == "written").then_some(value));
    assert_eq!(written, Some(&Kv::Bool(false)), "EG-026: written");
    let after_tip = main_tip(&s);
    assert_eq!(after_tip, before_tip, "EG-026: main tip after refusal");
    assert_eq!(
        scope_state(&s, after_tip),
        before_scope,
        "EG-026: scope state after refusal"
    );
}

/// [LQ/errors §5.5], §5.7 (spec sync 2b S2B-F-41): E406's verb-level cases refuse the call as a whole, so their
/// `statement` is null; the statement case names the 1-based statement.
#[test]
fn verb_level_e406_names_no_statement() {
    let mut s = S::base();
    base_block(&mut s);
    let del = || {
        tx(vec![crate::tx::Stmt::Delete {
            target: Target::Id(Nid(3)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }])
    };
    // A node `DELETE` through MCP runs only through `moirai tx` (CLI-only statements).
    let mcp = Ctx {
        door: Door::Mcp,
        ..orch()
    };
    let r = s.refused(del(), mcp, "E406");
    let e = r.error.as_ref().unwrap();
    assert_eq!(e.get("statement"), Some(&Kv::Null), "{e:?}");
    assert_eq!(e.get("written"), Some(&Kv::Bool(false)));
    // The statement case: a developer's node `DELETE` through the CLI.
    let dev = Ctx {
        agent: Some("dev".into()),
        ..Default::default()
    };
    let r = s.refused(del(), dev, "E406");
    let e = r.error.as_ref().unwrap();
    assert_eq!(e.get("statement"), Some(&Kv::Int(1)), "{e:?}");
}

/// GR-018 ([RULES/status-machines]; [F08 §8.5.1]; spec sync 2b): a node of a project kind moves from any of its kind's
/// statuses to any other through `set-status`, unguarded, and is created in any of them; a value outside the kind's
/// statuses is E102.
#[test]
fn a_project_kind_reaches_any_status() {
    use crate::schema::{EnumItem, Item, KindItem, UidDerivation};
    let mut s = S::base();
    let status = |name: &str, rank: u16| {
        Item::Enum(EnumItem {
            kind: Some("spike".into()),
            field: "status".into(),
            name: name.into(),
            rank,
            side: false,
            done: false,
            covers: vec![],
            retired: false,
        })
    };
    s.ok(
        Cmd::Schema {
            items: vec![
                Item::Kind(KindItem {
                    name: "spike".into(),
                    id: 64,
                    uid: UidDerivation::Random,
                    root_variant: false,
                    existence_policy: "delete-wins",
                    title_derived: false,
                    immutable_fields: false,
                    has_done: false,
                    done_derived: false,
                    retired: false,
                }),
                status("idea", 0),
                status("probing", 1),
                status("shelved", 2),
            ],
            message: String::new(),
        },
        orch(),
    );
    s.ok(
        tx(vec![node("a", "spike", &[("title", P::Text("a".into()))])]),
        orch(),
    );
    let state_of_main = |s: &S| {
        let tip = s.st.dag.live("main").and_then(|x| x.tip);
        s.st.dag.state_at(tip, &s.st.alloc)
    };
    let status_of = |s: &S| state_of_main(s).nodes[&Nid(1)].status.clone();
    // Any status to any other, in both directions, with no path between them (a repeated block is a new write, not a
    // default-key replay).
    let fresh = || Ctx {
        no_dedupe: true,
        ..orch()
    };
    for to in ["shelved", "idea", "probing", "shelved"] {
        s.ok(tx(vec![set(1, &[("status", P::Text(to.into()))])]), fresh());
        assert_eq!(status_of(&s), to);
    }
    // A value outside the kind's statuses: the block's LQ equivalent passes it as a parameter, so the binder's type
    // check (E110, [LQ/errors §5.2]) refuses it before the status write would (E102).
    s.refused(
        tx(vec![set(1, &[("status", P::Text("done".into()))])]),
        fresh(),
        "E110",
    );
    assert!(
        crate::status::project_transition(
            &state_of_main(&s).schema,
            "spike",
            "shelved",
            "done",
            crate::status::Door::SetStatus
        )
        .is_err_and(|e| e.code == "E102")
    );
    // Created straight in a later status: one `set-status` step.
    s.ok(
        tx(vec![node(
            "b",
            "spike",
            &[
                ("title", P::Text("b".into())),
                ("status", P::Text("shelved".into())),
            ],
        )]),
        orch(),
    );
}

/// A native schema write preserves the fixed core row and a held project enum key on the same view.
#[test]
fn i11_schema_preserves_core_and_held_project_enum_keys() {
    use crate::schema::{EnumItem, Item};

    let mut s = S::base();
    let schema = |name: &str, rank| Cmd::Schema {
        items: vec![Item::Enum(EnumItem {
            kind: None,
            field: "priority".into(),
            name: name.into(),
            rank,
            side: false,
            done: false,
            covers: vec![],
            retired: false,
        })],
        message: String::new(),
    };
    let fresh = || Ctx {
        no_dedupe: true,
        ..orch()
    };
    let main_tip = |s: &S| s.st.dag.live("main").expect("main branch").tip;
    let priority_rank = |s: &S, name| {
        s.st.dag
            .state_at(main_tip(s), &s.st.alloc)
            .schema
            .value("task", "priority", name)
            .map(|entry| entry.rank)
    };

    let core_tip = main_tip(&s);
    assert_eq!(priority_rank(&s, "P2"), Some(2), "F08 v1 priority ordinal");
    let core_refusal = s.refused(schema("P2", 12), fresh(), "E405");
    assert_eq!(
        core_refusal.error.unwrap().detail,
        "schema weakening: schema:enum:*.priority.P2 is held already"
    );
    assert_eq!(main_tip(&s), core_tip, "tip after core enum refusal");
    assert_eq!(
        priority_rank(&s, "P2"),
        Some(2),
        "core priority rank after refusal"
    );

    let addition = s.ok(schema("project-extra", 40), fresh());
    let project_tip = main_tip(&s);
    assert_ne!(project_tip, core_tip, "project enum advances the tip");
    assert_eq!(addition.commit, project_tip, "project enum commit is live");
    assert_eq!(priority_rank(&s, "project-extra"), Some(40));
    let project_refusal = s.refused(schema("project-extra", 41), fresh(), "E405");
    assert_eq!(
        project_refusal.error.unwrap().detail,
        "schema weakening: schema:enum:*.priority.project-extra is held already"
    );
    assert_eq!(main_tip(&s), project_tip, "tip after project enum refusal");
    assert_eq!(
        priority_rank(&s, "project-extra"),
        Some(40),
        "held project priority rank after refusal"
    );
    assert_eq!(priority_rank(&s, "P2"), Some(2));
}

const IP3_FIXTURE: &str = "ip3-inverse-adjacency-v1";
const IP3_CHANGE: &str = "lane/ip3-change";
const IP3_PEER: &str = "lane/ip3-peer";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Ip3Role {
    A,
    B,
    P,
    Q,
}

impl Ip3Role {
    const ALL: [Self; 4] = [Self::A, Self::B, Self::P, Self::Q];
    const TITLES: [&str; 4] = ["IP3-A", "Peer", "IP3-P", "IP3-Q"];

    fn parse(record: &I5Record<'_>, token: &str) -> Self {
        match token {
            "A" => Self::A,
            "B" => Self::B,
            "P" => Self::P,
            "Q" => Self::Q,
            _ => panic!("{IP3_FIXTURE} line {}: unknown role {token:?}", record.line),
        }
    }
}

type Ip3Pair = (Ip3Role, Ip3Role);

fn ip3_pairs(record: &I5Record<'_>, phase: &str, row: &str) -> Vec<Ip3Pair> {
    let tokens = record.tail(&[phase, row]);
    if tokens == ["-"] {
        return Vec::new();
    }
    assert!(
        (1..=4).contains(&tokens.len()),
        "{IP3_FIXTURE} {phase} {row}: expected one to four pairs or a dash"
    );
    let pairs: Vec<_> = tokens
        .iter()
        .map(|token| {
            let (first, second) = token.split_once(':').unwrap_or_else(|| {
                panic!("{IP3_FIXTURE} {phase} {row}: expected a pair, got {token:?}")
            });
            (
                Ip3Role::parse(record, first),
                Ip3Role::parse(record, second),
            )
        })
        .collect();
    assert!(
        pairs.windows(2).all(|pair| pair[0] < pair[1]),
        "{IP3_FIXTURE} {phase} {row}: expected strictly ascending pairs"
    );
    pairs
}

struct Ip3Expected {
    phase: &'static str,
    out: Vec<Ip3Pair>,
    incoming: Vec<Ip3Pair>,
    parents: [Option<Ip3Role>; 4],
    children: Vec<Ip3Pair>,
    title_b: String,
}

impl Ip3Expected {
    fn read() -> [Self; 3] {
        let text = read_i5_fixture(
            "ip3-inverse-adjacency-v1.cases",
            IP3_FIXTURE,
            512,
            "IP3_INVERSE_ADJACENCY_INPUT_ABSENT",
        );
        let records = i5_records(IP3_FIXTURE, &text);
        assert_eq!(records.len(), 17, "{IP3_FIXTURE}: expected 17 records");
        let [] = records[0].fields(&[IP3_FIXTURE]);
        let [] = records[1].fields(&["roles", "A", "B", "P", "Q"]);
        let (groups, _) = records[2..].as_chunks::<5>();
        std::array::from_fn(|i| {
            let phase = ["history", "changed", "peer"][i];
            let [out, incoming, parents, children, title] = &groups[i];
            let [title_b] = title.fields(&[phase, "title-b"]);
            assert!(
                (1..=32).contains(&title_b.len())
                    && title_b.as_bytes()[0].is_ascii_alphabetic()
                    && title_b
                        .bytes()
                        .all(|byte| byte.is_ascii_alphabetic() || byte == b'-'),
                "{IP3_FIXTURE} {phase} title-b: malformed title {title_b:?}"
            );
            Self {
                phase,
                out: ip3_pairs(out, phase, "out"),
                incoming: ip3_pairs(incoming, phase, "in"),
                parents: parents.fields(&[phase, "parents"]).map(|token| {
                    if token == "-" {
                        None
                    } else {
                        Some(Ip3Role::parse(parents, token))
                    }
                }),
                children: ip3_pairs(children, phase, "children"),
                title_b: title_b.into(),
            }
        })
    }
}

struct Ip3Bindings([(Nid, Uid); 4]);

impl Ip3Bindings {
    fn id(&self, role: Ip3Role) -> Nid {
        self.0[role as usize].0
    }

    fn role(&self, id: Nid) -> Ip3Role {
        Ip3Role::ALL
            .into_iter()
            .find(|&role| self.id(role) == id)
            .unwrap_or_else(|| panic!("unbound I-P3 Task identity {id}"))
    }
}

fn ip3_write(s: &mut S, branch: &str, parent: u64, stmts: Vec<Stmt>) -> u64 {
    let reply = s.ok(tx(stmts), orch_on(branch));
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Ok, 0),
        "{branch} write"
    );
    let seq = reply.commit.expect("I-P3 ordinary commit");
    assert_ne!(seq, parent, "{branch} creates a commit");
    let branch_ref = s.st.dag.live(branch).expect("I-P3 live ref");
    assert_eq!(branch_ref.tip, Some(seq), "{branch} tip");
    let commit = &s.st.dag.commits[&seq];
    assert_eq!(commit.ref_id, branch_ref.id, "{branch} commit ref");
    assert_eq!(commit.kind, "ordinary", "{branch} commit kind");
    assert_eq!(commit.parents, [parent], "{branch} commit parent");
    seq
}

fn ip3_fork(s: &mut S, name: &str, branch: &str, shared: u64) {
    let reply = s.ok(
        Cmd::BranchCreate {
            name: name.into(),
            from: Some(format!("s{shared}")),
            kind: None,
        },
        orch(),
    );
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Ok, 0),
        "{branch} fork"
    );
    assert_eq!(reply.branch.as_deref(), Some(branch), "{branch} reply ref");
    assert_eq!(reply.rev, Some(shared), "{branch} reply revision");
    let Data::BranchCreate(name, id, RefKind::Work, Some(fork)) = reply.data else {
        panic!("{branch}: expected a Work fork");
    };
    assert_eq!(
        (name.as_str(), fork),
        (branch, shared),
        "{branch} reply fork"
    );
    let branch_ref = s.st.dag.live(branch).expect("I-P3 live fork");
    assert_eq!(branch_ref.kind, RefKind::Work, "{branch} ref kind");
    assert_eq!(branch_ref.id, id, "{branch} ref id");
    assert_eq!(branch_ref.fork, Some(shared), "{branch} fork point");
    assert_eq!(branch_ref.tip, Some(shared), "{branch} initial tip");
}

fn ip3_observe_views(
    expected: [Ip3Expected; 3],
    mut observe: impl FnMut(&Ip3Expected, &State, &Index<'_>, &Ip3Bindings),
) {
    use Ip3Role::{A, B, Q};

    let mut s = S::base();
    let [title_a, title_b, title_p, title_q] = Ip3Role::TITLES;
    let created = s.ok(
        tx(vec![
            i5_task("p", title_p, None),
            i5_task("a", title_a, Some("p")),
            i5_task("b", title_b, None),
            i5_task("q", title_q, None),
        ]),
        orch(),
    );
    assert_eq!(
        (created.outcome, created.exit),
        (Outcome::Ok, 0),
        "I-P3 creation"
    );
    let initial = i4_view(&mut s, "main");
    let initial_tip = created.commit.expect("I-P3 creation commit");
    assert_eq!(initial.commit, Some(initial_tip), "I-P3 initial State");
    let bound = I5Bindings::bind_titles(&initial, Ip3Role::TITLES);
    bound.node_rows(&initial, ["A", "B", "P", "Q"]);
    let bindings = Ip3Bindings(bound.0);
    let [a, b, q] = [A, B, Q].map(|role| bindings.id(role));

    let shared = ip3_write(&mut s, "main", initial_tip, vec![link(a.0, "blocks", b.0)]);
    ip3_fork(&mut s, "ip3-change", IP3_CHANGE, shared);
    ip3_fork(&mut s, "ip3-peer", IP3_PEER, shared);
    let changed = ip3_write(
        &mut s,
        IP3_CHANGE,
        shared,
        vec![
            Stmt::Unlink {
                src: Target::Id(a),
                kind: "blocks".into(),
                dst: Target::Id(b),
            },
            link(b.0, "blocks", a.0),
            Stmt::Move {
                target: Target::Id(a),
                under: Some(Target::Id(q)),
                position: None,
            },
        ],
    );
    let peer = ip3_write(
        &mut s,
        IP3_PEER,
        shared,
        vec![set(b.0, &[("title", t("Peer-edited"))])],
    );
    assert_ne!(changed, peer, "I-P3 tips are distinct");

    let store = &s.st;
    assert_eq!(store.dag.live("main").expect("main ref").tip, Some(shared));
    let ctx = orch();
    let caller = store.resolve(&ctx, false).expect("I-P3 reader resolves");
    let world = store.world(&caller, &ctx, Ablations::default(), None);
    let as_of = format!("s{shared}");
    let revisions = [
        (as_of.as_str(), shared, None, ViewKind::AsOf),
        (IP3_CHANGE, changed, Some(IP3_CHANGE), ViewKind::Tip),
        (IP3_PEER, peer, Some(IP3_PEER), ViewKind::Tip),
    ];
    for (expected, (rev, seq, branch, kind)) in expected.iter().zip(revisions) {
        let phase = expected.phase;
        let at = at_rev(store, rev).expect("I-P3 revision parses");
        let view = world.open(Some(&at)).expect("I-P3 view opens");
        assert_eq!(view.commit, Some(seq), "{phase} commit");
        assert_eq!(view.branch.as_deref(), branch, "{phase} branch");
        assert_eq!(view.kind, kind, "{phase} view kind");
        let st = &view.st;
        assert_eq!(
            st.nodes.values().filter(|node| node.live()).count(),
            4,
            "{phase} live Task count"
        );
        for role in Ip3Role::ALL {
            let (id, uid) = bindings.0[role as usize];
            let node = st
                .live(id)
                .unwrap_or_else(|| panic!("{phase}: missing live Task {role:?} at {id}"));
            assert_eq!(node.kind, "task", "{phase} {role:?} kind");
            assert_eq!(node.uid, uid, "{phase} {role:?} UID");
        }
        assert_eq!(
            st.nodes[&b].fields.get("title"),
            Some(&Value::Text(expected.title_b.clone())),
            "{phase} title-b"
        );
        let ev = Ev::new(&world, &view);
        observe(expected, st, ev.ix(), &bindings);
    }
}

#[test]
fn ip3_directed_adjacency_matches_across_visible_versions() {
    ip3_observe_views(Ip3Expected::read(), |expected, st, ix, bindings| {
        let phase = expected.phase;
        let mut out = Vec::new();
        let mut incoming = Vec::new();
        for role in Ip3Role::ALL {
            let id = bindings.id(role);
            for (key, props) in &st.nodes[&id].out {
                if key.kind == "blocks" {
                    assert!(!props.flagged, "{phase} {role:?} out edge is flagged");
                    out.push((role, bindings.role(key.dst)));
                }
            }
            for (src, key, props) in ix.in_edges(id, "blocks") {
                assert_eq!(key.dst, id, "{phase} {role:?} in edge destination");
                assert_eq!(key.kind, "blocks", "{phase} {role:?} in edge kind");
                assert!(!props.flagged, "{phase} {role:?} in edge is flagged");
                incoming.push((role, bindings.role(src)));
            }
        }
        out.sort_unstable();
        incoming.sort_unstable();
        assert_eq!(out, expected.out, "{phase} out");
        assert_eq!(incoming, expected.incoming, "{phase} in");
        let mut inverse: Vec<_> = out.into_iter().map(|(src, dst)| (dst, src)).collect();
        inverse.sort_unstable();
        assert_eq!(incoming, inverse, "{phase} directed inverse");
    });
}

#[test]
fn ip3_parent_adjacency_matches_across_visible_versions() {
    ip3_observe_views(Ip3Expected::read(), |expected, st, ix, bindings| {
        let phase = expected.phase;
        let parents = Ip3Role::ALL.map(|role| {
            st.nodes[&bindings.id(role)]
                .parent
                .map(|id| bindings.role(id))
        });
        let mut children = Vec::new();
        for (&parent, ids) in &ix.children {
            let parent = bindings.role(parent);
            children.extend(ids.iter().map(|&id| (parent, bindings.role(id))));
        }
        children.sort_unstable();
        assert_eq!(parents, expected.parents, "{phase} parents");
        assert_eq!(children, expected.children, "{phase} children");
        let mut inverse: Vec<_> = Ip3Role::ALL
            .into_iter()
            .zip(parents)
            .filter_map(|(child, parent)| parent.map(|parent| (parent, child)))
            .collect();
        inverse.sort_unstable();
        assert_eq!(children, inverse, "{phase} parent inverse");
    });
}

const IF3_FIXTURE: &str = "if3-anchor-adjacency-v1";
const IF3_TITLE: &str = "I-F3 synthetic Task";
const IF3_PATH: &str = "anchor.txt";
const IF3_RENDERED_PATH: &str = "project:anchor.txt";
const IF3_HINT: (u32, u32) = (2, 3);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum If3Label {
    A,
    B,
}

impl If3Label {
    const ALL: [Self; 2] = [Self::A, Self::B];

    fn parse(record: &I5Record<'_>, token: &str) -> Self {
        match token {
            "a" => Self::A,
            "b" => Self::B,
            _ => panic!(
                "{} line {}: unknown anchor label {token:?}",
                record.fixture, record.line
            ),
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Self::A => "file",
            Self::B => "lines",
        }
    }
}

struct If3Expected {
    phase: &'static str,
    keys: Vec<(If3Label, If3Label)>,
    adjacent: bool,
}

impl If3Expected {
    fn read() -> [Self; 3] {
        let input = read_i5_fixture(
            "if3-anchor-adjacency-v1.cases",
            IF3_FIXTURE,
            256,
            "IF3_ANCHOR_ADJACENCY_INPUT_ABSENT",
        );
        let records = i5_records(IF3_FIXTURE, &input);
        let [
            header,
            roles,
            link,
            initial_keys,
            initial_adjacency,
            unlink_a,
            partial_keys,
            partial_adjacency,
            unlink_b,
            final_keys,
            final_adjacency,
        ] = records.as_slice()
        else {
            panic!(
                "{IF3_FIXTURE}: expected 11 records, found {}",
                records.len()
            );
        };
        header.fields::<0>(&[IF3_FIXTURE]);
        roles.fields::<0>(&["roles", "S", "D"]);
        link.fields::<0>(&["link", "S", "at", "D", "a", "b"]);
        unlink_a.fields::<0>(&["unlink", "S", "at", "D", "a"]);
        unlink_b.fields::<0>(&["unlink", "S", "at", "D", "b"]);

        [
            Self::phase("initial", initial_keys, initial_adjacency),
            Self::phase("partial", partial_keys, partial_adjacency),
            Self::phase("final", final_keys, final_adjacency),
        ]
    }

    fn phase(phase: &'static str, key_row: &I5Record<'_>, adjacency_row: &I5Record<'_>) -> Self {
        let keys = match key_row.tail(&[phase, "keys"]) {
            ["-"] => Vec::new(),
            [] => panic!("{IF3_FIXTURE} line {}: missing keys", key_row.line),
            tokens => tokens
                .iter()
                .map(|token| {
                    let (disc, owner) = token
                        .strip_prefix("S:at:D:")
                        .and_then(|row| row.split_once('='))
                        .unwrap_or_else(|| {
                            panic!("{IF3_FIXTURE} line {}: invalid key {token:?}", key_row.line)
                        });
                    (
                        If3Label::parse(key_row, disc),
                        If3Label::parse(key_row, owner),
                    )
                })
                .collect(),
        };
        assert!(
            keys.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "{IF3_FIXTURE} line {}: discriminators must be strictly ascending",
            key_row.line
        );
        let [adjacency] = adjacency_row.fields(&[phase, "adjacency"]);
        let adjacent = match adjacency {
            "S:at:D" => true,
            "-" => false,
            _ => panic!(
                "{IF3_FIXTURE} line {}: invalid adjacency {adjacency:?}",
                adjacency_row.line
            ),
        };
        Self {
            phase,
            keys,
            adjacent,
        }
    }
}

fn if3_bind_tree(s: &mut S) -> Ctx {
    const TREE: &str = "C:/work/if3-witness";
    const HEAD: &str = "sha1:3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c";
    const BLOB: &str = "sha1:4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d";
    s.ok(
        Cmd::EnvTree {
            tree: TREE.into(),
            volume: Some("C".into()),
            caps: None,
            ops: vec![TreeOp::Write {
                path: IF3_PATH.into(),
                // Lines 2–3 are trivial, with nontrivial context on each side.
                bytes: b"Synthetic leading context.\n\n\nSynthetic trailing context.\n".to_vec(),
                btime_ns: None,
            }],
        },
        Ctx::default(),
    );
    s.ok(
        Cmd::EnvGit {
            repo: "if3-witness".into(),
            algo: Some(Algo::Sha1),
            commits: vec![EnvGitCommit {
                id: HEAD.into(),
                parents: Vec::new(),
                committer_time: 1_789_999_000,
                author_time: 1_789_999_000,
                tree: vec![(IF3_PATH.into(), BLOB.into())],
            }],
            refs: vec![("refs/heads/main".into(), Some(HEAD.into()))],
            heads: vec![(TREE.into(), EnvHead::Ref("refs/heads/main".into()))],
        },
        Ctx::default(),
    );
    s.ok(
        Cmd::WorktreeBind {
            dir: TREE.into(),
            ref_: "main".into(),
            replace: false,
        },
        orch(),
    );
    Ctx {
        tree: Some(TREE.into()),
        ..orch()
    }
}

struct If3Yield<'a> {
    file: Nid,
    handle: &'a str,
    kind: &'a str,
}

fn if3_yields<'a>(reply: &'a Reply, verb: &str, created: bool) -> Vec<If3Yield<'a>> {
    let [yielded] = reply.yields.as_slice() else {
        panic!("{verb}: expected one yield");
    };
    assert_eq!(yielded.proc, verb);
    yielded
        .rows
        .iter()
        .map(|row| {
            let [
                (file_col, file),
                (path_col, path),
                (anchor_col, handle),
                (kind_col, kind),
                (created_col, actual_created),
            ] = row.as_slice()
            else {
                panic!("{verb}: expected a complete anchor yield row, found {row:?}");
            };
            assert_eq!(
                [
                    file_col.as_str(),
                    path_col.as_str(),
                    anchor_col.as_str(),
                    kind_col.as_str(),
                    created_col.as_str()
                ],
                ["file", "path", "anchor", "kind", "created"],
                "{verb}: yield columns"
            );
            assert_eq!(path, IF3_RENDERED_PATH, "{verb}: path");
            assert_eq!(
                actual_created,
                if created { "true" } else { "false" },
                "{verb}: created"
            );
            let Some(Target::Id(file)) = crate::tx::parse_node(file) else {
                panic!("{verb}: expected a file node ID, got {file:?}");
            };
            assert!(
                handle.strip_prefix('a').is_some_and(|number| {
                    !number.starts_with('0')
                        && number.bytes().all(|byte| byte.is_ascii_digit())
                        && number.parse::<u32>().is_ok_and(|n| n < u32::MAX)
                }),
                "{verb}: invalid anchor handle {handle:?}"
            );
            If3Yield { file, handle, kind }
        })
        .collect()
}

fn if3_live(snapshot: &Snapshot, id: Nid) -> &SnapNode {
    snapshot
        .nodes
        .iter()
        .find(|row| row.id == id && row.node.live())
        .unwrap_or_else(|| panic!("I-F3 {:?}: missing live node {id}", snapshot.commit))
}

fn if3_check_tip(snapshot: &Snapshot, seq: u64, source: (Nid, Uid), artifact: (Nid, Uid)) {
    assert_eq!(snapshot.ref_.as_deref(), Some("main"));
    assert_eq!(snapshot.commit, Some(seq), "I-F3 main tip");
    let task = &if3_live(snapshot, source.0).node;
    assert_eq!(task.uid, source.1, "s{seq}: Task UID");
    assert_eq!(task.kind, "task", "s{seq}: source kind");
    assert_eq!(task.text("title"), Some(IF3_TITLE), "s{seq}: Task title");
    let file = &if3_live(snapshot, artifact.0).node;
    assert_eq!(file.uid, artifact.1, "s{seq}: artifact UID");
    assert_eq!(file.kind, "artifact", "s{seq}: destination kind");
    let Some(Value::Path(path)) = file.fields.get("path") else {
        panic!("s{seq}: artifact {} has no path", artifact.0);
    };
    assert_eq!(
        (path.root.as_str(), path.text.as_str()),
        ("project", IF3_PATH),
        "s{seq}: artifact path"
    );
}

fn if3_owner(props: &EdgeProps, phase: &str, direction: &str) -> If3Label {
    let anchor = props
        .anchor
        .as_deref()
        .unwrap_or_else(|| panic!("{phase} {direction}: missing anchor property"));
    match (anchor.kind.as_str(), anchor.hint, anchor.window.is_empty()) {
        ("file", None, _) => If3Label::A,
        ("lines", Some(IF3_HINT), false) => If3Label::B,
        _ => panic!("{phase} {direction}: unexpected anchor signature {anchor:?}"),
    }
}

fn if3_check_keys<'a>(
    expected: &If3Expected,
    direction: &str,
    endpoints: [Nid; 2],
    initial: [(&EdgeKey, &EdgeProps); 2],
    edges: impl Iterator<Item = (Nid, &'a EdgeKey, &'a EdgeProps)>,
) {
    let phase = expected.phase;
    let mut keys = Vec::new();
    for (src, key, props) in edges {
        assert_eq!([src, key.dst], endpoints, "{phase} {direction}: endpoints");
        assert_eq!(key.kind, "at", "{phase} {direction}: kind");
        assert!(!props.flagged, "{phase} {direction}: retained key");
        let disc = key
            .disc
            .unwrap_or_else(|| panic!("{phase} {direction}: missing discriminator"));
        let owner = if3_owner(props, phase, direction);
        let (label, (_, original)) = If3Label::ALL
            .into_iter()
            .zip(initial)
            .find(|(_, (original, _))| original.disc == Some(disc))
            .unwrap_or_else(|| panic!("{phase} {direction}: unfamiliar discriminator {disc:?}"));
        assert_eq!(
            props, original,
            "{phase} {direction}: property block for {label:?}"
        );
        assert!(
            !keys
                .iter()
                .any(|&(seen_disc, seen_owner)| seen_disc == label || seen_owner == owner),
            "{phase} {direction}: duplicate discriminator or owner"
        );
        keys.push((label, owner));
    }
    keys.sort_unstable();
    assert_eq!(keys, expected.keys, "{phase} {direction}: keyed owners");
}

fn if3_check_neighbors(
    s: &mut S,
    expected: &If3Expected,
    seq: u64,
    from: Nid,
    to: Nid,
    direction: &str,
) {
    let phase = expected.phase;
    let reply = s.ok(
        Cmd::Query {
            input: QueryInput::Lq(format!(
                "CALL neighbors({from}, depth: 1, types: ['AT']) YIELD node, dir RETURN node, dir"
            )),
            params: Params::new(),
            at: Some(format!("s{seq}")),
            mode: Mode::Run,
            strict_gql: false,
            ablations: Ablations::default(),
        },
        orch(),
    );
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Ok, 0),
        "{phase} {direction}: Query"
    );
    let Data::Query(query) = reply.data else {
        panic!("{phase} {direction}: expected Query data");
    };
    let [view] = query.views.as_slice() else {
        panic!("{phase} {direction}: expected a single Query view");
    };
    assert_eq!(
        (view.commit, view.kind),
        (Some(seq), ViewKind::AsOf),
        "{phase} {direction}: Query view"
    );
    let neighbors = if expected.adjacent {
        vec![vec![V::Node(to), V::text(direction)]]
    } else {
        Vec::new()
    };
    assert_eq!(
        query.rows, neighbors,
        "{phase} {direction}: logical neighbors"
    );
}

#[test]
fn if3_anchor_adjacency_matches_across_visible_versions() {
    let expected = If3Expected::read();
    let mut s = S::base();
    s.ok(tx(vec![task("source", IF3_TITLE)]), orch());
    let setup = i4_view(&mut s, "main");
    let sources: Vec<_> = setup
        .nodes
        .iter()
        .filter(|row| {
            row.node.live() && row.node.kind == "task" && row.node.text("title") == Some(IF3_TITLE)
        })
        .collect();
    let [source] = sources.as_slice() else {
        panic!("I-F3: expected a unique live source Task");
    };
    let (src, src_uid) = (source.id, source.node.uid);

    let ctx = if3_bind_tree(&mut s);
    let parent = i4_view(&mut s, "main").commit.expect("I-F3 setup commit");
    let (first, last) = IF3_HINT;
    let linked = s.ok(
        Cmd::LinkFile {
            node: Target::Id(src),
            specs: vec![IF3_PATH.into(), format!("{IF3_PATH}:{first}-{last}")],
            watch: None,
            planned: false,
            quote: None,
            end: None,
        },
        ctx.clone(),
    );
    let initial_seq = i4_depth_landed(&s, "main", &linked, Some(parent));
    let created = if3_yields(&linked, "tx.link_file", true);
    assert_eq!(created.len(), 2, "I-F3: created anchor count");
    let selected = If3Label::ALL.map(|label| {
        let rows: Vec<_> = created
            .iter()
            .filter(|row| row.kind == label.kind())
            .collect();
        let [row] = rows.as_slice() else {
            panic!("I-F3: expected one created anchor of kind {}", label.kind());
        };
        *row
    });
    let [file, lines] = selected;
    assert_ne!(file.handle, lines.handle, "I-F3: distinct handles");
    assert_eq!(file.file, lines.file, "I-F3: shared destination");
    let dst = file.file;
    assert_ne!(src, dst, "I-F3: distinct endpoints");
    let initial_tip = i4_view(&mut s, "main");
    let dst_uid = if3_live(&initial_tip, dst).node.uid;
    if3_check_tip(&initial_tip, initial_seq, (src, src_uid), (dst, dst_uid));

    let mut parent = initial_seq;
    let [(partial_seq, removed_a), (final_seq, removed_b)] = selected.map(|selected| {
        let removed = s.ok(
            Cmd::UnlinkFile {
                node: Target::Id(src),
                anchor: Some(selected.handle.into()),
                path: None,
            },
            ctx.clone(),
        );
        let seq = i4_depth_landed(&s, "main", &removed, Some(parent));
        let yielded = if3_yields(&removed, "tx.unlink_file", false);
        let [row] = yielded.as_slice() else {
            panic!("s{seq}: expected one unlinked anchor");
        };
        assert_eq!(
            (row.file, row.handle, row.kind),
            (dst, selected.handle, selected.kind),
            "s{seq}: unlinked anchor"
        );
        if3_check_tip(
            &i4_view(&mut s, "main"),
            seq,
            (src, src_uid),
            (dst, dst_uid),
        );
        parent = seq;
        (seq, removed)
    });

    let revisions = [initial_seq, partial_seq, final_seq];
    {
        let reader = orch();
        let caller = s.st.resolve(&reader, false).expect("I-F3 reader resolves");
        let world = s.st.world(&caller, &reader, Ablations::default(), None);
        let open = |seq| {
            let at = at_rev(&s.st, &format!("s{seq}")).expect("I-F3 revision parses");
            let view = world.open(Some(&at)).expect("I-F3 view opens");
            assert_eq!(
                (view.commit, view.kind),
                (Some(seq), ViewKind::AsOf),
                "I-F3 s{seq} view"
            );
            view
        };

        // Bind the opaque discriminators by the two input signatures before classifying either direction.
        let first = open(initial_seq);
        let initial_out = &first.st.live(src).expect("initial live Task").out;
        let initial = If3Label::ALL.map(|label| {
            let matching: Vec<_> = initial_out
                .iter()
                .filter(|(key, props)| {
                    key.kind == "at" && if3_owner(props, "initial", "out") == label
                })
                .collect();
            let [edge] = matching.as_slice() else {
                panic!("initial out: expected one keyed record for {label:?}");
            };
            *edge
        });
        assert_ne!(
            initial[0].0.disc, initial[1].0.disc,
            "initial: distinct anchor discriminators"
        );
        for (expected, seq) in expected.iter().zip(revisions) {
            let view = open(seq);
            let task = view.st.live(src).expect("I-F3 visible Task");
            let artifact = view.st.live(dst).expect("I-F3 visible artifact");
            assert_eq!(
                (task.uid, artifact.uid),
                (src_uid, dst_uid),
                "{}: visible UIDs",
                expected.phase
            );
            let ev = Ev::new(&world, &view);
            if3_check_keys(
                expected,
                "out",
                [src, dst],
                initial,
                task.out
                    .iter()
                    .filter(|(key, _)| key.kind == "at")
                    .map(|(key, props)| (src, key, props)),
            );
            if3_check_keys(
                expected,
                "in",
                [src, dst],
                initial,
                ev.ix().in_edges(dst, "at"),
            );
        }

        for (removed, (key, props)) in [removed_a, removed_b].iter().zip(initial) {
            assert_eq!(
                removed.diff.len(),
                1,
                "unlink {:?}: single changed key",
                removed.commit
            );
            assert_eq!(
                removed.diff.get(&Key::Node(src, Aspect::Edge(key.clone()))),
                Some(&(
                    KState::Plain(Some(KVal::Edge(props.clone()))),
                    KState::ABSENT
                )),
                "unlink {:?}: exact anchor removal",
                removed.commit
            );
        }
    }
    for (expected, seq) in expected.iter().zip(revisions) {
        if3_check_neighbors(&mut s, expected, seq, src, dst, "out");
        if3_check_neighbors(&mut s, expected, seq, dst, src, "in");
    }
}

const I4_DEPTH_FIXTURE: &str = "i4-parent-depth-v1";
const I4_DEPTH_DST: &str = "lane/i4-depth-dst";
const I4_DEPTH_SRC: &str = "lane/i4-depth-src";
const I4_DEPTH_STAGE: &str = "merge/lane/i4-depth-dst/from/lane/i4-depth-src";
const I4_DEPTH_ROLES: [&str; 14] = [
    "D00", "D01", "D02", "D03", "D04", "D05", "D06", "D07", "D08", "D09", "D10", "D11", "P", "L",
];
const I4_D11: usize = 11;
const I4_P: usize = 12;
const I4_L: usize = 13;

type I4Parents = [Option<usize>; I4_DEPTH_ROLES.len()];

struct I4DepthRecord<'a> {
    line: usize,
    fields: Vec<&'a str>,
}

impl<'a> I4DepthRecord<'a> {
    fn new(line: usize, text: &'a str) -> Self {
        assert!(
            !text.is_empty() && text.len() <= 96,
            "{I4_DEPTH_FIXTURE} line {line}: expected 1–96 bytes"
        );
        let fields: Vec<_> = text.split(' ').collect();
        assert!(
            fields.iter().all(|field| !field.is_empty()),
            "{I4_DEPTH_FIXTURE} line {line}: expected single spaces between fields"
        );
        Self { line, fields }
    }

    fn after<const N: usize>(&self, prefix: &[&str]) -> [&'a str; N] {
        assert!(
            self.fields.starts_with(prefix),
            "{I4_DEPTH_FIXTURE} line {}: expected prefix {prefix:?}",
            self.line
        );
        self.fields[prefix.len()..].try_into().unwrap_or_else(|_| {
            panic!(
                "{I4_DEPTH_FIXTURE} line {}: expected {N} fields after {prefix:?}",
                self.line
            )
        })
    }

    fn role(&self, token: &str) -> usize {
        I4_DEPTH_ROLES
            .iter()
            .position(|&role| role == token)
            .unwrap_or_else(|| {
                panic!(
                    "{I4_DEPTH_FIXTURE} line {}: unknown role {token:?}",
                    self.line
                )
            })
    }

    fn number(&self, token: &str) -> u8 {
        assert!(
            !token.is_empty()
                && (token == "0" || !token.starts_with('0'))
                && token.bytes().all(|byte| byte.is_ascii_digit()),
            "{I4_DEPTH_FIXTURE} line {}: invalid decimal {token:?}",
            self.line
        );
        token.parse().unwrap_or_else(|_| {
            panic!(
                "{I4_DEPTH_FIXTURE} line {}: decimal {token:?} exceeds 255",
                self.line
            )
        })
    }

    fn parents(&self, phase: &str) -> I4Parents {
        self.after(&[phase, "parents"])
            .map(|token| (token != "-").then(|| self.role(token)))
    }

    fn depth(&self, phase: &str) -> (usize, u8) {
        let [role, depth] = self.after(&[phase, "depth"]);
        (self.role(role), self.number(depth))
    }
}

struct I4DepthFixture {
    base: I4Parents,
    dst: I4Parents,
    dst_depth: (usize, u8),
    refusal_exit: u8,
    refusal_statement: u8,
    src: I4Parents,
    src_depth: (usize, u8),
    stage: I4Parents,
    stage_depth: (usize, u8),
    stage_exit: u8,
    stage_conflicts: u8,
    stage_violations: u8,
    violation_code: u8,
    violation_role: usize,
}

impl I4DepthFixture {
    fn read() -> Self {
        let text = read_i5_fixture(
            "i4-parent-depth-v1.cases",
            I4_DEPTH_FIXTURE,
            768,
            "I4_PARENT_DEPTH_INPUT_ABSENT",
        );
        let records: Vec<_> = text
            .split_terminator('\n')
            .enumerate()
            .map(|(line, text)| I4DepthRecord::new(line + 1, text))
            .collect();
        let [
            version,
            roles,
            base,
            dst,
            dst_depth,
            refusal,
            src,
            src_depth,
            stage,
            stage_depth,
            result,
            violation,
        ] = records.as_slice()
        else {
            panic!("{I4_DEPTH_FIXTURE}: expected 12 records");
        };
        let [] = version.after(&[I4_DEPTH_FIXTURE]);
        assert_eq!(
            roles.after(&["roles"]),
            I4_DEPTH_ROLES,
            "{I4_DEPTH_FIXTURE} roles"
        );
        let [refusal_exit, refusal_statement, written] = refusal.after(&["dst", "refusal", "E405"]);
        assert_eq!(written, "false", "{I4_DEPTH_FIXTURE}: refusal written flag");
        let [stage_exit, stage_conflicts, stage_violations] =
            result.after(&["stage", "result", "staged"]);
        let [violation_code, violation_key] =
            violation.after(&["stage", "violation", "DepthExceeded"]);
        let role = violation_key.strip_suffix(".parent").unwrap_or_else(|| {
            panic!("{I4_DEPTH_FIXTURE}: expected a parent key, got {violation_key:?}")
        });
        let refusal_statement = refusal.number(refusal_statement);
        assert_ne!(
            refusal_statement, 0,
            "{I4_DEPTH_FIXTURE}: expected a one-based statement"
        );
        Self {
            base: base.parents("base"),
            dst: dst.parents("dst"),
            dst_depth: dst_depth.depth("dst"),
            refusal_exit: refusal.number(refusal_exit),
            refusal_statement,
            src: src.parents("src"),
            src_depth: src_depth.depth("src"),
            stage: stage.parents("stage"),
            stage_depth: stage_depth.depth("stage"),
            stage_exit: result.number(stage_exit),
            stage_conflicts: result.number(stage_conflicts),
            stage_violations: result.number(stage_violations),
            violation_code: violation.number(violation_code),
            violation_role: violation.role(role),
        }
    }
}

struct I4DepthBindings([(Nid, Uid); I4_DEPTH_ROLES.len()]);

impl I4DepthBindings {
    fn bind(base: &Snapshot) -> Self {
        let bindings = I4_DEPTH_ROLES.map(|role| {
            let title = Value::Text(format!("I4 parent depth {role}"));
            let mut rows = base
                .nodes
                .iter()
                .filter(|row| row.node.fields.get("title") == Some(&title));
            let row = rows
                .next()
                .unwrap_or_else(|| panic!("base: missing Task {role}"));
            assert!(rows.next().is_none(), "base: duplicate Task {role}");
            (row.id, row.node.uid)
        });
        let ids: std::collections::BTreeSet<_> = bindings.iter().map(|(id, _)| id).collect();
        let uids: std::collections::BTreeSet<_> = bindings.iter().map(|(_, uid)| uid).collect();
        assert_eq!((ids.len(), uids.len()), (bindings.len(), bindings.len()));
        Self(bindings)
    }

    fn id(&self, role: usize) -> Nid {
        self.0[role].0
    }

    fn parents(&self, view: &Snapshot, branch: &str, tip: u64) -> I4Parents {
        assert_eq!(
            (view.ref_.as_deref(), view.commit),
            (Some(branch), Some(tip))
        );
        assert_eq!(view.nodes.len(), self.0.len(), "{branch}: Task count");
        self.0.map(|(id, uid)| {
            let row = view
                .nodes
                .iter()
                .find(|row| row.id == id)
                .unwrap_or_else(|| panic!("{branch}: missing Task {id}"));
            assert!(row.node.live(), "{branch}: dead Task {id}");
            assert_eq!(row.node.kind, "task", "{branch}: kind at {id}");
            assert_eq!(row.node.uid, uid, "{branch}: UID at {id}");
            row.node.parent.map(|parent| {
                self.0
                    .iter()
                    .position(|&(id, _)| id == parent)
                    .unwrap_or_else(|| panic!("{branch}: unbound parent {parent} of {id}"))
            })
        })
    }
}

fn i4_depth_walks(parents: I4Parents) -> [u8; I4_DEPTH_ROLES.len()] {
    std::array::from_fn(|start| {
        let mut visited = [false; I4_DEPTH_ROLES.len()];
        let mut current = start;
        let mut depth = 0;
        while let Some(parent) = parents[current] {
            assert!(
                !visited[current],
                "parent cycle from {}",
                I4_DEPTH_ROLES[start]
            );
            visited[current] = true;
            depth += 1;
            current = parent;
        }
        depth
    })
}

fn i4_depth_move(child: Nid, parent: Nid) -> Cmd {
    tx(vec![Stmt::Move {
        target: Target::Id(child),
        under: Some(Target::Id(parent)),
        position: None,
    }])
}

fn i4_depth_landed(s: &S, branch: &str, reply: &Reply, parent: Option<u64>) -> u64 {
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Ok, 0),
        "{branch}: ordinary write"
    );
    assert_eq!(
        (reply.branch.as_deref(), reply.rev),
        (Some(branch), Some(parent.unwrap_or(0)))
    );
    let seq = reply.commit.expect("I4 ordinary commit");
    assert_ne!(Some(seq), parent);
    assert_eq!(reply.rev_new, Some(seq));
    let live_ref = s.st.dag.live(branch).expect("I4 live ref");
    assert_eq!(live_ref.tip, Some(seq), "{branch}: ordinary tip");
    let commit = &s.st.dag.commits[&seq];
    assert_eq!((commit.kind, commit.ref_id), ("ordinary", live_ref.id));
    assert_eq!(commit.parents.as_slice(), parent.as_slice());
    seq
}

fn i4_depth_landed_move(s: &mut S, branch: &str, base: u64, child: Nid, parent: Nid) -> u64 {
    let reply = s.ok(i4_depth_move(child, parent), orch_on(branch));
    let tip = i4_depth_landed(s, branch, &reply, Some(base));
    let keys: Vec<_> = s.st.dag.commits[&tip]
        .changeset
        .keys()
        .filter_map(|key| match key {
            Key::Node(id, Aspect::Hierarchy) => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(keys, [child], "{branch}: changed hierarchy keys");
    tip
}

fn i4_depth_fork(s: &mut S, branch: &str, base: u64) {
    let reply = s.ok(
        Cmd::BranchCreate {
            name: branch.strip_prefix("lane/").expect("I4 lane name").into(),
            from: Some(format!("s{base}")),
            kind: None,
        },
        orch(),
    );
    assert_eq!((reply.outcome, reply.exit), (Outcome::Ok, 0));
    assert_eq!(
        (reply.branch.as_deref(), reply.rev),
        (Some(branch), Some(base))
    );
    let Data::BranchCreate(name, id, RefKind::Work, Some(fork)) = reply.data else {
        panic!("{branch}: expected I4 Work fork");
    };
    assert_eq!((name.as_str(), fork), (branch, base));
    let live = s.st.dag.live(branch).expect("I4 live Work fork");
    assert_eq!(
        (live.kind, live.id, live.fork, live.tip),
        (RefKind::Work, id, Some(base), Some(base))
    );
}

struct I4DepthSetup {
    s: S,
    bindings: I4DepthBindings,
    base: u64,
    dst_tip: u64,
}

impl I4DepthSetup {
    fn new(fixture: &I4DepthFixture) -> Self {
        let mut s = S::base();
        let parent = s.st.dag.live("main").expect("I4 main ref").tip;
        let stmts = I4_DEPTH_ROLES
            .iter()
            .enumerate()
            .map(|(i, role)| {
                let title = format!("I4 parent depth {role}");
                let name = role.to_ascii_lowercase();
                if (1..=I4_D11).contains(&i) {
                    child(
                        &name,
                        &title,
                        Target::Var(I4_DEPTH_ROLES[i - 1].to_ascii_lowercase()),
                    )
                } else {
                    task(&name, &title)
                }
            })
            .collect();
        let reply = s.ok(tx(stmts), orch());
        let base = i4_depth_landed(&s, "main", &reply, parent);
        let view = i4_view(&mut s, "main");
        let bindings = I4DepthBindings::bind(&view);
        assert_eq!(
            bindings.parents(&view, "main", base),
            fixture.base,
            "base parents"
        );
        i4_depth_fork(&mut s, I4_DEPTH_DST, base);
        i4_depth_fork(&mut s, I4_DEPTH_SRC, base);
        let dst_tip = i4_depth_landed_move(
            &mut s,
            I4_DEPTH_DST,
            base,
            bindings.id(I4_P),
            bindings.id(I4_D11),
        );
        let view = i4_view(&mut s, I4_DEPTH_DST);
        let parents = bindings.parents(&view, I4_DEPTH_DST, dst_tip);
        assert_eq!(parents, fixture.dst, "destination parents");
        let depths = i4_depth_walks(parents);
        assert_eq!(fixture.dst_depth, (I4_P, 12));
        assert_eq!((depths[I4_P], parents[I4_L]), (fixture.dst_depth.1, None));
        assert!(depths.iter().all(|&depth| depth <= 12));
        Self {
            s,
            bindings,
            base,
            dst_tip,
        }
    }
}

#[test]
fn i4_parent_depth_reaches_twelve_and_refuses_thirteen() {
    let fixture = I4DepthFixture::read();
    let I4DepthSetup {
        mut s,
        bindings,
        dst_tip,
        ..
    } = I4DepthSetup::new(&fixture);
    let before = i4_view(&mut s, I4_DEPTH_DST);
    let dst_ref =
        s.st.dag
            .live(I4_DEPTH_DST)
            .expect("I4 destination ref")
            .clone();
    let counters = (s.st.commit_seq, s.st.next_id);
    let reply = s.run(
        i4_depth_move(bindings.id(I4_L), bindings.id(I4_P)),
        orch_on(I4_DEPTH_DST),
    );
    assert_eq!(
        (reply.outcome, reply.exit, reply.commit, reply.rev_new),
        (Outcome::Refused, 6, None, None),
        "ordinary depth-13 Move must refuse"
    );
    assert_eq!(reply.exit, fixture.refusal_exit);
    let error = reply.error.expect("I4 ordinary refusal");
    assert_eq!(
        (error.code.as_str(), error.exit),
        ("E405", fixture.refusal_exit)
    );
    assert_eq!(
        error.detail,
        "statement 1: forest depth 12 (I4) would be violated"
    );
    assert_eq!(fixture.refusal_statement, 1);
    assert_eq!(
        error.keys,
        vec![
            (
                "statement".into(),
                Kv::Int(fixture.refusal_statement.into())
            ),
            ("written".into(), Kv::Bool(false)),
        ]
    );
    assert!(reply.diff.is_empty());
    assert_eq!(dst_ref.tip, Some(dst_tip));
    assert_eq!(s.st.dag.live(I4_DEPTH_DST), Some(&dst_ref));
    assert_eq!(i4_view(&mut s, I4_DEPTH_DST), before);
    assert_eq!((s.st.commit_seq, s.st.next_id), counters);
}

#[test]
fn i4_parent_depth_stages_two_valid_tips_at_thirteen() {
    let fixture = I4DepthFixture::read();
    let I4DepthSetup {
        mut s,
        bindings,
        base,
        dst_tip,
    } = I4DepthSetup::new(&fixture);
    let l = bindings.id(I4_L);
    let src_tip = i4_depth_landed_move(&mut s, I4_DEPTH_SRC, base, l, bindings.id(I4_P));
    assert_ne!(src_tip, dst_tip, "I4 distinct Work tips");
    let src_before = i4_view(&mut s, I4_DEPTH_SRC);
    let dst_before = i4_view(&mut s, I4_DEPTH_DST);
    let src_ref = s.st.dag.live(I4_DEPTH_SRC).expect("I4 source ref").clone();
    let dst_ref =
        s.st.dag
            .live(I4_DEPTH_DST)
            .expect("I4 destination ref")
            .clone();
    assert_eq!((src_ref.tip, dst_ref.tip), (Some(src_tip), Some(dst_tip)));
    let src_parents = bindings.parents(&src_before, I4_DEPTH_SRC, src_tip);
    let dst_parents = bindings.parents(&dst_before, I4_DEPTH_DST, dst_tip);
    assert_eq!(src_parents, fixture.src, "source parents");
    assert_eq!(dst_parents, fixture.dst, "destination parents before merge");
    let src_depths = i4_depth_walks(src_parents);
    assert_eq!(fixture.src_depth, (I4_L, 1));
    assert_eq!(
        (src_depths[I4_L], src_parents[I4_P]),
        (fixture.src_depth.1, None)
    );
    assert!(src_depths.iter().all(|&depth| depth <= 12));
    assert!(i4_depth_walks(dst_parents).iter().all(|&depth| depth <= 12));
    let next_id = s.st.next_id;

    let reply = s.run(
        Cmd::Merge {
            src: I4_DEPTH_SRC.into(),
            into: Some(I4_DEPTH_DST.into()),
            policy: None,
            strict: None,
            base: None,
            message: String::new(),
        },
        orch_on(I4_DEPTH_DST),
    );
    let result = if let Data::Merge(data) = &reply.data {
        Some(data)
    } else {
        None
    };
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Staged, 6),
        "two valid I4 tips must stage: commit={:?}, rev_new={:?}, staging_ref={:?}, violations={:?}, error={:?}",
        reply.commit,
        reply.rev_new,
        result.and_then(|data| data.staging_ref.as_deref()),
        result.map(|data| &data.violations),
        reply.error,
    );
    assert_eq!(reply.exit, fixture.stage_exit);
    assert_eq!(
        (reply.branch.as_deref(), reply.rev),
        (Some(I4_DEPTH_DST), Some(dst_tip))
    );
    let data = result.expect("I4 typed merge data");
    assert_eq!(
        (data.outcome, data.src.as_str(), data.into.as_str()),
        ("staged", I4_DEPTH_SRC, I4_DEPTH_DST)
    );
    assert_eq!(data.lca, [base]);
    assert!(!data.virtual_base && data.sync.is_none());
    assert!(data.conflicts.is_empty());
    assert_eq!(data.conflicts.len(), usize::from(fixture.stage_conflicts));
    assert_eq!(data.violations.len(), usize::from(fixture.stage_violations));
    let [violation] = data.violations.as_slice() else {
        panic!("I4 expected one staged violation")
    };
    let fixture_key = bindings.id(fixture.violation_role);
    assert_eq!(fixture_key, l);
    assert_eq!(
        (violation.class.as_str(), violation.code),
        ("DepthExceeded", 67)
    );
    assert_eq!(violation.code, fixture.violation_code);
    assert_eq!(violation.key, format!("{fixture_key}.parent"));
    assert_eq!(data.staging_ref.as_deref(), Some(I4_DEPTH_STAGE));
    let stage = s.st.dag.live(I4_DEPTH_STAGE).expect("I4 live staging ref");
    let tip = reply.commit.expect("I4 staged commit");
    assert_eq!(
        (stage.kind, stage.fork, stage.tip, reply.rev_new),
        (RefKind::Merge, Some(dst_tip), Some(tip), Some(tip))
    );
    let stored = &s.st.dag.commits[&tip];
    assert_eq!((stored.ref_id, stored.kind), (stage.id, "merge"));
    assert_eq!(stored.parents, [dst_tip, src_tip]);
    let [saved] = stored.violations.as_slice() else {
        panic!("I4 expected one stored violation")
    };
    assert_eq!(
        (saved.class, saved.code),
        (violation.class.as_str(), violation.code)
    );
    assert_eq!(saved.key, Some(Key::Node(l, Aspect::Hierarchy)));

    let view = i4_view(&mut s, I4_DEPTH_STAGE);
    let parents = bindings.parents(&view, I4_DEPTH_STAGE, tip);
    assert_eq!(parents, fixture.stage, "staged parents");
    assert_eq!((parents[I4_L], parents[I4_P]), (Some(I4_P), Some(I4_D11)));
    let depths = i4_depth_walks(parents);
    let overdepth: Vec<_> = depths
        .into_iter()
        .enumerate()
        .filter(|&(_, depth)| depth > 12)
        .collect();
    assert_eq!(fixture.stage_depth, (I4_L, 13));
    assert_eq!(
        overdepth,
        [fixture.stage_depth],
        "single actual overdepth Task"
    );
    assert_eq!(s.st.dag.live(I4_DEPTH_SRC), Some(&src_ref));
    assert_eq!(s.st.dag.live(I4_DEPTH_DST), Some(&dst_ref));
    assert_eq!(i4_view(&mut s, I4_DEPTH_SRC), src_before);
    assert_eq!(i4_view(&mut s, I4_DEPTH_DST), dst_before);
    assert_eq!(s.st.next_id, next_id);
}
