//! Unit tests of `TX` blocks on the fixture store ([50 §3.10]; [LQ/envelope §9]): every statement form compiled to the
//! kernel's operations — counter increments in both spellings, the pinned commits of created edges, `DELETE` of
//! every edge a variable holds, joins on a variable bound to several values, each repeated binding written once, the
//! leases earlier statements took —
//! the named-query validators V10 and V11 on `DEFINE QUERY` and `DROP QUERY`, GR-019 on a knowledge `CREATE`, and
//! the refusal payloads of [LQ/errors §5.5] and §5.7.

use super::*;
use crate::err::Kv;
use crate::value::Nid;

fn code(r: &Reply) -> Option<&str> {
    r.error.as_ref().map(|e| e.code.as_str())
}

fn ok(st: &mut Store, text: &str) -> Reply {
    let r = tx_lq(st, text, Params::new(), &ctx());
    assert_eq!(r.outcome, Outcome::Ok, "{text}: {:?}", r.error);
    r
}

fn one(st: &mut Store, text: &str) -> V {
    rows(st, text).rows[0][0].clone()
}

/// [50 §3.2], §3.10 item 6: `SET n.c = n.c + k` and `SET n.c = k + n.c` are the counter's `Incr`; k is an integer of
/// the same node's counter; any other assignment to a counter is refused (E103).
#[test]
fn counter_increments_in_both_spellings() {
    let mut st = store();
    ok(&mut st, "TX { CREATE (n:note {title: 'inc'}) }");
    let r = ok(
        &mut st,
        "TX { MATCH (n:note) WHERE n.title = 'inc' EXPECT 1 SET n.incidents = 1 + n.incidents }",
    );
    let c = &st.dag.commits[&r.rev_new.expect("a commit")];
    assert!(
        c.changeset
            .values()
            .any(|(_, after)| format!("{after:?}").contains("Counter")),
        "{:?}",
        c.changeset
    );
    ok(
        &mut st,
        "TX { MATCH (n:note) WHERE n.title = 'inc' EXPECT 1 SET n.incidents = n.incidents + 2 }",
    );
    assert_eq!(
        one(
            &mut st,
            "MATCH (n:note) WHERE n.title = 'inc' RETURN n.incidents"
        ),
        V::Int(3)
    );
    let other = tx_lq(
        &mut st,
        "TX { MATCH (n:note), (m:note) WHERE n.title = 'inc' AND m.id = #7 EXPECT 1 SET n.incidents = 1 + m.incidents }",
        Params::new(),
        &ctx(),
    );
    assert_eq!(code(&other), Some("E103"), "{:?}", other.error);
    // An increment that evaluates absent is refused, never taken as 0.
    let absent = tx_lq(
        &mut st,
        "TX { MATCH (n:note) WHERE n.title = 'inc' EXPECT 1 SET n.incidents = n.incidents + toInteger('x') }",
        Params::new(),
        &ctx(),
    );
    assert_eq!(code(&absent), Some("E103"), "{:?}", absent.error);
}

/// [50 §3.10] item 6; [F08 §10]: the pinned commit of an edge that a node's `CREATE` or an edge's `CREATE` writes is
/// kept; another property of a created edge, and a pin on a kind without one, are refused.
#[test]
fn created_edges_keep_their_pinned_commit() {
    let mut st = store();
    let past = st
        .dag
        .rev_commit(
            "main~1",
            &st.rev_ctx(&st.resolve(&ctx(), false).expect("caller")),
        )
        .expect("resolves")
        .expect("a commit");
    ok(
        &mut st,
        "TX { CREATE (n:note {title: 'p1'})-[:CITES {pinned: 'main~1'}]->(#7) }",
    );
    assert_eq!(
        one(
            &mut st,
            "MATCH (n:note {title: 'p1'})-[e:CITES]->() RETURN e.pinned"
        ),
        V::Rev(past)
    );
    let tip = st.dag.live("main").and_then(|r| r.tip).expect("a tip");
    ok(
        &mut st,
        "TX { CREATE (#1)-[:CITES {pinned: 'main'}]->(#7) }",
    );
    assert_eq!(
        one(
            &mut st,
            "MATCH (a {id: #1})-[e:CITES]->(b {id: #7}) RETURN e.pinned"
        ),
        V::Rev(tip)
    );
    for bad in [
        "TX { CREATE (#14)-[:BLOCKS {pinned: 'main'}]->(#93) }",
        "TX { CREATE (n:note {title: 'p2'})-[:CITES {flagged: true}]->(#7) }",
        "TX { CREATE (#2)-[:CITES {pinned: 'no-such-ref'}]->(#7) }",
    ] {
        let r = tx_lq(&mut st, bad, Params::new(), &ctx());
        assert_ne!(r.outcome, Outcome::Ok, "{bad} is refused");
    }
}

