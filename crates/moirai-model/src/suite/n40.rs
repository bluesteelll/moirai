//! The node-40 table of [AR §5d.3] as the owner-signed fixture rows of [RULES/delete-policy-matrix] `n40-nodes`,
//! `n40-edges`, `n40-cases` and `n40-expect`, run through the Store API. The suite checks the C6, C7b and C8b
//! merge cases, the C11 revert and the decoded C12 foreign removal.

use super::*;
use crate::coord::{self, Oracle};
use crate::derived::{self, Index};
use crate::err::Kv;
use crate::inv::{I3Endpoint, i3_historical_edges_resolve, ip3_reverse_is_inverse};
use crate::lq::eval::{Ablations, at_rev, val::EdgeV, view::Ev};
use crate::markers::MKind;
use crate::rules::rules;
use crate::state::{Aspect, EdgeKey, Side};
use std::collections::BTreeMap;

/// A store in a node-40 state, with the fixture's ids mapped to the allocated `#N`s.
struct N40 {
    s: S,
    ids: BTreeMap<String, Nid>,
    lease19: Option<u64>,
    /// The commit of the TX that created the `n40-nodes` rows, as its reply returned it.
    nodes: u64,
}

impl N40 {
    fn id(&self, fixture: &str) -> Nid {
        *self
            .ids
            .get(fixture)
            .unwrap_or_else(|| panic!("no fixture node {fixture}"))
    }

    /// The pin an `n40-edges` row's `props` token names: `-` is none, and `pinned_commit=created(#N)` is the commit
    /// that created #N ([API §15.4] `created`), written as the revision `s<seq>`. Every fixture node is created by the
    /// nodes TX, an earlier commit than the edges TX: a pin never names the commit that writes it ([F08 §10.2]).
    fn pin(&self, row: &crate::rules::Row) -> Option<String> {
        let props = row.tok("props");
        if props == "-" {
            return None;
        }
        let node = props
            .strip_prefix("pinned_commit=created(")
            .and_then(|x| x.strip_suffix(')'))
            .unwrap_or_else(|| panic!("{}: unknown props {props}", row.id));
        let tip = self.s.st.dag.live("main").and_then(|z| z.tip);
        let created = self.s.st.dag.local_seqs(tip, self.id(node)).1;
        assert_eq!(
            created, self.nodes,
            "{}: {node} is created by the nodes TX",
            row.id
        );
        Some(format!("s{created}"))
    }
}

/// `c0`, optionally with `edges.blocks.on-src-deleted = drop-notify` on `main` (a `policy` item written by `Schema`,
/// [F08 §8.5.6]; the lanes forked later carry it). The nodes are created in one TX and the edges written in the next,
/// each `n40-edges` row's `props` token read as its pin ([`N40::pin`]; NG-005).
fn c0(drop_notify: bool) -> N40 {
    let mut s = S::base();
    if drop_notify {
        s.ok(
            Cmd::Schema {
                items: vec![crate::schema::Item::Policy(crate::schema::PolicyItem {
                    name: "edges.blocks.on-src-deleted".into(),
                    value: Some("drop-notify".into()),
                })],
                message: String::new(),
            },
            orch(),
        );
    }
    let r = rules();
    let mut stmts = Vec::new();
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    for (i, row) in r.table("n40-nodes").rows.iter().enumerate() {
        let v = format!("v{i}");
        vars.insert(row.tok("node").to_string(), v.clone());
        let under =
            (row.tok("parent") != "-").then(|| Target::Var(vars[row.tok("parent")].clone()));
        stmts.push(Stmt::Create {
            name: Some(v),
            kind: row.tok("kind").into(),
            fields: vec![("title".into(), t(&format!("node {}", row.tok("node"))))],
            body: None,
            under,
            position: None,
            edges_out: vec![],
            edges_in: vec![],
        });
    }
    let nodes = s
        .ok(tx(stmts), orch())
        .commit
        .expect("the nodes TX writes a commit");
    let ids: BTreeMap<String, Nid> = r
        .table("n40-nodes")
        .rows
        .iter()
        .enumerate()
        .map(|(i, row)| (row.tok("node").to_string(), Nid(i as u32 + 1)))
        .collect();
    let mut x = N40 {
        s,
        ids,
        lease19: None,
        nodes,
    };
    let mut stmts = Vec::new();
    for row in &r.table("n40-edges").rows {
        let (a, b) = (x.id(row.tok("src")), x.id(row.tok("dst")));
        match row.tok("kind") {
            "parent" => {}
            "mentions" => stmts.push(Stmt::Set {
                target: Target::Id(a),
                fields: vec![],
                incr: vec![],
                body: Some(Some(format!("see {b}"))),
                guard: None,
            }),
            k => stmts.push(Stmt::Link {
                src: Target::Id(a),
                kind: k.into(),
                dst: Target::Id(b),
                pinned: x.pin(row),
            }),
        }
    }
    x.s.ok(tx(stmts), orch());
    for lane in ["x", "y"] {
        x.s.ok(
            Cmd::BranchCreate {
                name: lane.into(),
                from: Some("main".into()),
                kind: None,
            },
            orch(),
        );
    }
    x
}

/// The state a case starts from (`n40-cases` `after`).
fn start(after: &str) -> Option<N40> {
    match after {
        "c0" => Some(c0(false)),
        "c0/drop-notify" => Some(c0(true)),
        "c0/lease-L-19" => {
            // [RULES/delete-policy-matrix] §11 "Cases": `lane/y` moved #41 under #9 and removed `#203 -blocks-> #40`
            // (#40 unmodified), then `dev#2` claimed #40 on `lane/y`, which gave the live lease `L-19`; at `c0` itself
            // #40 is a container with an open blocker, so no claim leases it (PD-005, PD-006, PD-017).
            let mut x = c0(false);
            let (n41, n9, n203, n40) = (x.id("#41"), x.id("#9"), x.id("#203"), x.id("#40"));
            x.s.ok(
                tx(vec![
                    Stmt::Move {
                        target: Target::Id(n41),
                        under: Some(Target::Id(n9)),
                        position: None,
                    },
                    Stmt::Unlink {
                        src: Target::Id(n203),
                        kind: "blocks".into(),
                        dst: Target::Id(n40),
                    },
                ]),
                orch_on("lane/y"),
            );
            let r = x.s.ok(
                Cmd::Claim {
                    ids: vec![Target::Id(n40)],
                    next: false,
                    scope: None,
                    role: None,
                    agent: Some("dev#2".into()),
                    ttl: None,
                    start: false,
                    run: None,
                    session: false,
                },
                orch_on("lane/y"),
            );
            let lease = r.yields[0].rows[0]
                .iter()
                .find(|(k, _)| k == "lease")
                .map(|(_, v)| v.clone())
                .expect("the claim's lease");
            x.lease19 = crate::tx::parse_lease(&lease);
            Some(x)
        }
        case => {
            let r = rules();
            let row = r
                .table("n40-cases")
                .rows
                .iter()
                .find(|c| c.tok("case") == case)?;
            let mut x = start(row.tok("after"))?;
            run_action(&mut x, row.tok("ref"), row.tok("action"))?;
            Some(x)
        }
    }
}

/// Runs one `n40-cases` action; `None` when it needs a later work package (merge, revert, import).
fn run_action(x: &mut N40, r: &str, action: &str) -> Option<Reply> {
    let parts: Vec<&str> = action.split(':').collect();
    let ctx = orch_on(r);
    Some(match parts[0] {
        "none" => Reply::refused(crate::err::Refusal::usage("none")),
        "rm" => {
            let target = Target::Id(x.id(&format!("#{}", parts[1])));
            let mut policy = None;
            let mut replaced_by = None;
            let mut release = false;
            for p in &parts[2..] {
                match *p {
                    "reparent" => policy = Some("reparent".to_string()),
                    "cascade" => policy = Some("cascade".to_string()),
                    "release" => release = true,
                    o => {
                        replaced_by = o
                            .strip_prefix("replaced-by=")
                            .map(|y| Target::Id(x.id(&format!("#{y}"))))
                    }
                }
            }
            x.s.run(
                tx(vec![Stmt::Delete {
                    target,
                    policy,
                    replaced_by,
                    release,
                    reason: Some("obsolete".into()),
                }]),
                ctx,
            )
        }
        "resolve" => {
            // resolve:edge:#A:kind:#B:drop | repoint=<id>
            let key = format!("edge:{}:{}:{}", x.id(parts[2]), parts[3], x.id(parts[4]));
            let take = match parts[5] {
                "drop" => crate::tx::Take::Drop,
                p => crate::tx::Take::Repoint(Target::Id(
                    x.id(&format!("#{}", p.strip_prefix("repoint=")?)),
                )),
            };
            x.s.run(tx(vec![Stmt::Resolve { key, take }]), ctx)
        }
        "set" => {
            let (f, v) = parts[2].split_once('=')?;
            let n = x.id(&format!("#{}", parts[1]));
            x.s.run(tx(vec![set(n.0, &[(f, P::Int(v.parse().ok()?))])]), ctx)
        }
        "add" => {
            let (k, d) = parts[2].split_once('=')?;
            let d = x.id(&format!("#{d}"));
            let reply = x.s.run(
                tx(vec![Stmt::Create {
                    name: Some("n".into()),
                    kind: "task".into(),
                    fields: vec![("title".into(), t("new"))],
                    body: None,
                    under: None,
                    position: None,
                    edges_out: vec![(k.into(), Target::Id(d))],
                    edges_in: vec![],
                }]),
                ctx,
            );
            x.ids
                .insert(format!("#{}", parts[1]), Nid(x.s.st.next_id - 1));
            reply
        }
        "branch" => {
            let from = parts[2].strip_prefix("from=")?;
            x.s.run(
                Cmd::BranchCreate {
                    name: parts[1].into(),
                    from: Some(from.into()),
                    kind: None,
                },
                orch(),
            )
        }
        "branch-D" => x.s.run(
            Cmd::BranchDelete {
                name: parts[1].into(),
                force: true,
            },
            orch(),
        ),
        "merge" | "revert" | "import" => return None,
        other => panic!("unknown n40 action {other}"),
    })
}

/// The value of one `n40-properties` property for a subject on a ref.
fn property(x: &N40, reply: &Reply, r: &str, subject: &str, prop: &str) -> Option<String> {
    let st =
        x.s.st
            .dag
            .state_at(x.s.st.dag.live(r).and_then(|z| z.tip), &x.s.st.alloc);
    let ix = Index::new(&st);
    let yn = |b: bool| {
        if b {
            "yes".to_string()
        } else {
            "no".to_string()
        }
    };
    if subject == "rm" || subject == "merge" || subject == "import" {
        let e = reply.error.as_ref();
        return match prop {
            "refusal" => e.map(|e| e.code.clone()),
            "exit" => Some(reply.exit.to_string()),
            "refusal-names" => e
                .and_then(|e| match e.get("leases") {
                    Some(crate::err::Kv::List(v)) => v
                        .first()
                        .and_then(|l| l.member("id"))
                        .and_then(|i| i.as_str())
                        .map(str::to_string),
                    _ => None,
                })
                .map(|l| {
                    if crate::tx::parse_lease(&l) == x.lease19 {
                        "L-19".into()
                    } else {
                        l
                    }
                }),
            _ => None,
        };
    }
    if let Some(l) = subject.strip_prefix("lease:") {
        assert_eq!(l, "L-19");
        let lease = &x.s.st.leases[&x.lease19?];
        return Some(yn(crate::lease::is_live(lease, &x.s.st.env).is_live()));
    }
    if let Some(rest) = subject.strip_prefix("edge:") {
        let p: Vec<&str> = rest.split(':').collect();
        let (a, k, b) = (x.id(p[0]), p[1], x.id(p[2]));
        let e = st.nodes.get(&a).and_then(|n| {
            n.out.get(&EdgeKey {
                kind: k.into(),
                dst: b,
                disc: None,
            })
        });
        return match prop {
            "exists" => Some(yn(e.is_some())),
            "flagged" => Some(yn(e.is_some_and(|e| e.flagged))),
            _ => None,
        };
    }
    let n = x.id(subject);
    let node = st.nodes.get(&n);
    let mut o = Oracle::new(&x.s.st.dag, &x.s.st.alloc);
    let name_of = |m: Nid| {
        x.ids
            .iter()
            .find(|(_, v)| **v == m)
            .map_or(m.to_string(), |(k, _)| k.clone())
    };
    Some(match prop {
        "exists" => yn(st.live(n).is_some()),
        "deleted" => yn(node.is_some_and(|z| !z.live())),
        "conflict" => node?.conflicts.get(&Aspect::Existence)?.class.clone(),
        "parent" => node.and_then(|z| z.parent).map_or("-".into(), name_of),
        "status" => node?.status.clone(),
        "open_blockers" => derived::open_blockers(&ix, n).to_string(),
        "unblocked" => yn(derived::unblocked(&ix, n)),
        "has_dangling" => yn(derived::has_dangling(&ix, n)),
        "is_blocker" => yn(derived::is_blocker(&ix, n)),
        "suspect" => yn(derived::suspect(&ix, n)),
        "replaced_by" => node?.tomb.as_ref()?.replaced_by.map_or("-".into(), name_of),
        "hold" => coord::hold(&st, n).to_string(),
        "deleted_elsewhere" => yn(o.deleted_elsewhere(r, n)),
        "excluded" => yn(o.i26p_excluded(r, n)),
        "blocking-listed" => {
            yn(derived::is_blocker(&ix, n) && node?.kind == "task" && !o.i26p_excluded(r, n))
        }
        _ => return None,
    })
}

