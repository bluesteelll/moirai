mod settle_revision_fixture;

use super::*;
use crate::api::{Cmd, Outcome};
use crate::clock::EnvClock;
use crate::links::{EnvGitCommit, EnvHead};
use crate::r4::cascade::FileObs;
use crate::r4::tree::{StatOut, TreeOp};
use crate::state::Key;
use crate::suite::{S, orch, set, t, task, tx};
use crate::value::Algo;
use proptest::prelude::*;

const TREE: &str = "C:/settle";
const TIME: i64 = 1_790_000_000_000;

fn ctx() -> Ctx {
    Ctx {
        tree: Some(TREE.into()),
        no_dedupe: true,
        ..orch()
    }
}

fn clock(s: &mut S, offset: i64) {
    s.ok(
        Cmd::EnvClock(EnvClock {
            set_wall_ms: Some(TIME + offset),
            ..Default::default()
        }),
        Ctx::default(),
    );
}

fn tree(s: &mut S, ops: Vec<TreeOp>) {
    s.ok(
        Cmd::EnvTree {
            tree: TREE.into(),
            volume: Some("C".into()),
            caps: None,
            ops,
        },
        Ctx::default(),
    );
}

fn write(path: &str, body: &str) -> TreeOp {
    TreeOp::Write {
        path: path.into(),
        bytes: body.as_bytes().to_vec(),
        btime_ns: None,
    }
}

fn mv(from: &str, to: &str) -> TreeOp {
    TreeOp::Mv {
        from: from.into(),
        to: to.into(),
    }
}

fn git_id(byte: u8) -> String {
    format!("sha1:{}", format!("{byte:02x}").repeat(20))
}

fn git(s: &mut S, id: u8, parent: Option<u8>, paths: &[(&str, u8)]) {
    let commit = git_id(id);
    s.ok(
        Cmd::EnvGit {
            repo: "settle".into(),
            algo: Some(Algo::Sha1),
            commits: vec![EnvGitCommit {
                id: commit.clone(),
                parents: parent.into_iter().map(git_id).collect(),
                committer_time: TIME / 1000 - 20 + i64::from(id),
                author_time: TIME / 1000 - 20 + i64::from(id),
                tree: paths
                    .iter()
                    .map(|(p, b)| (p.to_string(), git_id(*b)))
                    .collect(),
            }],
            refs: vec![("refs/heads/main".into(), Some(commit))],
            heads: vec![(TREE.into(), EnvHead::Ref("refs/heads/main".into()))],
        },
        Ctx::default(),
    );
}

fn task_id(s: &mut S, title: &str) -> Nid {
    s.ok(tx(vec![task("task", title)]), ctx()).statements[0].targets[0]
}

fn init(files: &[(&str, &str, u8)]) -> (S, Nid, Nid) {
    let mut s = S::base();
    clock(&mut s, 0);
    let source = task_id(&mut s, "Files");
    let other = task_id(&mut s, "Separate source");
    tree(
        &mut s,
        files.iter().map(|(p, bytes, _)| write(p, bytes)).collect(),
    );
    git(
        &mut s,
        1,
        None,
        &files.iter().map(|(p, _, b)| (*p, *b)).collect::<Vec<_>>(),
    );
    s.ok(
        Cmd::WorktreeBind {
            dir: TREE.into(),
            ref_: "main".into(),
            replace: false,
        },
        orch(),
    );
    (s, source, other)
}

fn link_file(s: &mut S, source: Nid, path: &str) -> Nid {
    let reply = s.ok(
        Cmd::LinkFile {
            node: Target::Id(source),
            specs: vec![path.into()],
            watch: None,
            planned: false,
            quote: None,
            end: None,
        },
        ctx(),
    );
    reply
        .diff
        .keys()
        .find_map(|k| match k {
            Key::Node(n, Aspect::Edge(edge)) if *n == source && edge.kind == "at" => Some(edge.dst),
            _ => None,
        })
        .expect("LinkFile added its source edge")
}

fn relink(n: Nid, to: &str) -> Cmd {
    Cmd::FileRelink {
        from: n.to_string(),
        to: to.into(),
    }
}

fn sync(scope: Option<Nid>, all: bool) -> Cmd {
    Cmd::LinksSync {
        scope: scope.map(Target::Id),
        budget_ms: None,
        since: None,
        deep: false,
        all,
        force: false,
    }
}

fn tip(s: &S) -> u64 {
    s.st.dag.live("main").unwrap().tip.unwrap()
}

fn cold(s: &S, seq: u64) -> State {
    s.st.dag.state_from_scratch(Some(seq), &s.st.alloc)
}

fn fileobs(s: &S, n: Nid) -> &FileObs {
    &s.st.files.rt.fileobs[&(n.0, TREE.into())]
}

fn prepare(s: &S, scope: Option<Nid>, all: bool) -> (Caller, PreparedSettle) {
    let ctx = ctx();
    let caller = s.st.resolve_keyed(&ctx, false, None).unwrap();
    let tc = s.st.tree_ctx(&caller, &ctx).unwrap();
    assert!(tc.eligible && tc.writer);
    let set = s.st.settle_scope(&cold(s, tip(s)), scope, all);
    let epoch = if scope.is_some() {
        EpochKind::Partial
    } else {
        EpochKind::Full
    };
    let prepared = s.st.prepare_settle(&caller, &tc, &set, epoch, all);
    (caller, prepared)
}

fn apply(s: &mut S, caller: &Caller, prepared: PreparedSettle) -> Reply {
    s.st.apply_settle(caller, &ctx(), prepared, None, [0; 16], "LinksSync")
        .unwrap()
        .0
}

