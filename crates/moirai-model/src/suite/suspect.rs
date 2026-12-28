//! `suspect` after the merge-family histories, the target-state clause by citing kind, and a commit's `affected`
//! ([F13 §6.2], §6.3; [F17 §8.2]). `suspect` reads only the state of a citing edge's target: a `derived_from`, `cites`,
//! `implements` or `depends_on` target retracted, superseded or deleted. `pinned_commit` is data and no predicate of
//! `P_F15` reads it, so a pinned citer whose target stays live and active is never suspect, whatever its pin names.

mod i42_affected_notification;

use super::*;
use crate::api::Data;
use crate::history::MergeData;
use crate::state::EdgeKey;

/// The orchestrator on a branch, without the default idempotency key: each write is a new command.
fn fresh(b: &str) -> Ctx {
    Ctx {
        no_dedupe: true,
        ..orch_on(b)
    }
}

fn tip(s: &S, r: &str) -> Option<u64> {
    s.st.dag.live(r).and_then(|x| x.tip)
}

/// The id of a commit, from its seq.
fn id(s: &S, seq: u64) -> [u8; 32] {
    s.st.dag.commits[&seq].id
}

/// The kind of a ref's tip commit.
fn tip_kind(s: &S, r: &str) -> &'static str {
    s.st.dag.commits[&tip(s, r).expect("a tip")].kind
}

/// `suspect` of a live node on a ref, read from the view's `State` snapshot ([API §15.5]).
fn suspect(s: &S, r: &str, n: Nid) -> bool {
    s.st.snapshot(r, tip(s, r))
        .nodes
        .iter()
        .find(|x| x.id == n)
        .and_then(|x| x.derived.as_ref())
        .unwrap_or_else(|| panic!("{n} is not live on {r}"))
        .suspect
}

/// The edge `a -kind-> b` on a ref, if the view holds it, with its pin.
fn edge(s: &S, r: &str, a: Nid, kind: &str, b: Nid) -> Option<Option<[u8; 32]>> {
    let st = s.st.dag.state_at(tip(s, r), &s.st.alloc);
    st.nodes.get(&a).and_then(|x| {
        x.out
            .get(&EdgeKey {
                kind: kind.into(),
                dst: b,
                disc: None,
            })
            .map(|p| p.pinned)
    })
}

/// Whether a node is live on a ref.
fn live(s: &S, r: &str, n: Nid) -> bool {
    s.st.dag.state_at(tip(s, r), &s.st.alloc).live(n).is_some()
}

/// The status of a node on a ref.
fn status(s: &S, r: &str, n: Nid) -> String {
    s.st.dag.state_at(tip(s, r), &s.st.alloc).nodes[&n]
        .status
        .clone()
}

/// The node with a title on `main`.
fn titled(s: &S, title: &str) -> Nid {
    let st = s.st.dag.state_at(tip(s, "main"), &s.st.alloc);
    st.nodes
        .iter()
        .find(|(_, x)| x.text("title") == Some(title))
        .map(|(n, _)| *n)
        .unwrap_or_else(|| panic!("no node titled {title}"))
}

/// A `link`, pinned when `pin` names a commit.
fn pin_link(a: Nid, kind: &str, b: Nid, pin: Option<&str>) -> Stmt {
    Stmt::Link {
        src: Target::Id(a),
        kind: kind.into(),
        dst: Target::Id(b),
        pinned: pin.map(str::to_string),
    }
}

/// A true edit of a node: a new body, which mentions no node.
fn edit(n: Nid, text: &str) -> Stmt {
    Stmt::Set {
        target: Target::Id(n),
        fields: vec![],
        incr: vec![],
        body: Some(Some(text.into())),
        guard: None,
    }
}

fn delete(n: Nid) -> Stmt {
    Stmt::Delete {
        target: Target::Id(n),
        policy: None,
        replaced_by: None,
        release: false,
        reason: Some("gone".into()),
    }
}

/// A `supersedes` edge from a new node of `kind` to `old` ([AR §3.4] I6: the target is superseded in the same commit).
fn supersede(kind: &str, title: &str, old: Nid) -> Vec<Stmt> {
    vec![
        node("new", kind, &[("title", t(title))]),
        Stmt::Link {
            src: Target::Var("new".into()),
            kind: "supersedes".into(),
            dst: Target::Id(old),
            pinned: None,
        },
    ]
}

fn merge_data(r: &Reply) -> &MergeData {
    match &r.data {
        Data::Merge(d) => d,
        other => panic!("not a merge result: {other:?}"),
    }
}

/// A store with the notes `n` (the citer) and `m` (its target) on `main`, and `lane/x` forked from it.
fn citer_and_target() -> (S, Nid, Nid) {
    let mut s = S::base();
    s.ok(
        tx(vec![
            node("n", "note", &[("title", t("the citer"))]),
            node("m", "note", &[("title", t("the target"))]),
        ]),
        fresh("main"),
    );
    s.ok(
        Cmd::BranchCreate {
            name: "x".into(),
            from: Some("main".into()),
            kind: None,
        },
        fresh("main"),
    );
    let (n, m) = (titled(&s, "the citer"), titled(&s, "the target"));
    (s, n, m)
}