/// C7b's ordinary merge lands only its step-0 sync, then refuses to merge into main.
fn run_c7b(x: &mut N40) -> Reply {
    let n40 = x.id("#40");
    let store = &x.s.st;
    let dag = &store.dag;
    let main = dag.live("main").expect("C7a main is live");
    let lane_x = dag.live("lane/x").expect("C5 lane/x is live");
    let lane_y = dag.live("lane/y").expect("C7a lane/y is live");
    let (main_id, lane_x_id, lane_y_id) = (main.id, lane_x.id, lane_y.id);
    let pre_main = main.tip.expect("C7a main tip");
    let pre_lane_x = lane_x.tip.expect("C5 lane/x tip");
    let pre_lane_y = lane_y.tip.expect("C7a lane/y tip");
    let pre_seq = store.commit_seq;
    let pre_refs = dag.refs.len();
    let stage = "merge/lane/x/from/main";

    assert_eq!(lane_x.kind, crate::dag::RefKind::Work);
    assert_eq!(lane_y.fork, Some(pre_lane_y), "C7a lane/y is at its fork");
    assert_eq!(lane_x.fork, Some(pre_lane_y), "C5 shares the fixture fork");
    assert!(dag.ancestors(Some(pre_main)).contains(&pre_lane_y));
    assert!(dag.ancestors(Some(pre_lane_x)).contains(&pre_lane_y));
    assert!(!dag.ancestors(Some(pre_main)).contains(&pre_lane_x));
    assert!(!dag.ancestors(Some(pre_lane_x)).contains(&pre_main));
    assert!(!dag.refs.values().any(|r| r.name == stage));
    assert!(!store.conf.flag("merge.strict"));

    let source = dag.state_at(Some(pre_lane_x), &store.alloc);
    let destination = dag.state_at(Some(pre_main), &store.alloc);
    let fork = dag.state_at(Some(pre_lane_y), &store.alloc);
    let tomb = source.nodes[&n40]
        .tomb
        .as_ref()
        .expect("C5 lane/x #40 tombstone");
    assert_eq!(tomb.replaced_by, Some(x.id("#52")));
    assert!(source.schema_conflicts.is_empty());
    assert!(source.nodes.values().all(|node| node.conflicts.is_empty()));
    for state in [&source, &destination, &fork] {
        assert_eq!(state.schema.policy("merge.policy.task"), None);
    }
    for (state, priority) in [(&destination, "P0"), (&fork, "P2")] {
        let node = state
            .live(n40)
            .expect("C7a main and lane/y retain live #40");
        assert_eq!(
            node.field(&state.schema, "priority"),
            Some(crate::value::Value::Enum(priority.into()))
        );
    }

    let reply = x.s.run(
        Cmd::Merge {
            src: "lane/x".into(),
            into: Some("main".into()),
            policy: None,
            strict: None,
            base: None,
            message: String::new(),
        },
        orch_on("main"),
    );
    let witness = "C7B-REFUSAL-LANDED-SYNC";
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Refused, 6),
        "{witness}: {reply:?}"
    );
    assert!(
        matches!(reply.data, crate::api::Data::None),
        "{witness}: {reply:?}"
    );
    let error = reply
        .error
        .as_ref()
        .unwrap_or_else(|| panic!("{witness}: {reply:?}"));
    let key = format!("{n40}.existence");
    assert_eq!(error.code, "conflicted_src", "{witness}: {error:?}");
    assert_eq!(
        error.get("keys"),
        Some(&Kv::List(vec![Kv::from(&key)])),
        "{witness}: {error:?}"
    );
    let sync = error
        .get("sync")
        .unwrap_or_else(|| panic!("{witness}: {error:?}"));
    let Some(Kv::Commit(synced)) = sync.member("commit") else {
        panic!("{witness}: {error:?}");
    };
    let synced = *synced;
    assert_eq!(
        sync.member("outcome"),
        Some(&Kv::from("landed")),
        "{witness}: {sync:?}"
    );
    assert_eq!(
        sync.member("conflicts"),
        Some(&Kv::List(vec![Kv::Obj(vec![
            ("key".into(), Kv::from(key)),
            ("class".into(), Kv::from("DeleteVsModify")),
        ])])),
        "{witness}: {sync:?}"
    );
    assert_eq!(
        sync.member("violations"),
        Some(&Kv::List(vec![])),
        "{witness}: {sync:?}"
    );

    let store = &x.s.st;
    let dag = &store.dag;
    assert_eq!((synced, store.commit_seq), (pre_seq + 1, pre_seq + 1));
    let commit = &dag.commits[&synced];
    assert_eq!((commit.kind, commit.ref_id), ("sync", lane_x_id));
    assert_eq!(commit.parents, [pre_lane_x, pre_main]);
    assert_eq!(commit.sync_base, Some(pre_main));
    assert_eq!(dag.refs.len(), pre_refs, "C7b creates no staging ref");
    for (r, id, tip) in [
        ("main", main_id, pre_main),
        ("lane/x", lane_x_id, synced),
        ("lane/y", lane_y_id, pre_lane_y),
    ] {
        let branch = dag.live(r).unwrap_or_else(|| panic!("C7b {r} is live"));
        assert_eq!((branch.id, branch.tip), (id, Some(tip)), "C7b {r}");
        let state = dag.state_at(branch.tip, &store.alloc);
        if r == "lane/x" {
            let node = &state.nodes[&n40];
            assert!(node.tomb.is_some(), "C7b lane/x #40 remains deleted");
            let conflict = node
                .conflicts
                .get(&Aspect::Existence)
                .expect("C7b #40 existence conflict");
            assert_eq!(
                (conflict.class.as_str(), conflict.prov),
                ("DeleteVsModify", Some(Side::Ours))
            );
        } else {
            assert!(state.live(n40).is_some(), "C7b {r} retains live #40");
        }
    }
    reply
}

/// C11 reverts the commit returned by the one C2 deletion on this store.
fn run_c11(x: &mut N40, c2_case: &crate::rules::Row) -> Reply {
    assert_eq!(
        (
            c2_case.tok("case"),
            c2_case.tok("ref"),
            c2_case.tok("after"),
            c2_case.tok("action")
        ),
        ("C2", "main", "c0", "rm:40:replaced-by=52:reparent")
    );
    let n40 = x.id("#40");
    let dag = &x.s.st.dag;
    let main = dag.live("main").expect("C11 c0 main is live");
    let main_id = main.id;
    let c0_tip = main.tip.expect("C11 c0 main tip");
    let c0 = dag.state_at(Some(c0_tip), &x.s.st.alloc);
    let pre_delete_seq = x.s.st.commit_seq;
    let uid = c0.live(n40).expect("C11 c0 has live #40").uid;
    let lane_tips = ["lane/x", "lane/y"].map(|r| {
        dag.live(r)
            .and_then(|branch| branch.tip)
            .unwrap_or_else(|| panic!("C11 c0 {r} has no tip"))
    });

    let deleted =
        run_action(x, c2_case.tok("ref"), c2_case.tok("action")).expect("C11 runs C2 once");
    assert_eq!(
        (deleted.outcome, deleted.exit),
        (Outcome::Ok, 0),
        "C11 C2: {deleted:?}"
    );
    let c2 = deleted.commit.expect("C11 C2 delete reply commit");
    let store = &x.s.st;
    let dag = &store.dag;
    let main = dag.live("main").expect("C11 C2 main is live");
    assert_eq!((main.id, main.tip), (main_id, Some(c2)));
    assert_eq!(
        (c2, store.commit_seq),
        (pre_delete_seq + 1, pre_delete_seq + 1)
    );
    let commit = &dag.commits[&c2];
    assert_eq!((commit.kind, commit.ref_id), ("ordinary", main_id));
    assert_eq!(commit.parents, [c0_tip], "C11 C2 parent");
    for (subject, prop, want) in [
        ("#40", "deleted", "yes"),
        ("#40", "replaced_by", "#52"),
        ("edge:#40:blocks:#12", "exists", "no"),
        ("edge:#52:blocks:#12", "exists", "yes"),
        ("edge:#203:blocks:#40", "exists", "no"),
        ("edge:#203:blocks:#52", "exists", "yes"),
        ("#41", "parent", "#9"),
        ("#17", "suspect", "yes"),
        ("#40", "hold", "deleted"),
    ] {
        assert_eq!(
            property(x, &deleted, "main", subject, prop).as_deref(),
            Some(want),
            "C11 C2 {subject} {prop}"
        );
    }
    let origins: Vec<_> = store
        .markers
        .hot
        .values()
        .filter(|m| m.kind == MKind::Deleted && m.active())
        .map(|m| m.key)
        .collect();
    assert_eq!(origins, [(n40, main_id, c2)], "C11 C2 deleted-hold origin");
    let pre_seq = store.commit_seq;
    let pin = dag.commits[&x.nodes].id;

    let reply = x.s.run(
        Cmd::Revert {
            commit: format!("s{c2}"),
            onto: Some("main".into()),
            mainline: None,
            message: String::new(),
        },
        orch_on("main"),
    );
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Ok, 0),
        "C11 revert: {reply:?}"
    );
    assert_eq!(reply.rev, Some(c2));
    let crate::api::Data::Merge(merge) = &reply.data else {
        panic!("C11 expected a typed revert reply, got {:?}", reply.data);
    };
    assert_eq!(
        (merge.into.as_str(), merge.outcome, merge.origin),
        ("main", "landed", Some(c2))
    );
    assert!(
        merge.sync.is_none() && merge.staging_ref.is_none(),
        "C11 revert: {merge:?}"
    );
    assert!(
        merge.conflicts.is_empty() && merge.violations.is_empty(),
        "C11 revert: {merge:?}"
    );

    let store = &x.s.st;
    let dag = &store.dag;
    let reverted = reply.commit.expect("C11 revert reply commit");
    assert_eq!(
        (reverted, store.commit_seq, reply.rev_new),
        (pre_seq + 1, pre_seq + 1, Some(reverted))
    );
    let main = dag.live("main").expect("C11 reverted main is live");
    assert_eq!((main.id, main.tip), (main_id, Some(reverted)));
    let commit = &dag.commits[&reverted];
    assert_eq!(
        (commit.kind, commit.ref_id, commit.origin),
        ("revert", main_id, Some(c2))
    );
    assert_eq!(commit.parents, [c2]);
    for (r, tip) in ["lane/x", "lane/y"].into_iter().zip(lane_tips) {
        assert_eq!(
            dag.live(r).and_then(|branch| branch.tip),
            Some(tip),
            "C11 {r}"
        );
    }

    let state = dag.state_at(main.tip, &store.alloc);
    let live = state.live(n40).expect("C11 restores live #40");
    assert_eq!(live.uid, uid);
    let edge = EdgeKey {
        kind: "derived_from".into(),
        dst: n40,
        disc: None,
    };
    let pinned = state
        .live(x.id("#17"))
        .and_then(|node| node.out.get(&edge))
        .and_then(|props| props.pinned);
    assert_eq!(
        pinned,
        Some(pin),
        "C11 retains #17's pinned derived_from edge"
    );
    let markers: Vec<_> = merge
        .markers
        .iter()
        .map(|m| (m.kind, m.id, m.ref_.as_str(), m.commit))
        .collect();
    assert_eq!(
        markers,
        [(MKind::Cleared, n40, "main", c2)],
        "C11 clears the C2 deleted-hold origin"
    );
    reply
}