// Independent Â§15.4 check over the actual first-parent net owner keys.
fn revision(s: &S, mut seq: u64, n: Nid) -> u64 {
    loop {
        let c = &s.st.dag.commits[&seq];
        if c.changeset.iter().any(|(key, (before, after))| {
            matches!(key, Key::Node(owner, _) if *owner == n) && before != after
        }) {
            return seq;
        }
        let Some(parent) = c.parents.first() else {
            return 0;
        };
        seq = *parent;
    }
}

fn path(n: &str) -> PathVal {
    PathVal {
        root: "project".into(),
        text: n.into(),
    }
}

fn exact(
    s: &S,
    p: &PreparedSettle,
    n: Nid,
    from: &str,
    to: &str,
) -> (Nid, PathVal, PathVal, String) {
    let proposal = p
        .out
        .rebinds
        .iter()
        .find(|r| r.n == n.0)
        .unwrap_or_else(|| {
            panic!(
                "no prepared rebind for {n} to {to}: {:?}",
                p.out.results.get(&n.0)
            )
        });
    let r = &p.out.results[&n.0];
    assert!(r.fresh && r.committed && r.guess.is_none());
    let (evidence, how) = r.evidence.expect("exact proposal");
    let token = crate::r4::strings::evidence_token(evidence);
    assert_eq!(proposal.relink, format!("{how}/{token}"));
    assert_eq!((proposal.from.as_str(), proposal.to.as_str()), (from, to));
    assert!(proposal.observed_git.is_some() && proposal.observed_blob.is_some());
    let StatOut::Present(stat) = s.st.files.fs.trees[TREE].stat(to) else {
        panic!("no disk destination {to}");
    };
    assert!(fileobs(s, n).file_id.as_ref().unwrap().same(&stat.id));
    let observed = p.out.fileobs.iter().find(|((m, _), _)| *m == n.0).unwrap();
    assert_eq!(observed.1.readback.as_ref().unwrap().disk_path, to);
    (n, path(from), path(to), token.into())
}

fn row<'a>(reply: &'a Reply, field: &str) -> &'a str {
    reply.yields[0].rows[0]
        .iter()
        .find(|(k, _)| k == field)
        .unwrap()
        .1
        .as_str()
}

fn rebound(reply: &Reply, moves: &[(Nid, PathVal, PathVal, String)]) {
    let expected = sync_yield(&SyncOut {
        rebound: moves.to_vec(),
        ..Default::default()
    });
    assert_eq!(row(reply, "rebound"), expected.rows[0][0].1);
}

fn landed(s: &S, reply: &Reply, parent: u64, rb: &(Nid, PathVal, PathVal, String)) {
    let (n, from, to, ev) = rb;
    let seq = reply.rev_new.expect("accepted rebind must commit");
    let commit = &s.st.dag.commits[&seq];
    assert_eq!(commit.parents, [parent]);
    assert_eq!(reply.diff, commit.changeset);
    assert!(
        commit
            .changeset
            .contains_key(&Key::Node(*n, Aspect::Observation))
    );
    assert!(
        commit
            .changeset
            .contains_key(&Key::Node(*n, Aspect::Field("aliases".into())))
    );
    let state = cold(s, seq);
    let file = state.live(*n).unwrap();
    assert_eq!(file.fields["path"], Value::Path(to.clone()));
    assert!(
        file.fields["aliases"]
            .elems()
            .contains(&Value::Path(from.clone()))
    );
    assert_eq!(
        file.text("relink").unwrap().split('/').nth(1),
        Some(ev.as_str())
    );
    assert_eq!(
        &file.fields["oid"],
        &Value::Oid(fileobs(s, *n).last_oid.clone().unwrap())
    );
    assert_eq!(fileobs(s, *n).readback.as_ref().unwrap().disk_path, to.text);
}

#[derive(Clone, Copy)]
enum Advance {
    Relink,
    Excerpt,
    Unrelated,
    None,
}

