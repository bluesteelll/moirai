//! The I36′ witness for WP-92: claims, markers and lease state are never versioned or exported
//! ([F13 §3.4] I36′). The witness shows the positive over a view whose runtime tables hold markers, claims and
//! leases, and the negative over hand-built canonical keys whose class codes lie outside the versioned key
//! vocabulary.

use super::*;
use crate::canon::{self, CKey, CVal};
use crate::lease::LeaseKind;
use crate::markers::MKind;
use crate::value::Uid;

#[test]
fn runtime_tables_introduce_no_canonical_key_class() {
    use crate::state::Alloc;

    let mut s = S::base();
    s.ok(tx(vec![task("a", "first"), task("b", "second")]), orch());
    s.ok(tx(vec![set(1, &[("status", t("done"))])]), orch());
    s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(2))],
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

    let runtime = s.st.runtime();
    assert!(
        runtime
            .markers
            .iter()
            .any(|row| row.marker.kind == MKind::Settled),
        "runtime markers hold a settled marker"
    );
    assert!(
        runtime.leases.iter().any(|row| {
            row.lease.task == Some(Nid(2))
                && row.lease.branch == "main"
                && row.lease.kind == LeaseKind::Task
                && row.live.is_live()
        }),
        "runtime leases hold a live task lease"
    );
    assert!(
        runtime.leases.iter().any(|row| {
            row.lease.task.is_none()
                && row.lease.kind == LeaseKind::Role
                && row.lease.role == "orchestrator"
                && row.live.is_live()
        }),
        "runtime leases hold the orchestrator role lease"
    );

    let tip = s.st.dag.live("main").unwrap().tip;
    let state = s.st.dag.state_at(tip, &s.st.alloc);
    let cs = canon::canonical_state(&state, &|id| s.st.alloc.uid(id));
    assert!(!cs.is_empty(), "the canonical state is non-empty");
    assert!(
        canon::i36p_runtime_not_canonical(&cs),
        "a canonical state with runtime state in its view has no runtime key class"
    );

    let node_key = |class: u8| CKey::Node {
        uid: Uid([0u8; 16]),
        class,
        name: String::new(),
        dst: None,
        disc: None,
    };
    let schema_key = |class: u8| CKey::Schema {
        class,
        key: vec!["policy".into()],
    };
    let state_of = |key: CKey| {
        let mut cs = canon::Cs::new();
        cs.insert(key, CVal::Plain(vec![1]));
        cs
    };

    let outside_node = state_of(node_key(9));
    assert!(
        !canon::i36p_runtime_not_canonical(&outside_node),
        "a node key class outside 1-8 is rejected"
    );
    let outside_schema = state_of(schema_key(7));
    assert!(
        !canon::i36p_runtime_not_canonical(&outside_schema),
        "a schema key class outside 1-6 is rejected"
    );

    let boundary = {
        let mut cs = canon::Cs::new();
        cs.insert(node_key(8), CVal::Plain(vec![1]));
        cs.insert(schema_key(6), CVal::Plain(vec![1]));
        cs
    };
    assert!(
        canon::i36p_runtime_not_canonical(&boundary),
        "the boundary classes 8 and 6 are in the vocabulary"
    );
    assert!(!canon::i36p_runtime_not_canonical(&state_of(node_key(0))));
    assert!(!canon::i36p_runtime_not_canonical(&state_of(node_key(9))));
    assert!(!canon::i36p_runtime_not_canonical(&state_of(schema_key(0))));
    assert!(!canon::i36p_runtime_not_canonical(&state_of(schema_key(7))));
}
