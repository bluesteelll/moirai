#![no_main]
use libfuzzer_sys::fuzz_target;
use moirai_files::ignore::{Case, IgnoreStack, Mode, PatternList, PatternParser};

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);
    let list = PatternList::parse(data);
    for p in list.iter() {
        // A pattern that is empty after the line rules is not kept.
        assert!(!p.text.is_empty());
        // Lines are numbered from 1.
        assert!(p.line >= 1);
        // `write_git_form` appends `!` if negated, the text, `/` if directory-only.
        let mut out = Vec::new();
        p.write_git_form(&mut out);
        let mut want = Vec::new();
        if p.negated {
            want.push(b'!');
        }
        want.extend_from_slice(p.text);
        if p.dir_only {
            want.push(b'/');
        }
        assert_eq!(out, want);
    }
    let _ = list.len();
    let _ = list.heap_bytes();
    let _ = list.too_large();
    // The streaming parser over a fuzzer-chosen chunking: chunk boundaries never change the result, and
    // `PatternList::parse` is one `feed` and `finish`.
    let at = usize::from(data.first().copied().unwrap_or(0)).min(data.len());
    let mut parser = PatternParser::new();
    parser.feed(&data[..at]);
    parser.feed(&data[at..]);
    let chunked = parser.finish();
    assert_eq!(chunked, list);
    // The matcher, over the parser's own output.
    let path = data.get(..data.len().min(32)).unwrap_or_default();
    let is_dir = data.get(1).copied().unwrap_or(0) % 2 == 0;
    let mut stack = IgnoreStack::new(
        Mode::Git {
            info_exclude: None,
            excludes_file: None,
        },
        Case::from_insensitive(data.get(2).copied().unwrap_or(0) % 2 == 0),
    );
    let Ok(verdict) = stack.check(path, is_dir, |dir| {
        Ok::<Option<PatternList>, ()>(if dir.is_empty() {
            Some(PatternList::parse(data))
        } else {
            None
        })
    }) else {
        return;
    };
    // `Verdict`: positive when `ignored`, negated when a `!` pattern re-included the path.
    assert_eq!(
        verdict.ignored,
        verdict.hit.is_some_and(|h| !h.pattern.negated)
    );
});