fn flat_case(seed: u16, history: u8, reverse: bool, advance: Advance) {
    let a0 = format!("source-a-{seed}.md");
    let b0 = format!("source-b-{seed}.md");
    let a1 = format!("moved-a-{seed}.md");
    let b1 = format!("moved-b-{seed}.md");
    let a_body = format!("First distinctive synthetic text ({seed}), several words.\n");
    let b_body = format!("Second independent generated sentence ({}).\n", seed ^ 973);
    let third = "third.md";
    let (mut s, source, other) = init(&[
        (&a0, &a_body, 71),
        (&b0, &b_body, 72),
        (third, "Independent destination.\n", 73),
    ]);
    for h in 0..history {
        task_id(&mut s, &format!("Earlier ordinary task {h}"));
    }
    let (a, b) = if reverse {
        let b = link_file(&mut s, source, &b0);
        (link_file(&mut s, source, &a0), b)
    } else {
        let a = link_file(&mut s, source, &a0);
        (a, link_file(&mut s, source, &b0))
    };
    clock(&mut s, 1000);
    tree(&mut s, vec![mv(&a0, &a1), mv(&b0, &b1)]);
    git(&mut s, 2, Some(1), &[(&a1, 71), (&b1, 72), (third, 73)]);
    let (caller, prepared) = prepare(&s, Some(source), false);
    assert_eq!(prepared.out.rebinds.len(), 2);
    let mut both = vec![
        exact(&s, &prepared, a, &a0, &a1),
        exact(&s, &prepared, b, &b0, &b1),
    ];
    let b_move = both[1].clone();
    both.sort_by_key(|r| r.0);
    let before = tip(&s);
    assert_eq!(prepared.tip, Some(before));
    for n in [a, b] {
        assert_eq!(prepared.revisions[&n], revision(&s, before, n));
    }
    clock(&mut s, 2000);
    match advance {
        Advance::Relink => {
            s.ok(relink(a, third), ctx());
        }
        Advance::Excerpt => {
            s.ok(
                tx(vec![set(a.0, &[("excerpt", t("Changed file excerpt"))])]),
                ctx(),
            );
        }
        Advance::Unrelated => {
            s.ok(
                tx(vec![set(other.0, &[("title", t("Updated task title"))])]),
                ctx(),
            );
        }
        Advance::None => {}
    }
    let parent = tip(&s);
    let st = cold(&s, parent);
    let obs = fileobs(&s, a).clone();
    let stale = matches!(advance, Advance::Relink | Advance::Excerpt);
    if stale {
        let interposed = &s.st.dag.commits[&parent];
        assert_eq!(interposed.parents, [before]);
        assert!(!interposed.changeset.is_empty());
        assert!(
            interposed
                .changeset
                .keys()
                .all(|k| matches!(k, Key::Node(n, _) if *n == a))
        );
        assert_eq!(revision(&s, parent, a), parent);
        assert!(revision(&s, parent, a) > prepared.revisions[&a]);
    } else {
        assert_eq!(revision(&s, parent, a), prepared.revisions[&a]);
    }
    assert_eq!(revision(&s, parent, b), prepared.revisions[&b]);
    if matches!(advance, Advance::Excerpt) {
        assert_eq!(st.nodes[&a].fields["path"], Value::Path(path(&a0)));
        assert!(
            st.nodes[&a]
                .fields
                .get("aliases")
                .is_none_or(|aliases| !aliases.elems().contains(&Value::Path(path(&a0))))
        );
    }
    let reply = if matches!(advance, Advance::None) {
        s.ok(sync(Some(source), false), ctx())
    } else {
        apply(&mut s, &caller, prepared)
    };
    landed(&s, &reply, parent, &b_move);
    if matches!(advance, Advance::Excerpt) {
        assert!(
            !reply
                .diff
                .contains_key(&Key::Node(a, Aspect::Field("aliases".into()))),
            "scalar-edited A emitted its old path as a new alias"
        );
    }
    if stale {
        assert!(
            !reply
                .diff
                .keys()
                .any(|k| matches!(k, Key::Node(n, _) if *n == a)),
            "changed revision emitted an A observation or alias"
        );
        assert_eq!(cold(&s, tip(&s)).nodes[&a], st.nodes[&a]);
        assert_eq!(fileobs(&s, a), &obs, "changed A FILEOBS was overwritten");
        rebound(&reply, &[b_move]);
    } else {
        for rb in &both {
            landed(&s, &reply, parent, rb);
        }
        rebound(&reply, &both);
    }
}

#[test]
fn gt18_settle_drops_only_changed_file_revision() {
    crate::r4::tests::runner(24)
        .run(
            &(any::<u16>(), 0_u8..4, any::<bool>()),
            |(seed, history, reverse)| {
                for advance in [
                    Advance::None,
                    Advance::Unrelated,
                    Advance::Relink,
                    Advance::Excerpt,
                ] {
                    flat_case(seed, history, reverse, advance);
                }
                Ok(())
            },
        )
        .unwrap();
}

fn globs(s: &mut S, task: Nid) {
    use crate::lq::ctx::Value as P;
    s.ok(
        tx(vec![set(
            task.0,
            &[("files_owned", P::List(vec![t("old/**"), t("src/*.rs")]))],
        )]),
        ctx(),
    );
}

fn prefix(s: &S) -> BTreeSet<u32> {
    s.st.files
        .rt
        .prefixev
        .get(&(TREE.into(), "project".into(), "old/".into(), "new/".into()))
        .cloned()
        .unwrap_or_default()
}

fn directory_moves(st: &State, class: MoveClass) -> Vec<crate::value::PathMove> {
    st.nodes
        .values()
        .filter_map(|n| n.fields.get("path_moves"))
        .flat_map(Value::elems)
        .filter_map(|v| match v {
            Value::PathMove(m)
                if m.class == class && m.from == path("old/") && m.to == path("new/") =>
            {
                Some((**m).clone())
            }
            _ => None,
        })
        .collect()
}

fn exact_holder(s: &S, target: &str) -> Vec<Nid> {
    cold(s, tip(s))
        .nodes
        .iter()
        .filter_map(|(n, x)| {
            (x.live() && x.fields.get("path") == Some(&Value::Path(path(target)))).then_some(*n)
        })
        .collect()
}

fn blocked_a(s: &mut S, source: Nid, prepared: &PreparedSettle, a: Nid, b: Nid, b_path: &str) {
    assert!(exact_holder(s, "new/a.md").is_empty());
    let c = link_file(s, source, "new/a.md");
    assert_ne!(c, a);
    assert_ne!(c, b);
    assert_eq!(exact_holder(s, "new/a.md"), [c]);
    assert!(exact_holder(s, b_path).is_empty());
    for n in [a, b] {
        assert_eq!(revision(s, tip(s), n), prepared.revisions[&n]);
    }
}

fn expected_globs(st: &State, n: Nid, rewritten: bool) {
    let owned = st.nodes[&n].fields["files_owned"].elems();
    assert_eq!(owned.len(), 2);
    assert!(owned.contains(&Value::Text("src/*.rs".into())));
    if rewritten {
        assert!(
            owned.contains(&Value::Text("new/**".into())),
            "retained committed tuple lost its glob rewrite"
        );
    } else {
        assert!(
            owned.contains(&Value::Text("old/**".into())),
            "rejected committed tuple leaked a glob rewrite"
        );
    }
}

