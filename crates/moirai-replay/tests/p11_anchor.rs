//! WP-77: the P11 differential — FL-1's anchor resolver (WP-64) against WP-92's brute force on generated files,
//! measured by the order of `at_least_as_conservative` ([F20 §6.6]; [40 §8.3.2] P11).
//!
//! The corpus is [`gen_anchor`]'s shapes on `common::runner(TEST, 256)`: 256 cases at the `pr` tier, 4096 at
//! `nightly` and 16 384 at `exit`. The differential spawns no process and writes no file, so it runs under the
//! poisoned gate and needs no oracle.
//!
//! **What is asserted here** ([F20 §6.6]; the unit's cut §5.3): P11 on every case outside the four buckets, the
//! floor on the asserted cases as a ratio, the reach of the seven states and of the halves of A1, A2 and A3 that
//! can be produced, the empty markers and the per-case bound. **What is pinned at the `pr` tier only** (R-206 item
//! 3, R-209 item 2): the bucket counts, the in-bucket violations, the refused and unmapped counts, the asserted
//! cases and the exactness counters. At the `nightly` and `exit` tiers the same quantities are printed and only the
//! tier-independent assertions hold, because a literal measured on 256 cases cannot hold on 4096 cases from
//! another seed.
//!
//! A violation outside the buckets is a red gate that goes to triage and is never widened away; a violation inside
//! a bucket is a finding for R-FL1A, R-MODEL and R-SPEC-R.

mod common;
mod gen_anchor;

use std::cell::RefCell;

use moirai_files::anchor::Anchors;
use moirai_replay::anchordiff::{STATE_NAMES, Tally, run};

#[test]
fn p11_holds_on_generated_files() {
    const TEST: &str = "p11_holds_on_generated_files";
    let tally = RefCell::new(Tally::default());
    let anchors = RefCell::new(Anchors::new());
    // (cases, contents whose FL-1 `atext` differs from the model's, cases whose two span_hash values differ).
    // The counter measures the equality of the two sides' normalised anchor texts (`moirai_files::text::atext`
    // against `moirai_model::r4::text::atext`), which are the input of each side's N construction; FL-1's N
    // stream itself has no public API, so nothing more is claimed here.
    let exactness = RefCell::new((0u64, 0u64, 0u64));
    common::runner(TEST, 256)
        .run(&gen_anchor::case(), |case| {
            let mut bad = 0u64;
            for b in [&case.original, &case.current] {
                let fl1 = moirai_files::text::atext(b).map(|t| t.to_vec());
                let model = moirai_model::r4::text::atext(b);
                if fl1 != model {
                    bad += 1;
                }
            }
            let j = {
                let mut a = anchors.borrow_mut();
                run(&mut a, &case)
            };
            let mut t = tally.borrow_mut();
            t.add(&case, &j);
            let mut e = exactness.borrow_mut();
            e.0 += 1;
            e.1 += bad;
            if j.divergences[9] {
                e.2 += 1;
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    let t = tally.into_inner();
    let (cases, n_disagreements, span_hash_divergences) = exactness.into_inner();
    moirai_replay::job_log(&t.outcome_line());
    moirai_replay::job_log(&t.reach_line());
    moirai_replay::job_log(&format!(
        "p11 exactness: {cases} cases, {n_disagreements} contents whose FL-1 atext differs from the model's, {span_hash_divergences} cases whose two span_hash values differ"
    ));
    assert_eq!(t.cases, cases);
    assert_eq!(
        t.violations, 0,
        "P11 does not hold outside the buckets: {}",
        t.first_violation
    );
    assert!(
        t.asserted * 2 >= t.cases,
        "the floor on the asserted cases: {} asserted of {} cases",
        t.asserted,
        t.cases
    );
    for (i, name) in STATE_NAMES.iter().enumerate() {
        assert!(
            t.states_fl1[i] + t.states_model[i] > 0,
            "the corpus never reaches the state {name}"
        );
    }
    assert!(t.reach[0] > 0, "A1's model half is never reached");
    assert!(t.reach[1] > 0, "A1's FL-1 half is never reached");
    assert!(t.reach[2] > 0, "A2's model half is never reached");
    assert!(t.reach[4] > 0, "A3's model half is never reached");
    assert!(t.reach[5] > 0, "A3's FL-1 half is never reached");
    assert_eq!(
        t.markers_empty, t.cases,
        "a captured anchor carries a marker"
    );
    assert_eq!(t.within_bound, t.cases, "a case is past the per-case bound");
    if common::tier() == "pr" {
        // The measured literals of this head with this corpus (R-206 item 3). Widening a predicate or the corpus,
        // or repairing a pending finding, turns one of them red; a follow-up unit re-pins.
        assert_eq!(
            t.buckets,
            [59, 0, 13, 0],
            "the bucket counts A1, A2, A3, A4"
        );
        assert_eq!(t.refused, 11, "the refused cases");
        assert_eq!(t.unmapped, 0, "the unmapped cases");
        assert_eq!(t.asserted, 173, "the asserted cases");
        assert_eq!(
            t.in_bucket_violations,
            [0, 0, 0, 0],
            "the in-bucket violations of A1, A2, A3, A4"
        );
        assert_eq!(
            n_disagreements, 0,
            "a content whose FL-1 atext differs from the model's"
        );
        assert_eq!(
            span_hash_divergences, 0,
            "a case whose two span_hash values differ"
        );
    }
}