/// A pin taken on a lane at the target's own edit, merged into `main`: the citer is not suspect on `main`.
#[test]
fn a_pin_taken_on_a_lane_is_not_suspect_after_the_merge_into_main() {
    let (mut s, n, m) = citer_and_target();
    let l1 = s
        .ok(tx(vec![edit(m, "edited on the lane")]), fresh("lane/x"))
        .commit
        .expect("the edit commits");
    s.ok(
        tx(vec![pin_link(n, "cites", m, Some(&format!("s{l1}")))]),
        fresh("lane/x"),
    );
    let r = s.ok(
        Cmd::Merge {
            src: "lane/x".into(),
            into: Some("main".into()),
            policy: None,
            strict: None,
            base: None,
            message: String::new(),
        },
        fresh("main"),
    );
    assert_eq!(merge_data(&r).outcome, "landed");
    assert_eq!(tip_kind(&s, "main"), "merge");
    assert_eq!(edge(&s, "main", n, "cites", m), Some(Some(id(&s, l1))));
    assert_eq!(status(&s, "main", m), "active");
    assert!(
        !suspect(&s, "main", n),
        "the target is live and active ([F13 §6.2])"
    );
}

/// A pin taken on `main` at the target's own edit, synced into a lane: the citer is not suspect on the lane.
#[test]
fn a_pin_taken_on_main_is_not_suspect_on_a_lane_after_its_sync() {
    let (mut s, n, m) = citer_and_target();
    let m1 = s
        .ok(tx(vec![edit(m, "edited on main")]), fresh("main"))
        .commit
        .expect("the edit commits");
    s.ok(
        tx(vec![pin_link(n, "cites", m, Some(&format!("s{m1}")))]),
        fresh("main"),
    );
    let r = s.ok(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        fresh("lane/x"),
    );
    assert_eq!(merge_data(&r).outcome, "landed");
    assert_eq!(tip_kind(&s, "lane/x"), "sync");
    assert_eq!(edge(&s, "lane/x", n, "cites", m), Some(Some(id(&s, m1))));
    assert_eq!(status(&s, "lane/x", m), "active");
    assert!(
        !suspect(&s, "lane/x", n),
        "the target is live and active ([F13 §6.2])"
    );
}

/// NX-080's form: the target of a pinned `derived_from` is deleted, which makes its citer suspect (EG-035), and a
/// revert of the delete restores it (UD-001); the citer is then not suspect.
#[test]
fn a_revert_of_the_targets_delete_leaves_the_pinned_citer_not_suspect() {
    let (mut s, n, m) = citer_and_target();
    let r = s.ok(
        tx(vec![pin_link(n, "derived_from", m, Some("main"))]),
        fresh("main"),
    );
    let pin = Some(id(&s, r.rev.expect("main's tip before the link")));
    let d = s
        .ok(tx(vec![delete(m)]), fresh("main"))
        .commit
        .expect("the delete commits");
    assert!(!live(&s, "main", m), "the target is a tombstone");
    assert_eq!(
        edge(&s, "main", n, "derived_from", m),
        Some(pin),
        "the edge is kept to the tombstone (EG-035)"
    );
    assert!(
        suspect(&s, "main", n),
        "a deleted target ([F13 §6.2]; EG-035)"
    );
    s.ok(
        Cmd::Revert {
            commit: format!("s{d}"),
            onto: Some("main".into()),
            mainline: None,
            message: String::new(),
        },
        fresh("main"),
    );
    assert_eq!(tip_kind(&s, "main"), "revert");
    assert!(
        live(&s, "main", m),
        "the revert restores the target (UD-001)"
    );
    assert_eq!(status(&s, "main", m), "active");
    assert_eq!(edge(&s, "main", n, "derived_from", m), Some(pin));
    assert!(
        !suspect(&s, "main", n),
        "the target is live and active again ([F13 §6.2]; NX-080)"
    );
}

/// A pin taken on a lane at the target's own edit, both commits cherry-picked onto `main`: the citer is not suspect.
#[test]
fn a_pin_cherry_picked_with_its_targets_edit_is_not_suspect() {
    let (mut s, n, m) = citer_and_target();
    let l1 = s
        .ok(tx(vec![edit(m, "edited on the lane")]), fresh("lane/x"))
        .commit
        .expect("the edit commits");
    let l2 = s
        .ok(
            tx(vec![pin_link(n, "cites", m, Some(&format!("s{l1}")))]),
            fresh("lane/x"),
        )
        .commit
        .expect("the link commits");
    for c in [l1, l2] {
        s.ok(
            Cmd::CherryPick {
                commit: format!("s{c}"),
                onto: Some("main".into()),
                message: String::new(),
            },
            fresh("main"),
        );
        assert_eq!(tip_kind(&s, "main"), "cherry-pick");
    }
    assert_eq!(edge(&s, "main", n, "cites", m), Some(Some(id(&s, l1))));
    assert_eq!(status(&s, "main", m), "active");
    assert!(
        !suspect(&s, "main", n),
        "the target is live and active ([F13 §6.2])"
    );
}