fn observed_case(block: bool, prior: bool) {
    let (mut s, source, other) = init(&[
        ("old/a.md", "First directory observation.\n", 71),
        ("old/b.md", "Second directory observation.\n", 72),
    ]);
    let a = link_file(&mut s, source, "old/a.md");
    let b = link_file(&mut s, source, "old/b.md");
    globs(&mut s, source);
    let mut next = 2;
    if prior {
        clock(&mut s, 1000);
        tree(&mut s, vec![mv("old/a.md", "new/a.md")]);
        git(
            &mut s,
            next,
            Some(1),
            &[("old/a.md", 71), ("old/b.md", 72), ("new/a.md", 71)],
        );
        let first = s.ok(sync(Some(source), false), ctx());
        let seq = first.rev_new.expect("first ordinary prefix contribution");
        assert_eq!(prefix(&s), BTreeSet::from([a.0]));
        assert!(directory_moves(&cold(&s, seq), MoveClass::Observed).is_empty());
        clock(&mut s, 2000);
        tree(&mut s, vec![mv("new/a.md", "old/a.md")]);
        let back = s.ok(relink(a, "old/a.md"), ctx()).rev_new.unwrap();
        assert_eq!(revision(&s, back, a), back);
        assert!(back > seq);
        assert_eq!(exact_holder(&s, "old/a.md"), [a]);
        assert_eq!(
            fileobs(&s, a).readback.as_ref().unwrap().disk_path,
            "old/a.md"
        );
        assert_eq!(prefix(&s), BTreeSet::from([a.0]));
        next += 1;
    }
    clock(&mut s, 3000);
    tree(
        &mut s,
        vec![
            mv("old/a.md", "new/a.md"),
            mv("old/b.md", "new/b.md"),
            TreeOp::Rm { path: "old".into() },
        ],
    );
    git(
        &mut s,
        next,
        Some(next - 1),
        &[
            ("old/a.md", 71),
            ("old/b.md", 72),
            ("new/a.md", 71),
            ("new/b.md", 72),
        ],
    );
    let (caller, p) = prepare(&s, Some(source), false);
    let a_move = exact(&s, &p, a, "old/a.md", "new/a.md");
    let b_move = exact(&s, &p, b, "old/b.md", "new/b.md");
    let key = (TREE.into(), "project".into(), "old/".into(), "new/".into());
    assert!(p.out.moves.iter().all(|m| !m.committed));
    assert!(p.out.prefixev.contains(&(key, BTreeSet::from([a.0, b.0]))));
    assert_eq!(
        prefix(&s),
        if prior {
            BTreeSet::from([a.0])
        } else {
            BTreeSet::new()
        }
    );
    if block {
        blocked_a(&mut s, other, &p, a, b, "new/b.md");
    }
    let parent = tip(&s);
    let reply = apply(&mut s, &caller, p);
    landed(&s, &reply, parent, &b_move);
    let st = cold(&s, tip(&s));
    let observed = directory_moves(&st, MoveClass::Observed);
    if block {
        rebound(&reply, &[b_move]);
        assert!(
            !reply
                .diff
                .keys()
                .any(|k| matches!(k, Key::Node(n, _) if *n == a))
        );
        assert_eq!(st.nodes[&a].fields["path"], Value::Path(path("old/a.md")));
        if prior {
            assert_eq!(
                prefix(&s),
                BTreeSet::from([a.0, b.0]),
                "retained observed supporter was erased"
            );
        } else {
            assert_eq!(
                prefix(&s),
                BTreeSet::from([b.0]),
                "rejected new observed supporter leaked"
            );
        }
        assert!(observed.is_empty(), "rejected observed move leaked");
    } else {
        landed(&s, &reply, parent, &a_move);
        rebound(&reply, &[a_move, b_move]);
        assert_eq!(prefix(&s), BTreeSet::from([a.0, b.0]));
        assert_eq!(observed.len(), 1);
    }
    assert!(directory_moves(&st, MoveClass::Committed).is_empty());
    expected_globs(&st, source, false);
    assert!(
        !reply
            .diff
            .contains_key(&Key::Node(source, Aspect::Field("files_owned".into())))
    );
}