/// [LQ/canonical-ast §5.7] V10: a variable a `MATCH … EXPECT` bound to several edges names all of them in a later
/// `DELETE`; a later `MATCH` that joins on a variable bound to several nodes binds each in turn; a `DELETE` target that
/// is neither a node nor an edge is refused.
#[test]
fn later_statements_use_every_value_of_a_variable() {
    let mut st = store();
    ok(
        &mut st,
        "TX { MATCH (a:task)-[e:BLOCKS]->(b:task) WHERE b.id = #51 EXPECT 2 SET a.priority = 1; DELETE e }",
    );
    assert_eq!(
        one(
            &mut st,
            "MATCH (a)-[:BLOCKS]->(b {id: #51}) RETURN count(*) AS n"
        ),
        V::Int(0)
    );
    let mut st = store();
    ok(
        &mut st,
        "TX { MATCH (t:task) WHERE t IN children(#9) EXPECT 3 SET t.estimate = 1; MATCH (t)-[:BLOCKS]->(u) EXPECT 3 SET u.estimate = 2 }",
    );
    let est = rows(
        &mut st,
        "MATCH (t:task) WHERE t.id IN [#12, #14, #17, #51] RETURN t.id, t.estimate ORDER BY t.id",
    );
    assert_eq!(
        est.rows,
        vec![
            vec![V::Node(Nid(12)), V::Int(1)],
            vec![V::Node(Nid(14)), V::Int(1)],
            vec![V::Node(Nid(17)), V::Int(2)],
            vec![V::Node(Nid(51)), V::Int(2)],
        ]
    );
    let r = tx_lq(
        &mut st,
        "TX { MATCH (t:task {id: #93}) EXPECT 1 SET t.estimate = 3; DELETE t.assignee }",
        Params::new(),
        &ctx(),
    );
    assert_ne!(r.outcome, Outcome::Ok);
}

/// [LQ/canonical-ast §5.7] V10, [50 §3.10] item 6: a variable whose rows repeat a value holds each value once, in
/// order of first binding, so a later statement writes or joins on it once; a statement deletes each node and edge
/// once however many of its rows name it; a `DELETE` of an edge an earlier statement removed is `not_found` (exit 3),
/// as one of a node is, never E401.
#[test]
fn repeated_bindings_are_written_once() {
    let mut st = store();
    ok(
        &mut st,
        "TX { CREATE (n:note {title: 'n1'}); CREATE (a:task {title: 't1'}); CREATE (b:task {title: 't2'}); CREATE (a)-[:BLOCKS]->(b) }",
    );
    let count = |st: &mut Store, q: &str| one(st, q);
    let notes = "MATCH (n:note) WHERE n.title = 'n1' RETURN count(n)";
    let edges = "MATCH (a:task)-[:BLOCKS]->(b:task) WHERE a.title = 't1' RETURN count(*)";
    for (block, query) in [
        // A later statement deletes a node the rows of an earlier one repeat once.
        (
            "TX { MATCH (n:note), (c:task) WHERE n.title = 'n1' AND c.title IN ['t1', 't2'] EXPECT 2 SET c.estimate = 1; DELETE n }",
            notes,
        ),
        // One statement deletes a node or an edge its rows repeat once.
        (
            "TX { MATCH (n:note), (c:task) WHERE n.title = 'n1' AND c.title IN ['t1', 't2'] EXPECT 2 DELETE n }",
            notes,
        ),
        (
            "TX { MATCH (a:task)-[e:BLOCKS]->(b:task), (c:task) WHERE a.title = 't1' AND c.title IN ['t1', 't2'] EXPECT 2 DELETE e }",
            edges,
        ),
        (
            "TX { MATCH (a:task)-[e:BLOCKS]->(b:task), (c:task) WHERE a.title = 't1' AND c.title IN ['t1', 't2'] EXPECT 2 SET c.estimate = 1; DELETE e, e }",
            edges,
        ),
        // A later `MATCH` joins on each distinct value once: one edge, not one per repeated row.
        (
            "TX { MATCH (a:task), (c:task) WHERE a.title IN ['t1', 't2'] AND c.title IN ['t1', 't2'] EXPECT 4 SET a.estimate = 2; MATCH (a)-[e:BLOCKS]->(b) EXPECT 1 DELETE e }",
            edges,
        ),
    ] {
        let mut s = st.clone();
        ok(&mut s, block);
        assert_eq!(count(&mut s, query), V::Int(0), "{block}");
    }
    let gone = tx_lq(
        &mut st,
        "TX { MATCH (a:task)-[e:BLOCKS]->(b:task) WHERE a.title = 't1' EXPECT 1 DELETE e; DELETE e }",
        Params::new(),
        &ctx(),
    )
    .error
    .expect("not_found");
    assert_eq!((gone.code.as_str(), gone.exit), ("not_found", 3));
    assert_eq!(gone.get("what"), Some(&Kv::Str("edge".into())));
    assert!(gone.detail.starts_with("edge #"), "{}", gone.detail);
    assert!(
        gone.detail.ends_with("is not live on main"),
        "{}",
        gone.detail
    );
    let twice = tx_lq(
        &mut st,
        "TX { MATCH (n:note) WHERE n.title = 'n1' EXPECT 1 DELETE n; DELETE n }",
        Params::new(),
        &ctx(),
    )
    .error
    .expect("not_found");
    assert_eq!((twice.code.as_str(), twice.exit), ("not_found", 3));
    assert_eq!(twice.get("what"), Some(&Kv::Str("node".into())));
}