/// A pin by revision name taken after an unrelated commit names that commit, not the target's: the citer is not
/// suspect.
#[test]
fn a_pin_by_revision_name_after_an_unrelated_commit_is_not_suspect() {
    let (mut s, n, m) = citer_and_target();
    let u = s
        .ok(tx(vec![task("u", "an unrelated task")]), fresh("main"))
        .commit
        .expect("the unrelated commit");
    let r = s.ok(
        tx(vec![pin_link(n, "cites", m, Some("main"))]),
        fresh("main"),
    );
    assert_eq!(r.rev, Some(u), "`main` names the unrelated commit");
    assert_eq!(edge(&s, "main", n, "cites", m), Some(Some(id(&s, u))));
    assert!(
        !suspect(&s, "main", n),
        "the target is live and active ([F13 §6.2])"
    );
}

/// A true edit of the target after the pin leaves the citer not suspect: no predicate reads the pin ([F13 §6.2]).
#[test]
fn an_edit_of_the_target_after_the_pin_leaves_the_citer_not_suspect() {
    let (mut s, n, m) = citer_and_target();
    let r = s.ok(
        tx(vec![pin_link(n, "cites", m, Some("main"))]),
        fresh("main"),
    );
    let pin = Some(id(&s, r.rev.expect("main's tip before the link")));
    s.ok(tx(vec![edit(m, "a new text")]), fresh("main"));
    assert_eq!(edge(&s, "main", n, "cites", m), Some(pin));
    assert_eq!(status(&s, "main", m), "active");
    assert!(
        !suspect(&s, "main", n),
        "`pinned_commit` is data; no predicate of `P_F15` reads it ([F13 §6.2])"
    );
}

/// A pin written in the TX that edits its target names the tip before the TX: the citer is not suspect.
#[test]
fn a_pin_written_in_the_tx_that_edits_its_target_is_not_suspect() {
    let (mut s, n, m) = citer_and_target();
    let r = s.ok(
        tx(vec![
            edit(m, "edited with the pin"),
            pin_link(n, "cites", m, Some("main")),
        ]),
        fresh("main"),
    );
    let pin = Some(id(&s, r.rev.expect("main's tip before the TX")));
    assert_eq!(edge(&s, "main", n, "cites", m), Some(pin));
    assert!(
        !suspect(&s, "main", n),
        "the target is live and active ([F13 §6.2])"
    );
}

/// A commit that adds a pinned edge to a live, active target changes no `P_F15` value, so its `affected` is empty and
/// complete ([F13 §6.3] `D(c)`; [F17 §8.2]).
#[test]
fn a_commit_that_adds_a_pinned_edge_leaves_its_source_out_of_affected() {
    let (mut s, n, m) = citer_and_target();
    let r = s.ok(
        tx(vec![pin_link(n, "cites", m, Some("main"))]),
        fresh("main"),
    );
    let c = r.commit.expect("the link commits");
    let pin = Some(id(&s, r.rev.expect("main's tip before the link")));
    assert_eq!(
        edge(&s, "main", n, "cites", m),
        Some(pin),
        "the edge is pinned at the commit `main` names"
    );
    let x = &s.st.dag.commits[&c];
    assert_eq!(
        (x.affected.clone(), x.affected_complete),
        (vec![], true),
        "no P_F15 value of the source or the target changes"
    );
}

