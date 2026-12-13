//! Idempotency of the family-W commands and the default key ([API §7.2]–§7.5; [AR §4.5] step 2): a retry of a keyed
//! command that succeeded replays its result, looked up before any precondition of the command; the payload is
//! [API §7.3]'s `payload(c)` over the arguments as given; the default key names the attested thread or agent.

use super::*;
use crate::api::{Data, StampCtx};
use crate::clock::EnvClock;
use crate::dag::RefKind;
use crate::err::Kv;
use crate::schema::{FieldItem, Item, Shape, Storage, Ty};

fn field(name: &str, ty: Ty) -> Item {
    Item::Field(FieldItem {
        kind: Some("task".into()),
        name: name.into(),
        ty,
        class: "scalar",
        storage: Storage::Field,
        decl: 0,
        optional: true,
        default: None,
        range: None,
        one_line: false,
        ascii: false,
        shape: Shape::Plain,
        index: "none",
        coerce: "none",
        retired: false,
    })
}

fn keyed(k: &str) -> Ctx {
    Ctx {
        key: Some(k.into()),
        ..orch()
    }
}

#[test]
fn i36_runtime_state_is_separate_from_canonical_task_state() {
    use crate::canon::{self, CVal};
    use crate::state::{Alloc, Aspect};
    use crate::value::Value;

    let mut s = S::base();
    let task_id = Nid(1);
    s.ok(tx(vec![task("task", "Draft")]), orch());

    let tip = |store: &Store| store.dag.live("main").unwrap().tip;
    let canonical = |store: &Store, rev| {
        let state = store.dag.state_at(rev, &store.alloc);
        canon::canonical_state(&state, &|id| store.alloc.uid(id))
    };
    let before_tip = tip(&s.st);
    let before_state = s.st.snapshot("main", before_tip);
    let before_claim = canonical(&s.st, before_tip);
    let runtime_before = s.st.runtime();
    assert!(
        runtime_before
            .leases
            .iter()
            .all(|row| row.lease.task != Some(task_id))
    );

    let claim = s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(task_id)],
            next: false,
            scope: None,
            role: None,
            agent: Some("orch".into()),
            ttl: None,
            start: false,
            run: None,
            session: false,
        },
        orch(),
    );
    assert_eq!(claim.outcome, Outcome::Ok);
    let runtime_after = s.st.runtime();
    assert!(
        runtime_after.leases.iter().any(|row| {
            row.lease.task == Some(task_id)
                && row.lease.branch == "main"
                && row.lease.holder == "orch"
                && row.live.is_live()
        }),
        "task lease appears in runtime after claim"
    );

    let after_tip = tip(&s.st);
    let after_claim = canonical(&s.st, after_tip);
    assert_eq!(claim.rev_new, None, "claim creates no durable revision");
    assert_eq!(s.st.snapshot("main", after_tip), before_state);
    assert_eq!(after_claim, before_claim);
    assert!(canon::entries(&before_claim, &after_claim).is_empty());

    let update = s.ok(tx(vec![set(task_id.0, &[("title", t("Revised"))])]), orch());
    let titled_tip = tip(&s.st);
    assert_ne!(titled_tip, after_tip);
    assert_eq!(update.rev_new, titled_tip);
    let uid = |id| s.st.alloc.uid(id);
    let title_key = canon::node_ckey(uid(task_id), &Aspect::Field("title".into()), &uid, false);
    let title = |text: &str| CVal::Plain(canon::cv(Some(&Value::Text(text.into())), &uid));
    let expected = canon::entry(&title_key, Some(&title("Draft")), Some(&title("Revised")));
    assert_eq!(
        canon::entries(&after_claim, &canonical(&s.st, titled_tip)),
        vec![expected],
        "title update produces exactly one canonical title entry"
    );
}