/// [50 §3.10] item 2: a lease an earlier statement of the block took is visible to a later statement's runtime
/// predicates.
#[test]
fn leases_taken_earlier_in_a_block_are_visible() {
    let mut st = store();
    let r = tx_lq(
        &mut st,
        "TX { CALL tx.claim(ids: [#92]); MATCH (t:task {id: #92}) WHERE t.claimed EXPECT 1 SET t.estimate = 3 }",
        Params::new(),
        &ctx(),
    );
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
}

/// [F19 §12.5.6]; [50 §3.10] item 5: a write that leaves a named query unbound or on a call cycle is refused with
/// E405, the checks reading the parsed texts (keyword case and comments do not matter).
#[test]
fn writes_keep_named_queries_bound_and_acyclic() {
    let mut st = store();
    ok(
        &mut st,
        "TX { DEFINE QUERY qb() SHAPE node AS { MATCH (t:task) WHERE t IN children(#9) RETURN t } }",
    );
    ok(
        &mut st,
        "TX { DEFINE QUERY qa() SHAPE node AS { CALL qb() YIELD t RETURN t } }",
    );
    let drop = tx_lq(&mut st, "TX { DROP QUERY qb }", Params::new(), &ctx());
    assert_eq!(code(&drop), Some("E405"), "{:?}", drop.error);
    assert!(
        drop.error.as_ref().unwrap().detail.contains("QueryInvalid"),
        "{:?}",
        drop.error
    );
    let breaks = tx_lq(
        &mut st,
        "TX { DEFINE QUERY qb() AS { MATCH (n:note) RETURN n.title AS title } }",
        Params::new(),
        &ctx(),
    );
    assert_eq!(code(&breaks), Some("E405"), "{:?}", breaks.error);
    ok(
        &mut st,
        "TX { DEFINE QUERY qd() SHAPE node AS { MATCH (t:task) WHERE t IN children(#9) RETURN t } }",
    );
    ok(
        &mut st,
        "TX { DEFINE QUERY qc() SHAPE node AS { call qd() YIELD t RETURN t } }",
    );
    let cycle = tx_lq(
        &mut st,
        "TX { DEFINE QUERY qd() SHAPE node AS { call qc() YIELD t RETURN t } }",
        Params::new(),
        &ctx(),
    );
    assert_eq!(code(&cycle), Some("E405"), "{:?}", cycle.error);
    assert!(
        cycle.error.as_ref().unwrap().detail.contains("QueryCycle"),
        "{:?}",
        cycle.error
    );
    ok(
        &mut st,
        "TX { DEFINE QUERY qe() SHAPE node AS { MATCH (t:task) // CALL qe() later\n RETURN t } }",
    );
    // The definitions still run.
    let o = rows(&mut st, "CALL qa() YIELD t RETURN t");
    assert_eq!(col_nodes(&o, 0), vec![12, 14, 17]);
}

/// [RULES/status-machines] GR-019: a rule or a decision that a block creates without the owner attestation starts
/// `proposed`, and a `CREATE` that names another status is refused (E404).
#[test]
fn knowledge_creates_start_proposed() {
    let mut st = store();
    ok(&mut st, "TX { CREATE (r:rule {title: 'gr19', text: 'y'}) }");
    assert_eq!(
        one(
            &mut st,
            "MATCH (r:rule {title: 'gr19'}) RETURN toString(r.status)"
        ),
        V::text("proposed")
    );
    let named = tx_lq(
        &mut st,
        "TX { CREATE (r:rule {title: 'gr19b', text: 'y', status: 'active'}) }",
        Params::new(),
        &ctx(),
    );
    assert_eq!(code(&named), Some("E404"), "{:?}", named.error);
}