/// [F13 §6.2] `suspect`'s target-state clause for each citing kind, pinned (at `main`, as NX-017's #17) and unpinned:
/// a retracted, superseded or deleted target of `derived_from` and `cites`, a superseded or deleted target of
/// `implements`, and a superseded target of `depends_on` make the citer suspect; a deleted target of `depends_on` drops
/// the edge, so the citer is not suspect, and is in that delete's `affected` (EG-031, `src-affected`).
#[test]
fn the_target_state_clause_holds_for_each_citing_kind() {
    let mut s = S::base();
    // The targets: notes to retract, supersede and delete; docs to supersede and delete.
    let targets = [
        ("tr", "note"),
        ("ts", "note"),
        ("td", "note"),
        ("ds", "doc"),
        ("dd", "doc"),
    ];
    // The citers: (kind of the citer, edge kind, target, pinned).
    let mut citers = Vec::new();
    for k in ["derived_from", "cites"] {
        for tg in ["tr", "ts", "td"] {
            for p in [true, false] {
                citers.push(("note", k, tg, p));
            }
        }
    }
    for tg in ["ds", "dd"] {
        for p in [true, false] {
            citers.push(("task", "implements", tg, p));
        }
        citers.push(("doc", "depends_on", tg, false));
    }
    let name = |c: &(&str, &str, &str, bool)| format!("{} {} {} {}", c.0, c.1, c.2, c.3);
    let mut stmts: Vec<Stmt> = targets
        .iter()
        .map(|(v, k)| node(v, k, &[("title", t(v))]))
        .collect();
    stmts.extend(
        citers
            .iter()
            .enumerate()
            .map(|(i, c)| node(&format!("c{i}"), c.0, &[("title", t(&name(c)))])),
    );
    s.ok(tx(stmts), fresh("main"));
    let id: std::collections::BTreeMap<String, Nid> = targets
        .iter()
        .map(|(v, _)| v.to_string())
        .chain(citers.iter().map(name))
        .map(|x| (x.clone(), titled(&s, &x)))
        .collect();
    let ds = id["ds"];
    s.ok(
        tx(vec![set(ds.0, &[("status", t("current"))])]),
        fresh("main"),
    );
    let links = citers
        .iter()
        .map(|c| pin_link(id[&name(c)], c.1, id[c.2], c.3.then_some("main")))
        .collect();
    let r = s.ok(tx(links), fresh("main"));
    // `id` names the map of nodes here; `self::id` is the id of a commit.
    let pin = self::id(&s, r.rev.expect("main's tip before the links"));
    let pin_of = |c: &(&str, &str, &str, bool)| Some(c.3.then_some(pin));
    for c in &citers {
        let e = edge(&s, "main", id[&name(c)], c.1, id[c.2]);
        assert_eq!(e, pin_of(c), "{}: the edge and its pin", name(c));
    }
    for c in citers.iter().filter(|c| !c.3) {
        assert!(!suspect(&s, "main", id[&name(c)]), "{} before", name(c));
    }
    // The changes: TR-024, TR-023, a delete, TR-020, a delete.
    s.ok(
        Cmd::Mutation {
            name: "tx.retract".into(),
            params: vec![
                ("id".into(), t(&id["tr"].to_string())),
                ("reason".into(), t("wrong")),
            ],
            message: String::new(),
            move_lease: None,
        },
        fresh("main"),
    );
    s.ok(tx(supersede("note", "ts2", id["ts"])), fresh("main"));
    let (td, dd) = (id["td"], id["dd"]);
    s.ok(tx(vec![delete(td)]), fresh("main"));
    s.ok(tx(supersede("doc", "ds2", ds)), fresh("main"));
    let d = s
        .ok(tx(vec![delete(dd)]), fresh("main"))
        .commit
        .expect("the delete commits");
    assert_eq!(status(&s, "main", id["tr"]), "retracted");
    assert_eq!(status(&s, "main", id["ts"]), "superseded");
    assert_eq!(status(&s, "main", ds), "superseded");
    assert!(!live(&s, "main", td) && !live(&s, "main", dd));
    for c in &citers {
        let (a, b) = (id[&name(c)], id[c.2]);
        let e = edge(&s, "main", a, c.1, b);
        if c.1 == "depends_on" && c.2 == "dd" {
            assert_eq!(e, None, "{}: the edge is dropped (EG-031)", name(c));
            assert!(!suspect(&s, "main", a), "{}: not suspect", name(c));
            assert!(
                s.st.dag.commits[&d].affected.contains(&a),
                "{}: in the delete's affected (EG-031 `src-affected`)",
                name(c)
            );
        } else {
            assert_eq!(e, pin_of(c), "{}: the edge stays with its pin", name(c));
            assert!(suspect(&s, "main", a), "{}: suspect", name(c));
        }
    }
}