const C8B_STAGE: &str = "merge/lane/x/from/main";
const EDGE_FALLBACK: &str = "apply the edge kind's delete policy, or --replaced-by";

fn structural_key(kind: &str, dst: Nid) -> EdgeKey {
    EdgeKey {
        kind: kind.into(),
        dst,
        disc: None,
    }
}

/// Observe the ordinary step-0 sync before testing any recommendation text.
fn run_c8b(x: &mut N40, aspect: Aspect, replacement: Option<Nid>) -> Reply {
    let source = x.id("#205");
    let deleted = x.id("#40");
    let store = &x.s.st;
    let refs = ["main", "lane/x", "lane/y"].map(|name| {
        let branch = store.dag.live(name).expect("live C8a input ref");
        let tip = branch.tip.expect("C8a input ref has a tip");
        (
            name,
            branch.id,
            tip,
            store.dag.state_at(Some(tip), &store.alloc),
        )
    });
    let [
        (_, _, pre_main, main),
        (_, _, pre_lane, lane),
        (_, _, pre_fork, fork),
    ] = &refs;
    assert_ne!(pre_main, pre_lane);
    assert!(store.dag.ancestors(Some(*pre_main)).contains(pre_fork));
    assert!(store.dag.ancestors(Some(*pre_lane)).contains(pre_fork));
    assert!(!store.dag.ancestors(Some(*pre_main)).contains(pre_lane));
    assert!(!store.dag.ancestors(Some(*pre_lane)).contains(pre_main));
    assert!(
        !store
            .dag
            .refs
            .values()
            .any(|branch| branch.name == C8B_STAGE)
    );
    assert_eq!(
        lane.nodes[&deleted]
            .tomb
            .as_ref()
            .expect("C5 tombstone")
            .replaced_by,
        replacement
    );
    assert!(main.live(deleted).is_some());
    assert!(fork.live(deleted).is_some());
    assert!(!lane.nodes.contains_key(&source));
    assert!(!fork.nodes.contains_key(&source));
    if let Some(target) = replacement {
        assert!(lane.live(target).is_some());
        assert!(main.live(target).is_some());
    }
    let assert_dangling_aspect = |state: &crate::state::State| {
        let node = state.live(source).expect("fresh source is live");
        match &aspect {
            Aspect::Edge(edge) => assert_eq!(
                node.out.get(edge),
                Some(&crate::state::EdgeProps::default())
            ),
            Aspect::Hierarchy => assert_eq!(node.parent, Some(deleted)),
            _ => panic!("unexpected dangling aspect {aspect:?}"),
        }
    };
    assert_dangling_aspect(main);
    for (_, _, _, arm) in &refs {
        assert!(derived::i5p_cycle_witness(arm).is_none());
    }
    let pre_seq = store.commit_seq;
    let pre_refs = store.dag.refs.len();
    let pre_commits = store.dag.commits.len();

    let reply = x.s.run(
        Cmd::Merge {
            src: "lane/x".into(),
            into: Some("main".into()),
            policy: None,
            strict: None,
            base: None,
            message: String::new(),
        },
        orch_on("main"),
    );
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Staged, 6),
        "{reply:?}"
    );
    let crate::api::Data::Merge(data) = &reply.data else {
        panic!("C8b requires typed merge data: {reply:?}");
    };
    assert_eq!(
        (data.outcome, data.staging_ref.as_deref()),
        ("staged", Some(C8B_STAGE))
    );
    assert!(data.conflicts.is_empty());
    assert!(data.violations.is_empty());
    assert!(data.markers.is_empty());
    assert!(data.lca.is_empty());
    assert!(!data.virtual_base);

    let sync = data.sync.as_ref().expect("C8b staged step-0 sync");
    assert_eq!(sync.outcome, "staged");
    assert!(sync.conflicts.is_empty());
    let seq = pre_seq + 1;
    assert_eq!(
        (reply.commit, sync.commit, x.s.st.commit_seq),
        (Some(seq), Some(seq), seq)
    );

    let store = &x.s.st;
    let dag = &store.dag;
    assert_eq!(dag.commits.len(), pre_commits + 1);
    assert_eq!(dag.refs.len(), pre_refs + 1);
    let g = dag.live(C8B_STAGE).expect("C8b staging ref");
    assert_eq!((g.kind, g.tip), (crate::dag::RefKind::Merge, Some(seq)));
    let on_g = dag.state_at(g.tip, &store.alloc);
    assert_eq!(on_g.nodes[&deleted].tomb, lane.nodes[&deleted].tomb);
    assert_dangling_aspect(&on_g);
    assert!(derived::i5p_cycle_witness(&on_g).is_none());
    for (name, id, tip, before) in &refs {
        let branch = dag.live(name).expect("C8a input ref remains live");
        assert_eq!((branch.id, branch.tip), (*id, Some(*tip)), "{name}");
        assert_eq!(&dag.state_at(branch.tip, &store.alloc), before, "{name}");
    }

    let commit = &dag.commits[&seq];
    assert_eq!((commit.kind, commit.ref_id), ("sync", g.id));
    assert_eq!(commit.parents, [*pre_lane, *pre_main]);
    assert_eq!(commit.sync_base, Some(*pre_main));
    let (key, description) = match &aspect {
        Aspect::Edge(edge) => (
            format!("edge:{source}:{}:{deleted}", edge.kind),
            format!(
                "the {} edge {source} -> {deleted} has a deleted endpoint",
                edge.kind
            ),
        ),
        Aspect::Hierarchy => (
            format!("{source}.parent"),
            format!("the parent {deleted} of {source} is deleted"),
        ),
        _ => unreachable!("checked above"),
    };
    let [violation] = sync.violations.as_slice() else {
        panic!("C8b requires just one violation: {sync:?}");
    };
    assert_eq!(
        (
            violation.key.as_str(),
            violation.class.as_str(),
            violation.code
        ),
        (key.as_str(), "DanglingEdge", 66)
    );
    assert_eq!(violation.description, description);
    let [stored] = commit.violations.as_slice() else {
        panic!("C8b requires just one persisted violation: {commit:?}");
    };
    assert_eq!(stored.key, Some(crate::state::Key::Node(source, aspect)));
    assert_eq!((stored.class, stored.code), ("DanglingEdge", 66));
    assert_eq!(stored.description, description);
    assert_eq!(stored.suggested, violation.suggested);

    let error = reply.error.as_ref().expect("C8b structured staged error");
    assert_eq!(error.code, "staged");
    assert_eq!(error.get("staging_ref"), Some(&Kv::from(C8B_STAGE)));
    assert_eq!(
        error.get("violations"),
        Some(&Kv::List(vec![Kv::Obj(vec![
            ("key".into(), Kv::from(key)),
            ("class".into(), Kv::from("DanglingEdge")),
            ("code".into(), Kv::Int(66)),
            ("description".into(), Kv::from(description)),
            ("suggested".into(), Kv::from(&violation.suggested)),
        ])]))
    );
    reply
}

fn assert_c8b_remedy(x: &N40, reply: &Reply, expected: &str, witness: &str) {
    let crate::api::Data::Merge(data) = &reply.data else {
        panic!("C8b requires typed merge data");
    };
    let commit = &x.s.st.dag.commits[&reply.commit.expect("staged commit")];
    let actual = &data.sync.as_ref().expect("staged sync").violations[0].suggested;
    if expected.starts_with("moirai resolve ") {
        eprintln!(
            "{witness} id={} digest={}",
            crate::value::hex(&commit.id),
            crate::value::hex(&commit.digest)
        );
    }
    assert_eq!(actual, expected, "{witness}");
}

fn c8b_remedy(x: &N40, target: Nid) -> String {
    format!(
        "moirai resolve 'edge:{}:blocks:{}' --take repoint:{}",
        x.id("#205"),
        x.id("#40"),
        target.0
    )
}

fn add_c8b_source(
    x: &mut N40,
    kind: &str,
    under: Option<Nid>,
    out: Vec<(&str, Nid)>,
    incoming: Vec<(&str, Nid)>,
) {
    x.s.ok(
        tx(vec![Stmt::Create {
            name: None,
            kind: kind.into(),
            fields: if kind == "verdict" {
                vec![
                    ("title".into(), t("new")),
                    ("outcome".into(), t("fail_fixable")),
                ]
            } else {
                vec![("title".into(), t("new"))]
            },
            body: None,
            under: under.map(Target::Id),
            position: None,
            edges_out: out
                .into_iter()
                .map(|(k, n)| (k.into(), Target::Id(n)))
                .collect(),
            edges_in: incoming
                .into_iter()
                .map(|(k, n)| (k.into(), Target::Id(n)))
                .collect(),
        }]),
        orch_on("main"),
    );
    x.ids.insert("#205".into(), Nid(x.s.st.next_id - 1));
}

#[test]
fn c8b_repoint_uses_recorded_replacement() {
    let mut x = c0(false);
    let target = x.id("#9");
    x.s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(x.id("#40")),
            policy: Some("reparent".into()),
            replaced_by: Some(Target::Id(target)),
            release: false,
            reason: Some("obsolete".into()),
        }]),
        orch_on("lane/x"),
    );
    let authored = run_action(&mut x, "main", "add:205:blocks=40").expect("C8a create");
    assert_eq!(authored.outcome, Outcome::Ok);
    let edge = structural_key("blocks", x.id("#40"));
    let reply = run_c8b(&mut x, Aspect::Edge(edge), Some(target));
    let dag = &x.s.st.dag;
    let staged = dag.state_at(reply.commit, &x.s.st.alloc);
    assert_eq!(staged.nodes[&x.id("#41")].parent, Some(target));
    assert_c8b_remedy(
        &x,
        &reply,
        &c8b_remedy(&x, target),
        "C8B-ALTERNATE-REPOINT-REMEDY",
    );
}

#[test]
fn c8b_repoint_keeps_generic_fallback() {
    // No target was recorded on the deleted node.
    let mut x = c0(false);
    let authored =
        run_action(&mut x, "lane/x", "rm:40:reparent").expect("C5 without a replacement");
    assert_eq!(authored.outcome, Outcome::Ok);
    let authored = run_action(&mut x, "main", "add:205:blocks=40").expect("C8a create");
    assert_eq!(authored.outcome, Outcome::Ok);
    let edge = structural_key("blocks", x.id("#40"));
    let reply = run_c8b(&mut x, Aspect::Edge(edge), None);
    assert_c8b_remedy(&x, &reply, EDGE_FALLBACK, "C8B-NO-REPLACEMENT");

    // Repoint would hit an already present edge.
    let mut x = start("C5").expect("C5");
    let (deleted, replacement) = (x.id("#40"), x.id("#52"));
    add_c8b_source(
        &mut x,
        "task",
        None,
        vec![("blocks", deleted), ("blocks", replacement)],
        vec![],
    );
    let reply = run_c8b(
        &mut x,
        Aspect::Edge(structural_key("blocks", deleted)),
        Some(replacement),
    );
    let staged = x.s.st.dag.state_at(reply.commit, &x.s.st.alloc);
    assert!(
        staged.nodes[&x.id("#205")]
            .out
            .contains_key(&structural_key("blocks", replacement))
    );
    assert_c8b_remedy(&x, &reply, EDGE_FALLBACK, "C8B-OCCUPIED-REPLACEMENT");

    // The existing edge and hierarchy remedies survive the same topology.
    let mut x = start("C5").expect("C5");
    let (deleted, replacement) = (x.id("#40"), x.id("#52"));
    add_c8b_source(&mut x, "verdict", None, vec![("gates", deleted)], vec![]);
    let reply = run_c8b(
        &mut x,
        Aspect::Edge(structural_key("gates", deleted)),
        Some(replacement),
    );
    assert_c8b_remedy(&x, &reply, EDGE_FALLBACK, "C8B-GATES-FALLBACK");

    let mut x = start("C5").expect("C5");
    let (deleted, replacement) = (x.id("#40"), x.id("#52"));
    add_c8b_source(&mut x, "task", Some(deleted), vec![], vec![]);
    let reply = run_c8b(&mut x, Aspect::Hierarchy, Some(replacement));
    assert_c8b_remedy(
        &x,
        &reply,
        "move the node, or resolve its parent key",
        "C8B-HIERARCHY-FALLBACK",
    );
}