/// [LQ/errors §5.5], §5.7: the message, detail lines and help of E401, E402 and E403 are separate; E401 names each id
/// once; E402 carries the tip.
#[test]
fn refusal_payloads_follow_the_error_tables() {
    let mut st = store();
    let e401 = tx_lq(
        &mut st,
        "TX { MATCH (t:task {id: #51}) EXPECT 2 SET t.priority = 1 }",
        Params::new(),
        &ctx(),
    )
    .error
    .expect("E401");
    assert_eq!(e401.code, "E401");
    assert_eq!(e401.detail, "statement 1 matched 1 bindings, expected 2");
    assert_eq!(e401.help_text(), Some("re-read with moirai q show ids=51"));
    let e403 = tx_lq(
        &mut st,
        "TX { SET #52.priority = 1; ASSERT #52.priority = 0 ELSE 'not P0' }",
        Params::new(),
        &ctx(),
    )
    .error
    .expect("E403");
    assert_eq!(e403.detail, "statement 2: ASSERT is false");
    assert_eq!(e403.lines(), ["\"not P0\"", "nothing was written"]);
    let e402 = tx_lq(
        &mut st,
        "TX IF TARGETS '00000000000000000000000000000000' { MATCH (t:task {id: #51}) EXPECT 1 SET t.priority = 1 }",
        Params::new(),
        &ctx(),
    )
    .error
    .expect("E402");
    let tip = st.dag.live("main").and_then(|r| r.tip).expect("a tip");
    assert_eq!(e402.get("tip"), Some(&Kv::Commit(tip)));
    let moved = tx_lq(
        &mut st,
        "TX IF TIP main~1 { SET #52.priority = 2 }",
        Params::new(),
        &ctx(),
    )
    .error
    .expect("E402");
    let past = st
        .dag
        .rev_commit(
            "main~1",
            &st.rev_ctx(&st.resolve(&ctx(), false).expect("caller")),
        )
        .expect("resolves")
        .expect("a commit");
    let c8 = |s: u64| crate::value::hex(&st.dag.commits[&s].id)[..8].to_string();
    assert_eq!(
        moved.detail,
        format!(
            "main moved: IF TIP {}, the tip is {} (rev {tip})",
            c8(past),
            c8(tip)
        )
    );
}