/// [F08 §9.6] and the delete-policy matrix §5: historical links retain their directed key and properties.
#[test]
fn retaining_supersedes_and_pinned_history_after_deletion() {
    use crate::state::EdgeProps;

    let commit = |s: &mut S, stmts, row: &str, phase: &str| {
        let parent = tip(s, "main");
        let reply = s.run(tx(stmts), fresh("main"));
        assert_eq!(
            (reply.outcome, reply.exit),
            (Outcome::Ok, 0),
            "{row}: {phase} succeeds: {:?}",
            reply.error
        );
        let seq = reply
            .commit
            .unwrap_or_else(|| panic!("{row}: {phase} commits"));
        assert_ne!(Some(seq), parent, "{row}: {phase} makes a new commit");
        assert_eq!(tip(s, "main"), Some(seq), "{row}: {phase} becomes the tip");
        seq
    };

    let survivor_row = |snapshot: crate::api::Snapshot, (nid, uid), row: &str, checkpoint: &str| {
        let observed = snapshot
            .nodes
            .into_iter()
            .find(|node| node.id == nid)
            .unwrap_or_else(|| panic!("{row}: {checkpoint} survivor is in the snapshot"));
        assert_eq!(
            (observed.id, observed.node.uid),
            (nid, uid),
            "{row}: {checkpoint} survivor identity"
        );
        assert!(observed.node.live(), "{row}: {checkpoint} survivor is live");
        observed
            .derived
            .unwrap_or_else(|| panic!("{row}: {checkpoint} survivor derived row is present"))
    };

    for (row, delete_source) in [("EG-033", false), ("EG-034", true)] {
        let original_title = format!("{row} original");
        let successor_title = format!("{row} successor");
        let mut s = S::base();
        commit(
            &mut s,
            vec![node("old", "note", &[("title", t(&original_title))])],
            row,
            "create original",
        );
        let old = titled(&s, &original_title);
        let linked = commit(
            &mut s,
            supersede("note", &successor_title, old),
            row,
            "supersede",
        );
        let new = titled(&s, &successor_title);
        let key = EdgeKey {
            kind: "supersedes".into(),
            dst: old,
            disc: None,
        };
        let props = EdgeProps::default();
        let before = s.st.dag.state_at(Some(linked), &s.st.alloc);
        let source = before
            .live(new)
            .unwrap_or_else(|| panic!("{row}: live successor"));
        let target = before
            .live(old)
            .unwrap_or_else(|| panic!("{row}: live original"));
        assert_eq!(target.status, "superseded", "{row}: original is superseded");
        assert_eq!(source.out.get(&key), Some(&props), "{row}: initial edge");

        let (deleted, survivor) = if delete_source {
            (new, old)
        } else {
            (old, new)
        };
        let survivor_uid = if delete_source {
            target.uid
        } else {
            source.uid
        };
        let survivor_identity = (survivor, survivor_uid);
        let before_row = survivor_row(
            s.st.snapshot("main", Some(linked)),
            survivor_identity,
            row,
            "pre-delete",
        );
        let deletion = commit(&mut s, vec![delete(deleted)], row, "delete endpoint");
        let after = s.st.dag.state_at(Some(deletion), &s.st.alloc);
        assert!(
            after.nodes.get(&deleted).is_some_and(|node| !node.live()),
            "{row}: deleted endpoint is a tombstone"
        );
        assert_eq!(
            after.nodes.get(&new).and_then(|node| node.out.get(&key)),
            Some(&props),
            "{row}: original supersedes edge survives deletion"
        );
        let remaining = after
            .live(survivor)
            .unwrap_or_else(|| panic!("{row}: survivor is live"));
        if delete_source {
            assert_eq!(
                remaining.status, "superseded",
                "{row}: live original stays superseded"
            );
        }
        assert_eq!(
            Some(remaining),
            before.live(survivor),
            "{row}: survivor is unchanged"
        );
        let after_row = survivor_row(
            s.st.snapshot("main", Some(deletion)),
            survivor_identity,
            row,
            "post-delete",
        );
        assert_eq!(
            before_row, after_row,
            "{row}: unchanged survivor derived row"
        );
    }

    for (row, kind, source_kind, target_kind) in [
        ("EG-036", "derived_from", "note", "note"),
        ("EG-038", "cites", "note", "note"),
        ("EG-040", "implements", "task", "doc"),
    ] {
        let mut s = S::base();
        let source_title = format!("{row} source");
        let target_title = format!("{row} target");
        let created = commit(
            &mut s,
            vec![
                node("source", source_kind, &[("title", t(&source_title))]),
                node("target", target_kind, &[("title", t(&target_title))]),
            ],
            row,
            "create endpoints",
        );
        let (src, dst) = (titled(&s, &source_title), titled(&s, &target_title));
        let props = EdgeProps {
            pinned: Some(id(&s, created)),
            ..EdgeProps::default()
        };
        let key = EdgeKey {
            kind: kind.into(),
            dst,
            disc: None,
        };
        let linked = commit(
            &mut s,
            vec![pin_link(src, kind, dst, Some("main"))],
            row,
            "link with pin",
        );
        let before = s.st.dag.state_at(Some(linked), &s.st.alloc);
        let source = before
            .live(src)
            .unwrap_or_else(|| panic!("{row}: live source"));
        let target = before
            .live(dst)
            .unwrap_or_else(|| panic!("{row}: live target"));
        assert_eq!(
            source.out.get(&key),
            Some(&props),
            "{row}: initial pinned edge"
        );

        let survivor_identity = (dst, target.uid);
        let before_row = survivor_row(
            s.st.snapshot("main", Some(linked)),
            survivor_identity,
            row,
            "pre-delete",
        );
        let deletion = commit(&mut s, vec![delete(src)], row, "delete source");
        let after = s.st.dag.state_at(Some(deletion), &s.st.alloc);
        let tombstone = after
            .nodes
            .get(&src)
            .unwrap_or_else(|| panic!("{row}: source is present"));
        assert!(!tombstone.live(), "{row}: source is a tombstone");
        assert_eq!(
            tombstone.out.get(&key),
            Some(&props),
            "{row}: source tombstone retains the exact pinned edge"
        );
        assert_eq!(
            after.live(dst),
            Some(target),
            "{row}: target stays live and unchanged"
        );
        let after_row = survivor_row(
            s.st.snapshot("main", Some(deletion)),
            survivor_identity,
            row,
            "post-delete",
        );
        assert_eq!(
            before_row, after_row,
            "{row}: unchanged survivor derived row"
        );
    }
}