#[test]
fn schema_retries_replay_and_other_items_mismatch() {
    let mut s = S::base();
    let cmd = |it: Item| Cmd::Schema {
        items: vec![it],
        message: "add effort".into(),
    };
    let a = s.ok(cmd(field("effort", Ty::Int)), orch());
    let seq = s.st.commit_seq;
    // The retry replays: the lookup precedes the "held already" check.
    let b = s.run(cmd(field("effort", Ty::Int)), orch());
    assert_eq!(b.outcome, Outcome::Replayed);
    assert_eq!((b.commit, b.rev_new), (a.commit, a.rev_new));
    assert_eq!(b.data, a.data);
    assert_eq!(s.st.commit_seq, seq);
    // Another definition under one explicit key has another payload: E408, not a replay.
    s.ok(cmd(field("size", Ty::Int)), keyed("k1"));
    let e = s.refused(cmd(field("size", Ty::Text)), keyed("k1"), "E408");
    let err = e.error.unwrap();
    assert_eq!(err.key_names(), vec!["key", "original"]);
    assert_eq!(err.get("key"), Some(&Kv::Str("k1".into())));
    let o = err.get("original").unwrap();
    assert_eq!(o.member("ref"), Some(&Kv::Str("main".into())));
    assert!(matches!(o.member("commit"), Some(Kv::Commit(_))));
}

#[test]
fn branch_create_and_delete_replay_their_data() {
    let mut s = S::base();
    s.ok(tx(vec![task("x", "x")]), orch());
    let create = |kind| Cmd::BranchCreate {
        name: "a".into(),
        from: None,
        kind,
    };
    let a = s.ok(create(None), keyed("mk"));
    let b = s.run(create(None), keyed("mk"));
    assert_eq!(b.outcome, Outcome::Replayed, "not ref_exists");
    assert_eq!(b.data, a.data);
    assert_eq!(b.branch.as_deref(), Some("lane/a"));
    // `kind` is in the payload: the same key with another kind is E408.
    s.refused(create(Some(RefKind::Work)), keyed("mk"), "E408");
    // A delete releases the lane's live leases; its retry replays the counts and the released leases.
    s.ok(tx(vec![set(1, &[("title", t("lane"))])]), orch_on("lane/a"));
    s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(1))],
            next: false,
            scope: None,
            role: None,
            agent: Some("dev".into()),
            ttl: None,
            start: false,
            run: None,
            session: false,
        },
        orch_on("lane/a"),
    );
    let del = || Cmd::BranchDelete {
        name: "lane/a".into(),
        force: true,
    };
    let d1 = s.ok(del(), orch());
    assert!(
        matches!(d1.data, Data::BranchDelete(_, 1, Some((1, 0, 0)), ref rel) if rel == &vec![2])
    );
    let d2 = s.run(del(), orch());
    assert_eq!(d2.outcome, Outcome::Replayed, "not E301 on the deleted ref");
    // `dropped` is not replayed ([API §11.2]): a replay gives null, the rest equals the original.
    assert!(matches!(d2.data, Data::BranchDelete(_, 1, None, ref rel) if rel == &vec![2]));
}

#[test]
fn run_open_and_close_replay_their_data() {
    let mut s = S::base();
    let open = || Cmd::RunOpen {
        name: "r1".into(),
        fields: vec![("wf_id".into(), t("w-1"))],
    };
    let a = s.ok(open(), orch());
    let b = s.run(open(), orch());
    assert_eq!(b.outcome, Outcome::Replayed, "not name_taken");
    assert_eq!(b.data, a.data);
    assert!(matches!(b.data, Data::RunOpen(Nid(1), ref n) if n == "r1"));
    let c = &s.st.dag.commits[&a.rev_new.unwrap()];
    assert_eq!(
        (c.stmt_origin, c.stmt_sym.as_deref(), c.stmt_hash),
        ("verb", Some("run open"), None)
    );
    s.ok(
        Cmd::Claim {
            ids: vec![],
            next: false,
            scope: None,
            role: Some("tester".into()),
            agent: Some("w1".into()),
            ttl: Some(t("run")),
            start: false,
            run: Some("r1".into()),
            session: false,
        },
        orch(),
    );
    let close = || Cmd::RunClose {
        name: "r1".into(),
        outcome: "red".into(),
    };
    let x = s.ok(close(), orch());
    assert!(
        matches!(x.data, Data::RunClose(Nid(1), ref st, ref rel) if st == "red" && rel == &vec![2])
    );
    let y = s.run(close(), orch());
    assert_eq!(y.outcome, Outcome::Replayed);
    assert_eq!(y.data, x.data, "the released leases are replayed");
}

