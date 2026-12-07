#![no_main]
use libfuzzer_sys::fuzz_target;
use moirai_files::r14::{RESOLVER_VERSION, SKETCH_K};
use moirai_files::sketch::{
    Basis, Fingerprint, LineMultiset, RefEstimates, e8_content, estimates, exact, jaccard,
    pair_score, replaced_content, resemblance, winnow,
};

/// A `u32` read from `data` at `at`, 0 when those bytes are not there.
fn word(data: &[u8], at: usize) -> u32 {
    match data.get(at..at.saturating_add(4)) {
        Some(s) => u32::from_le_bytes([s[0], s[1], s[2], s[3]]),
        None => 0,
    }
}

/// A fingerprint encoded as the stored value and decoded again; `None` when the encoding does not decode.
/// `distinct` is `n_sketch`, which is what `from_bytes` accepts with `flags = 0`.
fn fingerprint(data: &[u8], seed: usize) -> Option<Fingerprint> {
    let n = usize::from(data.get(seed).copied().unwrap_or(0)) % (SKETCH_K + 1);
    let mut sketch = Vec::with_capacity(n);
    let mut next = 0u32;
    for i in 0..n {
        next += u32::from(data.get(seed + 1 + i).copied().unwrap_or(0)) % 16 + 1;
        sketch.push(next);
    }
    let mut bytes = Vec::with_capacity(20 + 4 * n);
    bytes.extend_from_slice(&RESOLVER_VERSION.to_le_bytes());
    bytes.push(n as u8);
    bytes.push(0);
    for v in [
        word(data, seed + 66),
        word(data, seed + 70),
        word(data, seed + 74),
        n as u32,
    ] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    for v in &sketch {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    Fingerprint::from_bytes(&bytes).ok()
}

/// `M(X)` of the pairs derived from `data` at `seed`.
fn multiset(data: &[u8], seed: usize) -> Option<LineMultiset> {
    let count = usize::from(data.get(seed).copied().unwrap_or(0)) % 8;
    let mut pairs = Vec::with_capacity(count);
    for i in 0..count {
        pairs.push((
            u64::from(word(data, seed + 1 + 4 * i)),
            word(data, seed + 3 + 4 * i),
        ));
    }
    LineMultiset::from_pairs(pairs)
}

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);
    // Never assume an `Ok` from `from_bytes`: an encoding that does not decode ends the run.
    let (Some(old), Some(new)) = (fingerprint(data, 0), fingerprint(data, 80)) else {
        return;
    };
    // `r(A, B)` is symmetric in A and B.
    assert_eq!(resemblance(&old, &new), resemblance(&new, &old));
    // `hit` is at most `#S_A`, the length of the sketch of the first argument.
    let hit_old = word(data, 160) % (old.sketch().len() as u32 + 1);
    let est = estimates(&old, hit_old, &new);
    // `esym = min(eoin, enio)`.
    assert_eq!(est.esym, est.eoin.min(est.enio));
    // `RefEstimates::new` passes `reference` as the first argument of `estimates`, so `hit` is clamped to it.
    let hit_ref = word(data, 164) % (new.sketch().len() as u32 + 1);
    let pair = RefEstimates::new(&new, hit_ref, &old);
    assert!(!replaced_content(None));
    assert!(!e8_content(None));
    let _ = replaced_content(Some(&pair));
    let _ = e8_content(Some(&pair));
    let (Some(ma), Some(mb)) = (multiset(data, 168), multiset(data, 200)) else {
        return;
    };
    let e = exact(&ma, &mb);
    // `sym = min(oin, nio)`.
    assert_eq!(e.sym, e.oin.min(e.nio));
    // The estimate basis: `lines` is `None`.
    let estimated = pair_score(None, None, &est);
    assert_eq!(estimated.basis, Basis::Estimate);
    // The exact basis: `score = max(sym, J)` when both winnowing sets exist.
    let (Some(wa), Some(wb)) = (winnow(data), winnow(&data[data.len() / 2..])) else {
        return;
    };
    let scored = pair_score(Some((&ma, &mb)), Some((&wa, &wb)), &est);
    assert_eq!(scored.basis, Basis::Exact);
    assert!(scored.score >= e.sym);
    assert!(scored.score >= jaccard(&wa, &wb));
});