fn committed_case(shared: bool) {
    let b_from = if shared { "old/b.md" } else { "b.md" };
    let b_to = if shared { "new/b.md" } else { "b-next.md" };
    let (mut s, source, other) = init(&[
        ("old/a.md", "Committed directory first file.\n", 71),
        (b_from, "Committed move second file.\n", 72),
    ]);
    let a = link_file(&mut s, source, "old/a.md");
    let b = if shared {
        Some(link_file(&mut s, source, b_from))
    } else {
        None
    };
    globs(&mut s, source);
    clock(&mut s, 1000);
    tree(&mut s, vec![mv("old", "new")]);
    let git_b = if shared { b_to } else { b_from };
    git(&mut s, 2, Some(1), &[("new/a.md", 71), (git_b, 72)]);
    let b = b.unwrap_or_else(|| {
        let b = link_file(&mut s, source, b_from);
        clock(&mut s, 2000);
        tree(&mut s, vec![mv(b_from, b_to)]);
        git(&mut s, 3, Some(2), &[("new/a.md", 71), (b_to, 72)]);
        b
    });
    let (caller, p) = prepare(&s, Some(source), false);
    exact(&s, &p, a, "old/a.md", "new/a.md");
    let b_move = exact(&s, &p, b, b_from, b_to);
    let tuple = (
        "old/".to_string(),
        "new/".to_string(),
        crate::links::git_hex(&git_id(2)),
    );
    assert!(p.out.results[&a.0].committed_moves.contains(&tuple));
    assert_eq!(p.out.results[&b.0].committed_moves.contains(&tuple), shared);
    assert_eq!(
        p.out
            .moves
            .iter()
            .filter(|m| m.from == "old/" && m.to == "new/")
            .map(|m| m.committed)
            .collect::<Vec<_>>(),
        [true]
    );
    blocked_a(&mut s, other, &p, a, b, b_to);
    let parent = tip(&s);
    let reply = apply(&mut s, &caller, p);
    landed(&s, &reply, parent, &b_move);
    rebound(&reply, &[b_move]);
    assert!(
        !reply
            .diff
            .keys()
            .any(|k| matches!(k, Key::Node(n, _) if *n == a))
    );
    let st = cold(&s, tip(&s));
    let committed = directory_moves(&st, MoveClass::Committed);
    let rewrite = Key::Node(source, Aspect::Field("files_owned".into()));
    if shared {
        assert_eq!(committed.len(), 1, "surviving committed tuple was erased");
        assert_eq!(
            committed[0].git,
            crate::links::git_oid(Algo::Sha1, &tuple.2)
        );
        assert!(
            reply.diff.contains_key(&rewrite),
            "surviving committed rewrite did not land"
        );
    } else {
        assert!(committed.is_empty(), "sole rejected committed tuple leaked");
        assert!(
            !reply.diff.contains_key(&rewrite),
            "sole rejected committed rewrite landed"
        );
    }
    expected_globs(&st, source, shared);
    assert!(directory_moves(&st, MoveClass::Observed).is_empty());
}

#[test]
fn settle_moves_use_only_accepted_rebinds() {
    observed_case(false, false);
    observed_case(true, false);
    observed_case(true, true);
    committed_case(false);
    committed_case(true);
}

fn full(s: &S) -> u64 {
    s.st.files.rt.trees[TREE]
        .epochs
        .iter()
        .find_map(|(kind, stamp)| (*kind == EpochKind::Full).then_some(*stamp))
        .unwrap_or(0)
}

fn assert_partial(s: &S, old_full: u64, excluded: &[(Nid, FileObs)]) {
    let epoch = &s.st.files.rt.trees[TREE];
    assert_eq!(full(s), old_full, "incomplete explicit all advanced Full");
    assert!(
        epoch
            .epochs
            .iter()
            .any(|(kind, h)| *kind == EpochKind::Partial && *h > old_full),
        "incomplete explicit all omitted its newer Partial"
    );
    for (n, before) in excluded {
        let after = fileobs(s, *n);
        assert_eq!(
            after, before,
            "excluded file {n} lost its independent FILEOBS"
        );
        assert_eq!(
            after.verified_at.max(full(s)),
            before.verified_at.max(old_full),
            "excluded file {n} was newly verified"
        );
    }
}

fn two_files() -> (S, Nid, Nid, Nid, Nid) {
    two_files_at("a.md")
}

fn two_files_at(a_path: &str) -> (S, Nid, Nid, Nid, Nid) {
    let (mut s, source, other) = init(&[
        (a_path, "First independently identified document.\n", 71),
        ("b.md", "Second independently identified document.\n", 72),
        ("c.md", "New independent project member.\n", 73),
    ]);
    let a = link_file(&mut s, source, a_path);
    let b = link_file(&mut s, source, "b.md");
    s.ok(sync(None, true), ctx());
    assert!(full(&s) > 0);
    (s, source, other, a, b)
}

fn explicit_all_changes(add_member: bool) {
    let (mut s, _, other, a, b) = two_files();
    let old_full = full(&s);
    clock(&mut s, 1000);
    let mut ops = vec![mv("b.md", "b-next.md")];
    let a_path = if add_member {
        ops.push(mv("a.md", "a-next.md"));
        "a-next.md"
    } else {
        "a.md"
    };
    tree(&mut s, ops);
    git(
        &mut s,
        2,
        Some(1),
        &[(a_path, 71), ("b-next.md", 72), ("c.md", 73)],
    );
    let (caller, prepared) = prepare(&s, None, true);
    assert!(prepared.explicit_all);
    assert_eq!(
        prepared
            .out
            .results
            .keys()
            .copied()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([a.0, b.0])
    );
    let a_move = add_member.then(|| exact(&s, &prepared, a, "a.md", "a-next.md"));
    if !add_member {
        assert_eq!(prepared.out.results[&a.0].state, LState::Ok);
        assert!(prepared.out.fileobs.iter().any(|((n, _), _)| *n == a.0));
        assert!(!prepared.out.conditional_fileobs.contains(&a.0));
    }
    let b_move = exact(&s, &prepared, b, "b.md", "b-next.md");
    let excluded = if add_member {
        let c = link_file(&mut s, other, "c.md");
        assert!(!prepared.revisions.contains_key(&c));
        assert_eq!(s.st.settle_scope(&cold(&s, tip(&s)), None, true), [a, b, c]);
        assert_eq!(revision(&s, tip(&s), a), prepared.revisions[&a]);
        c
    } else {
        s.ok(
            tx(vec![set(
                a.0,
                &[("excerpt", t("Revision advances with membership fixed"))],
            )]),
            ctx(),
        );
        assert_eq!(s.st.settle_scope(&cold(&s, tip(&s)), None, true), [a, b]);
        assert!(revision(&s, tip(&s), a) > prepared.revisions[&a]);
        a
    };
    assert_eq!(revision(&s, tip(&s), b), prepared.revisions[&b]);
    let obs = fileobs(&s, excluded).clone();
    clock(&mut s, 2000);
    let parent = tip(&s);
    let reply = apply(&mut s, &caller, prepared);
    landed(&s, &reply, parent, &b_move);
    if let Some(a_move) = a_move {
        landed(&s, &reply, parent, &a_move);
        rebound(&reply, &[a_move, b_move]);
    } else {
        rebound(&reply, &[b_move]);
        assert!(
            !reply
                .diff
                .keys()
                .any(|k| matches!(k, Key::Node(n, _) if *n == a))
        );
    }
    assert_partial(&s, old_full, &[(excluded, obs)]);
}