/// [API §6.7]: under `EnvCrash in-next` the applied command's retry with the same key converges, for a family-W
/// command too.
#[test]
fn a_retry_after_a_crash_converges() {
    let mut s = S::base();
    s.ok(Cmd::EnvCrash { in_next: true }, Ctx::default());
    let open = || Cmd::RunOpen {
        name: "r1".into(),
        fields: vec![],
    };
    let r = s.run(open(), keyed("run-r1"));
    assert_eq!(r.error.map(|e| e.code), Some("outcome_unknown".into()));
    assert_eq!(s.st.commit_seq, 1, "the applied candidate");
    let again = s.run(open(), keyed("run-r1"));
    assert_eq!(again.outcome, Outcome::Replayed);
    // Quiet is a write: a crash in it keeps the store without it.
    s.ok(Cmd::EnvCrash { in_next: true }, Ctx::default());
    let q = s.run(Cmd::Quiet { on: true }, orch());
    assert_eq!(q.error.map(|e| e.code), Some("outcome_unknown".into()));
    assert!(s.st.quiet);
    s.st.adopt_without();
    assert!(!s.st.quiet);
}

/// The default key's `a` is `codex:` + `meta.threadId`, else `claude:` + `stamp.agent_id`, else the resolved actor
/// ([API §7.2]), whatever lease is presented or thread the environment names.
#[test]
fn default_keys_name_the_attested_agent() {
    let mut s = S::base();
    // Two Claude subagents presenting one lease: the actor is the lease's holder for both, the key's agent differs.
    let sub = |agent: &str| Ctx {
        lease: Some("L-1".into()),
        client: Some("claude".into()),
        stamp: Some(StampCtx {
            session_id: Some("s1".into()),
            agent_id: Some(agent.into()),
            agent_type: None,
            cwd: None,
        }),
        ..Default::default()
    };
    let n = || tx(vec![node("n", "note", &[("title", t("same"))])]);
    let a = s.ok(n(), sub("ag7"));
    let b = s.ok(n(), sub("ag8"));
    assert_eq!((a.outcome, b.outcome), (Outcome::Ok, Outcome::Ok));
    assert_eq!(s.run(n(), sub("ag7")).outcome, Outcome::Replayed);
    // In a Codex environment without `meta`, the declared agents differ and so do their keys. The Codex client's
    // default profile is `unknown` ([90 §8.2]); the store lets that profile write free-form `TX` here.
    s.ok(
        Cmd::ConfigSet {
            key: "query.safelist.model.unknown".into(),
            value: "off".into(),
            scope: crate::confcmd::FileScope::Store,
        },
        Ctx::default(),
    );
    let codex = |agent: &str| {
        let mut c = Ctx {
            agent: Some(agent.into()),
            ..Default::default()
        };
        c.env.insert("CODEX_THREAD_ID".into(), "T1".into());
        c
    };
    let m = || tx(vec![node("m", "note", &[("title", t("mine"))])]);
    assert_eq!(s.ok(m(), codex("dev1")).outcome, Outcome::Ok);
    assert_eq!(s.ok(m(), codex("dev2")).outcome, Outcome::Ok);
    assert_eq!(s.run(m(), codex("dev1")).outcome, Outcome::Replayed);
    // The default window closes.
    s.ok(
        Cmd::EnvClock(EnvClock {
            advance_ms: Some(601_000),
            ..Default::default()
        }),
        Ctx::default(),
    );
    assert_eq!(s.run(n(), sub("ag7")).outcome, Outcome::Ok);
}

