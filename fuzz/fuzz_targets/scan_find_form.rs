#![no_main]
use libfuzzer_sys::fuzz_target;
use moirai_files::scan::{FormKind, FormOutcome, Lang, Selector, find_form, scan};

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);
    // Subject: `find_form`; the `Selector::parse` call below is its argument builder.
    // `Selector` has no other public constructor, so that call is not a second subject.
    // Three bytes pick the language, the form and the cut between the anchor text and the selector text;
    // the anchor text is scanned as bytes and never decoded.
    let lang = match data.first().copied().unwrap_or(0) % 3 {
        0 => Lang::Rust,
        1 => Lang::Markdown,
        _ => Lang::Toml,
    };
    let kind = if data.get(1).copied().unwrap_or(0) % 2 == 0 {
        FormKind::Symbol
    } else {
        FormKind::Heading
    };
    let rest = data.get(3..).unwrap_or_default();
    let cut = usize::from(data.get(2).copied().unwrap_or(0)).min(rest.len());
    let (text, sel_bytes) = rest.split_at(cut);
    let scanned = scan(lang, text);
    // An encoding that does not decode ends the execution; a malformed selector has no `find_form` call.
    let Ok(sel) = std::str::from_utf8(sel_bytes) else {
        return;
    };
    let Ok(selector) = Selector::parse(kind, sel) else {
        return;
    };
    let outcome = find_form(&scanned, &selector);
    // A hit is read only through `Items::get`, after it is clamped to the length it indexes.
    if let Ok(items) = &scanned {
        let last = items.len().saturating_sub(1);
        match outcome {
            FormOutcome::Found(i) | FormOutcome::NotRecordable(i) => {
                let _ = items.get(i.min(last));
            }
            FormOutcome::Several(v) => {
                for i in v {
                    let _ = items.get(i.min(last));
                }
            }
            FormOutcome::NotFound | FormOutcome::FailedScan => {}
        }
    }
});