/// [F17 §8.2]'s model function over a write commit's first parent and the commit equals the `affected` and
/// `affected_complete` the write stored: for a commit that adds a pinned edge, which changes no `P_F15` value, and for
/// one that supersedes the target, which makes the citer suspect. Neither commit deletes or restores a node, so no
/// notified node joins `affected`.
#[test]
fn affected_with_budget_equals_the_stored_affected_of_a_write() {
    let (mut s, n, m) = citer_and_target();
    let c1 = s
        .ok(
            tx(vec![pin_link(n, "cites", m, Some("main"))]),
            fresh("main"),
        )
        .commit
        .expect("the link commits");
    let c2 = s
        .ok(tx(supersede("note", "the successor", m)), fresh("main"))
        .commit
        .expect("the supersede commits");
    assert!(
        s.st.dag.commits[&c2].affected.contains(&n),
        "the superseded target makes the citer suspect, so the comparison is not vacuous"
    );
    for c in [c1, c2] {
        let x = &s.st.dag.commits[&c];
        let parent = s.st.dag.state_at(Some(x.parents[0]), &s.st.alloc);
        let child = s.st.dag.state_at(Some(c), &s.st.alloc);
        let (affected, complete) =
            crate::derived::affected_with_budget(&parent, &child, s.st.cfg.suspect_budget);
        assert_eq!(
            (
                affected
                    .into_iter()
                    .collect::<std::collections::BTreeSet<Nid>>(),
                complete
            ),
            (x.affected.iter().copied().collect(), x.affected_complete),
            "commit s{c}"
        );
    }
}

/// [F17 §8.2], EG-010: deleting a finished blocker names its dependent even when the dependent's predicates stay fixed.
#[test]
fn deleting_finished_blocker_with_drop_notify_names_dependent_in_complete_affected() {
    use crate::derived::{affected, recompute_all};
    use crate::lq::eval::{QueryReq, V};
    use crate::schema::{Item, PolicyItem};

    let [blocker, dependent] = [Nid(1), Nid(2)];
    let blocks = EdgeKey {
        kind: "blocks".into(),
        dst: dependent,
        disc: None,
    };
    for (case, linked) in [("unlinked", false), ("linked", true)] {
        let mut s = S::base();
        s.ok(
            Cmd::Schema {
                items: vec![Item::Policy(PolicyItem {
                    name: "edges.blocks.on-src-deleted".into(),
                    value: Some("drop-notify".into()),
                })],
                message: String::new(),
            },
            fresh("main"),
        );
        let mut create = vec![task("blocker", "Blocker"), task("dependent", "Dependent")];
        if linked {
            create.push(Stmt::Link {
                src: Target::Var("blocker".into()),
                kind: "blocks".into(),
                dst: Target::Var("dependent".into()),
                pinned: None,
            });
        }
        s.ok(tx(create), fresh("main"));
        let parent = s
            .ok(
                tx(vec![set(blocker.0, &[("done", P::Bool(true))])]),
                fresh("main"),
            )
            .commit
            .expect("finishing the blocker commits");
        let before = s.st.dag.state_at(Some(parent), &s.st.alloc);
        let source = before.live(blocker).expect("the blocker starts live");
        assert_eq!(
            source.out.get(&blocks).map(|p| p.flagged),
            linked.then_some(false),
            "{case}: initial blocks edge"
        );
        let before_rows = recompute_all(&before);
        assert_eq!(
            before_rows[&blocker].done,
            Some(true),
            "{case}: blocker is finished"
        );
        assert_eq!(before_rows[&dependent].open_blockers, 0, "{case}");

        let deleted = s.ok(tx(vec![delete(blocker)]), fresh("main"));
        assert_eq!((deleted.outcome, deleted.exit), (Outcome::Ok, 0), "{case}");
        let commit = deleted.commit.expect("the delete commits");
        assert_eq!(
            tip(&s, "main"),
            Some(commit),
            "{case}: delete commit is the tip"
        );
        let stored = &s.st.dag.commits[&commit];
        assert_eq!(stored.parents, [parent], "{case}: delete parent");
        let after = s.st.dag.state_at(Some(commit), &s.st.alloc);
        let source = &after.nodes[&blocker];
        assert!(!source.live(), "{case}: blocker is a tombstone");
        assert!(
            !source.out.contains_key(&blocks),
            "{case}: no surviving blocks edge"
        );
        assert!(
            after.live(dependent).is_some(),
            "{case}: dependent survives"
        );

        let after_rows = recompute_all(&after);
        assert_eq!(after_rows[&dependent].open_blockers, 0, "{case}");
        assert_eq!(
            before_rows[&dependent], after_rows[&dependent],
            "{case}: dependent predicates"
        );
        assert_eq!(
            affected(&before_rows, &after_rows),
            [blocker].into(),
            "{case}: predicate-only changes"
        );

        let expected: &[Nid] = if linked {
            &[blocker, dependent]
        } else {
            &[blocker]
        };
        assert!(stored.affected_complete, "{case}: affected is complete");
        assert_eq!(stored.affected, expected, "{case}: stored affected list");

        let feed_query = format!(
            "CALL changes(since: s{parent}) YIELD seq, ref, commit, node, op, aspect, name, affected \
             WHERE name = 'BLOCKS' RETURN seq, ref, commit, node, op, aspect, name, affected"
        );
        let rows =
            s.st.query(&QueryReq::lq(&feed_query), &fresh("main"))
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
                    V::Node(blocker),
                    V::text("-"),
                    V::text("edge"),
                    V::text("BLOCKS"),
                    V::List(vec![V::Node(blocker), V::Node(dependent)]),
                ]],
                "linked: BLOCKS removal feed row"
            );
        } else {
            assert!(
                rows.is_empty(),
                "unlinked: unexpected BLOCKS feed rows {rows:?}"
            );
        }
    }
}