#[test]
fn c8b_repoint_rejects_direct_cycle() {
    let mut x = start("C5").expect("C5");
    let (deleted, replacement) = (x.id("#40"), x.id("#52"));
    add_c8b_source(
        &mut x,
        "task",
        None,
        vec![("blocks", deleted)],
        vec![("blocks", replacement)],
    );
    let reply = run_c8b(
        &mut x,
        Aspect::Edge(structural_key("blocks", deleted)),
        Some(replacement),
    );
    let source = x.id("#205");
    let staged = x.s.st.dag.state_at(reply.commit, &x.s.st.alloc);
    assert!(
        staged.nodes[&replacement]
            .out
            .contains_key(&structural_key("blocks", source))
    );
    assert!(
        !staged.nodes[&source]
            .out
            .contains_key(&structural_key("blocks", replacement))
    );
    assert_c8b_remedy(&x, &reply, EDGE_FALLBACK, "C8B-DIRECT-CYCLE");
}

#[test]
fn c8b_repoint_rejects_implied_only_cycle() {
    let mut x = start("C5").expect("C5");
    let (deleted, replacement) = (x.id("#40"), x.id("#52"));
    let authored = x.s.ok(
        tx(vec![child("d", "descendant", Target::Id(replacement))]),
        orch_on("main"),
    );
    let descendant = authored.statements[0].targets[0];
    add_c8b_source(
        &mut x,
        "task",
        None,
        vec![("blocks", deleted)],
        vec![("blocks", descendant)],
    );
    let reply = run_c8b(
        &mut x,
        Aspect::Edge(structural_key("blocks", deleted)),
        Some(replacement),
    );
    let source = x.id("#205");
    let staged = x.s.st.dag.state_at(reply.commit, &x.s.st.alloc);
    let ix = Index::new(&staged);
    assert_eq!(staged.nodes[&descendant].parent, Some(replacement));
    assert!(!ix.in_subtree(source, replacement));
    assert!(
        !staged.nodes[&source]
            .out
            .contains_key(&structural_key("blocks", replacement))
    );

    // Walk forward in the actual combined graph, independently of the producer's reverse traversal.
    let mut outgoing = BTreeMap::<Nid, Vec<Nid>>::new();
    for (from, to, _) in derived::precedence_edges(&ix) {
        outgoing.entry(from).or_default().push(to);
    }
    let reaches_source = |start| {
        let mut pending = vec![start];
        let mut visited = std::collections::BTreeSet::new();
        while let Some(node) = pending.pop() {
            if node == source {
                return true;
            }
            if visited.insert(node) {
                pending.extend(outgoing.get(&node).into_iter().flatten().copied());
            }
        }
        false
    };
    assert!(
        !reaches_source(replacement),
        "the explicit repoint is acyclic"
    );
    assert!(
        reaches_source(descendant),
        "the new implied arc closes a cycle"
    );
    assert_c8b_remedy(&x, &reply, EDGE_FALLBACK, "C8B-IMPLIED-ONLY-CYCLE");
}

/// A separate stage proves the suggested target is accepted by the ordinary typed repair.
fn check_c8b_typed_repoint() {
    let mut x = start("C8a").expect("C8a");
    let (source, deleted, replacement) = (x.id("#205"), x.id("#40"), x.id("#52"));
    let old = structural_key("blocks", deleted);
    let reply = run_c8b(&mut x, Aspect::Edge(old.clone()), Some(replacement));
    let before = x.s.st.dag.state_at(reply.commit, &x.s.st.alloc);
    let original_tips =
        ["main", "lane/x", "lane/y"].map(|r| x.s.st.dag.live(r).expect("live C8a ref").tip);
    let repaired = x.s.ok(
        tx(vec![Stmt::Resolve {
            key: format!("edge:{source}:blocks:{deleted}"),
            take: crate::tx::Take::Repoint(Target::Id(replacement)),
        }]),
        Ctx {
            no_dedupe: true,
            ..orch_on(C8B_STAGE)
        },
    );
    let store = &x.s.st;
    let g = store.dag.live(C8B_STAGE).expect("repair stays on stage");
    assert_ne!(g.tip, reply.commit);
    assert_eq!(g.tip, repaired.commit);
    let after = store.dag.state_at(g.tip, &store.alloc);
    let new = structural_key("blocks", replacement);
    assert!(before.nodes[&source].out.contains_key(&old));
    assert!(!before.nodes[&source].out.contains_key(&new));
    assert!(!after.nodes[&source].out.contains_key(&old));
    assert_eq!(
        after.nodes[&source].out.get(&new),
        Some(&crate::state::EdgeProps::default())
    );
    for (r, tip) in ["main", "lane/x", "lane/y"].into_iter().zip(original_tips) {
        assert_eq!(store.dag.live(r).expect("live C8a ref").tip, tip, "{r}");
    }
}

/// Populate the simulated foreign history independently of the model commit DAG.
fn c12_foreign_input(x: &mut N40) -> crate::history::ForeignNodeRemoval {
    use crate::links::EnvGitCommit;
    use crate::value::{Algo, Oid};

    let main = x.s.st.dag.live("main").expect("C12 starts on main");
    let (main_id, parent_seq) = (main.id, main.tip.expect("c0 has a tip"));
    let parent = &x.s.st.dag.commits[&parent_seq];
    let (parent_id, parent_hlc) = (parent.id, parent.hlc);
    let st =
        x.s.st
            .dag
            .state_from_scratch(Some(parent_seq), &x.s.st.alloc);
    let node = &st.nodes[&x.id("#40")];
    assert!(node.tomb.is_none());
    let uid = node.uid;
    let uid_hex = uid.hex();
    let path = format!("nodes/{}/{}/{uid_hex}.moi", &uid_hex[..2], &uid_hex[2..4]);

    let parent_git = "11".repeat(20);
    let child_git = "22".repeat(20);
    let retained = ("meta.moi".to_string(), "33".repeat(20));
    let removed = (path.clone(), "44".repeat(20));
    let before = BTreeMap::from([retained.clone(), removed.clone()]);
    let after = BTreeMap::from([retained]);
    let git_ref = "refs/heads/main";
    let seconds = i64::try_from((parent_hlc >> 16) / 1000).expect("c0 time fits") + 10;
    assert_ne!(parent_git, crate::value::hex(&parent_id));
    let reply = x.s.run(
        Cmd::EnvGit {
            repo: "c12-image".into(),
            algo: Some(Algo::Sha1),
            commits: vec![
                EnvGitCommit {
                    id: format!("sha1:{parent_git}"),
                    parents: vec![],
                    committer_time: seconds - 1,
                    author_time: seconds - 1,
                    tree: before
                        .iter()
                        .map(|(p, b)| (p.clone(), format!("sha1:{b}")))
                        .collect(),
                },
                EnvGitCommit {
                    id: format!("sha1:{child_git}"),
                    parents: vec![format!("sha1:{parent_git}")],
                    committer_time: seconds,
                    author_time: seconds,
                    tree: after
                        .iter()
                        .map(|(p, b)| (p.clone(), format!("sha1:{b}")))
                        .collect(),
                },
            ],
            refs: vec![(git_ref.into(), Some(format!("sha1:{child_git}")))],
            heads: vec![],
        },
        Ctx::default(),
    );
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Ok, 0),
        "{:?}",
        reply.error
    );
    assert_eq!(reply.data, crate::api::Data::Git("c12-image".into(), 2));

    let repo = &x.s.st.files.git.repos["c12-image"];
    assert_eq!((repo.algo, repo.commits.len()), (Algo::Sha1, 2));
    assert_eq!(repo.refs[git_ref], child_git);
    let git_before = &repo.commits[&parent_git];
    let git_after = &repo.commits[&child_git];
    assert_eq!(git_before.id, parent_git);
    assert_eq!(git_after.id, child_git);
    assert!(git_before.parents.is_empty());
    assert_eq!(git_after.parents, [parent_git]);
    assert_eq!(git_before.tree, before);
    assert_eq!(git_after.tree, after);
    assert_eq!(git_after.committer_time, seconds);
    let mut remaining = git_before.tree.clone();
    assert_eq!(remaining.remove(&path), Some(removed.1));
    assert_eq!(remaining, git_after.tree);

    let dag = &x.s.st.dag;
    let held = &dag.commits[&parent_seq];
    assert_eq!((held.id, held.hlc), (parent_id, parent_hlc));
    assert_eq!(
        dag.live("main").map(|r| (r.id, r.tip)),
        Some((main_id, Some(parent_seq)))
    );
    assert!(dag.live("import/main").is_none());
    crate::history::ForeignNodeRemoval {
        destination: "main".into(),
        destination_id: main_id,
        parent: parent_id,
        removed: uid,
        oid: Oid {
            algo: Algo::Sha1,
            digest: vec![0x22; 20],
        },
        committer_secs: git_after.committer_time,
        author_email: C12_AUTHOR_EMAIL.to_vec(),
        message: b"body\r\n".to_vec(),
        schema_version: 1,
        actor: C12_ACTOR.into(),
    }
}

fn c12_stage_commit(store: &Store, old_seq: u64) -> u64 {
    let found = store.dag.live("import/main").map(|r| (r.kind, r.tip));
    assert_eq!(
        found,
        Some((crate::dag::RefKind::Import, Some(old_seq + 1))),
        "C12-IMPORT-STAGE-APPEND"
    );
    found.and_then(|(_, tip)| tip).expect("checked stage tip")
}

const C12_AUTHOR_EMAIL: &[u8] = b"c12@example.invalid";
const C12_ACTOR: &str = "c12-admission";
const C12_GIT_ACTOR: &str = "git:c12@example.invalid";

fn c12_main_input(
    store: &Store,
    target: Nid,
    oid: crate::value::Oid,
) -> crate::history::ForeignNodeRemoval {
    let dst = store.dag.live("main").expect("main");
    let parent = &store.dag.commits[&dst.tip.expect("a known first parent")];
    let st = store.dag.state_from_scratch(dst.tip, &store.alloc);
    crate::history::ForeignNodeRemoval {
        destination: dst.name.clone(),
        destination_id: dst.id,
        parent: parent.id,
        removed: st.live(target).expect("live removal target").uid,
        oid,
        committer_secs: i64::try_from((parent.hlc >> 16) / 1000).expect("parent time fits") + 10,
        author_email: C12_AUTHOR_EMAIL.to_vec(),
        message: b"body\r\n".to_vec(),
        schema_version: 1,
        actor: C12_ACTOR.into(),
    }
}

fn c12_state(s: &mut S, name: &str) -> Box<crate::api::Snapshot> {
    let reply = s.ok(
        Cmd::State {
            ref_: Some(name.into()),
            at: None,
            parts: None,
        },
        orch(),
    );
    let crate::api::Data::State(snapshot) = reply.data else {
        panic!("C12 expected a typed State reply");
    };
    assert_eq!(snapshot.ref_.as_deref(), Some(name));
    snapshot
}

#[derive(Debug, PartialEq)]
struct C12Observed {
    runtime: crate::api::RuntimeSnap,
    commits: BTreeMap<u64, crate::dag::Commit>,
    identities: Vec<Option<u64>>,
    feed: Vec<crate::feed::Change>,
    clock: crate::clock::Hlc,
    facts: Vec<(crate::markers::Fact, BTreeMap<u32, u64>)>,
    marker_groups: Vec<Vec<crate::markers::Entry>>,
    hot: BTreeMap<crate::markers::MKey, crate::markers::Marker>,
    old: BTreeMap<crate::markers::MKey, crate::markers::Marker>,
    rows: BTreeMap<u64, std::rc::Rc<BTreeMap<Nid, derived::Row>>>,
    cache: (usize, usize),
}

