//! The node-40 table of [AR §5d.3] as the owner-signed fixture rows of [RULES/delete-policy-matrix] `n40-nodes`,
//! `n40-edges`, `n40-cases` and `n40-expect`, run through the Store API. The suite checks the C6, C7b and C8b
//! merge cases and the C11 revert. The C12 image import remains deferred.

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

/// Every `n40-expect` row for a supported action holds, including C6, C7b, C8b and C11.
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
    // The remaining deferred rows cover merge setup and the C12 import.
    for l in &later {
        let case = r
            .table("n40-expect")
            .row(l)
            .map_or(l.as_str(), |e| e.tok("case"));
        assert!(
            ["C7a", "C8a", "C12"].contains(&case),
            "{l} ({case}) is not merge setup, a deferred merge or an import case"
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