/// [F17 §8.2]: deleting a non-suspect target spends the budget only on its two newly suspect sources.
#[test]
fn suspect_budget_counts_only_membership_changes() {
    use crate::confcmd::FileScope;
    use crate::derived::{Row, affected_rows, affected_with_budget, suspect_changes};
    use std::collections::BTreeMap;

    #[derive(Debug, PartialEq, Eq)]
    struct Observation {
        budget: u32,
        other: Vec<Nid>,
        history: (Vec<Nid>, bool),
        model: (Vec<Nid>, bool),
        hints: Vec<String>,
    }

    let [target, first, second, unrelated] = [Nid(1), Nid(2), Nid(3), Nid(4)];
    let observe = |budget: u32| {
        let mut s = S { st: Store::new() };
        s.ok(
            Cmd::EnvSlots(EnvSlots {
                hold: vec!["claude:s1".into()],
                ..Default::default()
            }),
            Ctx::default(),
        );
        s.ok(
            Cmd::Init {
                seed: 142,
                params: vec![],
                default_branch: None,
                tree: None,
            },
            Ctx::default(),
        );
        let mut ctx = Ctx {
            agent: Some("orch".into()),
            ..Default::default()
        };
        ctx.env.insert("CLAUDECODE".into(), "1".into());
        ctx.env.insert("CLAUDE_CODE_SESSION_ID".into(), "s1".into());
        s.ok(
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
            ctx,
        );
        s.ok(
            Cmd::ConfigSet {
                key: "store.suspect-budget".into(),
                value: budget.to_string(),
                scope: FileScope::Store,
            },
            Ctx::default(),
        );
        assert_eq!(s.st.cfg.suspect_budget, budget, "configured P23");
        let cite_target = |source: &str| Stmt::Link {
            src: Target::Var(source.into()),
            kind: "derived_from".into(),
            dst: Target::Var("target".into()),
            pinned: None,
        };
        let parent_seq = s
            .ok(
                tx(vec![
                    task("target", "target"),
                    node("first", "note", &[("title", t("first"))]),
                    node("second", "note", &[("title", t("second"))]),
                    node("unrelated", "note", &[("title", t("unrelated"))]),
                    cite_target("first"),
                    cite_target("second"),
                ]),
                fresh("main"),
            )
            .commit
            .expect("fixture creation commits");
        let parent = s.st.dag.state_at(Some(parent_seq), &s.st.alloc);
        assert_eq!(status(&s, "main", target), "open", "fixture target status");
        assert!(
            crate::derived::unblocked(&crate::derived::Index::new(&parent), target),
            "fixture target is unblocked"
        );
        for n in [target, first, second, unrelated] {
            assert!(live(&s, "main", n), "fixture node {n} is live");
            assert!(!suspect(&s, "main", n), "fixture node {n} is unsuspicious");
        }
        for n in [first, second] {
            assert_eq!(edge(&s, "main", n, "derived_from", target), Some(None));
        }

        let reply = s.ok(tx(vec![delete(target)]), fresh("main"));
        assert_eq!(
            reply.outcome,
            Outcome::Ok,
            "P23={budget}: deletion succeeds"
        );
        assert_eq!(reply.exit, 0, "P23={budget}: deletion exit");
        let deletion_seq = reply.commit.expect("the deletion commits");
        assert!(
            deletion_seq > parent_seq,
            "the deletion creates a new commit"
        );
        assert_eq!(tip(&s, "main"), Some(deletion_seq));
        assert!(!live(&s, "main", target), "the target ceased to be live");
        for n in [first, second] {
            assert!(live(&s, "main", n), "source {n} survives");
            assert!(suspect(&s, "main", n), "source {n} becomes suspect");
            assert_eq!(
                edge(&s, "main", n, "derived_from", target),
                Some(None),
                "source {n} retains the edge to the tombstone"
            );
        }
        assert!(live(&s, "main", unrelated), "unrelated note survives");
        assert!(
            !suspect(&s, "main", unrelated),
            "unrelated note stays unsuspicious"
        );

        let history = s.ok(
            Cmd::History {
                ref_: Some("main".into()),
                since_seq: parent_seq,
            },
            fresh("main"),
        );
        let Data::History(commits, _) = history.data else {
            panic!("expected typed History");
        };
        let commit = commits
            .into_iter()
            .find(|c| c.seq == deletion_seq)
            .expect("History contains the exact deletion");
        assert_eq!(commit.parents, [parent_seq], "deletion's first parent");
        let child = s.st.dag.state_at(Some(deletion_seq), &s.st.alloc);
        Observation {
            budget,
            other: reply.other,
            history: (commit.affected, commit.affected_complete),
            model: affected_with_budget(&parent, &child, budget),
            hints: reply
                .hints
                .into_iter()
                .filter_map(|(class, text)| (class == "SuspectBudget").then_some(text))
                .collect(),
        }
    };

    let member = Row {
        suspect: true,
        ..Row::default()
    };
    let parent_only = BTreeMap::from([(first, member.clone())]);
    let child_only = BTreeMap::from([(second, member)]);
    let empty = BTreeMap::new();
    assert_eq!(suspect_changes(&parent_only, &empty), 1, "member removed");
    assert_eq!(suspect_changes(&empty, &child_only), 1, "member added");
    assert_eq!(suspect_changes(&parent_only, &child_only), 2);
    assert_eq!(
        affected_rows(&parent_only, &child_only, 1),
        (vec![first, second], false),
        "both live-row presence changes contribute to A"
    );

    assert_eq!(
        [observe(2), observe(1)],
        [
            Observation {
                budget: 2,
                other: vec![target, first, second],
                history: (vec![target, first, second], true),
                model: (vec![target, first, second], true),
                hints: vec![],
            },
            Observation {
                budget: 1,
                other: vec![target],
                history: (vec![target], false),
                model: (vec![target], false),
                hints: vec![
                    "suspect changed on 2 nodes, above store.suspect-budget (1); affected is incomplete and past views recompute derived state".into(),
                ],
            },
        ],
        "P23 equality and excess outcomes after passing setup, deletion, and true-member controls"
    );
}