/// [50 §3.10] item 6: `MOVE … UNDER … FIRST`, `REMOVE x.f`, `SET x.body`, `REOPEN … REASON` and an edge `DELETE`
/// compile to their operations.
#[test]
fn statement_forms_compile_to_their_operations() {
    let mut st = store();
    ok(&mut st, "TX { MOVE #95 UNDER #90 }");
    assert_eq!(
        one(&mut st, "MATCH (t {id: #95}) RETURN t.parent"),
        V::Node(Nid(90))
    );
    ok(&mut st, "TX { SET #93.estimate = 5; SET #93.body = 'b' }");
    ok(&mut st, "TX { REMOVE #93.estimate; REMOVE #93.body }");
    let o = rows(&mut st, "MATCH (t {id: #93}) RETURN t.estimate, t.body");
    assert_eq!(o.rows, vec![vec![V::Absent, V::Absent]]);
    ok(&mut st, "TX { SET #92.status = 'done' }");
    ok(&mut st, "TX { REOPEN #92 REASON 'flaky' }");
    let o = rows(
        &mut st,
        "MATCH (t {id: #92}) RETURN toString(t.status), t.reopen_count",
    );
    assert_eq!(o.rows, vec![vec![V::text("reopened"), V::Int(1)]]);
    ok(
        &mut st,
        "TX { MATCH (a {id: #14})-[e:BLOCKS]->(b {id: #17}) EXPECT 1 DELETE e }",
    );
    assert_eq!(
        one(
            &mut st,
            "MATCH (a {id: #14})-[:BLOCKS]->(b) RETURN count(*) AS n"
        ),
        V::Int(0)
    );
}
#[test]
fn i8_reopened_status_remains_an_exact_enum() {
    use crate::lq::ctx::Value as P;
    use crate::tx::{Guard, Stmt, Target};

    let mut st = store();
    ok(&mut st, "TX { SET #92.done = true }");
    let r = st.run(
        &Cmd::TxLq {
            lq: "TX { REOPEN #92 REASON 'Later work' }".into(),
            params: Params::new(),
            message: "Supplied audit message".into(),
            if_targets: None,
        },
        &Ctx {
            key: Some("lq-exact-reopen".into()),
            ..ctx()
        },
    );
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(
        st.dag.commits[&r.commit.unwrap()].message,
        "Supplied audit message"
    );
    assert_eq!(r.statements[0].targets, [Nid(92)]);
    let result = rows(
        &mut st,
        "MATCH (t:task) WHERE t.id IN [#92, #93] AND t.status IN ['open', 'reopened'] RETURN t.id, t.status, t.unfinished ORDER BY t.status",
    );
    assert_eq!(result.rows.len(), 2);
    assert_eq!(
        (result.rows[0][0].node(), result.rows[1][0].node()),
        (Some(Nid(93)), Some(Nid(92)))
    );
    let V::Enum(open) = &result.rows[0][1] else {
        panic!("expected typed open")
    };
    let V::Enum(reopened) = &result.rows[1][1] else {
        panic!("expected typed reopened")
    };
    assert_eq!((open.name.as_str(), open.rank), ("open", 0));
    assert_eq!(
        (
            reopened.name.as_str(),
            reopened.rank,
            reopened.kind.as_str(),
            reopened.field.as_str()
        ),
        ("reopened", 6, "task", "status")
    );
    assert_eq!(
        (result.rows[0][2].clone(), result.rows[1][2].clone()),
        (V::Bool(true), V::Bool(true))
    );
    assert_eq!(
        one(
            &mut st,
            "MATCH (t:task {id: #92}) WHERE t.status = 'reopened' RETURN t.reopen_count"
        ),
        V::Int(1)
    );
    assert!(
        rows(
            &mut st,
            "MATCH (t:task {id: #92}) WHERE t.status = 'open' RETURN t.id"
        )
        .rows
        .is_empty()
    );
    assert_eq!(
        one(
            &mut st,
            "MATCH (t:task {id: #92}) WHERE t.status > 'done' RETURN t.id"
        ),
        V::Node(Nid(92))
    );

    for (key, status, expected) in [
        ("guard-open", "open", Some("E401")),
        ("guard-reopened", "reopened", None),
    ] {
        let r = st.run(
            &Cmd::Tx {
                stmts: vec![Stmt::Set {
                    target: Target::Id(Nid(92)),
                    fields: vec![("title".into(), P::Text("Exact status guard".into()))],
                    incr: vec![],
                    body: None,
                    guard: Some(Guard {
                        if_status: Some(status.into()),
                        ..Guard::default()
                    }),
                }],
                message: String::new(),
            },
            &Ctx {
                key: Some(key.into()),
                ..ctx()
            },
        );
        assert_eq!(code(&r), expected, "{:?}", r.error);
    }
}

fn i8_b_store() -> Store {
    crate::suite::S::base().st
}

fn i8_b_run(st: &mut Store, text: &str, key: &str) -> Reply {
    tx_lq(
        st,
        text,
        Params::new(),
        &Ctx {
            key: Some(key.into()),
            ..ctx()
        },
    )
}

fn i8_b_refused(
    st: &mut Store,
    text: &str,
    key: &str,
    code: &str,
    statement: Option<i64>,
) -> crate::err::Refusal {
    let snap = st.snapshot("main", Some(st.commit_seq));
    let runtime = st.runtime();
    let feed = st.feed.rows.clone();
    let reply = i8_b_run(st, text, key);
    assert_eq!(reply.outcome, Outcome::Refused, "{text}");
    let error = reply.error.unwrap();
    assert_eq!(error.code, code, "{error:?}");
    if let Some(i) = statement {
        assert_eq!(error.get("statement"), Some(&Kv::Int(i)), "{error:?}");
    }
    assert_eq!(st.snapshot("main", Some(st.commit_seq)), snap);
    assert_eq!(st.runtime(), runtime);
    assert_eq!(st.feed.rows, feed);
    error
}

fn i8_b_digest(st: &Store, ids: &[u32]) -> [u8; 16] {
    let mut bindings: Vec<_> = ids
        .iter()
        .map(|&id| st.alloc.uids[&Nid(id)].0.to_vec())
        .collect();
    bindings.sort();
    super::super::txrun::digest(&[(1, bindings)])
}

