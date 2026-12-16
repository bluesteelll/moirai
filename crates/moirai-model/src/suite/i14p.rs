//! The I14′ witness for WP-92: an idempotency key is bound to the payload hash and the branch of the entry it hits
//! ([F13 §3.4] I14′). The witness drives `idem::Table::lookup` over one recorded entry and shows, for both the
//! positive and the negative cases, that `inv::i14p_key_binding` accepts the lookup's decision: an own-branch hit
//! and an absorbed-branch hit replay, a different payload and an unabsorbed other branch are refused E408 at exit 9.

use crate::clock::Hlc;
use crate::idem::{Entry, Lookup, Recorded, Table, Windows, explicit_key};

#[test]
fn i14p_key_binding_binds_key_to_payload_and_branch() {
    let mut hlc = Hlc::default();
    let at = hlc.commit(1_000_000);
    let key = explicit_key("k");
    let payload = [1u8; 16];
    let windows = Windows {
        retention_ms: 3_600_000,
        default_ms: 60_000,
    };
    let wall_ms = 1_000_000;
    let mut table = Table::default();
    table.record(
        key,
        Entry {
            payload,
            ref_id: 0,
            branch: "main".into(),
            commit: Some((1, 1)),
            default_key: false,
            append_hlc: at,
            key_text: Some("k".into()),
            result: Recorded::default(),
        },
    );
    let not_absorbed = |_: u32, _: u64| false;
    let absorbed = |rid: u32, rs: u64| rid == 0 && rs == 1;

    // Positive: row 2, the hit is on the entry's own branch.
    assert!(
        matches!(
            table.lookup(
                &key,
                &payload,
                Some(0),
                wall_ms,
                &hlc,
                windows,
                &not_absorbed
            ),
            Lookup::Replay(_)
        ),
        "I14′ own branch: the lookup replays"
    );
    assert!(
        crate::inv::i14p_key_binding(
            &table,
            &key,
            &payload,
            Some(0),
            wall_ms,
            &hlc,
            windows,
            &not_absorbed
        )
        .is_ok(),
        "I14′ own branch: the binding accepts the replay"
    );

    // Positive: row 3, the caller's branch has absorbed the entry's (ref_id, ref_seq).
    assert!(
        matches!(
            table.lookup(&key, &payload, Some(1), wall_ms, &hlc, windows, &absorbed),
            Lookup::Replay(_)
        ),
        "I14′ absorbed branch: the lookup replays"
    );
    assert!(
        crate::inv::i14p_key_binding(
            &table,
            &key,
            &payload,
            Some(1),
            wall_ms,
            &hlc,
            windows,
            &absorbed
        )
        .is_ok(),
        "I14′ absorbed branch: the binding accepts the replay"
    );

    // Negative: row 4, the key is presented with a different payload hash.
    let other = [2u8; 16];
    match table.lookup(&key, &other, Some(0), wall_ms, &hlc, windows, &not_absorbed) {
        Lookup::Mismatch(r) => assert_eq!(
            (r.code.as_str(), r.exit),
            ("E408", 9),
            "I14′ different payload: E408 at exit 9"
        ),
        decision => panic!("I14′ different payload: expected Mismatch, got {decision:?}"),
    }
    assert!(
        crate::inv::i14p_key_binding(
            &table,
            &key,
            &other,
            Some(0),
            wall_ms,
            &hlc,
            windows,
            &not_absorbed
        )
        .is_ok(),
        "I14′ different payload: the refusal is the binding's enforcement"
    );

    // Negative: row 5, the key is presented on another branch that has not absorbed the entry.
    match table.lookup(
        &key,
        &payload,
        Some(1),
        wall_ms,
        &hlc,
        windows,
        &not_absorbed,
    ) {
        Lookup::Mismatch(r) => assert_eq!(
            (r.code.as_str(), r.exit),
            ("E408", 9),
            "I14′ unabsorbed other branch: E408 at exit 9"
        ),
        decision => panic!("I14′ unabsorbed other branch: expected Mismatch, got {decision:?}"),
    }
    assert!(
        crate::inv::i14p_key_binding(
            &table,
            &key,
            &payload,
            Some(1),
            wall_ms,
            &hlc,
            windows,
            &not_absorbed
        )
        .is_ok(),
        "I14′ unabsorbed other branch: the refusal is the binding's enforcement"
    );
}
