#![no_main]
use libfuzzer_sys::fuzz_target;
use moirai_files::ignore::{
    NeverCandidate, is_cloud_conflict_copy, is_old_name_plus_suffix, last_component,
    matches_name_pattern, never_candidate, never_pattern,
};
use moirai_files::r14::NEVER_CANDIDATE_PATTERNS;

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);
    // q, p and the sibling list are three slices of `data`; the derivation is total.
    let n = data.len();
    let at = usize::from(data.first().copied().unwrap_or(0)).min(n);
    let bt = usize::from(data.get(1).copied().unwrap_or(0))
        .min(n)
        .max(at);
    let q = &data[..at];
    let p = &data[at..bt];
    let siblings = &data[bt..];
    let under_cloud_root = data.get(2).copied().unwrap_or(0) % 2 == 0;

    // Matching is on the last component, whole-name.
    let name = last_component(q);
    let row = never_pattern(q);
    assert_eq!(row, never_pattern(name));
    // `never_pattern` is the first pattern of the list the last component matches.
    if let Some(r) = row {
        if let Some(pattern) = r
            .checked_sub(1)
            .and_then(|i| NEVER_CANDIDATE_PATTERNS.get(i))
        {
            assert!(matches_name_pattern(pattern, name));
        }
        for m in 1..r {
            if let Some(pattern) = NEVER_CANDIDATE_PATTERNS.get(m - 1) {
                assert!(!matches_name_pattern(pattern, name));
            }
        }
    }
    // `is_old_name_plus_suffix`: the last component of q is that of p followed by at least one more byte.
    let old_name_plus_suffix = is_old_name_plus_suffix(q, p);
    if old_name_plus_suffix {
        assert!(last_component(q).len() > last_component(p).len());
    }
    let _ = is_cloud_conflict_copy(q, p);
    // The order of the three rules of `never_candidate`.
    let verdict = never_candidate(q, p, under_cloud_root, siblings.split(|&b| b == b'/'));
    match row {
        Some(r) => assert_eq!(verdict, Some(NeverCandidate::Pattern(r))),
        None if old_name_plus_suffix => {
            assert_eq!(verdict, Some(NeverCandidate::OldNamePlusSuffix));
        }
        None => {}
    }
    if !under_cloud_root {
        assert_ne!(verdict, Some(NeverCandidate::CloudConflictCopy));
    }
});