/// I42′ ([F13 §3.6]): a commit's stored `affected` names every node the from-scratch recomputation requires
/// and `affected_complete` matches the recomputation under `store.suspect-budget`; missing one changed node, or
/// claiming completeness beyond the budget, is rejected.
#[test]
fn i42p_affected_accepts_the_recomputation_and_rejects_a_missing_node_or_complete_beyond_budget() {
    use crate::confcmd::FileScope;

    let (mut s, n, m) = citer_and_target();
    s.ok(
        tx(vec![pin_link(n, "cites", m, Some("main"))]),
        fresh("main"),
    )
    .commit
    .expect("the citer link commits");
    let c1 = s
        .ok(tx(supersede("note", "the successor", m)), fresh("main"))
        .commit
        .expect("the supersede commits");
    let x1 = &s.st.dag.commits[&c1];
    let parent1 = s.st.dag.state_at(Some(x1.parents[0]), &s.st.alloc);
    let child1 = s.st.dag.state_at(Some(c1), &s.st.alloc);
    let budget = s.st.cfg.suspect_budget;
    assert!(x1.affected_complete);
    assert!(
        x1.affected.contains(&n),
        "the superseded target makes the citer suspect"
    );
    let (expected1, complete1) = crate::derived::affected_with_budget(&parent1, &child1, budget);
    assert_eq!(
        (
            expected1
                .into_iter()
                .collect::<std::collections::BTreeSet<Nid>>(),
            complete1
        ),
        (
            x1.affected
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<Nid>>(),
            x1.affected_complete
        )
    );
    assert!(
        crate::inv::i42p_affected(
            &x1.affected,
            x1.affected_complete,
            &parent1,
            &child1,
            budget
        )
        .is_ok()
    );
    let mut missing = x1.affected.clone();
    missing.retain(|&id| id != n);
    assert_eq!(missing.len() + 1, x1.affected.len());
    assert!(
        crate::inv::i42p_affected(&missing, x1.affected_complete, &parent1, &child1, budget)
            .is_err()
    );

    let (mut s2, n2, m2) = citer_and_target();
    s2.ok(
        Cmd::ConfigSet {
            key: "store.suspect-budget".into(),
            value: "1".into(),
            scope: FileScope::Store,
        },
        Ctx::default(),
    );
    assert_eq!(s2.st.cfg.suspect_budget, 1);
    s2.ok(
        tx(vec![
            node("q", "note", &[("title", t("the second citer"))]),
            pin_link(n2, "cites", m2, Some("main")),
            Stmt::Link {
                src: Target::Var("q".into()),
                kind: "cites".into(),
                dst: Target::Id(m2),
                pinned: None,
            },
        ]),
        fresh("main"),
    )
    .commit
    .expect("the second citer and both links commit");
    let q = titled(&s2, "the second citer");
    let c2 = s2
        .ok(tx(supersede("note", "the successor", m2)), fresh("main"))
        .commit
        .expect("the supersede commits");
    let x2 = &s2.st.dag.commits[&c2];
    let parent2 = s2.st.dag.state_at(Some(x2.parents[0]), &s2.st.alloc);
    let child2 = s2.st.dag.state_at(Some(c2), &s2.st.alloc);
    let (d2, complete_at_2) = crate::derived::affected_with_budget(&parent2, &child2, 2);
    assert!(complete_at_2);
    assert!(d2.contains(&n2) && d2.contains(&q));
    assert!(!x2.affected_complete);
    let (expected2, complete2) = crate::derived::affected_with_budget(&parent2, &child2, 1);
    assert_eq!(
        (
            expected2
                .into_iter()
                .collect::<std::collections::BTreeSet<Nid>>(),
            complete2
        ),
        (
            x2.affected
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<Nid>>(),
            x2.affected_complete
        )
    );
    assert!(
        crate::inv::i42p_affected(&x2.affected, x2.affected_complete, &parent2, &child2, 1).is_ok()
    );
    assert!(crate::inv::i42p_affected(&x2.affected, true, &parent2, &child2, 1).is_err());
}
