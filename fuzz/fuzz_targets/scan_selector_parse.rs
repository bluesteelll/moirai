#![no_main]
use libfuzzer_sys::fuzz_target;
use moirai_files::scan::{FormKind, Selector};

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);
    // Subject: `Selector::parse` ([F21 SS6.1]). The first byte picks the form, the rest is the selector text.
    let kind = if data.first().copied().unwrap_or(0) % 2 == 0 {
        FormKind::Symbol
    } else {
        FormKind::Heading
    };
    // An encoding that does not decode ends the execution: no assumed `Ok`, no `&str` cut at an index.
    let Ok(text) = std::str::from_utf8(data.get(1..).unwrap_or_default()) else {
        return;
    };
    let _ = Selector::parse(kind, text);
});