/// [API §4.3] "The idempotency pre-check comes first" and §7.4 (spec sync 2b, S2B-F-63; the WP-90a review's R17): a
/// keyed `Complete` interrupted by `EnvCrash in-next` whose applied candidate settled its lease is retried with the same
/// key and the ended lease: the lookup runs before §4.3 row 1's E407 and replays the result. A different payload under
/// that key is E408, and without an entry the ended lease is E407.
#[test]
fn a_retry_after_its_lease_ended_replays_before_the_lease_check() {
    let mut s = S::base();
    s.ok(tx(vec![task("a", "task a")]), orch());
    let r = s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(1))],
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
    let lease = r.yields[0].rows[0]
        .iter()
        .find(|(k, _)| k == "lease")
        .map(|(_, v)| v.clone())
        .unwrap();
    let ctx = Ctx {
        lease: Some(lease.clone()),
        key: Some("done-1".into()),
        client: Some("claude".into()),
        ..Default::default()
    };
    let complete = |summary: &str| Cmd::Complete {
        id: Target::Id(Nid(1)),
        outcome: "done".into(),
        summary: summary.into(),
        evidence: vec![],
        move_lease: None,
    };
    s.ok(Cmd::EnvCrash { in_next: true }, Ctx::default());
    let r = s.run(complete("ok"), ctx.clone());
    assert_eq!(r.error.map(|e| e.code), Some("outcome_unknown".into()));
    let n = s.st.commit_seq;
    let again = s.run(complete("ok"), ctx.clone());
    assert_eq!(again.outcome, Outcome::Replayed, "{:?}", again.error);
    assert_eq!(s.st.commit_seq, n);
    s.refused(complete("other"), ctx, "E408");
    s.refused(
        complete("ok"),
        Ctx {
            lease: Some(lease),
            key: Some("fresh".into()),
            client: Some("claude".into()),
            ..Default::default()
        },
        "E407",
    );
}

