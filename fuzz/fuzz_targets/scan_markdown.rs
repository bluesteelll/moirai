#![no_main]
use libfuzzer_sys::fuzz_target;
use moirai_files::scan::{Lang, scan};

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);
    let Ok(items) = scan(Lang::Markdown, data) else {
        return;
    };
    // The span of lines a capture would record, derived from `data`; the derivation is total.
    let qs = u64::from(data.first().copied().unwrap_or(0));
    let qe = qs + u64::from(data.get(1).copied().unwrap_or(0));
    for item in items.iter() {
        let i = item.index;
        // A1 - `Item::skind` is a code the language defines.
        assert!(Lang::Markdown.skind_name(item.skind).is_some());
        // A2 - `Item::end` is at least `start`.
        assert!(item.end >= item.start);
        // A3 - `Item::parent` is always less than `index`.
        assert!(item.parent.is_none_or(|p| p < i));
        // A4 - an item encloses its descendants' ranges ([F21 SS2.1]).
        if let Some(parent) = item.parent.and_then(|p| items.get(p)) {
            assert!(parent.start <= item.start && item.end <= parent.end);
        }
        // A5 - a name is a non-empty byte string of valid UTF-8 ([F21 SS2.1]).
        assert!(!item.name.is_empty());
        // A6 - a long name or qualifier makes the name path unrecordable.
        if item.name_long || item.qual_long {
            assert!(!items.recordable(i));
        }
        // `scope_of` gives the name path exactly when it is recordable.
        assert_eq!(items.scope_of(i).is_some(), items.recordable(i));
        let _ = items.path_text(i);
    }
    let _ = items.capture_scope(qs, qe);
});