fn i8_b_assert_events(reply: &Reply, ids: &[u32]) {
    use crate::state::{Aspect, KState, KVal, Key};
    use crate::value::Value;

    let pair = |status: &str, resolution: &str| {
        KState::Plain(Some(KVal::Status {
            status: status.into(),
            resolution: resolution.into(),
        }))
    };
    for &id in ids {
        let n = Nid(id);
        assert_eq!(
            reply.diff.get(&Key::Node(n, Aspect::Status)),
            Some(&(pair("done", "completed"), pair("reopened", "none"))),
            "status pair for {n}"
        );
        assert_eq!(
            reply
                .diff
                .get(&Key::Node(n, Aspect::Counter("reopen_count".into()))),
            Some(&(
                KState::ABSENT,
                KState::Plain(Some(KVal::Value(Value::Counter(1))))
            )),
            "one reopen increment for {n}"
        );
    }
    assert_eq!(
        reply
            .diff
            .keys()
            .filter(|k| matches!(k, Key::Node(_, Aspect::Status | Aspect::Counter(_))))
            .count(),
        ids.len() * 2,
        "only selected tasks have status or counter changes"
    );
}

#[test]
fn i8_reopen_overlap_checks_every_reason_per_mutation() {
    let mut st = i8_b_store();
    ok(
        &mut st,
        "TX {
        CREATE (c:task {title: 'Child'}); CREATE (p:task {title: 'Parent'});
        MOVE c UNDER p; SET c.done = true; SET p.done = true;
        CREATE (first:note {title: 'First review'}); CREATE (last:note {title: 'Second review'})
    }",
    );
    let matches =
        "MATCH (t:task), (copy:note) WHERE t.id IN [#1, #2] AND copy.id IN [#3, #4] EXPECT 4";
    let good = "CASE WHEN t.id = #1 THEN copy.title ELSE toString(copy.id) END";
    let block = format!("TX {{ {matches} REOPEN t REASON {good} }}");
    let mut success = st.clone();
    let reply = i8_b_run(&mut success, &block, "overlap");
    assert_eq!(reply.outcome, Outcome::Ok, "{:?}", reply.error);
    // The notes are explicit inputs to the reason expressions. Only the tasks get effects.
    assert_eq!(
        reply.statements[0].targets,
        [Nid(1), Nid(2), Nid(3), Nid(4)]
    );
    i8_b_assert_events(&reply, &[1, 2]);

    // The first and last rows each refer to a task also present in another row.
    for (task, note, key) in [(1, 3, "bad-first"), (2, 4, "bad-last")] {
        let text = format!(
            "TX {{ {matches} REOPEN t REASON CASE WHEN t.id = #{task} AND copy.id = #{note} THEN '' ELSE {good} END }}"
        );
        let e = i8_b_refused(&mut st, &text, key, "E404", Some(1));
        assert_eq!(e.detail, "REOPEN needs a reason (DR-005)");
    }

    for (separator, key, index) in [("", "later-clause", 1), (";", "later-statement", 2)] {
        let text = format!(
            "TX {{ {matches} REOPEN t REASON {good} {separator} REOPEN #2 REASON 'Again' }}"
        );
        let e = i8_b_refused(&mut st, &text, key, "E404", Some(index));
        assert!(e.detail.contains("no transition reopened -> open"), "{e}");
    }
}