/// [F13 §3.3] I10: one ordinary transaction carries complete provenance for its landed changeset.
#[test]
fn i10_native_tx_keeps_git_provenance_of_its_resolved_worktree() {
    use crate::links::{EnvGitCommit, EnvHead};
    use crate::r4::tree::TreeOp;
    use crate::state::{Aspect, Changeset, KState, KVal, Key};
    use crate::value::{Algo, Value};

    const STORE_REF: &str = "lane/i10-provenance";
    const WORKTREE: &str = "C:/work/i10-provenance";
    const HEAD_DIGEST: &[u8] = b"0123456789abcdefghijklmnopqrstuv";
    const HEAD_OID: &str =
        "sha256:303132333435363738396162636465666768696a6b6c6d6e6f70717273747576";
    const GIT_REF: &str = "refs/heads/git-topic";

    let mut s = S::base();
    s.ok(
        Cmd::EnvTree {
            tree: r"c:\work\i10-provenance".into(),
            volume: Some("C".into()),
            caps: None,
            ops: vec![TreeOp::Mkdir {
                path: "src".into(),
                case_sensitive: None,
            }],
        },
        Ctx::default(),
    );
    s.ok(
        Cmd::EnvGit {
            repo: "i10-provenance".into(),
            algo: Some(Algo::Sha256),
            commits: vec![EnvGitCommit {
                id: HEAD_OID.into(),
                parents: vec![],
                committer_time: 1_790_000_000,
                author_time: 1_790_000_000,
                tree: Default::default(),
            }],
            refs: vec![(GIT_REF.into(), Some(HEAD_OID.into()))],
            heads: vec![(WORKTREE.into(), EnvHead::Ref(GIT_REF.into()))],
        },
        Ctx::default(),
    );

    let fork = s
        .ok(tx(vec![task("seed", "Seed the main tip")]), orch())
        .rev_new
        .unwrap();
    s.ok(
        Cmd::BranchCreate {
            name: "i10-provenance".into(),
            from: None,
            kind: None,
        },
        orch(),
    );
    let lane = s.st.dag.live(STORE_REF).unwrap();
    let (ref_id, ref_seq) = (lane.id, lane.ref_seq_next);
    assert_ne!(ref_id, s.st.dag.live("main").unwrap().id);
    assert_eq!(lane.tip, Some(fork));

    let next_seq = s.st.commit_seq + 1;
    let reply = s.ok(
        Cmd::Tx {
            stmts: vec![
                task("git", "Record Git provenance"),
                task("complete", "Record complete provenance"),
            ],
            message: "i10 provenance  \r\n\r\n".into(),
        },
        Ctx {
            key: Some("i10-native".into()),
            stamp: Some(StampCtx {
                session_id: Some("s1".into()),
                ..Default::default()
            }),
            tree: Some(format!("{WORKTREE}/src")),
            ..orch_on(STORE_REF)
        },
    );
    assert_eq!((reply.outcome, reply.exit), (Outcome::Ok, 0));
    assert_eq!(reply.branch.as_deref(), Some(STORE_REF));
    assert_eq!(reply.rev, Some(fork));
    assert_eq!(
        (reply.commit, reply.rev_new),
        (Some(next_seq), Some(next_seq))
    );
    assert_eq!(s.st.commit_seq, next_seq);
    assert_eq!(s.st.dag.live("main").unwrap().tip, Some(fork));
    assert_eq!(s.st.dag.live(STORE_REF).unwrap().tip, Some(next_seq));
    assert_eq!(
        reply
            .statements
            .iter()
            .map(|s| (s.index, s.targets.as_slice()))
            .collect::<Vec<_>>(),
        [(1, &[Nid(2)][..]), (2, &[Nid(3)][..])]
    );

    let mut expected = Changeset::new();
    for (id, title) in [
        (Nid(2), "Record Git provenance"),
        (Nid(3), "Record complete provenance"),
    ] {
        expected.insert(
            Key::Node(id, Aspect::Existence),
            (
                KState::ABSENT,
                KState::Plain(Some(KVal::Live("task".into()))),
            ),
        );
        expected.insert(
            Key::Node(id, Aspect::Field("title".into())),
            (
                KState::ABSENT,
                KState::Plain(Some(KVal::Value(Value::Text(title.into())))),
            ),
        );
    }
    let history = s.ok(
        Cmd::History {
            ref_: Some(STORE_REF.into()),
            since_seq: fork,
        },
        Ctx::default(),
    );
    let Data::History(commits, _) = history.data else {
        panic!("expected History commits");
    };
    let [landed] = commits.as_slice() else {
        panic!(
            "expected one lane commit after the fork, got {}",
            commits.len()
        );
    };
    assert_eq!(landed.changeset, expected, "I10 two-task net changeset");
    assert_eq!(reply.diff, landed.changeset);
    assert_eq!(landed.kind, "ordinary");
    assert_eq!(landed.parents, vec![fork]);
    assert_eq!(
        (landed.seq, landed.ref_id, landed.ref_seq),
        (next_seq, ref_id, ref_seq)
    );
    assert_eq!(
        (landed.actor.as_str(), landed.actor_src.as_str()),
        ("orch", "lease")
    );
    assert_eq!(landed.role, "orchestrator");
    assert_eq!(landed.session, "claude:s1", "I10 commit session");
    assert_eq!(landed.message, "i10 provenance");
    assert_eq!(
        (landed.stmt_origin, landed.stmt_sym.as_deref()),
        ("tx", None)
    );
    let (key, payload) = landed
        .idem
        .expect("the keyed commit has an idempotency pair");
    // F06 §4.4.7 and F01 §6.3 encode each operand with its u32 little-endian byte length.
    let key_hash = blake3::hash(b"\x12\0\0\0klotho-idem-key-v1\x0a\0\0\0i10-native");
    assert_eq!(key, key_hash.as_bytes()[..16]);
    assert_eq!(landed.stmt_hash, Some(payload));

    let git = landed
        .git
        .as_ref()
        .expect("the commit carries Git provenance");
    assert_eq!(git.algo, Algo::Sha256, "I10 Git object format");
    assert_eq!(
        git.head.as_deref(),
        Some(HEAD_DIGEST),
        "I10 Git HEAD digest"
    );
    assert_eq!(git.worktree, WORKTREE, "I10 canonical Git worktree root");
    assert_eq!(git.branch, "git-topic", "I10 short Git branch");
}

