#![no_main]
use libfuzzer_sys::fuzz_target;
use moirai_files::r14::{Ratio, WINNOW_W};
use moirai_files::sketch::{jaccard, select, tokens, winnow};

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);
    let _ = tokens(data).count();
    let half = data.len() / 2;
    let whole = winnow(data);
    let left = winnow(&data[..half]);
    let right = winnow(&data[half..]);
    // `FW(t)`: distinct values, ascending.
    if let Some(set) = &whole {
        assert!(set.values().windows(2).all(|w| w[0] < w[1]));
        // `J(A, A)` is 1 for a non-empty set; 0 only when the union is empty.
        if !set.is_empty() {
            assert_eq!(jaccard(set, set), Ratio::ONE);
        }
    }
    // `J` is symmetric in A and B.
    if let (Some(a), Some(b)) = (&left, &right) {
        assert_eq!(jaccard(a, b), jaccard(b, a));
    }
    // The k-gram hashes of the selection, as 8-byte little-endian words of `data`.
    let mut hashes = Vec::new();
    for word in data.as_chunks::<8>().0 {
        hashes.push(u64::from_le_bytes(*word));
    }
    let g = hashes.len();
    let selected = select(&hashes);
    // `select`: G - W + 1 entries when G >= W, one when 1 <= G < W, none when G = 0.
    let want = if g == 0 {
        0
    } else if g < WINNOW_W {
        1
    } else {
        g - WINNOW_W + 1
    };
    assert_eq!(selected.len(), want);
});