fn duplicate_all(public: bool) {
    let (mut s, source, _) = init(&[("a.md", "One file captured from two exact paths.\n", 71)]);
    let a = link_file(&mut s, source, "a.md");
    s.ok(sync(None, true), ctx());
    let old_full = full(&s);
    clock(&mut s, 1000);
    tree(&mut s, vec![mv("a.md", "b.md")]);
    let b = link_file(&mut s, source, "b.md");
    assert_ne!(a, b);
    assert!(
        fileobs(&s, a)
            .file_id
            .as_ref()
            .unwrap()
            .same(fileobs(&s, b).file_id.as_ref().unwrap())
    );
    tree(&mut s, vec![mv("b.md", "q.md")]);
    git(
        &mut s,
        2,
        Some(1),
        &[("a.md", 71), ("b.md", 71), ("q.md", 71)],
    );
    assert!(exact_holder(&s, "q.md").is_empty());
    for from in ["a.md", "b.md"] {
        assert!(matches!(
            s.st.files.fs.trees[TREE].stat(from),
            StatOut::Absent
        ));
    }
    clock(&mut s, 2000);
    let parent = tip(&s);
    let excluded = [(a, fileobs(&s, a).clone()), (b, fileobs(&s, b).clone())];
    let reply = if public {
        s.ok(sync(None, true), ctx())
    } else {
        let (caller, prepared) = prepare(&s, None, true);
        assert_eq!(prepared.tip, Some(parent));
        assert_eq!(s.st.settle_scope(&cold(&s, parent), None, true), [a, b]);
        assert_eq!(prepared.out.rebinds.len(), 2);
        for (n, from) in [(a, "a.md"), (b, "b.md")] {
            exact(&s, &prepared, n, from, "q.md");
            assert_eq!(prepared.revisions[&n], revision(&s, parent, n));
        }
        apply(&mut s, &caller, prepared)
    };
    assert_eq!(tip(&s), parent, "same-tip duplicate produced a commit");
    assert!(reply.diff.is_empty());
    assert_eq!(reply.rev_new, None);
    rebound(&reply, &[]);
    for (n, before) in &excluded {
        assert_eq!(
            fileobs(&s, *n),
            before,
            "same-tip duplicate kept a rejected observation"
        );
    }
    assert_partial(&s, old_full, &excluded);
}

fn explicit_all_requires_usable_observations(equivalent: bool, unavailable: bool) {
    let (a_from, a_at) = if equivalent {
        ("caf\u{e9}.md", "cafe\u{301}.md")
    } else {
        ("a.md", "a.md")
    };
    let (mut s, _, _, a, b) = two_files_at(a_from);
    assert_eq!(
        cold(&s, tip(&s)).nodes[&a].fields["path"],
        Value::Path(path(a_from))
    );
    let old_full = full(&s);
    let old = fileobs(&s, a).clone();
    clock(&mut s, 1000);

    let mut ops = vec![mv("b.md", "b-next.md")];
    if equivalent {
        ops.push(mv(a_from, a_at));
    }
    if unavailable {
        ops.push(TreeOp::Deny {
            path: a_at.into(),
            on: true,
        });
    }
    tree(&mut s, ops);
    let fs = &s.st.files.fs.trees[TREE];
    if equivalent {
        assert_eq!(fs.stat(a_from), StatOut::Absent);
    }
    if unavailable {
        assert_eq!(fs.stat(a_at), StatOut::Denied);
    } else {
        let StatOut::Present(stat) = fs.stat(a_at) else {
            panic!("readable chosen path must have current stat evidence");
        };
        assert!(old.file_id.as_ref().unwrap().same(&stat.id));
    }
    git(
        &mut s,
        2,
        Some(1),
        &[(a_from, 71), ("b-next.md", 72), ("c.md", 73)],
    );
    let parent = tip(&s);
    let (_, p) = prepare(&s, None, true);
    assert_eq!(p.tip, Some(parent));
    assert_eq!(s.st.settle_scope(&cold(&s, parent), None, true), [a, b]);
    for n in [a, b] {
        assert_eq!(revision(&s, parent, n), p.revisions[&n]);
    }
    let classification = if unavailable && !equivalent {
        LState::Unverified
    } else {
        LState::Ok
    };
    let result = &p.out.results[&a.0];
    assert_eq!(result.state, classification);
    if equivalent {
        assert_eq!(result.at.as_deref(), Some(a_at));
        assert!(result.details.iter().any(|detail| detail.code == 3));
    }
    let projected = p
        .out
        .fileobs
        .iter()
        .find_map(|((n, tree), row)| (*n == a.0 && tree == TREE).then_some(row))
        .expect("settle carries A's diagnostic or verified row")
        .clone();
    if unavailable {
        assert_eq!(projected.file_id, old.file_id);
        assert_eq!(projected.readback, old.readback);
        assert_eq!(
            projected.recorded.as_ref().map(|(state, _)| *state),
            Some(classification)
        );
    } else {
        assert_eq!(projected.readback.as_ref().unwrap().disk_path, a_at);
        assert!(projected.verified_at > old.verified_at);
    }
    let b_move = exact(&s, &p, b, "b.md", "b-next.md");
    let reply = s.ok(sync(None, true), ctx());
    landed(&s, &reply, parent, &b_move);
    rebound(&reply, &[b_move]);
    assert_eq!(cold(&s, tip(&s)).nodes[&a], cold(&s, parent).nodes[&a]);
    assert_eq!(
        fileobs(&s, a),
        &projected,
        "A's actual FILEOBS projection was retained"
    );
    if unavailable {
        assert_eq!(
            (fileobs(&s, a).verified_at, full(&s)),
            (old.verified_at, old_full),
            "unavailable file advanced FILEOBS or Full verification"
        );
        assert_eq!(
            fileobs(&s, a).verified_at.max(full(&s)),
            old.verified_at.max(old_full),
            "unavailable file became newly verified despite its diagnostic-only observation"
        );
        assert_partial(&s, old_full, &[(a, projected)]);
    } else {
        assert!(
            full(&s) > old_full,
            "readable explicit all must still advance Full"
        );
    }
}