fn observe_c12(store: &Store, target: Nid) -> C12Observed {
    let dag = &store.dag;
    let runtime = store.runtime();
    C12Observed {
        runtime,
        commits: dag.commits.clone(),
        identities: dag.commits.values().map(|c| dag.seq_of(&c.id)).collect(),
        feed: store.feed.rows.clone(),
        clock: store.hlc,
        facts: dag
            .commits
            .keys()
            .map(|&seq| {
                (
                    store.markers.fact_at(dag, Some(seq), target),
                    store.markers.vector(Some(seq)),
                )
            })
            .collect(),
        marker_groups: dag
            .commits
            .keys()
            .map(|&seq| {
                store
                    .markers
                    .group(crate::markers::Group::Commit(seq))
                    .to_vec()
            })
            .collect(),
        hot: store.markers.hot.clone(),
        old: store.markers.old.clone(),
        rows: store.rows.clone(),
        cache: (dag.cached_states(), dag.cache_bytes()),
    }
}

fn c12_expect_no_effect(
    store: &mut Store,
    target: Nid,
    input: crate::history::ForeignNodeRemoval,
    expected: Result<crate::history::ForeignAdmission, crate::history::ForeignAdmissionError>,
    label: &str,
) {
    let before = observe_c12(store, target);
    let result = store.admit_foreign_node_removal(input);
    assert_eq!(result, expected, "{label}");
    assert_eq!(observe_c12(store, target), before, "{label} wrote state");
}

fn c12_stage_rows(
    x: &mut N40,
    input: crate::history::ForeignNodeRemoval,
) -> crate::history::ForeignAdmission {
    use crate::dag::{MoveReason, Provenance};
    use crate::history::ForeignOutcome;
    use crate::state::{Key, Tomb};

    let (n40, n12, n41, n203, n17, n77) = (
        x.id("#40"),
        x.id("#12"),
        x.id("#41"),
        x.id("#203"),
        x.id("#17"),
        x.id("#77"),
    );
    let main_before = c12_state(&mut x.s, "main");
    let fork = main_before.commit.expect("c0 fork");
    let store = &x.s.st;
    let old_seq = store.commit_seq;
    let old_refs = store.dag.refs.clone();
    let old_markers: Vec<_> = store.markers.rows().cloned().collect();
    let old_clock = store.hlc;
    let before = store.dag.state_from_scratch(Some(fork), &store.alloc);
    let result = x.s.st.admit_foreign_node_removal(input.clone());
    let seq = c12_stage_commit(&x.s.st, old_seq);
    let result = result.expect("C12 admitted the decoded input");
    assert_eq!(c12_state(&mut x.s, "main"), main_before);
    let stage_snapshot = c12_state(&mut x.s, "import/main");
    assert_eq!(stage_snapshot.commit, Some(seq));
    let store = &x.s.st;
    let dag = &store.dag;
    let stage = dag.live("import/main").expect("checked import ref");
    let commit = &dag.commits[&seq];
    assert_eq!((store.commit_seq, stage.fork), (old_seq + 1, Some(fork)));
    assert_eq!(
        (
            result.outcome,
            result.destination.as_str(),
            result.destination_id,
            result.landing.as_str(),
            result.landing_id,
            result.seq,
            result.id
        ),
        (
            ForeignOutcome::Staged,
            "main",
            input.destination_id,
            "import/main",
            stage.id,
            seq,
            commit.id
        )
    );
    assert_eq!(
        (commit.kind, commit.provenance, commit.ref_id),
        ("ordinary", Provenance::Foreign, stage.id)
    );
    assert_eq!(commit.parents, [fork]);
    assert_eq!(commit.foreign_oid.as_ref(), Some(&input.oid));
    assert_eq!(commit.actor, C12_GIT_ACTOR);
    assert_eq!(commit.actor_src, "none");
    assert_eq!(commit.stmt_origin, "import");
    assert!(commit.git.is_none() && commit.origin.is_none());
    assert!(commit.role.is_empty() && commit.session.is_empty());
    assert_eq!(stage.moves.len(), 2);
    let [create, landed] = stage.moves.as_slice() else {
        panic!("C12 expected one create and one implied move");
    };
    assert_eq!(
        (create.reason, create.old, create.new, create.actor.as_str()),
        (MoveReason::Create, None, Some(fork), C12_ACTOR)
    );
    assert_eq!(
        (
            landed.reason,
            landed.old,
            landed.new,
            landed.hlc,
            landed.actor.as_str()
        ),
        (
            MoveReason::Commit,
            Some(fork),
            Some(seq),
            commit.append_hlc,
            C12_GIT_ACTOR
        )
    );
    assert!(old_clock.seq < create.hlc && create.hlc < landed.hlc);
    assert_ne!(commit.hlc, landed.hlc);
    assert_eq!(
        (store.hlc.seq, store.hlc.commit),
        (landed.hlc, old_clock.commit.max(commit.hlc))
    );
    assert_eq!(dag.refs.len(), old_refs.len() + 1);
    assert!(old_refs.iter().all(|(id, r)| dag.refs.get(id) == Some(r)));
    assert_eq!(
        store.markers.rows().cloned().collect::<Vec<_>>(),
        old_markers
    );
    assert!(
        store
            .markers
            .group(crate::markers::Group::Commit(seq))
            .is_empty()
    );
    assert!(
        store
            .markers
            .group(crate::markers::Group::Move(create.hlc))
            .is_empty()
    );
    assert_eq!(store.markers.fact_at(dag, Some(seq), n40), ("deleted", seq));
    assert_eq!(
        store.markers.absorbed[&stage.id],
        store.markers.vector(Some(seq))
    );

    let after = dag.state_from_scratch(Some(seq), &store.alloc);
    assert_eq!(after, *dag.state_at(Some(seq), &store.alloc));
    let after_node = &after.nodes[&n40];
    assert_eq!(
        after_node.tomb,
        Some(Tomb {
            reason: Some("image:file-removed".into()),
            replaced_by: None
        })
    );
    let snap_node = &stage_snapshot
        .nodes
        .iter()
        .find(|row| row.id == n40)
        .expect("#40 snapshot")
        .node;
    assert_eq!(snap_node.tomb, after_node.tomb);
    assert_eq!(
        (&after_node.kind, after_node.uid),
        (&before.nodes[&n40].kind, input.removed)
    );
    assert_eq!(
        after_node.fields.get("title"),
        before.nodes[&n40].fields.get("title")
    );
    assert_eq!(
        (
            after_node.parent,
            after_node.order.as_ref(),
            after_node.body.as_ref()
        ),
        (None, None, None)
    );
    assert_eq!(before.nodes[&n40].parent, Some(x.id("#9")));
    assert_eq!(before.nodes[&n41].parent, Some(n40));
    let inbound = structural_key("blocks", n40);
    let historical = structural_key("derived_from", n40);
    let mention = structural_key("mentions", n40);
    assert!(before.nodes[&n203].out.contains_key(&inbound));
    assert_eq!(
        before.nodes[&n17].out[&historical].pinned,
        Some(dag.commits[&x.nodes].id)
    );
    assert!(before.nodes[&n77].out.contains_key(&mention));
    for n in [n41, n203, n17, n77] {
        assert_eq!(after.live(n), before.live(n));
    }
    let blocker = structural_key("blocks", n12);
    let mut props = before.nodes[&n40].out[&blocker].clone();
    assert!(!props.flagged);
    props.flagged = true;
    assert_eq!(after_node.out, BTreeMap::from([(blocker, props)]));

    let mut expected = [
        Key::Node(n41, Aspect::Hierarchy),
        Key::Node(n203, Aspect::Edge(inbound)),
    ];
    expected.sort_by_key(|key| match key {
        Key::Node(id, _) => before.nodes[id].uid,
        Key::Schema(_) => unreachable!("both expected keys belong to actual nodes"),
    });
    let violations: Vec<_> = result
        .violations
        .iter()
        .map(|v| (v.class, v.code, v.key.clone()))
        .collect();
    assert_eq!(
        violations,
        expected.map(|key| ("DanglingEdge", 66, Some(key)))
    );
    assert_eq!(result.violations, commit.violations);
    assert_eq!(dag.verify_ids(&store.alloc), Ok(()));
    assert_eq!(dag.seq_of(&commit.id), Some(seq));

    let affected = derived::affected_with_budget(&before, &after, store.cfg.suspect_budget);
    assert_eq!(
        (&commit.affected, commit.affected_complete),
        (&affected.0, affected.1)
    );
    let on = |name, since| {
        crate::feed::changes(
            &store.feed,
            name,
            since,
            None,
            None,
            false,
            &after,
            &store.leases,
        )
    };
    let rows = on("import/main", old_seq);
    let (row, keys) = rows.split_first().expect("explicit create and commit rows");
    assert_eq!(
        (
            row.seq,
            row.ref_.as_str(),
            row.op.as_str(),
            row.aspect.as_str(),
            row.name.as_str(),
            row.commit,
            row.node,
            row.actor.as_str(),
            row.group
        ),
        (
            old_seq,
            "import/main",
            "create",
            "ref",
            "import/main",
            Some(fork),
            None,
            C12_ACTOR,
            None
        )
    );
    assert!(row.affected.is_empty());
    assert!(
        keys.iter()
            .all(|r| (r.seq, r.commit, r.group, r.actor.as_str())
                == (seq, Some(seq), Some(seq), C12_GIT_ACTOR)
                && r.affected == affected.0)
    );
    assert!(
        keys.iter()
            .any(|r| r.node == Some(n40) && r.aspect == "existence" && r.op == "~")
    );
    assert!(
        keys.iter().any(|r| r.node == Some(n40)
            && r.aspect == "edge"
            && r.name == "BLOCKS"
            && r.op == "~")
    );
    assert!(on("import/main", seq).is_empty());
    assert!(on("main", old_seq).is_empty());
    result
}

