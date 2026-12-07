//! WP-65: the anchor cascade of `moirai-files` ([F20 §6.2]-[F20 §6.6]; [40 §4.5]) under libFuzzer.
//!
//! An anchor is captured on the content and then resolved against a second content built from it - the first byte
//! dropped, a truncation, or one byte overwritten, chosen by input bytes - so `moved`, `edited`, `ambiguous` and
//! `orphaned` are reachable; a planned `file` anchor is resolved against the original content. Each input builds
//! its own `Anchors`, so nothing survives from one input to the next.
//!
//! Nothing here asserts what the module does not promise: a `Resolution` is read, never judged, and
//! `CaptureError::Internal` panics as the documented defect it is.

#![no_main]

use libfuzzer_sys::fuzz_target;
use moirai_files::anchor::{
    Anchors, CaptureError, CaptureInput, Form, Mode, ReadParams, ResolveInput, ScannerRule,
    SliceSource, Unlimited, Watch, capture_planned, parse_spec,
};
use moirai_files::oid::ObjectFormat;
use moirai_files::uid::Uid;

const FILE: Uid = Uid([7; 16]);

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
    let read = ReadParams {
        format: ObjectFormat::Sha1,
        max_read_bytes: 1 << 24,
        max_line_hashes: 1 << 16,
    };
    let input = CaptureInput {
        path: spec.path.as_bytes(),
        form,
        mode,
        watch,
        file_uid: &FILE,
        git: None,
        read,
        scanners: ScannerRule::CURRENT,
    };

    let mut anchors = Anchors::new();
    let anchor = match anchors.capture(&mut SliceSource::new(content), &input, &mut Unlimited) {
        Ok(captured) => captured.anchor,
        Err(CaptureError::Internal) => {
            panic!("capture: the uniqueness ladder lost the captured position")
        }
        Err(_) => return,
    };

    // The second content: the first byte dropped, a truncation at an offset, or one byte overwritten at an offset.
    let mut second = content.to_vec();
    if !second.is_empty() {
        let at = usize::from(data.first().copied().unwrap_or(0)) % second.len();
        match data.last().copied().unwrap_or(0) % 3 {
            0 => {
                second.remove(0);
            }
            1 => {
                second.truncate(at + 1);
            }
            _ => {
                second[at] = second[at].wrapping_add(1);
            }
        }
    }

    let resolve_input = ResolveInput {
        path: spec.path.as_bytes(),
        read,
        scanners: ScannerRule::CURRENT,
    };

    let mut sink = 0u64;
    let moved = anchors.resolve(
        &mut SliceSource::new(&second),
        &anchor,
        &resolve_input,
        &mut Unlimited,
    );
    sink += u64::from(moved.state as u8);
    sink += moved
        .span
        .map_or(0, |s| u64::from(s.first) + u64::from(s.last));
    sink += u64::from(moved.scope_only);
    sink += u64::from(moved.reason.is_some());

    let planned = capture_planned(&FILE, None);
    let file = anchors.resolve(
        &mut SliceSource::new(content),
        &planned,
        &resolve_input,
        &mut Unlimited,
    );
    sink += u64::from(file.state as u8);
    sink += file.span.map_or(0, |s| u64::from(s.first));

    std::hint::black_box(sink);
});
