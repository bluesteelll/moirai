//! WP-65: anchor capture of `moirai-files` ([F20 §6.1]; [F08 §11.4]) under libFuzzer.
//!
//! The input is split at the first `0x00` into a spec text and the content. The spec's own form is driven, or a
//! `Form::Quote` over the content, chosen by one input byte; the mode follows the spec's commit and the watch comes
//! from another byte, so `Refusal::HeaderWatch` is reachable. Each input builds its own `Anchors`, so nothing
//! survives from one input to the next and every artifact reproduces from the input libFuzzer writes.
//!
//! Nothing here asserts what the module does not promise: `Refused` and `Unavailable` are ordinary outcomes, while
//! `CaptureError::Internal` and `identify`'s `UidError` are documented defects, so they panic and the artifact
//! names the input.

#![no_main]

use libfuzzer_sys::fuzz_target;
use moirai_files::anchor::{
    AnchorKind, Anchors, CaptureError, CaptureInput, Form, Identity, Mode, ReadParams, ScannerRule,
    SliceSource, Unlimited, Watch, identify, parse_spec,
};
use moirai_files::oid::ObjectFormat;
use moirai_files::uid::Uid;

const FILE: Uid = Uid([7; 16]);
const OTHER: Uid = Uid([9; 16]);
const SAME: Uid = Uid([11; 16]);

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);

    let (spec_bytes, content) = match data.iter().position(|&b| b == 0) {
        Some(at) => (&data[..at], &data[at + 1..]),
        None => (data, &[][..]),
    };
    let spec_text = String::from_utf8_lossy(spec_bytes);
    let spec = parse_spec(&spec_text);

    let form = if data.last().copied().unwrap_or(0) & 1 == 1 {
        Form::Quote {
            text: content,
            within: match spec.form {
                Form::Lines(span) => Some(span),
                _ => None,
            },
        }
    } else {
        spec.form
    };
    let mode = if spec.commit.is_some() {
        Mode::Pinned
    } else {
        Mode::Live
    };
    let watch = match data.first().copied().unwrap_or(0) % 3 {
        0 => None,
        1 => Some(Watch::Header),
        _ => Some(Watch::Span),
    };
    let input = CaptureInput {
        path: spec.path.as_bytes(),
        form,
        mode,
        watch,
        file_uid: &FILE,
        git: None,
        read: ReadParams {
            format: ObjectFormat::Sha1,
            max_read_bytes: 1 << 24,
            max_line_hashes: 1 << 16,
        },
        scanners: ScannerRule::CURRENT,
    };

    let mut anchors = Anchors::new();
    let captured = anchors.capture(&mut SliceSource::new(content), &input, &mut Unlimited);

    let mut sink = 0u64;
    match captured {
        Ok(captured) => {
            // [F08 §11.4] step 1 against an anchor whose kind differs: `same_selectors` is false, so the derivation
            // loop of steps 2-4 runs.
            let mut other = captured.anchor.clone();
            other.kind = if captured.anchor.kind == AnchorKind::File {
                AnchorKind::Quote
            } else {
                AnchorKind::File
            };
            match identify(&FILE, &captured.anchor, [(&OTHER, &other)]) {
                Ok(Identity::Reuse(_)) => sink += 1,
                Ok(Identity::New { uid, pred }) => {
                    sink += 2 + u64::from(uid.0[0]) + pred.map_or(0, |p| u64::from(p.0[0]));
                }
                Err(e) => panic!("identify: {e}"),
            }
            // Step 1 against the captured anchor itself: `same_selectors` holds, so the anchor is reused.
            match identify(&FILE, &captured.anchor, [(&SAME, &captured.anchor)]) {
                Ok(Identity::Reuse(uid)) => sink += 3 + u64::from(uid.0[0]),
                Ok(Identity::New { .. }) => sink += 4,
                Err(e) => panic!("identify: {e}"),
            }
        }
        Err(CaptureError::Internal) => {
            panic!("capture: the uniqueness ladder lost the captured position")
        }
        Err(_) => {}
    }

    std::hint::black_box(sink);
});