#[test]
fn settle_full_epoch_excludes_new_unobserved_files() {
    explicit_all_changes(true);
    explicit_all_changes(false);
    duplicate_all(false);
    duplicate_all(true);
    for equivalent in [false, true] {
        explicit_all_requires_usable_observations(equivalent, false);
        explicit_all_requires_usable_observations(equivalent, true);
    }
    let (mut s, _, _, a, b) = two_files();
    let old_full = full(&s);
    clock(&mut s, 1000);
    let (caller, p) = prepare(&s, None, true);
    assert_eq!(
        p.out.results.keys().copied().collect::<Vec<_>>(),
        [a.0, b.0]
    );
    assert!(p.out.results.values().all(|r| r.state == LState::Ok));
    let parent = tip(&s);
    let reply = apply(&mut s, &caller, p);
    assert_eq!(reply.rev_new, None);
    assert_eq!(tip(&s), parent);
    assert!(
        full(&s) > old_full,
        "complete stable explicit all must advance Full"
    );
}

#[test]
fn settle_matches_the_source_owned_anchor_conflict() {
    use crate::r4::anchor::{Form, capture};
    use crate::r4::settle::settle_anchor_conflict;
    use crate::state::{Conflict, EdgeProps, KState};

    let body = "Introduced selector line.\nA unique fresh anchor.\nFinal context.\n";
    let (mut s, source, other) = init(&[("a.md", body, 71)]);
    let a = link_file(&mut s, source, "a.md:2");
    let seq = tip(&s);
    let mut snapshot = cold(&s, seq);
    let (edge, winner) = snapshot.nodes[&source].out.iter().next().unwrap();
    let (edge, winner) = (edge.clone(), winner.clone());
    let owner = Aspect::Edge(edge.clone());
    let key = Key::Node(source, owner.clone());
    let alternative = Key::Node(other, owner.clone());
    let (caller, p) = prepare(&s, Some(source), false);
    let opts = s.st.params(
        &p.tree,
        &caller.branch,
        true,
        &s.st.view_of(&snapshot, Some(seq)),
    );
    let (loser, _) = capture(
        snapshot.nodes[&source].uid,
        snapshot.nodes[&a].uid,
        &Form::Lines(2, 2),
        Some(b"Old preface.\nAn absent selector.\nOld conclusion.\n"),
        None,
        None,
        Algo::Sha1,
        &[],
        &opts.anchor,
    )
    .unwrap();
    let conflict = Conflict {
        class: "FieldEdit".into(),
        base: None,
        ours: Some(KVal::Edge(winner.clone())),
        theirs: Some(KVal::Edge(EdgeProps {
            anchor: Some(Box::new(loser.to_canon())),
            ..Default::default()
        })),
        prov: None,
        images: Default::default(),
    };
    snapshot
        .nodes
        .get_mut(&source)
        .unwrap()
        .conflicts
        .insert(owner.clone(), conflict.clone());
    let view = s.st.view_of(&snapshot, Some(seq));
    let choices = &view.anchor_conflicts[0];
    assert_eq!((choices.file, Some(choices.anchor)), (a.0, edge.disc));
    let side = settle_anchor_conflict(&choices.sides, body.as_bytes(), Algo::Sha1, &opts.anchor)
        .expect("one normally evaluated fresh side");
    assert_eq!(side, 0);

    let mut changed = snapshot.clone();
    let swapped = changed
        .nodes
        .get_mut(&source)
        .unwrap()
        .conflicts
        .get_mut(&owner)
        .unwrap();
    std::mem::swap(&mut swapped.ours, &mut swapped.theirs);
    let changed_key = changed.kstate(&key);
    apply_anchor(&mut changed, &snapshot, a.0, choices.anchor, side);
    assert_eq!(
        changed.kstate(&key),
        changed_key,
        "unevaluated ordered anchor sides were resolved"
    );

    let mut unrelated = snapshot.clone();
    let source_node = unrelated.nodes.get_mut(&source).unwrap();
    source_node
        .fields
        .insert("title".into(), Value::Text("New unrelated title".into()));
    let other_node = unrelated.nodes.get_mut(&other).unwrap();
    other_node.out.insert(edge.clone(), winner.clone());
    other_node.conflicts.insert(owner, conflict);
    let other_key = unrelated.kstate(&alternative);
    apply_anchor(&mut unrelated, &snapshot, a.0, choices.anchor, side);
    assert_eq!(
        unrelated.kstate(&key),
        KState::Plain(Some(KVal::Edge(winner)))
    );
    assert_eq!(
        unrelated.kstate(&alternative),
        other_key,
        "same discriminator on another source was resolved"
    );
    assert_eq!(
        unrelated.nodes[&source].text("title"),
        Some("New unrelated title")
    );
}

