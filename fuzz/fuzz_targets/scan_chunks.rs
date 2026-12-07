#![no_main]
use libfuzzer_sys::fuzz_target;
use moirai_files::scan::{Lang, Scanner, scan};

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);
    // The first three bytes pick the language and the two chunk boundaries; the rest is the anchor text.
    let lang = match data.first().copied().unwrap_or(0) % 3 {
        0 => Lang::Rust,
        1 => Lang::Markdown,
        _ => Lang::Toml,
    };
    let text = data.get(3..).unwrap_or_default();
    let first = usize::from(data.get(1).copied().unwrap_or(0)).min(text.len());
    let second = usize::from(data.get(2).copied().unwrap_or(0))
        .min(text.len())
        .max(first);
    let mut scanner = Scanner::new(lang);
    scanner.feed(&text[..first]);
    scanner.feed(&text[first..second]);
    scanner.feed(&text[second..]);
    let failed = scanner.has_failed();
    let streamed = scanner.finish();
    let whole = scan(lang, text);
    // Chunk boundaries never change a result: the module doc of `scan`.
    assert_eq!(streamed.is_ok(), whole.is_ok());
    // A failed scan has no items: `Scanner::has_failed`.
    if failed {
        assert!(streamed.is_err());
    }
    if let (Ok(a), Ok(b)) = (streamed, whole) {
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(x, y);
        }
    }
});
