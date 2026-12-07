//! WP-65: the authoring-spec parser of `moirai-files` ([40 §2.7] "Authoring forms"; [F21 §6.1]) under libFuzzer.
//!
//! `parse_spec` is infallible and takes a `&str`, so the input is read through `String::from_utf8_lossy` and no
//! invalid UTF-8 reaches it; `quote_text` takes the raw bytes. Nothing here asserts what the module does not
//! promise: a `Refusal` is an ordinary outcome and the target reads its `case()` instead of panicking.

#![no_main]

use libfuzzer_sys::fuzz_target;
use moirai_files::anchor::{Form, parse_spec, quote_text};

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);

    let text = String::from_utf8_lossy(data);
    let spec = parse_spec(&text);

    let mut sink = 0u64;
    sink += spec.path.len() as u64;
    sink += spec.commit.map_or(0, |c| c.len() as u64);
    sink += match spec.form {
        Form::File => 1,
        Form::Lines(span) => 2 + u64::from(span.first) + u64::from(span.last),
        Form::Quote {
            text: quoted,
            within,
        } => 3 + quoted.len() as u64 + within.map_or(0, |w| u64::from(w.last)),
        Form::Symbol(sel) => 4 + sel.len() as u64,
        Form::Heading(sel) => 5 + sel.len() as u64,
    };
    match quote_text(data) {
        Ok(quote) => sink += quote.len() as u64,
        Err(refusal) => sink += refusal.case().len() as u64,
    }

    std::hint::black_box(sink);
});