/// [F13 §3.3] I10: the written ref owns the net row, and a keyed retry still names its original commit.
#[test]
fn i10_keyed_tx_lands_one_net_changeset_on_its_ref() {
    use crate::state::{Aspect, Changeset, KState, KVal, Key};
    use crate::tx::Guard;
    use crate::value::Value;

    let mut s = S::base();
    let fork = s.ok(tx(vec![task("a", "before")]), orch()).rev_new.unwrap();
    s.ok(
        Cmd::BranchCreate {
            name: "a".into(),
            from: None,
            kind: None,
        },
        orch(),
    );
    let branch = "lane/a";
    let lane = s.st.dag.live(branch).unwrap();
    let (ref_id, ref_seq) = (lane.id, lane.ref_seq_next);
    let next_seq = s.st.commit_seq + 1;
    let idem_count = s.st.idem.entries.len();
    let ctx = Ctx {
        key: Some("i10-title".into()),
        stamp: Some(StampCtx {
            session_id: Some("s1".into()),
            ..Default::default()
        }),
        ..orch_on(branch)
    };
    let title = |s: &S, tip| {
        s.st.dag
            .state_at(tip, &s.st.alloc)
            .live(Nid(1))
            .unwrap()
            .text("title")
            .unwrap()
            .to_string()
    };
    let history = |s: &mut S| {
        let r = s.ok(
            Cmd::History {
                ref_: Some(branch.into()),
                since_seq: fork,
            },
            Ctx::default(),
        );
        let Data::History(commits, _) = r.data else {
            panic!("expected History commits");
        };
        commits
    };
    let block = |after, guard| {
        let mut last = set(1, &[("title", t(after))]);
        let Stmt::Set { guard: slot, .. } = &mut last else {
            unreachable!("set constructs a Set");
        };
        *slot = guard;
        Cmd::Tx {
            stmts: vec![set(1, &[("title", t("intermediate"))]), last],
            message: "i10 title  \r\n\r\n".into(),
        }
    };

    let guard = Guard {
        if_status: Some("done".into()),
        ..Default::default()
    };
    let refused = s.refused(block("after", Some(guard)), ctx.clone(), "E401");
    let e = refused.error.unwrap();
    assert_eq!(refused.exit, 4);
    assert_eq!(
        e.detail,
        "the guard of #1 does not hold (EXPECT 1 matched 0)"
    );
    assert_eq!(e.get("statement"), Some(&Kv::Int(2)));
    assert_eq!(e.get("written"), Some(&Kv::Bool(false)));
    assert!(history(&mut s).is_empty());
    assert_eq!(s.st.dag.live(branch).unwrap().tip, Some(fork));
    assert_eq!(title(&s, Some(fork)), "before");
    assert_eq!(s.st.idem.entries.len(), idem_count);

    let r = s.ok(block("after", None), ctx.clone());
    assert_eq!((r.outcome, r.exit), (Outcome::Ok, 0));
    assert_eq!(r.branch.as_deref(), Some(branch));
    assert_eq!(r.rev, Some(fork));
    assert_eq!((r.commit, r.rev_new), (Some(next_seq), Some(next_seq)));
    assert_eq!(
        r.statements
            .iter()
            .map(|s| (s.index, s.targets.as_slice()))
            .collect::<Vec<_>>(),
        vec![(1, &[Nid(1)][..]), (2, &[Nid(1)][..])]
    );
    let commits = history(&mut s);
    let [landed] = commits.as_slice() else {
        panic!(
            "expected one lane commit after the fork, got {}",
            commits.len()
        );
    };
    let text = |s: &str| KState::Plain(Some(KVal::Value(Value::Text(s.into()))));
    let expected = Changeset::from([(
        Key::Node(Nid(1), Aspect::Field("title".into())),
        (text("before"), text("after")),
    )]);
    assert_eq!(landed.changeset, expected, "I10 commit net title row");
    assert_eq!(r.diff, expected);
    assert_eq!(s.st.dag.live("main").unwrap().tip, Some(fork));
    assert_eq!(s.st.dag.live(branch).unwrap().tip, Some(next_seq));
    assert_eq!(
        (landed.seq, landed.ref_id, landed.ref_seq),
        (next_seq, ref_id, ref_seq)
    );
    assert_eq!(landed.parents, vec![fork]);
    assert_eq!(landed.kind, "ordinary");
    assert_eq!(
        (landed.actor.as_str(), landed.actor_src.as_str()),
        ("orch", "lease")
    );
    assert_eq!(landed.role, "orchestrator");
    assert_eq!(landed.session, "claude:s1", "I10 commit session");
    assert!(landed.git.is_none());
    assert_eq!(landed.message, "i10 title");
    assert_eq!(
        (landed.stmt_origin, landed.stmt_sym.as_deref()),
        ("tx", None)
    );
    let (key, payload) = landed
        .idem
        .expect("the keyed commit has an idempotency pair");
    // F06 §4.4.7 and F01 §6.3: each operand starts with its u32 little-endian byte length.
    let key_hash = blake3::hash(b"\x12\0\0\0klotho-idem-key-v1\x09\0\0\0i10-title");
    assert_eq!(key, key_hash.as_bytes()[..16]);
    assert_eq!(landed.stmt_hash, Some(payload));

    let later = s
        .ok(
            tx(vec![set(1, &[("title", t("later"))])]),
            Ctx {
                no_dedupe: true,
                ..orch_on(branch)
            },
        )
        .rev_new
        .unwrap();
    assert_eq!(later, next_seq + 1);
    let replay = s.run(block("after", None), ctx.clone());
    assert_eq!((replay.outcome, replay.exit), (Outcome::Replayed, 0));
    assert_eq!(replay.rev, Some(later));
    assert_eq!(
        (replay.commit, replay.rev_new),
        (Some(next_seq), Some(next_seq))
    );
    assert!(replay.statements.is_empty());
    assert_eq!(replay.diff, expected);
    assert_eq!(s.st.dag.live(branch).unwrap().tip, Some(later));
    assert_eq!(title(&s, Some(later)), "later");
    let after_replay = history(&mut s);
    assert_eq!(
        after_replay.iter().map(|c| c.seq).collect::<Vec<_>>(),
        vec![next_seq, later]
    );
    assert_eq!(&after_replay[0], landed);

    let refused = s.refused(block("different", None), ctx, "E408");
    let e = refused.error.unwrap();
    assert_eq!(refused.exit, 9);
    assert_eq!(e.detail, "the key was used for a different payload");
    assert_eq!(e.get("key").and_then(Kv::as_str), Some("i10-title"));
    assert_eq!(
        e.get("original"),
        Some(&Kv::Obj(vec![
            ("rev".into(), Kv::Int(i64::try_from(next_seq).unwrap())),
            ("commit".into(), Kv::Commit(next_seq)),
            ("ref".into(), Kv::Str(branch.into())),
        ]))
    );
    assert_eq!(s.st.dag.live(branch).unwrap().tip, Some(later));
    assert_eq!(history(&mut s), after_replay);
}