fn with_key(name: &str) -> Ctx {
    Ctx {
        key: Some(name.into()),
        ..ctx()
    }
}

#[test]
fn settle_empty_landing_preserves_independent_keyed_yields() {
    let (mut s, source, _) = init(&[
        ("a.md", "An exact move that becomes obsolete.\n", 71),
        ("third.md", "A different explicitly selected file.\n", 72),
    ]);
    let a = link_file(&mut s, source, "a.md");
    clock(&mut s, 1000);
    tree(&mut s, vec![mv("a.md", "moved.md")]);
    git(&mut s, 2, Some(1), &[("moved.md", 71), ("third.md", 72)]);
    let (caller, prepared) = prepare(&s, Some(source), false);
    let (_, dry_prepared) = prepare(&s, Some(source), false);
    let rb = exact(&s, &prepared, a, "a.md", "moved.md");
    assert_eq!(prepared.out.rebinds.len(), 1);
    let result_class = prepared.out.results[&a.0].state.name().to_string();
    let mut args = BTreeMap::new();
    args.insert(
        "scope".into(),
        crate::links::verbs::target_cj(&s.st, &Target::Id(source)),
    );
    let payload = Store::file_payload("LinksSync", args);
    let settle_key = crate::idem::explicit_key("settle");
    let move_key = crate::idem::explicit_key("move");
    let dry_key = crate::idem::explicit_key("dry");
    let relink_cmd = relink(a, "third.md");
    let move_reply = s.ok(relink_cmd.clone(), with_key("move"));
    let parent = tip(&s);
    assert_eq!(move_reply.rev_new, Some(parent));
    let prior = s.st.idem.entries[&move_key].clone();
    assert!(revision(&s, parent, a) > prepared.revisions[&a]);

    let (reply, landed) =
        s.st.apply_settle(
            &caller,
            &with_key("settle"),
            prepared,
            Some((settle_key, false)),
            payload,
            "LinksSync",
        )
        .unwrap();
    assert_eq!(landed, None, "stale-only keyed settle landed a commit");
    assert_eq!(reply.commit, Some(parent));
    assert_eq!(reply.rev_new, None);
    assert_eq!(tip(&s), parent);
    assert!(reply.diff.is_empty());
    let expected = vec![sync_yield(&SyncOut {
        states: BTreeMap::from([(result_class, 1)]),
        pending: 0,
        ..Default::default()
    })];
    assert_eq!(reply.yields, expected);
    let stored = &s.st.idem.entries[&settle_key];
    assert_eq!(stored.commit, None);
    assert_eq!(stored.result.cmd, "LinksSync");
    assert_eq!(
        stored.result.yields, expected,
        "empty settle lost its exact keyed yield"
    );
    assert_eq!(
        s.st.idem.entries[&move_key], prior,
        "empty settle overwrote FileRelink's keyed yield"
    );
    let settle_replay = s.ok(sync(Some(source), false), with_key("settle"));
    assert_eq!(settle_replay.outcome, Outcome::Replayed);
    assert_eq!((settle_replay.commit, settle_replay.rev_new), (None, None));
    assert_eq!(settle_replay.yields, expected);
    let move_replay = s.ok(relink_cmd, with_key("move"));
    assert_eq!(move_replay.outcome, Outcome::Replayed);
    assert_eq!(
        (move_replay.commit, move_replay.rev_new),
        (Some(parent), Some(parent))
    );
    assert_eq!(move_replay.yields, move_reply.yields);
    assert_ne!(move_replay.yields, settle_replay.yields);

    let runtime = s.st.files.rt.clone();
    let settle_record = s.st.idem.entries[&settle_key].clone();
    let dry_ctx = Ctx {
        dry: true,
        ..with_key("dry")
    };
    let (dry, seq) =
        s.st.apply_settle(
            &caller,
            &dry_ctx,
            dry_prepared,
            Some((dry_key, false)),
            payload,
            "LinksSync",
        )
        .unwrap();
    assert_eq!(dry.outcome, Outcome::Dry);
    assert_eq!(seq, None);
    assert!(dry.diff.is_empty());
    assert_eq!(tip(&s), parent);
    assert_eq!(s.st.files.rt, runtime);
    assert!(!s.st.idem.entries.contains_key(&dry_key));
    assert_eq!(s.st.idem.entries[&settle_key], settle_record);
    assert_eq!(s.st.idem.entries[&move_key], prior);

    let (mut accepted, source, _) = init(&[("a.md", "An exact move that becomes obsolete.\n", 71)]);
    let a = link_file(&mut accepted, source, "a.md");
    clock(&mut accepted, 1000);
    tree(&mut accepted, vec![mv("a.md", "moved.md")]);
    git(&mut accepted, 2, Some(1), &[("moved.md", 71)]);
    let cmd = sync(Some(source), false);
    let reply = accepted.ok(cmd.clone(), with_key("settle"));
    let seq = reply.rev_new.expect("committed settle control");
    rebound(&reply, &[(a, rb.1, rb.2, rb.3)]);
    assert_eq!(row(&reply, "commit"), format!("s{seq}"));
    let stored = &accepted.st.idem.entries[&settle_key];
    assert_eq!(stored.commit.unwrap().0, seq);
    assert_eq!(stored.result.yields, reply.yields);
    let replay = accepted.ok(cmd, with_key("settle"));
    assert_eq!(replay.outcome, Outcome::Replayed);
    assert_eq!(replay.commit, Some(seq));
    assert_eq!(replay.yields, reply.yields);
}
