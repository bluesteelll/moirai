//! Allocation of a `#N` for a uid under the store-wide `UIDX` and `next_id` ([F13 §3.1] I1): the module-level
//! entry point over the model's one allocation implementation, [`FileCand::number`].

use crate::err::Res;
use crate::links::FileCand;
use crate::value::{Nid, Uid};
use std::collections::BTreeMap;

/// Allocates the `#N` of `u` on the candidate `cand` against the store-wide `UIDX` (`uidx`, `store.alloc.uidx`):
/// a uid the store already knows, on any branch, takes that uid's `#N`; a uid this candidate already allocated
/// takes the `#N` it was given; a new uid takes `cand.next_id` (seeded from the store's `next_id`), which
/// advances; no `#N` is reused. Delegates to [`FileCand::number`], so the allocation has one implementation.
// spec: [F13 §3.1] I1
pub fn allocate(cand: &mut FileCand, uidx: &BTreeMap<Uid, Nid>, u: Uid) -> Res<Nid> {
    cand.number(uidx, u)
}