#[test]
fn i8_reopen_clause_boundary_retains_explicit_match_and_targets_digest() {
    use crate::state::{Aspect, KState, KVal, Key};
    use crate::value::Value;

    let mut st = i8_b_store();
    let setup = ok(
        &mut st,
        "TX {
        CREATE (p:task {title: 'Original parent'});
        CREATE (a:task {title: 'First child'}) UNDER p;
        CREATE (b:task {title: 'Second child'}) UNDER p;
        CREATE (q:task {title: 'New parent'});
        SET a.done = true; SET b.done = true; SET p.done = true; SET q.done = true
    }",
    );
    let tip = setup.commit.unwrap();
    let body = "MATCH (t:task) WHERE t.id IN [#2, #3] EXPECT 2
        SET t.title = toString(#1.status)
        REOPEN t REASON t.title
        SET t.abstract = toString(t.status)";
    let e = i8_b_refused(
        &mut st,
        &format!("TX {{ {} }}", body.replace("EXPECT 2", "EXPECT 3")),
        "bad-expect",
        "E401",
        Some(1),
    );
    assert_eq!(e.get("matched"), Some(&Kv::Int(2)));

    let digest = i8_b_digest(&st, &[2, 3]);
    let dry_text = format!("TX {{ {body} }} DRY");
    let snap = st.snapshot("main", Some(tip));
    let runtime = st.runtime();
    let feed = st.feed.rows.clone();
    let dry = i8_b_run(&mut st, &dry_text, "dry-original");
    assert_eq!(dry.outcome, Outcome::Dry, "{:?}", dry.error);
    assert_eq!(dry.targets, Some(digest));
    assert_eq!(dry.statements[0].targets, [Nid(1), Nid(2), Nid(3)]);
    let text_value = |s: &str| KState::Plain(Some(KVal::Value(Value::Text(s.into()))));
    for id in [Nid(2), Nid(3)] {
        assert_eq!(
            dry.diff[&Key::Node(id, Aspect::Field("title".into()))].1,
            text_value("done"),
            "the prefix reads the same closed parent for {id}"
        );
        assert_eq!(
            dry.diff[&Key::Node(id, Aspect::Field("abstract".into()))].1,
            text_value("reopened"),
            "the suffix sees the new status for {id}"
        );
    }
    i8_b_assert_events(&dry, &[1, 2, 3]);
    assert_eq!(st.snapshot("main", Some(tip)), snap);
    assert_eq!(st.runtime(), runtime);
    assert_eq!(st.feed.rows, feed);

    let hex = crate::value::hex(&digest);
    let write_text = format!("TX IF TARGETS '{hex}' {{ {body} }}");
    let mut original = st.clone();
    let written = i8_b_run(&mut original, &write_text, "write-original");
    assert_eq!(written.outcome, Outcome::Ok, "{:?}", written.error);
    assert_eq!((written.targets, written.diff), (dry.targets, dry.diff));

    let moved = ok(&mut st, "TX { MOVE #2 UNDER #4; MOVE #3 UNDER #4 }");
    assert_eq!(moved.diff.len(), 2);
    assert!(
        moved
            .diff
            .keys()
            .all(|k| matches!(k, Key::Node(_, Aspect::Hierarchy)))
    );
    let changed = i8_b_run(&mut st, &dry_text, "dry-moved");
    assert_eq!(changed.outcome, Outcome::Dry, "{:?}", changed.error);
    assert_eq!(changed.targets, Some(digest));
    assert_eq!(changed.statements[0].targets, [Nid(2), Nid(3), Nid(4)]);
    i8_b_assert_events(&changed, &[2, 3, 4]);
    let stale = format!("TX IF TIP s{tip} IF TARGETS '{hex}' {{ {body} }}");
    i8_b_refused(&mut st, &stale, "stale-tip", "E402", None);
    let written = i8_b_run(&mut st, &write_text, "write-moved");
    assert_eq!(written.outcome, Outcome::Ok, "{:?}", written.error);
    assert_eq!(
        (written.targets, written.diff),
        (changed.targets, changed.diff)
    );
}

