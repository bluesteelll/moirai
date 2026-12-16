//! Witness for `alloc::allocate` ([F13 §3.1] I1): a new uid takes `next_id`, a known uid reuses its `#N`
//! through the store-wide `UIDX`, a deleted `#N` is never reused, a uid bound to two `#N`s is rejected, and a full
//! id space refuses with `id_space_exhausted`.

use super::*;
use crate::alloc::allocate;
use crate::api::AllocTable;
use crate::links::Landing;
use crate::state::{Creator, Tomb};
use crate::value::{Nid, Uid};
use std::collections::BTreeMap;

#[test]
fn allocate_reuses_known_uid_takes_next_id_and_rejects_two_n_for_one_uid() {
    let mut s = S::base();
    assert_eq!(s.st.next_id, 1, "I1 allocate: fresh store next_id is 1");
    assert!(
        s.st.alloc.rows.is_empty(),
        "I1 allocate: fresh ALLOC is empty"
    );
    assert!(
        s.st.alloc.uidx.is_empty(),
        "I1 allocate: fresh UIDX is empty"
    );
    assert!(
        s.st.alloc.uids.is_empty(),
        "I1 allocate: fresh allocation mirror is empty"
    );
    let ctx = orch_on("main");
    let caller =
        s.st.resolve(&ctx, false)
            .unwrap_or_else(|error| panic!("I1 allocate: resolve main: {error}"));
    let tip =
        s.st.dag
            .live("main")
            .expect("I1 allocate: main is live at base")
            .tip;

    // 1. A new uid takes next_id; create registers the node at that #N without a second allocation.
    let u_a = Uid([0xA1; 16]);
    let mut cand1 = s.st.file_cand(&caller, tip);
    assert_eq!(
        cand1.next_id, s.st.next_id,
        "I1 allocate: a fresh candidate is seeded from the store's next_id"
    );
    assert!(
        cand1.new_alloc.is_empty(),
        "I1 allocate: a fresh candidate has allocated nothing"
    );
    let n_a = allocate(&mut cand1, &s.st.alloc.uidx, u_a)
        .unwrap_or_else(|error| panic!("I1 allocate: first allocation refused: {error}"));
    assert_eq!(n_a, Nid(1), "I1 allocate: a new uid takes next_id");
    assert_eq!(
        n_a,
        Nid(s.st.next_id),
        "I1 allocate: a new uid takes the store's next_id"
    );
    assert_eq!(
        cand1.next_id, 2,
        "I1 allocate: allocation advances the candidate's next_id"
    );
    assert_eq!(
        cand1.new_alloc.get(&Nid(1)).map(|(u, _)| *u),
        Some(u_a),
        "I1 allocate: the new allocation is recorded in the candidate"
    );
    assert_eq!(
        cand1.new_alloc.len(),
        1,
        "I1 allocate: one new allocation recorded for the first uid"
    );
    let created = cand1
        .create(&s.st.alloc.uidx, u_a, "task")
        .unwrap_or_else(|error| panic!("I1 allocate: create refused: {error}"));
    assert_eq!(
        created, n_a,
        "I1 allocate: create registers the node at the allocated #N without a second allocation"
    );
    assert_eq!(
        cand1.next_id, 2,
        "I1 allocate: create does not allocate a second #N"
    );
    assert_eq!(
        cand1.new_alloc.len(),
        1,
        "I1 allocate: create adds no second binding"
    );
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
    let (_reply, seq1) =
        s.st.land_file(landing, cand1, tip, "", 0)
            .unwrap_or_else(|error| panic!("I1 allocate: land 1 refused: {error}"));
    let seq1 = seq1.expect("I1 allocate: the first allocation lands a commit");
    assert_eq!(
        s.st.next_id, 2,
        "I1 allocate: landing raises the store's next_id"
    );
    assert_eq!(
        s.st.alloc.uidx.get(&u_a),
        Some(&Nid(1)),
        "I1 allocate: UIDX binds u_a to #1"
    );
    assert_eq!(
        s.st.alloc.rows[&Nid(1)].0,
        u_a,
        "I1 allocate: the ALLOC row names u_a"
    );
    assert_eq!(
        s.st.alloc.uids[&Nid(1)],
        u_a,
        "I1 allocate: the allocation mirror binds #1 to u_a"
    );
    assert!(
        crate::inv::i1_ids_unique(&s.st.alloc, s.st.next_id).is_ok(),
        "I1 allocate: I1 holds after the first landing"
    );

    // 2. A known uid reuses its #N through the store-wide UIDX; a new uid takes the next #N.
    let mut cand2 = s.st.file_cand(&caller, Some(seq1));
    assert_eq!(
        cand2.next_id, 2,
        "I1 allocate: a candidate over the landed store starts at its next_id"
    );
    assert!(
        cand2.new_alloc.is_empty(),
        "I1 allocate: a fresh candidate has no own allocation, so a hit can only come from the UIDX"
    );
    let reused = allocate(&mut cand2, &s.st.alloc.uidx, u_a)
        .unwrap_or_else(|error| panic!("I1 allocate: known-uid allocation refused: {error}"));
    assert_eq!(
        reused, n_a,
        "I1 allocate: a known uid reuses its #N through the store-wide UIDX"
    );
    assert_eq!(reused, Nid(1), "I1 allocate: the known uid's #N is #1");
    assert_eq!(
        cand2.next_id, 2,
        "I1 allocate: reusing a known uid does not advance next_id"
    );
    assert!(
        cand2.new_alloc.is_empty(),
        "I1 allocate: reusing a known uid adds no second binding"
    );
    assert_eq!(
        s.st.alloc.rows[&Nid(1)].0,
        u_a,
        "I1 allocate: the store's row for #1 still names u_a"
    );
    let u_b = Uid([0xB2; 16]);
    let n_b = allocate(&mut cand2, &s.st.alloc.uidx, u_b)
        .unwrap_or_else(|error| panic!("I1 allocate: second new-uid allocation refused: {error}"));
    assert_eq!(n_b, Nid(2), "I1 allocate: a new uid takes next_id (2)");
    assert_eq!(
        n_b,
        Nid(s.st.next_id),
        "I1 allocate: the new uid takes the store's next_id"
    );
    assert_eq!(
        cand2.next_id, 3,
        "I1 allocate: the new allocation advances the candidate's next_id"
    );
    assert_eq!(
        cand2.new_alloc.len(),
        1,
        "I1 allocate: exactly one new allocation recorded"
    );
    assert_eq!(
        cand2.new_alloc.get(&Nid(2)).map(|(u, _)| *u),
        Some(u_b),
        "I1 allocate: the new allocation is Nid(2) to u_b"
    );
    let created_b = cand2
        .create(&s.st.alloc.uidx, u_b, "task")
        .unwrap_or_else(|error| panic!("I1 allocate: create u_b refused: {error}"));
    assert_eq!(created_b, Nid(2), "I1 allocate: create registers u_b at #2");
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
    let (_reply, seq2) =
        s.st.land_file(landing, cand2, Some(seq1), "", 0)
            .unwrap_or_else(|error| panic!("I1 allocate: land 2 refused: {error}"));
    let seq2 = seq2.expect("I1 allocate: the second allocation lands a commit");
    assert_eq!(s.st.next_id, 3, "I1 allocate: the store's next_id is 3");
    assert_eq!(
        s.st.alloc.rows[&Nid(1)].0,
        u_a,
        "I1 allocate: ALLOC binds #1 to u_a"
    );
    assert_eq!(
        s.st.alloc.rows[&Nid(2)].0,
        u_b,
        "I1 allocate: ALLOC binds #2 to u_b"
    );
    assert_eq!(
        s.st.alloc.uidx.get(&u_a),
        Some(&Nid(1)),
        "I1 allocate: UIDX binds u_a to #1"
    );
    assert_eq!(
        s.st.alloc.uidx.get(&u_b),
        Some(&Nid(2)),
        "I1 allocate: UIDX binds u_b to #2"
    );
    assert!(
        crate::inv::i1_ids_unique(&s.st.alloc, s.st.next_id).is_ok(),
        "I1 allocate: I1 holds after the second landing"
    );

    // 3. A deleted #N keeps its allocation and is never reused for a new uid.
    let mut cand3 = s.st.file_cand(&caller, Some(seq2));
    assert!(
        cand3.st.nodes[&Nid(1)].live(),
        "I1 allocate: #1 is live before the deletion"
    );
    cand3
        .st
        .nodes
        .get_mut(&Nid(1))
        .expect("I1 allocate: #1 is in the candidate state")
        .tomb = Some(Tomb {
        reason: None,
        replaced_by: None,
    });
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
    let (_reply, seq3) =
        s.st.land_file(landing, cand3, Some(seq2), "", 0)
            .unwrap_or_else(|error| panic!("I1 allocate: land 3 refused: {error}"));
    let seq3 = seq3.expect("I1 allocate: the deletion lands a commit");
    assert_eq!(
        s.st.next_id, 3,
        "I1 allocate: deleting a #N does not change next_id"
    );
    assert_eq!(
        s.st.alloc.rows[&Nid(1)].0,
        u_a,
        "I1 allocate: the deleted #1 keeps its ALLOC row"
    );
    assert_eq!(
        s.st.alloc.uidx.get(&u_a),
        Some(&Nid(1)),
        "I1 allocate: the deleted #1 keeps its UIDX row"
    );
    let mut cand4 = s.st.file_cand(&caller, Some(seq3));
    let u_c = Uid([0xC3; 16]);
    let n_c = allocate(&mut cand4, &s.st.alloc.uidx, u_c)
        .unwrap_or_else(|error| panic!("I1 allocate: third new-uid allocation refused: {error}"));
    assert_eq!(
        n_c,
        Nid(3),
        "I1 allocate: a new uid takes next_id (3) after the deletion"
    );
    assert_eq!(
        n_c,
        Nid(s.st.next_id),
        "I1 allocate: the new uid takes the store's next_id (3)"
    );
    assert_ne!(
        n_c, n_a,
        "I1 allocate: the deleted #1 is not reused for a new uid"
    );
    assert_eq!(
        cand4.next_id, 4,
        "I1 allocate: the new allocation advances next_id to 4"
    );
    assert_eq!(
        cand4.new_alloc.len(),
        1,
        "I1 allocate: exactly one new allocation recorded for u_c"
    );
    assert_eq!(
        cand4.new_alloc.get(&Nid(3)).map(|(u, _)| *u),
        Some(u_c),
        "I1 allocate: the new allocation is Nid(3) to u_c"
    );
    let own = allocate(&mut cand4, &s.st.alloc.uidx, u_a).unwrap_or_else(|error| {
        panic!("I1 allocate: deleted known-uid allocation refused: {error}")
    });
    assert_eq!(
        own,
        Nid(1),
        "I1 allocate: a known uid's own deleted #N is still its #N"
    );
    assert_eq!(
        cand4.new_alloc.len(),
        1,
        "I1 allocate: reusing the known uid's deleted #N records no new allocation"
    );
    assert!(
        !cand4.new_alloc.contains_key(&Nid(1)),
        "I1 allocate: the deleted #1 is not re-bound in the candidate"
    );
    let created_c = cand4
        .create(&s.st.alloc.uidx, u_c, "task")
        .unwrap_or_else(|error| panic!("I1 allocate: create u_c refused: {error}"));
    assert_eq!(created_c, Nid(3), "I1 allocate: create registers u_c at #3");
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
    let (_reply, seq4) =
        s.st.land_file(landing, cand4, Some(seq3), "", 0)
            .unwrap_or_else(|error| panic!("I1 allocate: land 4 refused: {error}"));
    let seq4 = seq4.expect("I1 allocate: the third allocation lands a commit");
    assert_eq!(s.st.next_id, 4, "I1 allocate: the store's next_id is 4");
    assert_eq!(
        s.st.alloc.rows[&Nid(1)].0,
        u_a,
        "I1 allocate: ALLOC binds #1 to u_a"
    );
    assert_eq!(
        s.st.alloc.rows[&Nid(2)].0,
        u_b,
        "I1 allocate: ALLOC binds #2 to u_b"
    );
    assert_eq!(
        s.st.alloc.rows[&Nid(3)].0,
        u_c,
        "I1 allocate: ALLOC binds #3 to u_c"
    );
    assert_eq!(
        s.st.alloc.uidx.get(&u_a),
        Some(&Nid(1)),
        "I1 allocate: UIDX binds u_a to #1"
    );
    assert_eq!(
        s.st.alloc.uidx.get(&u_b),
        Some(&Nid(2)),
        "I1 allocate: UIDX binds u_b to #2"
    );
    assert_eq!(
        s.st.alloc.uidx.get(&u_c),
        Some(&Nid(3)),
        "I1 allocate: UIDX binds u_c to #3"
    );
    assert!(
        crate::inv::i1_ids_unique(&s.st.alloc, s.st.next_id).is_ok(),
        "I1 allocate: I1 holds after the deletion and the third allocation"
    );

    // 4. Negative: a table binding one uid to two #Ns is rejected by the invariant predicate.
    let shared = Uid([0xD4; 16]);
    let mut rows = BTreeMap::new();
    rows.insert(Nid(1), (shared, Creator::default(), String::new(), 0));
    rows.insert(Nid(2), (shared, Creator::default(), String::new(), 0));
    let mut uidx = BTreeMap::new();
    uidx.insert(shared, Nid(1));
    let mut uids = BTreeMap::new();
    uids.insert(Nid(1), shared);
    uids.insert(Nid(2), shared);
    let shared_table = AllocTable { rows, uidx, uids };
    assert!(
        crate::inv::i1_ids_unique(&shared_table, 3).is_err(),
        "I1 allocate: a uid bound to two #Ns is rejected"
    );

    // 5. Negative: allocate itself refuses a new uid at a full id space with id_space_exhausted.
    let mut full = s.st.file_cand(&caller, Some(seq4));
    full.next_id = u32::MAX;
    let rows_before = s.st.alloc.rows.len();
    let uidx_before = s.st.alloc.uidx.len();
    let u_d = Uid([0xE5; 16]);
    let err = allocate(&mut full, &s.st.alloc.uidx, u_d)
        .expect_err("I1 allocate: a full id space refuses a new uid");
    assert_eq!(
        err.code, "id_space_exhausted",
        "I1 allocate: a full id space refuses with id_space_exhausted"
    );
    assert_eq!(
        full.next_id,
        u32::MAX,
        "I1 allocate: a refused allocation does not advance next_id"
    );
    assert!(
        full.new_alloc.is_empty(),
        "I1 allocate: a refused allocation records nothing"
    );
    assert_eq!(
        s.st.alloc.rows.len(),
        rows_before,
        "I1 allocate: a refused allocation leaves ALLOC unchanged"
    );
    assert_eq!(
        s.st.alloc.uidx.len(),
        uidx_before,
        "I1 allocate: a refused allocation leaves UIDX unchanged"
    );
}
