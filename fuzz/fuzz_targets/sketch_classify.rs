#![no_main]
use libfuzzer_sys::fuzz_target;
use moirai_files::r14::{MERGED_NIO_MAX, MERGED_OIN, Ratio, SPLIT_MIN_PIECES, SPLIT_NIO};
use moirai_files::sketch::{
    Candidate, Estimates, Scored, Similarity, classify, merged, pair_score, split,
};

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);
    // A bounded number of candidates: paths are slices of `data`, containments are built with `or_zero`.
    let count = usize::from(data.first().copied().unwrap_or(0)) % 8;
    let mut scored: Vec<Scored<'_>> = Vec::with_capacity(count);
    for i in 0..count {
        let path = data.get(1 + i..5 + i).unwrap_or_default();
        let oin = Ratio::or_zero(u64::from(data.get(40 + i).copied().unwrap_or(0)) % 16, 16);
        let nio = Ratio::or_zero(u64::from(data.get(60 + i).copied().unwrap_or(0)) % 16, 16);
        let est = Estimates {
            eoin: oin,
            enio: nio,
            esym: oin.min(nio),
        };
        let score = pair_score(None, None, &est);
        scored.push(Scored {
            path,
            score,
            same_dir: data.get(80 + i).copied().unwrap_or(0) % 2 == 0,
            same_base: data.get(90 + i).copied().unwrap_or(0) % 2 == 0,
        });
    }
    let candidates: Vec<Candidate<'_>> = scored
        .iter()
        .map(|s| Candidate {
            path: s.path,
            oin: s.score.oin,
            nio: s.score.nio,
        })
        .collect();
    // `split` needs at least `SPLIT_MIN_PIECES` candidates with `nio >= SPLIT_NIO`.
    let pieces = split(&candidates);
    let qualifying = candidates.iter().filter(|c| c.nio >= SPLIT_NIO).count();
    if qualifying < SPLIT_MIN_PIECES as usize {
        assert!(pieces.is_none());
    }
    // `merged` needs a candidate with `oin >= MERGED_OIN` and `nio < MERGED_NIO_MAX`.
    let host = merged(&candidates);
    let any = candidates
        .iter()
        .any(|c| c.oin >= MERGED_OIN && c.nio < MERGED_NIO_MAX);
    if !any {
        assert!(host.is_none());
    }
    let class = classify(&scored);
    if scored.is_empty() {
        assert_eq!(class, Similarity::Missing);
    }
});