fn check_c12(x: &mut N40, table: &crate::rules::Table) -> usize {
    use crate::history::ForeignAdmissionError;
    let n40 = x.id("#40");
    let input = c12_foreign_input(x);
    let result = c12_stage_rows(x, input.clone());
    let main = c12_state(&mut x.s, "main");
    let mut checked = Vec::new();
    for row in table.rows.iter().filter(|row| row.tok("case") == "C12") {
        assert_eq!(row.tok("ref"), "main");
        let value = match (row.tok("subject"), row.tok("property")) {
            ("import", "staged") => result.landing.as_str(),
            ("import", "violation") => result.violations[0].class,
            ("#40", "deleted") => {
                let node = main.nodes.iter().find(|n| n.id == n40).expect("main #40");
                if node.node.tomb.is_some() {
                    "yes"
                } else {
                    "no"
                }
            }
            _ => panic!("{} is outside the C12 observation", row.id),
        };
        assert_eq!(value, row.tok("value"), "{}", row.id);
        checked.push(row.id.as_str());
    }
    assert_eq!(
        checked,
        ["NX-082", "NX-083", "NX-084"],
        "C12-CHECKED-NX-082-084"
    );

    let store = &mut x.s.st;
    c12_expect_no_effect(
        store,
        n40,
        input.clone(),
        Ok(result.clone()),
        "C12 exact staged replay",
    );
    let equivalent = crate::history::ForeignNodeRemoval {
        message: b"body\n".to_vec(),
        ..input.clone()
    };
    assert_eq!(
        crate::canon::normalise_imported(&equivalent.message),
        store.dag.commits[&result.seq].message
    );
    c12_expect_no_effect(
        store,
        n40,
        equivalent,
        Err(ForeignAdmissionError),
        "C12 raw canonical-equivalent retry",
    );
    let changed = crate::history::ForeignNodeRemoval {
        message: b"other".to_vec(),
        ..input.clone()
    };
    c12_expect_no_effect(
        store,
        n40,
        changed,
        Err(ForeignAdmissionError),
        "C12 changed raw input with held OID",
    );
    let mut other = input.clone();
    other.oid.digest[0] += 1;
    c12_expect_no_effect(
        store,
        n40,
        other,
        Err(ForeignAdmissionError),
        "C12 different object and occupied stage",
    );

    let lane = store.dag.live("lane/x").expect("sibling work ref");
    let held_parent = store.dag.seq_of(&input.parent);
    assert_eq!(lane.tip, held_parent);
    assert!(store.dag.live("import/lane/x").is_none());
    let sibling = crate::history::ForeignNodeRemoval {
        destination: lane.name.clone(),
        destination_id: lane.id,
        ..input.clone()
    };
    // A standalone store at the same fork demonstrates that the sibling input has the same ID.
    let mut same = c0(false);
    let other_lane = same.s.st.dag.live("lane/x").expect("equivalent sibling");
    assert_eq!(other_lane.id, sibling.destination_id);
    assert_eq!(
        same.s.st.dag.commits[&other_lane.tip.unwrap()].id,
        sibling.parent
    );
    let lane_result = same
        .s
        .st
        .admit_foreign_node_removal(sibling.clone())
        .expect("fresh sibling can stage");
    assert_eq!(lane_result.id, result.id);
    assert_eq!(store.dag.seq_of(&result.id), Some(result.seq));
    c12_expect_no_effect(
        store,
        n40,
        sibling.clone(),
        Err(ForeignAdmissionError),
        "C12 held ID on another destination",
    );

    // Recreating the original work ref leaves the real import ref held, with a different work ID.
    same.s.ok(
        Cmd::BranchDelete {
            name: "lane/x".into(),
            force: false,
        },
        orch(),
    );
    same.s.ok(
        Cmd::BranchCreate {
            name: "x".into(),
            from: Some("main".into()),
            kind: None,
        },
        Ctx {
            no_dedupe: true,
            ..orch()
        },
    );
    let store = &mut same.s.st;
    let lane = store.dag.live("lane/x").expect("recreated lane");
    assert_ne!(lane.id, sibling.destination_id);
    assert_eq!(lane.tip, held_parent);
    assert_eq!(
        store
            .dag
            .live(&lane_result.landing)
            .expect("old import stage")
            .tip,
        Some(lane_result.seq)
    );
    let replacement = crate::history::ForeignNodeRemoval {
        destination_id: lane.id,
        ..sibling.clone()
    };
    for attempt in [sibling, replacement] {
        c12_expect_no_effect(
            store,
            n40,
            attempt,
            Err(ForeignAdmissionError),
            "C12 replaced destination identity",
        );
    }

    let mut override_case = c0(true);
    let store = &override_case.s.st;
    let parent = store
        .dag
        .state_from_scratch(store.dag.live("main").unwrap().tip, &store.alloc);
    assert!(matches!(
        parent.schema.items.get(&crate::schema::ItemKey::Policy("edges.blocks.on-src-deleted".into())),
        Some(crate::schema::Item::Policy(item)) if item.value.as_deref() == Some("drop-notify")
    ));
    let (parent, removed) = (override_case.id("#9"), override_case.id("#40"));
    override_case.s.ok(
        tx(vec![Stmt::Move {
            target: Target::Id(removed),
            under: Some(Target::Id(parent)),
            position: Some(Position::First),
        }]),
        orch(),
    );
    let store = &override_case.s.st;
    let main = store.dag.live("main").expect("ordered work ref");
    let ordered = store.dag.state_from_scratch(main.tip, &store.alloc);
    assert!(
        ordered.nodes[&removed].order.is_some(),
        "C12 explicit order control"
    );
    let other_task = override_case.id("#12");
    override_case.s.ok(
        tx(vec![set(other_task.0, &[("title", t("later sibling"))])]),
        orch_on("lane/y"),
    );
    let (boundary, fork) = (
        override_case.s.st.commit_seq,
        override_case.s.st.dag.live("main").unwrap().tip,
    );
    assert_ne!(
        Some(boundary),
        fork,
        "create feed sequence and fork tip are different"
    );
    let input = c12_foreign_input(&mut override_case);
    c12_stage_rows(&mut override_case, input);
    checked.len()
}

