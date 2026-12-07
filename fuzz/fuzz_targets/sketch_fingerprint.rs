#![no_main]
use libfuzzer_sys::fuzz_target;
use moirai_files::r14::SKETCH_K;
use moirai_files::sketch::{Fingerprint, node_is_tiny};

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);
    let Ok(fp) = Fingerprint::from_bytes(data) else {
        return;
    };
    // The stored value is the sequence table `to_bytes` writes, `20 + 4 * n_sketch` bytes.
    assert_eq!(fp.to_bytes().as_slice(), data);
    // The sketch is strictly ascending.
    let sketch = fp.sketch();
    assert!(sketch.windows(2).all(|w| w[0] < w[1]));
    // `distinct` is the estimate only above `SKETCH_K` distinct values.
    if fp.distinct_estimated() {
        assert_eq!(sketch.len(), SKETCH_K);
        assert!(fp.distinct() > SKETCH_K as u32);
    }
    let _ = fp.is_tiny();
    let _ = fp.nlines();
    let _ = fp.nbytes();
    let _ = fp.weight();
    let _ = fp.distinct();
    let _ = node_is_tiny(Some(&fp), data.len() as u64);
});