#[test]
fn i8_reopen_mixed_match_keeps_row_order_inside_ordinary_spans() {
    let mut st = i8_b_store();
    ok(
        &mut st,
        "TX {
        CREATE (p:task {title: 'Parent'});
        CREATE (a:task {title: 'A'}) UNDER p; CREATE (b:task {title: 'B'}) UNDER p;
        SET a.done = true; SET b.done = true; SET p.done = true;
        CREATE (sentinel:task {title: 'Sentinel', estimate: 0});
        CREATE (c:task {title: 'Ordinary C'}); CREATE (d:task {title: 'Ordinary D'});
        CREATE (ordinary:task {title: 'Ordinary sentinel', estimate: 0})
    }",
    );
    let reply = i8_b_run(
        &mut st,
        "TX {
        MATCH (t:task) WHERE t.id IN [#2, #3] EXPECT 2
            SET t.estimate = #4.estimate
            SET #4.estimate = #4.estimate + 10
            REOPEN t REASON toString(t.estimate)
            SET t.title = toString(#4.estimate), t.abstract = toString(t.status)
            SET #4.estimate = #4.estimate + 10;
        MATCH (u:task) WHERE u.id IN [#5, #6] EXPECT 2
            SET u.estimate = #7.estimate
            SET #7.estimate = #7.estimate + 10
    }",
        "mixed-spans",
    );
    assert_eq!(reply.outcome, Outcome::Ok, "{:?}", reply.error);
    let observed = rows(
        &mut st,
        "MATCH (t:task) WHERE t.id IN [#2, #3] RETURN t.estimate, t.title, t.abstract ORDER BY t.id",
    );
    assert_eq!(
        observed.rows,
        [
            vec![V::Int(0), V::text("20"), V::text("reopened")],
            vec![V::Int(10), V::text("30"), V::text("reopened")],
        ]
    );
    assert_eq!(
        one(&mut st, "MATCH (s:task {id: #4}) RETURN s.estimate"),
        V::Int(40)
    );
    let ordinary = rows(
        &mut st,
        "MATCH (t:task) WHERE t.id IN [#5, #6, #7] RETURN t.estimate ORDER BY t.id",
    );
    assert_eq!(
        ordinary.rows,
        [vec![V::Int(0)], vec![V::Int(10)], vec![V::Int(20)]]
    );
    i8_b_assert_events(&reply, &[1, 2, 3]);
}

#[test]
fn i8_reopen_standalone_batches_an_exported_v10_list() {
    let mut st = i8_b_store();
    ok(
        &mut st,
        "TX {
        CREATE (c:task {title: 'Child'});
        CREATE (p:task {title: 'Parent'});
        CREATE (g:task {title: 'Grandparent'});
        MOVE c UNDER p; MOVE p UNDER g;
        SET c.done = true; SET p.done = true; SET g.done = true;
        CREATE (a:note {title: 'First copy'}); CREATE (b:note {title: 'Second copy'});
        CREATE (d:task {title: 'Separate task'}); SET d.done = true
    }",
    );
    // The separate task has to be reopened explicitly. The child's ancestor walk cannot select it.
    let body = "MATCH (t:task), (copy:note) WHERE t.id IN [#1, #2, #6] AND copy.id IN [#4, #5]
        EXPECT 6 SET t.estimate = 1; REOPEN t REASON 'review'";
    let e = i8_b_refused(
        &mut st,
        &format!("TX {{ {} }}", body.replace("EXPECT 6", "EXPECT 7")),
        "list-bad-expect",
        "E401",
        Some(1),
    );
    assert_eq!(e.get("matched"), Some(&Kv::Int(6)));
    let dry = i8_b_run(&mut st, &format!("TX {{ {body} }} DRY"), "dry-list");
    assert_eq!(dry.outcome, Outcome::Dry, "{:?}", dry.error);

    let digest = i8_b_digest(&st, &[1, 2, 6]);
    assert_eq!(dry.targets, Some(digest));
    assert_eq!(dry.statements.len(), 2);
    assert_eq!(
        (
            dry.statements[0].index,
            dry.statements[0].targets.as_slice()
        ),
        (1, &[Nid(1), Nid(2), Nid(6)][..])
    );
    assert_eq!(
        (
            dry.statements[1].index,
            dry.statements[1].targets.as_slice()
        ),
        (2, &[Nid(1), Nid(2), Nid(3), Nid(6)][..])
    );
    assert_eq!(dry.diff.len(), 11);
    i8_b_assert_events(&dry, &[1, 2, 3, 6]);

    let hex = crate::value::hex(&digest);
    let written = i8_b_run(
        &mut st,
        &format!("TX IF TARGETS '{hex}' {{ {body} }}"),
        "write-list",
    );
    assert_eq!(written.outcome, Outcome::Ok, "{:?}", written.error);
    assert_eq!(written.targets, Some(digest));
    assert_eq!(written.statements, dry.statements);
    assert_eq!(written.diff, dry.diff);
}

#[test]
fn i8_reopen_barrier_keeps_delete_dedup_at_statement_scope() {
    use crate::state::{Aspect, KState, Key};

    let mut st = i8_b_store();
    ok(
        &mut st,
        "TX {
        CREATE (a:task {title: 'Blocker'}); CREATE (b:task {title: 'Blocked'});
        CREATE (a)-[:BLOCKS]->(b);
        CREATE (c:task {title: 'First done'}); CREATE (d:task {title: 'Second done'});
        SET c.done = true; SET d.done = true
    }",
    );
    let body = "MATCH (a:task)-[e:BLOCKS]->(b:task), (t:task)
        WHERE a.id = #1 AND b.id = #2 AND t.id IN [#3, #4] EXPECT 2
        DELETE e REOPEN t REASON 'Review' DELETE e";
    let e = i8_b_refused(
        &mut st,
        &format!("TX {{ {body}; DELETE e }}"),
        "delete-next-statement",
        "not_found",
        None,
    );
    assert_eq!(e.exit, 3);
    assert_eq!(e.get("what"), Some(&Kv::Str("edge".into())));
    let reply = i8_b_run(
        &mut st,
        &format!("TX {{ {body} }}"),
        "delete-same-statement",
    );
    assert_eq!(reply.outcome, Outcome::Ok, "{:?}", reply.error);
    let edges: Vec<_> = reply
        .diff
        .iter()
        .filter(|(k, _)| matches!(k, Key::Node(_, Aspect::Edge(_))))
        .collect();
    assert_eq!(edges.len(), 1);
    let (Key::Node(src, Aspect::Edge(edge)), (old, new)) = edges[0] else {
        panic!("expected edge diff")
    };
    assert_eq!(
        (*src, edge.kind.as_str(), edge.dst),
        (Nid(1), "blocks", Nid(2))
    );
    assert_ne!(*old, KState::ABSENT);
    assert_eq!(*new, KState::ABSENT);
    i8_b_assert_events(&reply, &[3, 4]);
}