/// A clean ordinary Store fixture, optionally finishing a task with one outgoing blocks edge.
fn c12_clean_store(finished_blocker: bool) -> (S, Nid) {
    let mut s = S::base();
    let mut stmts = vec![task("x", "removed task"), task("y", "other task")];
    if finished_blocker {
        stmts.push(Stmt::Link {
            src: Target::Var("x".into()),
            kind: "blocks".into(),
            dst: Target::Var("y".into()),
            pinned: None,
        });
    }
    s.ok(tx(stmts), orch());
    let target = Nid(1);
    if finished_blocker {
        let reply = s.ok(
            Cmd::Claim {
                ids: vec![Target::Id(target)],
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
        let lease = reply.yields[0].rows[0]
            .iter()
            .find(|(k, _)| k == "lease")
            .expect("the blocker received a lease")
            .1
            .clone();
        s.ok(
            Cmd::Complete {
                id: Target::Id(target),
                outcome: "done".into(),
                summary: "finished blocker".into(),
                evidence: vec![],
                move_lease: None,
            },
            Ctx {
                lease: Some(lease),
                ..Default::default()
            },
        );
    }
    (s, target)
}

fn c12_oid(byte: u8) -> crate::value::Oid {
    crate::value::Oid {
        algo: crate::value::Algo::Sha1,
        digest: vec![byte; 20],
    }
}

fn c12_clean_append(
    s: &mut S,
    target: Nid,
    input: crate::history::ForeignNodeRemoval,
) -> (crate::history::ForeignAdmission, u64, [u8; 32]) {
    use crate::canon::{self, Header};
    use crate::dag::{MoveReason, Provenance};
    use crate::history::ForeignOutcome;

    let store = &s.st;
    let main = store.dag.live("main").expect("main");
    let parent_seq = main.tip.expect("a known first parent");
    let old_seq = store.commit_seq;
    let parent_hlc = store.dag.commits[&parent_seq].hlc;
    let parent = store.dag.state_from_scratch(Some(parent_seq), &store.alloc);
    assert!(parent.live(target).is_some());
    assert!(
        parent
            .nodes
            .values()
            .all(|n| n.parent != Some(target) && n.out.keys().all(|k| k.dst != target))
    );
    let old_max = store.hlc;
    let admitted =
        s.st.admit_foreign_node_removal(input.clone())
            .expect("clean import");
    let snapshot = c12_state(s, "main");
    let store = &s.st;
    let dag = &store.dag;
    let landed = dag.live("main").expect("landed on main");
    let commit = &dag.commits[&admitted.seq];
    let after = dag.state_from_scratch(landed.tip, &store.alloc);
    let uid = |n: Nid| after.nodes[&n].uid;
    let digest = canon::changeset_digest(
        &canon::canonical_state(&parent, &uid),
        &canon::canonical_state(&after, &uid),
    );
    let expected_time = ((u64::try_from(input.committer_secs).expect("positive timestamp") * 1000)
        << 16)
        .max(parent_hlc + 1);
    let mut header = Header {
        kind: "ordinary".into(),
        parents: vec![input.parent],
        hlc: expected_time,
        actor: C12_GIT_ACTOR.into(),
        role: String::new(),
        session: String::new(),
        git: None,
        message: "body".into(),
        schema_version: 1,
        origin: None,
        foreign: Some(input.oid.clone()),
    };
    let expected_id = canon::commit_id(&header, &digest);
    header.foreign = None;
    let without_item_9 = canon::commit_id(&header, &digest);
    assert_eq!(commit.id, expected_id, "C12-FOREIGN-ID-ITEM9");
    assert_ne!(commit.id, without_item_9, "C12-FOREIGN-ID-ITEM9");
    assert_eq!(commit.digest, digest);
    assert_eq!(commit.hlc, expected_time);
    assert_eq!(commit.foreign_oid.as_ref(), Some(&input.oid));
    assert_ne!(commit.hlc, commit.append_hlc);
    assert_eq!(commit.actor, C12_GIT_ACTOR);
    assert_eq!(commit.actor_src, "none");
    assert_eq!(
        (commit.provenance, commit.stmt_origin),
        (Provenance::Foreign, "import")
    );
    assert_eq!(commit.parents, [parent_seq]);
    assert!(dag.live("import/main").is_none());
    assert_eq!(
        (
            admitted.outcome,
            admitted.seq,
            admitted.landing.as_str(),
            admitted.landing_id,
            admitted.id
        ),
        (
            ForeignOutcome::Applied,
            old_seq + 1,
            "main",
            input.destination_id,
            commit.id
        )
    );
    assert_eq!(
        (store.commit_seq, landed.id, landed.tip, snapshot.commit),
        (
            admitted.seq,
            input.destination_id,
            Some(admitted.seq),
            Some(admitted.seq)
        )
    );
    assert!(admitted.violations.is_empty() && commit.violations.is_empty());
    assert_eq!(after, *dag.state_at(landed.tip, &store.alloc));
    let node = &after.nodes[&target];
    assert!(node.out.is_empty());
    assert_eq!(
        node.tomb.as_ref().and_then(|tomb| tomb.reason.as_deref()),
        Some("image:file-removed")
    );
    assert!(node.tomb.as_ref().unwrap().replaced_by.is_none());
    assert_eq!(after.live(Nid(2)), parent.live(Nid(2)));
    let moved = landed.moves.last().expect("implied move");
    assert_eq!(
        (
            moved.reason,
            moved.old,
            moved.new,
            moved.hlc,
            moved.actor.as_str()
        ),
        (
            MoveReason::Commit,
            Some(parent_seq),
            Some(admitted.seq),
            commit.append_hlc,
            C12_GIT_ACTOR
        )
    );
    let marker = &store.markers.hot[&(target, landed.id, admitted.seq)];
    assert_eq!(marker.kind, MKind::Deleted);
    assert_eq!(
        marker.holders.iter().copied().collect::<Vec<_>>(),
        [landed.id]
    );
    assert_eq!(
        store.markers.fact_at(dag, Some(admitted.seq), target),
        ("deleted", admitted.seq)
    );
    assert_eq!(
        store.markers.absorbed[&landed.id],
        store.markers.vector(Some(admitted.seq))
    );
    assert_eq!(
        (store.hlc.seq, store.hlc.commit),
        (marker.hlc, old_max.commit.max(commit.hlc))
    );
    assert!(old_max.seq < moved.hlc && moved.hlc < marker.hlc);
    assert!(
        store
            .markers
            .group(crate::markers::Group::Commit(admitted.seq))
            .iter()
            .any(|entry| {
                entry.key == (target, landed.id, admitted.seq)
                    && entry.hlc == marker.hlc
                    && entry.listed() == Some(MKind::Deleted)
            })
    );
    let affected = derived::affected_with_budget(&parent, &after, store.cfg.suspect_budget);
    assert_eq!(
        (&commit.affected, commit.affected_complete),
        (&affected.0, affected.1)
    );
    let feed = crate::feed::changes(
        &store.feed,
        "main",
        old_seq,
        None,
        None,
        false,
        &after,
        &store.leases,
    );
    assert!(
        feed.iter()
            .any(|r| r.node == Some(target) && r.aspect == "existence" && r.affected == affected.0)
    );
    assert!(feed.iter().any(|r| {
        r.node == Some(target)
            && r.aspect == "marker"
            && r.op == "deleted"
            && r.group == Some(admitted.seq)
            && r.actor == C12_GIT_ACTOR
    }));
    assert_eq!(dag.seq_of(&admitted.id), Some(admitted.seq));
    assert_eq!(dag.verify_ids(&store.alloc), Ok(()));
    (admitted, commit.append_hlc, digest)
}

#[test]
fn c12_decoded_foreign_removal_advances_clean_ref() {
    use crate::history::ForeignAdmissionError;

    let (mut finished, target) = c12_clean_store(true);
    let st = finished.st.dag.state_from_scratch(
        finished.st.dag.live("main").unwrap().tip,
        &finished.st.alloc,
    );
    assert_eq!(derived::unfinished(&Index::new(&st), target), Some(false));
    assert!(
        st.nodes[&target]
            .out
            .contains_key(&structural_key("blocks", Nid(2)))
    );
    let input = c12_main_input(&finished.st, target, c12_oid(0x55));
    c12_clean_append(&mut finished, target, input);

    let (mut first, target) = c12_clean_store(false);
    let input = c12_main_input(&first.st, target, c12_oid(0x66));
    let (receipt, old_append, old_digest) = c12_clean_append(&mut first, target, input.clone());
    c12_expect_no_effect(
        &mut first.st,
        target,
        input.clone(),
        Ok(receipt.clone()),
        "C12 clean replay",
    );
    let local = first
        .ok(
            tx(vec![task("later", "after the future foreign commit")]),
            orch(),
        )
        .commit
        .expect("next local commit");
    assert!(first.st.dag.commits[&local].hlc > first.st.dag.commits[&receipt.seq].hlc);
    first.ok(
        Cmd::Undo {
            ref_: Some("main".into()),
            n: Some(2),
            expect: Some(format!("s{local}")),
        },
        orch(),
    );
    assert_eq!(
        first.st.dag.live("main").unwrap().tip,
        first.st.dag.seq_of(&input.parent)
    );
    c12_expect_no_effect(
        &mut first.st,
        target,
        input.clone(),
        Err(ForeignAdmissionError),
        "C12 retained ID after moving back to parent",
    );

    let (mut later, _) = c12_clean_store(false);
    later.ok(
        Cmd::EnvClock(crate::clock::EnvClock {
            advance_ms: Some(500),
            ..Default::default()
        }),
        Ctx::default(),
    );
    let (same, later_append, same_digest) = c12_clean_append(&mut later, target, input.clone());
    assert_eq!((same.id, same_digest), (receipt.id, old_digest));
    assert_ne!(later_append, old_append);
    let (mut other, _) = c12_clean_store(false);
    let different = crate::history::ForeignNodeRemoval {
        oid: c12_oid(0x77),
        ..input.clone()
    };
    let (other, _, digest) = c12_clean_append(&mut other, target, different);
    assert_ne!(other.id, receipt.id);
    assert_eq!(digest, old_digest);

    let (mut boundaries, _) = c12_clean_store(false);
    for (attempt, label) in [
        (
            crate::history::ForeignNodeRemoval {
                parent: [0; 32],
                ..input.clone()
            },
            "C12 unknown parent",
        ),
        (
            crate::history::ForeignNodeRemoval {
                removed: crate::value::Uid::ZERO,
                ..input.clone()
            },
            "C12 unknown UID",
        ),
        (
            crate::history::ForeignNodeRemoval {
                oid: crate::value::Oid {
                    algo: crate::value::Algo::Sha1,
                    digest: vec![1; 19],
                },
                ..input.clone()
            },
            "C12 wrong OID width",
        ),
        (
            crate::history::ForeignNodeRemoval {
                committer_secs: 200_000_000_000,
                ..input.clone()
            },
            "C12 signed append delta",
        ),
    ] {
        c12_expect_no_effect(
            &mut boundaries.st,
            target,
            attempt,
            Err(ForeignAdmissionError),
            label,
        );
    }
    let old_seq = boundaries.st.commit_seq;
    boundaries.st.commit_seq = u64::from(u32::MAX);
    c12_expect_no_effect(
        &mut boundaries.st,
        target,
        input.clone(),
        Err(ForeignAdmissionError),
        "C12 commit sequence ceiling",
    );
    boundaries.st.commit_seq = old_seq;
    let future = crate::history::ForeignNodeRemoval {
        committer_secs: 281_474_976_710,
        ..input
    };
    let expected_foreign_hlc = (281_474_976_710_000_u64) << 16;
    assert!(i64::try_from(i128::from(u64::MAX) - i128::from(expected_foreign_hlc)).is_ok());
    boundaries.st.hlc.seq = u64::MAX - 1;
    c12_expect_no_effect(
        &mut boundaries.st,
        target,
        future,
        Err(ForeignAdmissionError),
        "C12 commit tick fits but clean marker tick does not",
    );

    let mut stage = c0(false);
    let n40 = stage.id("#40");
    let mut input = c12_foreign_input(&mut stage);
    input.committer_secs = 281_474_976_710;
    let old_id = stage.s.st.next_ref_id;
    stage.s.st.next_ref_id = u32::MAX;
    c12_expect_no_effect(
        &mut stage.s.st,
        n40,
        input.clone(),
        Err(ForeignAdmissionError),
        "C12 stage ref ID ceiling",
    );
    stage.s.st.next_ref_id = old_id;
    stage.s.st.hlc.seq = u64::MAX - 1;
    c12_expect_no_effect(
        &mut stage.s.st,
        n40,
        input,
        Err(ForeignAdmissionError),
        "C12 create tick fits but staged commit tick does not",
    );

    let (mut unsupported, target) = c12_clean_store(false);
    unsupported.ok(
        tx(vec![Stmt::Set {
            target: Target::Id(target),
            fields: vec![],
            incr: vec![],
            body: Some(Some("see #2".into())),
            guard: None,
        }]),
        orch(),
    );
    let input = c12_main_input(&unsupported.st, target, c12_oid(0x88));
    let st = unsupported.st.dag.state_from_scratch(
        unsupported.st.dag.live("main").unwrap().tip,
        &unsupported.st.alloc,
    );
    assert!(
        st.nodes[&target]
            .out
            .contains_key(&structural_key("mentions", Nid(2)))
    );
    c12_expect_no_effect(
        &mut unsupported.st,
        target,
        input,
        Err(ForeignAdmissionError),
        "C12 unsupported removed-node edge",
    );
}

/// Every `n40-expect` row for a supported action holds, including C6, C7b, C8b, C11 and C12.
#[test]
fn node_40_rows_hold() {
    let r = rules();
    let mut checked = 0;
    let mut later = Vec::new();
    let mut c6_checked = Vec::new();
    let mut c7b_checked = Vec::new();
    let mut c11_checked = Vec::new();
    let mut c8b_checked = Vec::new();
    let cases = r.table("n40-cases");
    let c2_case = cases.row("NC-003").expect("C11 predecessor row NC-003");
    for case in &cases.rows {
        let name = case.tok("case");
        let after = if case.id == "NC-020" {
            c2_case.tok("after")
        } else {
            case.tok("after")
        };
        let Some(mut x) = start(after) else {
            later.push(name.to_string());
            continue;
        };
        if case.id == "NC-021" {
            assert_eq!(
                (name, case.tok("ref"), case.tok("after"), case.tok("action")),
                ("C12", "main", "c0", "import:file-removed=40")
            );
            checked += check_c12(&mut x, r.table("n40-expect"));
            continue;
        }
        let reply = if case.id == "NC-010" {
            assert_eq!(
                (name, case.tok("ref"), case.tok("after"), case.tok("action")),
                ("C6", "main", "C5", "merge:lane/x")
            );
            let dag = &x.s.st.dag;
            let main_ref_id = dag.live("main").expect("C5 main is live").id;
            let [pre_main, pre_lane_x, pre_lane_y] = ["main", "lane/x", "lane/y"].map(|r| {
                dag.live(r)
                    .and_then(|branch| branch.tip)
                    .unwrap_or_else(|| panic!("C5 {r} has no tip"))
            });
            assert_eq!(pre_main, pre_lane_y);
            assert_ne!(pre_main, pre_lane_x);
            let source = dag.state_at(Some(pre_lane_x), &x.s.st.alloc);
            assert!(
                source
                    .nodes
                    .get(&x.id("#40"))
                    .is_some_and(|node| node.tomb.is_some()),
                "C5 lane/x holds the #40 tombstone"
            );

            let reply = x.s.run(
                Cmd::Merge {
                    src: "lane/x".into(),
                    into: Some("main".into()),
                    policy: None,
                    strict: None,
                    base: None,
                    message: String::new(),
                },
                orch_on("main"),
            );
            assert_eq!(
                (reply.outcome, reply.exit),
                (Outcome::Ok, 0),
                "{:?}",
                reply.error
            );
            let crate::api::Data::Merge(merge) = &reply.data else {
                panic!("C6 expected a typed merge reply, got {:?}", reply.data);
            };
            assert_eq!(merge.src, "lane/x");
            assert_eq!(merge.into, "main", "C6 must land on main");
            assert_eq!(merge.outcome, "landed");
            assert!(
                merge.sync.is_none() && merge.staging_ref.is_none(),
                "{merge:?}"
            );
            assert!(
                merge.conflicts.is_empty() && merge.violations.is_empty(),
                "{merge:?}"
            );

            let merged = reply.commit.expect("C6 returned the landed commit");
            assert_ne!(merged, pre_main);
            assert_ne!(merged, pre_lane_x);
            let dag = &x.s.st.dag;
            let main = dag.live("main").expect("C6 main is live");
            assert_eq!((main.id, main.tip), (main_ref_id, Some(merged)));
            let commit = &dag.commits[&merged];
            assert_eq!(commit.kind, "merge");
            assert_eq!(commit.ref_id, main_ref_id);
            assert_eq!(commit.parents, [pre_main, pre_lane_x]);
            assert_eq!(dag.live("lane/x").and_then(|r| r.tip), Some(pre_lane_x));
            assert_eq!(dag.live("lane/y").and_then(|r| r.tip), Some(pre_lane_y));
            reply
        } else if case.id == "NC-012" {
            assert_eq!(
                (name, case.tok("ref"), case.tok("after"), case.tok("action")),
                ("C7b", "main", "C7a", "merge:lane/x")
            );
            run_c7b(&mut x)
        } else if case.id == "NC-014" {
            assert_eq!(
                (name, case.tok("ref"), case.tok("after"), case.tok("action")),
                ("C8b", "main", "C8a", "merge:lane/x")
            );
            let (edge, replacement) = (structural_key("blocks", x.id("#40")), x.id("#52"));
            run_c8b(&mut x, Aspect::Edge(edge), Some(replacement))
        } else if case.id == "NC-020" {
            assert_eq!(
                (name, case.tok("ref"), case.tok("after"), case.tok("action")),
                ("C11", "main", "C2", "revert:C2")
            );
            run_c11(&mut x, c2_case)
        } else if let Some(reply) = run_action(&mut x, case.tok("ref"), case.tok("action")) {
            reply
        } else {
            later.push(name.to_string());
            continue;
        };
        for e in r
            .table("n40-expect")
            .rows
            .iter()
            .filter(|e| e.tok("case") == name)
        {
            let got = match (name, e.tok("subject"), e.tok("property")) {
                ("C8b", "merge", property @ ("staged" | "violation")) => {
                    let crate::api::Data::Merge(data) = &reply.data else {
                        panic!("C8b requires typed merge data");
                    };
                    if property == "staged" {
                        data.staging_ref.clone()
                    } else {
                        Some(
                            data.sync.as_ref().expect("staged sync").violations[0]
                                .class
                                .clone(),
                        )
                    }
                }
                _ => property(
                    &x,
                    &reply,
                    e.tok("ref"),
                    e.tok("subject"),
                    e.tok("property"),
                ),
            };
            match got {
                Some(v) => {
                    assert_eq!(
                        v,
                        e.tok("value"),
                        "{} ({name} {} {} {})",
                        e.id,
                        e.tok("ref"),
                        e.tok("subject"),
                        e.tok("property")
                    );
                    checked += 1;
                    match name {
                        "C6" => c6_checked.push(e.id.as_str()),
                        "C7b" => c7b_checked.push(e.id.as_str()),
                        "C8b" => c8b_checked.push(e.id.as_str()),
                        "C11" => c11_checked.push(e.id.as_str()),
                        _ => {}
                    }
                }
                None => later.push(e.id.clone()),
            }
        }
        if name == "C8b" {
            assert_eq!(
                c8b_checked,
                ["NX-059", "NX-060", "NX-061", "NX-062", "NX-063"],
                "C8B-CHECKED-NX-059-063"
            );
            assert_c8b_remedy(
                &x,
                &reply,
                &c8b_remedy(&x, x.id("#52")),
                "C8B-NX-060-REPOINT-REMEDY",
            );
            check_c8b_typed_repoint();
        }
    }
    assert!(checked >= 50, "{checked} rows checked");
    assert_eq!(
        c6_checked,
        ["NX-049", "NX-050", "NX-051", "NX-052", "NX-053", "NX-054"],
        "C6-CHECKED-NX-049-054"
    );
    assert_eq!(
        c7b_checked,
        ["NX-055", "NX-056", "NX-057", "NX-058"],
        "C7B-CHECKED-NX-055-058"
    );
    assert_eq!(
        c11_checked,
        [
            "NX-073", "NX-074", "NX-075", "NX-076", "NX-077", "NX-078", "NX-079", "NX-080",
            "NX-081"
        ],
        "C11-CHECKED-NX-073-081"
    );
    // The remaining deferred rows cover merge setup.
    for l in &later {
        let case = r
            .table("n40-expect")
            .row(l)
            .map_or(l.as_str(), |e| e.tok("case"));
        assert!(
            ["C7a", "C8a"].contains(&case),
            "{l} ({case}) is not deferred merge setup"
        );
    }
}

fn check_i3(store: &Store, rev: &str, edges: &[(&EdgeV, [I3Endpoint<'_>; 2])]) {
    let ctx = orch();
    let caller = store.resolve(&ctx, false).expect("I3 reader resolves");
    let world = store.world(&caller, &ctx, Ablations::default(), None);
    let at = at_rev(store, rev).expect("I3 revision parses");
    let view = world.open(Some(&at)).expect("I3 view opens");
    let ev = Ev::new(&world, &view);
    for &(edge, endpoints) in edges {
        i3_historical_edges_resolve(&ev, edge, endpoints)
            .unwrap_or_else(|error| panic!("{rev}: {error}"));
    }
}

/// I-P3: both directions agree in the materialized view, including retained historical edges and parents.
#[test]
fn ip3_reverse_is_inverse_in_each_visible_version() {
    use crate::lq::eval::view::ViewKind;

    let mut x = c0(false);
    let (parent, dependent, deleted, child, replacement, note) = (
        x.id("#9"),
        x.id("#12"),
        x.id("#40"),
        x.id("#41"),
        x.id("#52"),
        x.id("#17"),
    );
    let shared =
        x.s.ok(tx(vec![link(deleted.0, "cites", note.0)]), orch())
            .commit
            .expect("historical link writes the shared commit");
    let sibling = "lane/ip3";
    x.s.ok(
        Cmd::BranchCreate {
            name: "ip3".into(),
            from: Some(format!("s{shared}")),
            kind: None,
        },
        orch(),
    );
    assert_eq!(
        x.s.st.dag.live(sibling).expect("sibling ref").tip,
        Some(shared)
    );
    let sibling_tip =
        x.s.ok(
            tx(vec![set(note.0, &[("title", t("Sibling title"))])]),
            orch_on(sibling),
        )
        .commit
        .expect("title edit writes the sibling commit");

    let case = rules().table("n40-cases").row("NC-003").expect("case C2");
    let deletion = run_action(&mut x, case.tok("ref"), case.tok("action")).expect("C2 runs");
    assert_eq!(deletion.outcome, Outcome::Ok, "{:?}", deletion.error);
    let main_tip = deletion.commit.expect("C2 writes the changed commit");
    assert_ne!(main_tip, sibling_tip);
    let store = &x.s.st;
    for tip in [main_tip, sibling_tip] {
        assert_ne!(tip, shared);
        assert_eq!(store.dag.commits[&tip].parents, vec![shared]);
    }

    let ctx = orch();
    let caller = store.resolve(&ctx, false).expect("I-P3 reader resolves");
    let world = store.world(&caller, &ctx, Ablations::default(), None);
    let as_of = format!("s{shared}");
    for (rev, seq, branch, blocker, current_parent) in [
        (as_of.as_str(), shared, None, deleted, deleted),
        ("main", main_tip, Some("main"), replacement, parent),
        (sibling, sibling_tip, Some(sibling), deleted, deleted),
    ] {
        let at = at_rev(store, rev).expect("I-P3 revision parses");
        let view = world.open(Some(&at)).expect("I-P3 view opens");
        let live_deleted = blocker == deleted;
        assert_eq!(view.commit, Some(seq), "{rev}");
        assert_eq!(view.branch.as_deref(), branch, "{rev}");
        assert_eq!(
            view.kind,
            if branch.is_some() {
                ViewKind::Tip
            } else {
                ViewKind::AsOf
            }
        );
        let ev = Ev::new(&world, &view);
        let ix = ev.ix();
        let check_edge = |src: Nid, kind: &str, dst: Nid, present: bool| {
            let key = EdgeKey {
                kind: kind.into(),
                dst,
                disc: None,
            };
            assert_eq!(
                ix.st.nodes[&src].out.contains_key(&key),
                present,
                "{rev}: out {src} {kind} {dst}"
            );
            assert_eq!(
                ix.in_edges(dst, kind)
                    .any(|(from, entry, _)| from == src && *entry == key),
                present,
                "{rev}: in {dst} {kind} {src}"
            );
        };
        check_edge(deleted, "blocks", dependent, live_deleted);
        check_edge(replacement, "blocks", dependent, !live_deleted);
        check_edge(dependent, "blocks", blocker, false);
        assert_eq!(
            ix.in_edges(dependent, "blocks")
                .map(|(src, _, _)| src)
                .collect::<Vec<_>>(),
            vec![blocker],
            "{rev}: exact incoming blockers"
        );
        assert_eq!(ix.st.nodes[&deleted].live(), live_deleted, "{rev}");
        assert_eq!(ix.st.nodes[&child].parent, Some(current_parent), "{rev}");
        for candidate in [deleted, parent] {
            assert_eq!(
                ix.children
                    .get(&candidate)
                    .is_some_and(|children| children.contains(&child)),
                current_parent == candidate,
                "{rev}: child {child} under {candidate}"
            );
        }
        check_edge(note, "derived_from", deleted, true);
        check_edge(deleted, "cites", note, true);
        ip3_reverse_is_inverse(ix).unwrap_or_else(|error| panic!("{rev}: {error}"));
    }

    let shared_state = store.dag.state_at(Some(shared), &store.alloc);
    let mut dropped = Index::new(&shared_state);
    let incoming = dropped
        .inn
        .get_mut(&dependent)
        .expect("nonempty pinned reverse bucket");
    let pos = incoming
        .iter()
        .position(|(src, key, _)| *src == deleted && key.kind == "blocks")
        .expect("pinned blocker is in its destination bucket");
    let edge = incoming.remove(pos);
    assert!(
        ip3_reverse_is_inverse(&dropped)
            .is_err_and(|error| error.starts_with("I-P3 ordinary adjacency:")),
        "I-P3 accepts a dropped ordinary reverse entry"
    );

    let mut surplus = Index::new(&shared_state);
    surplus.inn.entry(replacement).or_default().push(edge);
    assert!(
        ip3_reverse_is_inverse(&surplus)
            .is_err_and(|error| error.starts_with("I-P3 ordinary adjacency:")),
        "I-P3 accepts a wrong destination bucket"
    );

    let mut dropped_child = Index::new(&shared_state);
    let children = dropped_child
        .children
        .get_mut(&deleted)
        .expect("nonempty pinned parent bucket");
    let pos = children
        .iter()
        .position(|candidate| *candidate == child)
        .expect("pinned child is indexed");
    children.remove(pos);
    assert!(
        ip3_reverse_is_inverse(&dropped_child)
            .is_err_and(|error| error.starts_with("I-P3 parent adjacency:")),
        "I-P3 accepts a dropped reverse child"
    );
}

/// [F13 §3.2] I3: the historical edge in C2 resolves to the tombstone in the selected past view.
#[test]
fn i3_historical_edge_resolves_its_tombstone_in_a_past_view() {
    use crate::api::{Data, QueryInput};
    use crate::lq::ctx::Params;
    use crate::lq::eval::{Mode, V};

    let mut x = c0(false);
    let (source, deleted, replacement) = (x.id("#17"), x.id("#40"), x.id("#52"));
    let derived = EdgeV {
        src: source,
        kind: "derived_from".into(),
        dst: deleted,
        disc: None,
    };
    let mentions = EdgeV {
        src: x.id("#77"),
        kind: "mentions".into(),
        dst: deleted,
        disc: None,
    };
    // Exercise a retained tombstone source as well as C2's retained destinations (EG-038).
    let cites = EdgeV {
        src: deleted,
        kind: "cites".into(),
        dst: source,
        disc: None,
    };
    x.s.ok(
        tx(vec![Stmt::Link {
            src: Target::Id(cites.src),
            kind: cites.kind.clone(),
            dst: Target::Id(cites.dst),
            pinned: None,
        }]),
        orch(),
    );

    let case = rules().table("n40-cases").row("NC-003").expect("case C2");
    let deletion = run_action(&mut x, case.tok("ref"), case.tok("action")).expect("C2 runs");
    assert_eq!(deletion.outcome, Outcome::Ok, "{:?}", deletion.error);
    assert!(deletion.commit.is_some(), "C2 writes a commit");

    let tip_title = "node #17 edited after C2";
    let edit =
        x.s.ok(tx(vec![set(source.0, &[("title", t(tip_title))])]), orch());
    assert!(edit.commit > deletion.commit, "title edit advances main");

    let note = I3Endpoint::Live("note");
    let task = I3Endpoint::Live("task");
    let tombstone = I3Endpoint::Tombstone {
        kind: "task",
        reason: Some("obsolete"),
        replaced_by: Some(replacement),
    };
    check_i3(
        &x.s.st,
        "main~2",
        &[
            (&derived, [note, task]),
            (&mentions, [note, task]),
            (&cites, [task, note]),
        ],
    );
    for rev in ["main~1", "main"] {
        check_i3(
            &x.s.st,
            rev,
            &[
                (&derived, [note, tombstone]),
                (&mentions, [note, tombstone]),
                (&cites, [tombstone, note]),
            ],
        );
    }

    let mut query = |text: &str| {
        let reply = x.s.ok(
            Cmd::Query {
                input: QueryInput::Lq(text.into()),
                params: Params::new(),
                at: None,
                mode: Mode::Run,
                strict_gql: false,
                ablations: Ablations::default(),
            },
            orch(),
        );
        let Data::Query(out) = reply.data else {
            panic!("expected query rows for {text}");
        };
        out.rows
    };

    let edge = format!("MATCH (src:note {{id: {source}}})-[:DERIVED_FROM]->");
    let tombstones = format!("{edge}(dst:DELETED) RETURN src.title, dst.id, dst.replaced_by");
    assert_eq!(
        query(&format!("USE main~1 {tombstones}")),
        vec![vec![
            V::text("node #17"),
            V::Node(deleted),
            V::Node(replacement)
        ]]
    );
    assert_eq!(
        query(&format!("USE main {tombstones}")),
        vec![vec![
            V::text(tip_title),
            V::Node(deleted),
            V::Node(replacement)
        ]]
    );
    assert_eq!(
        query(&format!("USE main~2 {edge}(dst:task) RETURN dst.id")),
        vec![vec![V::Node(deleted)]]
    );
}

/// [F08 §10.4]: a store-wide mention can target an id that is live elsewhere but absent from this view.
#[test]
fn i3_missing_view_endpoint_is_not_a_tombstone() {
    let mut x = c0(false);
    let src = x.id("#77");
    let create = x.s.ok(
        tx(vec![task("target", "Only on lane x")]),
        orch_on("lane/x"),
    );
    let dst = create.statements[0].targets[0];
    let edge = EdgeV {
        src,
        kind: "mentions".into(),
        dst,
        disc: None,
    };
    let title = format!("Follow {dst}");
    for rev in ["main", "lane/x"] {
        x.s.ok(tx(vec![set(src.0, &[("title", t(&title))])]), orch_on(rev));
    }

    let note = I3Endpoint::Live("note");
    check_i3(&x.s.st, "main", &[(&edge, [note, I3Endpoint::Absent])]);
    check_i3(
        &x.s.st,
        "lane/x",
        &[(&edge, [note, I3Endpoint::Live("task")])],
    );
}

/// NG-005 at `c0`: #17's `derived_from` edge to #40 on `main` is pinned at the commit that created #40, the nodes TX's
/// commit as its reply returned it; and #17 is not suspect, since #40 is live and open and no predicate reads the pin
/// ([F13 §6.2]; NN-007, NP-010).
#[test]
fn c0_pins_17_at_the_commit_that_created_40_and_17_is_not_suspect() {
    let mut x = c0(false);
    let (n17, n40) = (x.id("#17"), x.id("#40"));
    let st =
        x.s.st
            .dag
            .state_at(x.s.st.dag.live("main").and_then(|z| z.tip), &x.s.st.alloc);
    let pin = st.nodes[&n17]
        .out
        .get(&EdgeKey {
            kind: "derived_from".into(),
            dst: n40,
            disc: None,
        })
        .expect("NG-005's edge")
        .pinned;
    assert_eq!(
        pin,
        Some(x.s.st.dag.commits[&x.nodes].id),
        "NG-005: pinned at the nodes TX's commit"
    );
    let reply = run_action(&mut x, "main", "none").expect("a reply");
    assert_eq!(
        property(&x, &reply, "main", "#17", "suspect").as_deref(),
        Some("no"),
        "#40 is live and open ([F13 §6.2])"
    );
}
