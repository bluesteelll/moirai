//! `fixtures/hex` (WP-20): reserved-codec cases require the specific [F10 §3.1] refusal. Every positive
//! `.bin` decodes into typed values and re-encodes byte-identically ([PLAN §6.2] R3:
//! compressed payloads are opaque), and the conclusion each file's first comment states holds: the slot a `HEAD`
//! selects or why none is ([F04 §8.1]); where and why a log's scan ends ([F05 §5.3]), what lies after that point, and
//! that the `HEAD` is the fold of the log it covers ([F04 §6], [F05 §10.2]); that a sealed file's header matches its name
//! ([F09 §17.1] V-3) and every reference in its store that names it (V-8); that every view a store's log and `HEAD`
//! name passes the set-wide checks (V-12, names resolved through every `SYMTAB` of the set); that the `DROPPED` and
//! `HARVEST` sections of every layer whose window the store's log covers are the fold of that window ([F05 §10.3],
//! [F11 §13.4], §13.5); and that a fragment decodes to its end, its schema items in item key order and every `Schema`
//! op's `item_key` its items' stored key form, with the symbols its first comment names ([F08 §8.5], [F06 §7.6]).

use std::collections::{BTreeMap, BTreeSet};

use moirai_format_oracle::fixture::{self, FileName, Fragment, Kind, Sealed};
use moirai_format_oracle::head::{Choice, HeadFile, HeadSlot, Refusal, SlotClass};
use moirai_format_oracle::log::{Payload, Scan, Stop};
use moirai_format_oracle::runtime::{self, FV, SegKind, Table};
use moirai_format_oracle::segment;

use super::common::{family, read, rel, run_all, walk};

/// The slot selection a `HEAD` fixture states ([F04 §8.1]).
#[derive(Clone, Copy, Debug)]
enum Sel {
    /// Slot A.
    A,
    /// Slot B.
    B,
    /// A slot is selected; the file does not say which.
    Some,
    /// No valid slot: read again, then exit 7.
    None,
    /// The slot fails check n of [F04 §7] after its checksum matched: exit 7.
    Fatal(Choice, u8),
    /// Both slots valid with equal `slot_seq` and different bytes: exit 7.
    EqualSeq,
    /// Both slots valid with different init blocks ([F17 §2.2] IP-3): exit 7.
    InitMismatch,
}

/// Where a log's scan stops ([F05 §5.3]).
#[derive(Clone, Copy, Debug)]
enum End {
    /// At the end of the valid log, at or above `committed_lsn`, with zeros after it ([F05 §2.4]).
    Zero,
    /// At the end of the valid log at this lsn, at or above `durable_lsn`, with stale bytes after it.
    At(u64),
    /// Corruption below `durable_lsn` at this lsn: exit 7.
    Corrupt(u64),
}

/// The records after a scan's end that decode detached and that do not ([`fixture::walk_tail`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tail {
    /// Records that decode and re-encode byte for byte.
    decoded: usize,
    /// Records that fail §5.2 or §5.4 on their own.
    refused: usize,
}

/// Nothing after the end of the valid log.
const NO_TAIL: Tail = Tail {
    decoded: 0,
    refused: 0,
};

/// What a hex fixture is and what it must yield.
#[derive(Clone, Debug)]
enum Expect {
    /// A whole file with a magic: decode, re-encode byte-identically, and match its name (V-3).
    File(Kind),
    /// Whole file of exactly this kind, refused for one of these reserved codec values ([F10 §3.1]).
    ReservedCodec(Kind, &'static [u8]),
    /// A `HEAD`: decode, re-encode every slot that can be, and select.
    Head(Sel),
    /// A standalone `HEAD` with exact P04 values in slots A and B.
    HeadP04(Sel, u32, u32),
    /// Log extents scanned with the `HEAD` their store publishes (path of that `HEAD`, then the other extents), where
    /// the scan ends, and what lies after it.
    Log(&'static str, &'static [&'static str], End, Tail),
    /// A sequence of one structure to the end of the file.
    Fragment(Fragment),
}

use End::*;
use Expect::*;

/// A fragment's symbols of class `name`, ids 1, 2, … in order.
fn names(n: &[&str]) -> Vec<String> {
    n.iter().map(|s| (*s).to_owned()).collect()
}

pub(super) const NC9_HEAD: &str = "decode-only/nc9-revert/HEAD.bin";
pub(super) const NC9_LOG: &str = "decode-only/nc9-revert/log.1.bin";

/// Every `.bin` of `fixtures/hex`, with its expectation from its first comment block and `fixtures/hex/INDEX.md` §3.
fn table() -> Vec<(&'static str, Expect)> {
    let mut t = vec![
        ("chain/corrupt/HEAD.bin", Head(Sel::Some)),
        (
            "chain/corrupt/log.1.bin",
            // log.1.hex: c2's group g4 at lsn 597 carries the flipped bit, so its record fails its checksum; c3's
            // valid group after it decodes on its own and repairs nothing (INDEX.md §3.5).
            Log(
                "chain/corrupt/HEAD.bin",
                &[],
                Corrupt(597),
                Tail {
                    decoded: 1,
                    refused: 1,
                },
            ),
        ),
        ("chain/lazy-tail/HEAD.bin", Head(Sel::Some)),
        (
            "chain/lazy-tail/log.1.bin",
            // L2 holds twelve cursor records; the crash lost its last 512-byte sector, so the first eleven records are
            // whole and the twelfth, with the chain trailer, fails its checksum (log.1.hex, INDEX.md §3.5).
            Log(
                "chain/lazy-tail/HEAD.bin",
                &[],
                At(680),
                Tail {
                    decoded: 11,
                    refused: 1,
                },
            ),
        ),
        ("chain/re-roll/HEAD.bin", Head(Sel::Some)),
        (
            "chain/re-roll/log.2.bin",
            Log("chain/re-roll/HEAD.bin", &[], Zero, NO_TAIL),
        ),
        ("chain/wrong-position/HEAD.bin", Head(Sel::Some)),
        (
            "chain/wrong-position/log.1.bin",
            // The record at p says lsn p + 64: invalid at p, but whole on its own (INDEX.md §3.5).
            Log(
                "chain/wrong-position/HEAD.bin",
                &[],
                At(597),
                Tail {
                    decoded: 1,
                    refused: 0,
                },
            ),
        ),
        // Each historical multi-payload file has one reserved codec value across its dictionary
        // bodies (hex index §3.10).
        ("codec/blobs.2.bin", ReservedCodec(Kind::Blobs, &[2])),
        ("codec/blobs.5.bin", File(Kind::Blobs)),
        ("codec/blobs.7.bin", ReservedCodec(Kind::Blobs, &[4])),
        ("codec/blobs.8.bin", File(Kind::Blobs)),
        ("codec/blobs.9.bin", ReservedCodec(Kind::Blobs, &[2])),
        ("codec/blobs.10.bin", ReservedCodec(Kind::Blobs, &[4])),
        ("codec/dict.1.bin", File(Kind::Dict)),
        ("codec/dict.6.bin", File(Kind::Dict)),
        ("codec/hist.3.bin", File(Kind::Hist)),
        ("codec/hist.4.bin", File(Kind::Hist)),
        ("codec/hist.5.bin", ReservedCodec(Kind::Hist, &[2])),
        ("codec/hist.6.bin", ReservedCodec(Kind::Hist, &[4])),
        ("decode-only/journal-cursor/HEAD.bin", Head(Sel::Some)),
        (
            "decode-only/journal-cursor/log.1.bin",
            Log("decode-only/journal-cursor/HEAD.bin", &[], Zero, NO_TAIL),
        ),
        (NC9_HEAD, Head(Sel::Some)),
        (NC9_LOG, Log(NC9_HEAD, &[], Zero, NO_TAIL)),
        (
            "fragments/anchors/records.bin",
            Fragment(Fragment::AnchorRecords),
        ),
        (
            "fragments/binding/binding-ext.bin",
            Fragment(Fragment::BindingExts),
        ),
        (
            "fragments/binding/clienthead-payload.bin",
            // [F05 §8.1] class 5 `git-branch`, symbol 7 = `u/l5np` (the fragment's first comment).
            Fragment(Fragment::ClientHeadPayload {
                defined: vec![(5, 7)],
            }),
        ),
        (
            "fragments/binding/heads-row.bin",
            Fragment(Fragment::HeadsRow),
        ),
        (
            "fragments/ops/variants.bin",
            // The fragment's symbols of class `name`, ids 1, 2, … in first-use order (named where used).
            Fragment(Fragment::OpFrames {
                lsn: 30_000,
                names: names(&[
                    "estimate",
                    "owner_quote",
                    "stale_blockers",
                    "incident",
                    "impact",
                    "priority",
                    "P5",
                    "status",
                    "triaged",
                    "escalates_to",
                    "ESCALATES_TO",
                    "escalated_from",
                ]),
            }),
        ),
        (
            "fragments/runtime/os-ids.bin",
            Fragment(Fragment::OsIds([5, 5, 5])),
        ),
        (
            "fragments/schema/items.bin",
            // The fragment's own symbols of class `name`, ids 1, 2, … in first-use order (named where used).
            Fragment(Fragment::SchemaItems {
                names: names(&[
                    "incident",
                    "impact",
                    "pager",
                    "seen_at",
                    "tags",
                    "status",
                    "open",
                    "resolved",
                    "wontfix",
                    "escalates_to",
                    "ESCALATES_TO",
                    "escalated_from",
                    "open_incidents",
                ]),
            }),
        ),
        (
            "fragments/values/cv.bin",
            Fragment(Fragment::CanonicalValues),
        ),
        (
            "fragments/values/field-block.bin",
            Fragment(Fragment::FieldBlocks),
        ),
        (
            "fragments/values/op-values.bin",
            Fragment(Fragment::OpValues),
        ),
        (
            "head-parameters/p04-agreed.bin",
            HeadP04(Sel::B, 8_192, 8_192),
        ),
        (
            "head-parameters/p04-below-range.bin",
            HeadP04(Sel::Fatal(Choice::B, 5), 8_192, 4_095),
        ),
        (
            "head-parameters/p04-above-range.bin",
            HeadP04(Sel::Fatal(Choice::B, 5), 8_192, 1_048_577),
        ),
        (
            "head-parameters/p04-init-mismatch.bin",
            HeadP04(Sel::InitMismatch, 4_096, 8_192),
        ),
        ("head/absent-zero.bin", Head(Sel::A)),
        ("head/fatal/equal-seq.bin", Head(Sel::EqualSeq)),
        ("head/fatal/format-2.bin", Head(Sel::Fatal(Choice::B, 3))),
        ("head/fatal/init-mismatch.bin", Head(Sel::InitMismatch)),
        ("head/fatal/range.bin", Head(Sel::Fatal(Choice::B, 5))),
        (
            "head/fatal/reserved-bit.bin",
            Head(Sel::Fatal(Choice::B, 4)),
        ),
        ("head/flags/boot-change.bin", Head(Sel::B)),
        ("head/flags/readonly.bin", Head(Sel::B)),
        ("head/flags/retired.bin", Head(Sel::B)),
        ("head/init.bin", Head(Sel::B)),
        ("head/two-slot/new-new.bin", Head(Sel::B)),
        ("head/two-slot/new-old.bin", Head(Sel::A)),
        ("head/two-slot/new-torn.bin", Head(Sel::A)),
        ("head/two-slot/old-new.bin", Head(Sel::B)),
        ("head/two-slot/old-old.bin", Head(Sel::B)),
        ("head/two-slot/old-torn.bin", Head(Sel::A)),
        ("head/two-slot/torn-new.bin", Head(Sel::B)),
        ("head/two-slot/torn-old.bin", Head(Sel::B)),
        ("head/two-slot/torn-torn.bin", Head(Sel::None)),
        ("lock/init.bin", File(Kind::Lock)),
        ("lock/live.bin", File(Kind::Lock)),
        ("store-a/blobs.2.bin", File(Kind::Blobs)),
        ("store-a/blobs.9.bin", File(Kind::Blobs)),
        ("store-a/cs.6.bin", File(Kind::Segment)),
        ("store-a/gitmap.3.bin", File(Kind::Gitmap)),
        ("store-a/gitmap.4.bin", File(Kind::Gitmap)),
        // Store A's HEAD is in hex/head/: every two-slot state is "store A at the end of its log.1 fixture".
        (
            "store-a/log.1.bin",
            Log("head/two-slot/new-new.bin", &[], Zero, NO_TAIL),
        ),
        ("store-a/seg.b1.5.bin", File(Kind::Segment)),
        ("store-a/seg.base.10.bin", File(Kind::Segment)),
        ("store-a/seg.d1.bin", File(Kind::Segment)),
        ("store-a/seg.d7.bin", File(Kind::Segment)),
        ("store-a/seg.d8.bin", File(Kind::Segment)),
        ("store-b/HEAD.bin", Head(Sel::Some)),
        ("store-b/blobs.4.bin", File(Kind::Blobs)),
        ("store-b/hist.2.bin", File(Kind::Hist)),
        ("store-b/hist.5.bin", File(Kind::Hist)),
        // Both extents in one scan: log.2's ExtentHead carries log.1's pad trailer ([F05 §4.5]).
        (
            "store-b/log.1.bin",
            Log("store-b/HEAD.bin", &["store-b/log.2.bin"], Zero, NO_TAIL),
        ),
        ("store-b/seg.d3.bin", File(Kind::Segment)),
        // Store F (INDEX.md §3.11): both slots hold one state after g12's publish (HEAD.hex, slot_seq 10 and 11).
        ("store-f/HEAD.bin", Head(Sel::Some)),
        ("store-f/blobs.3.bin", File(Kind::Blobs)),
        ("store-f/cs.1.bin", File(Kind::Segment)),
        ("store-f/hist.4.bin", File(Kind::Hist)),
        // Both extents in one scan from lsn 0: log.2's ExtentHead carries the trailer of log.1's pad, and zero follows
        // the end of the valid log, 66029 (log.2.hex); HEAD.hlc_seq is g12's BodyDrop hlc (INDEX.md §3.11).
        (
            "store-f/log.1.bin",
            Log("store-f/HEAD.bin", &["store-f/log.2.bin"], Zero, NO_TAIL),
        ),
        ("store-f/seg.d2.bin", File(Kind::Segment)),
        ("unknown-boot/HEAD.bin", Head(Sel::Some)),
        ("unknown-boot/LOCK.bin", File(Kind::Lock)),
        (
            "unknown-boot/log.1.bin",
            Log("unknown-boot/HEAD.bin", &[], Zero, NO_TAIL),
        ),
    ];
    t.sort_by_key(|x| x.0);
    t
}

/// Fixtures whose conclusion differs from the oracle's reading of the specification, reported as spec findings until the
/// ruling lands. The walk runs them as expected failures: one that passes, or names no fixture, fails the walk.
const KNOWN: &[&str] = &[];

/// The slot a store's `HEAD` selects ([F04 §8.1]), after its own decode and re-encode.
fn head_of(path: &str) -> Result<HeadSlot, String> {
    let h = fixture::check_head(&read(&family("hex").join(path)))
        .map_err(|e| format!("{path}: {e}"))?;
    let (_, s) = h
        .choose()
        .map_err(|e| format!("{path}: no slot to use: {e}"))?;
    Ok(s.clone())
}

/// The file name of a fixture path without `.bin` (the store file it stands for, [F02 §6.3]).
fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".bin").unwrap_or(name)
}

/// [F04 §5.12]: every valid `seq_ring` entry (s, lsn) whose lsn the scan covers names the `Commit` record with `seq` s
/// there; the ring is log-derived (§6), so a `HEAD` and the log it folds agree.
pub(super) fn seq_ring_names_commits(slot: &HeadSlot, s: &Scan) -> Result<(), String> {
    let Some(start) = s.groups.first().map(|g| g.lsn) else {
        return Ok(());
    };
    for (k, e) in slot.seq_ring.iter().enumerate() {
        let valid = e.seq != 0
            && e.seq % 32 == k as u64
            && e.seq <= slot.commit_seq
            && e.seq + 32 > slot.commit_seq;
        if !valid || e.lsn < start || e.lsn >= s.end {
            continue;
        }
        let rec = s
            .groups
            .iter()
            .flat_map(|g| &g.records)
            .find(|r| r.hdr.lsn == e.lsn);
        match rec.map(|r| &r.payload) {
            Some(Payload::Commit(c)) if c.seq == e.seq => {}
            other => {
                return Err(format!(
                    "HEAD seq_ring[{k}] = (seq {}, lsn {}) names no Commit of that seq in the log (found {})",
                    e.seq,
                    e.lsn,
                    match other {
                        Some(Payload::Commit(c)) => format!("the Commit of seq {}", c.seq),
                        Some(p) => format!("record kind {}", p.kind()),
                        None => "no record boundary".into(),
                    }
                ));
            }
        }
    }
    Ok(())
}

/// The extents of a log fixture as (n, bytes), `path` first.
fn extents(path: &str, more: &[&str]) -> Result<Extents, String> {
    let base = family("hex");
    let mut ext = Vec::new();
    for p in std::iter::once(path).chain(more.iter().copied()) {
        let n: u32 = stem(p)
            .strip_prefix("log.")
            .and_then(|x| x.parse().ok())
            .ok_or_else(|| format!("{p} is not named log.<n>"))?;
        ext.push((n, read(&base.join(p))));
    }
    Ok(ext)
}

/// A log's extents as (n, bytes of log.<n>).
type Extents = Vec<(u32, Vec<u8>)>;

/// The scan of a store's log with the slot its `HEAD` selects, and the extents scanned.
pub(super) fn scan_of(
    head: &str,
    path: &str,
    more: &[&str],
) -> Result<(HeadSlot, fixture::LogCheck, Extents), String> {
    let slot = head_of(head)?;
    let ext = extents(path, more)?;
    let refs: Vec<(u32, &[u8])> = ext.iter().map(|(n, b)| (*n, b.as_slice())).collect();
    let lc = fixture::check_log(&refs, &slot).map_err(|e| e.to_string())?;
    Ok((slot, lc, ext))
}

/// Check the exact typed P04 values and the slot conditions shared by the standalone HEAD fixtures.
fn check_p04(h: &HeadFile, sel: Sel, expected_a: u32, expected_b: u32) -> Result<(), String> {
    let SlotClass::Valid(a) = &h.a else {
        return Err(format!("expected valid slot A, got {:?}", h.a));
    };
    let b = match (&h.b, sel) {
        (SlotClass::Valid(slot), Sel::B | Sel::InitMismatch) => slot,
        (SlotClass::Fatal(fault, Some(slot)), Sel::Fatal(Choice::B, 5))
            if fault.check == 5 && fault.reason.contains("hist_frame_bytes") =>
        {
            slot
        }
        (got, _) => return Err(format!("slot B classification {got:?}, expected {sel:?}")),
    };
    let values = (a.init.hist_frame_bytes, b.init.hist_frame_bytes);
    if values != (expected_a, expected_b) {
        return Err(format!(
            "hist_frame_bytes (A, B) {values:?}, expected ({expected_a}, {expected_b})"
        ));
    }
    if b.slot_seq <= a.slot_seq {
        return Err(format!(
            "slot B must be newer: A={}, B={}",
            a.slot_seq, b.slot_seq
        ));
    }
    let mut b_init = b.init;
    b_init.hist_frame_bytes = a.init.hist_frame_bytes;
    if a.init != b_init || a.project_oid_algo != b.project_oid_algo {
        return Err(
            "slots must agree on every other init parameter and on the project algorithm".into(),
        );
    }
    Ok(())
}

fn check(path: &str, expect: &Expect) -> Result<(), String> {
    let base = family("hex");
    let b = read(&base.join(path));
    match expect {
        File(k) => {
            let got = fixture::check_file(&b, Some(stem(path))).map_err(|e| e.to_string())?;
            if got != *k {
                return Err(format!("decoded as {got:?}, not {k:?}"));
            }
        }
        ReservedCodec(k, values) => {
            // check_file reaches V-3 only on success. Check kind and identity independently
            // so a misnamed or malformed container cannot satisfy a negative expectation.
            let got = fixture::kind_of(&b);
            if got != Some(*k) {
                return Err(format!("file kind {got:?}, expected {k:?}"));
            }
            fixture::sealed_identity(stem(path), &b).map_err(|e| e.to_string())?;
            let Err(e) = fixture::check_file(&b, None) else {
                return Err(format!(
                    "{k:?} accepted; expected reserved codec {values:?}"
                ));
            };
            if !values.iter().any(|&codec| {
                matches!(codec, 2 | 4)
                    && e.reason
                        == format!("codec byte {codec} not admitted in format v1 [F10 §3.1]")
            }) {
                return Err(format!("expected reserved codec {values:?}, got {e}"));
            }
        }
        Head(sel) | HeadP04(sel, _, _) => {
            let h = fixture::check_head(&b).map_err(|e| e.to_string())?;
            let chosen = h.choose();
            match (&chosen, sel) {
                (Ok((Choice::A, _)), Sel::A | Sel::Some)
                | (Ok((Choice::B, _)), Sel::B | Sel::Some)
                | (Err(Refusal::NoValidSlot), Sel::None)
                | (Err(Refusal::EqualSeq), Sel::EqualSeq)
                | (Err(Refusal::InitMismatch), Sel::InitMismatch) => {}
                (Err(Refusal::Fatal(c, f)), Sel::Fatal(want_c, want_check))
                    if c == want_c && f.check == *want_check => {}
                (got, _) => return Err(format!("selection {got:?}, the fixture states {sel:?}")),
            }
            if let HeadP04(_, expected_a, expected_b) = expect {
                check_p04(&h, *sel, *expected_a, *expected_b)?;
                if let Ok((_, slot)) = chosen
                    && slot.init.hist_frame_bytes != *expected_b
                {
                    return Err(format!(
                        "selected hist_frame_bytes {}, expected {expected_b}",
                        slot.init.hist_frame_bytes
                    ));
                }
            }
        }
        Log(head, more, end, tail) => {
            let (slot, lc, ext) = scan_of(head, path, more)?;
            let s = &lc.scan;
            match (end, &s.stop) {
                (Zero, Stop::End(_) | Stop::Clean) => {
                    if !lc.zero_tail {
                        return Err(format!(
                            "bytes after the end of the valid log {} are not zero",
                            s.end
                        ));
                    }
                    if s.end < slot.committed_lsn {
                        return Err(format!(
                            "the valid log ends at {} below committed_lsn {}",
                            s.end, slot.committed_lsn
                        ));
                    }
                }
                (At(p), Stop::End(_)) if s.end == *p && *p >= slot.durable_lsn => {}
                (Corrupt(p), Stop::Corrupt(_)) if s.end == *p && *p < slot.durable_lsn => {}
                (_, stop) => {
                    return Err(format!(
                        "the scan stopped at {} ({stop:?}), the fixture states {end:?}",
                        s.end
                    ));
                }
            }
            seq_ring_names_commits(&slot, s)?;
            fixture::check_head_fold(&slot, s).map_err(|e| e.to_string())?;
            let e = slot.init.log_extent_bytes;
            let n = u32::try_from(s.end / e + 1).unwrap_or(u32::MAX);
            let got = match ext.iter().find(|x| x.0 == n) {
                Some((_, bytes)) => {
                    let recs = fixture::walk_tail(bytes, (s.end % e) as usize)
                        .map_err(|e| e.to_string())?;
                    Tail {
                        decoded: recs.iter().filter(|r| r.decoded.is_ok()).count(),
                        refused: recs.iter().filter(|r| r.decoded.is_err()).count(),
                    }
                }
                None => NO_TAIL,
            };
            if got != *tail {
                return Err(format!(
                    "after the end of the scan: {got:?}, the fixture states {tail:?}"
                ));
            }
        }
        Fragment(f) => {
            fixture::check_fragment(f, &b).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// E3 over every hex fixture.
#[test]
fn hex_fixtures() {
    run_all(
        "fixtures/hex",
        &table(),
        |x| x.0.to_owned(),
        KNOWN,
        |x| check(x.0, &x.1),
    );
}

/// Every `.bin` is in the table (as a fixture or an extent of one) and every `.hex` has its assembled `.bin`.
#[test]
fn hex_table_is_complete() {
    let base = family("hex");
    let t = table();
    let mut named: Vec<&str> = t.iter().map(|x| x.0).collect();
    for (_, e) in &t {
        if let Log(h, more, _, _) = e {
            named.push(h);
            named.extend(more.iter());
        }
    }
    let mut missing = Vec::new();
    for p in walk(&base) {
        let r = rel(&p, &base);
        match p.extension().and_then(|e| e.to_str()) {
            Some("bin") if !named.contains(&r.as_str()) => {
                missing.push(format!("{r}: not in the table"))
            }
            Some("hex") if !p.with_extension("bin").exists() => missing.push(format!(
                "{r}: no assembled .bin beside it (cargo xtask hex)"
            )),
            _ => {}
        }
    }
    for n in &named {
        if !base.join(n).exists() {
            missing.push(format!("{n}: in the table but not on disk"));
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

/// One reference to a sealed file ([F09 §17.1] V-8): who holds it and what it states.
struct Reference {
    /// Where the reference is (for the failure text).
    holder: String,
    /// The file it names.
    file: FileName,
    /// `total_len`, when the reference states it.
    total_len: Option<u64>,
    /// The 16-byte digest, when the reference states it.
    digest16: Option<[u8; 16]>,
    /// `upto_lsn`, when the reference states it.
    upto_lsn: Option<u64>,
    /// `from_lsn`, when the reference states it.
    from_lsn: Option<u64>,
}

impl Reference {
    fn new(holder: String, file: FileName) -> Reference {
        Reference {
            holder,
            file,
            total_len: None,
            digest16: None,
            upto_lsn: None,
            from_lsn: None,
        }
    }
}

/// The family of a `SegRef.kind` ([F04 §4.1]: 1 base, 2 delta, 3 dict).
fn segref_file(s: &moirai_format_oracle::head::SegRef) -> FileName {
    FileName {
        family: match s.kind {
            1 => 3,
            2 => 4,
            _ => 7,
        },
        ref_id: 0,
        file_no: s.file_no,
    }
}

fn segref_reference(holder: String, s: &moirai_format_oracle::head::SegRef) -> Reference {
    let mut r = Reference::new(holder, segref_file(s));
    r.digest16 = Some(s.blake3_16);
    if s.kind != 3 {
        r.upto_lsn = Some(s.upto_lsn);
    }
    r
}

/// A ref's `promoted_seg` ([F11 §3.1]) as a reference: it names `seg.b<ref_id>.<K>` by the ref's id and K, and states
/// nothing more of the file.
fn promoted_reference(holder: String, ref_id: u32, k: u32) -> Reference {
    Reference::new(
        holder,
        FileName {
            family: 5,
            ref_id,
            file_no: k,
        },
    )
}

/// The references a store's `HEAD` slot and scanned log hold ([F04 §4.1], [F05 §9.1] `cs_ref`, §9.9, §9.10
/// `promoted_seg`).
fn log_references(slot: &HeadSlot, scan: &Scan, head: &str) -> Vec<Reference> {
    let mut v: Vec<Reference> = slot.segments[..usize::from(slot.n_segments)]
        .iter()
        .map(|s| segref_reference(format!("{head} SegRef"), s))
        .collect();
    for rec in scan.groups.iter().flat_map(|g| &g.records) {
        let at = format!("the record at lsn {}", rec.hdr.lsn);
        match &rec.payload {
            Payload::Commit(c) => {
                if let Some((f, len, d)) = c.cs_ref {
                    let mut r = Reference::new(
                        format!("{at} (cs_ref)"),
                        FileName {
                            family: 9,
                            ref_id: 0,
                            file_no: f,
                        },
                    );
                    r.total_len = Some(len);
                    r.digest16 = Some(d);
                    v.push(r);
                }
            }
            Payload::RefTable(entries) => {
                for e in entries {
                    if let Some(u) = e.upsert.as_ref().filter(|u| u.promoted_seg != 0) {
                        v.push(promoted_reference(
                            format!("{at} (RefTable promoted_seg)"),
                            e.ref_id,
                            u.promoted_seg,
                        ));
                    }
                }
            }
            Payload::Checkpoint(ck) => {
                if let Some((_, _, segs)) = &ck.set {
                    v.extend(
                        segs.iter()
                            .map(|s| segref_reference(format!("{at} (set)"), s)),
                    );
                }
                for p in ck.promotions.iter().flatten() {
                    let mut r = Reference::new(
                        format!("{at} (Promotion)"),
                        FileName {
                            family: 5,
                            ref_id: p.ref_id,
                            file_no: p.seg_file,
                        },
                    );
                    r.total_len = Some(p.total_len);
                    r.digest16 = Some(p.digest);
                    v.push(r);
                }
                for t in ck.retirements.iter().flatten() {
                    let mut r = Reference::new(
                        format!("{at} (Retirement)"),
                        FileName {
                            family: 2,
                            ref_id: 0,
                            file_no: t.hist_file,
                        },
                    );
                    r.total_len = Some(t.total_len);
                    r.digest16 = Some(t.digest);
                    v.push(r);
                }
                for e in ck.added.iter().flatten() {
                    let mut r = Reference::new(
                        format!("{at} (FileEntry)"),
                        FileName {
                            family: e.file.family,
                            ref_id: e.file.ref_id,
                            file_no: e.file.file_no,
                        },
                    );
                    r.total_len = Some(e.total_len);
                    r.digest16 = Some(e.digest);
                    v.push(r);
                }
            }
            _ => {}
        }
    }
    v
}

/// The rows of a segment's `FILES` section ([F09 §14.4]) and the `promoted_seg` of its `REFS` rows ([F11 §3.1]) as
/// references, read from the sections alone.
fn segment_references(name: &str, b: &[u8]) -> Result<Vec<Reference>, String> {
    if !b.starts_with(b"KSEG") {
        return Ok(Vec::new());
    }
    let c = segment::decode_container(b).map_err(|e| format!("{name}: {e}"))?;
    let seg = match c.hdr.seg_kind {
        3 => SegKind::Base,
        4 => SegKind::Delta,
        _ => return Ok(Vec::new()),
    };
    let table = |t: Table| -> Result<Option<runtime::Section>, String> {
        c.entries
            .iter()
            .zip(&c.sections)
            .find(|(e, _)| e.tag == t.tag())
            .map(|(_, (bytes, at))| {
                runtime::decode_section(t, bytes, *at, seg)
                    .map_err(|e| format!("{name} {t:?}: {e}"))
            })
            .transpose()
    };
    let mut v = Vec::new();
    for row in table(Table::Refs)?.iter().flat_map(|s| &s.rows) {
        let k = row.u("promoted_seg") as u32;
        if k != 0 {
            v.push(promoted_reference(
                format!("{name} REFS promoted_seg"),
                row.u("ref_id") as u32,
                k,
            ));
        }
    }
    let Some(s) = table(Table::Files)? else {
        return Ok(v);
    };
    for row in &s.rows {
        let FV::FileRef(family, ref_id, file_no) = *row.get("file") else {
            continue;
        };
        let mut r = Reference::new(
            format!("{name} FILES"),
            FileName {
                family,
                ref_id,
                file_no,
            },
        );
        if row.u("flags") & 1 == 0 {
            r.total_len = Some(row.u("total_len"));
            r.digest16 = Some(row.bytes("digest16").try_into().expect("16"));
            if matches!(family, 2 | 5) {
                r.upto_lsn = Some(row.u("upto_lsn"));
            }
            if family == 2 {
                r.from_lsn = Some(row.u("from_lsn"));
            }
        }
        v.push(r);
    }
    Ok(v)
}

/// [F09 §17.1] V-8 over one store: every reference its `HEAD`, its log and its segments' `FILES` and `REFS` sections
/// hold to a sealed file of the store's fixtures states that file's `total_len`, digest and bounds (a ref's
/// `promoted_seg`, in a `RefTable` record or a `REFS` row, names `seg.b<ref_id>.<K>` by the ref id and K that the
/// file's header carries, V-3, and states nothing more); and every sealed file of the store is named by at least one
/// reference ([F09 §14.4]: `HEAD`, the log and `FILES` name every live file; a released file was named by the log that
/// made it live).
fn check_store(dir: &str, head: &str, log: &str, more: &[&str]) -> Result<(), String> {
    let base = family("hex");
    let mut files: BTreeMap<FileName, (String, Sealed)> = BTreeMap::new();
    let mut refs = Vec::new();
    for p in walk(&base.join(dir)) {
        let r = rel(&p, &base);
        let s = stem(&r);
        if !r.ends_with(".bin") || FileName::parse(s).is_none() {
            continue;
        }
        let b = read(&p);
        let sealed = fixture::sealed_identity(s, &b).map_err(|e| format!("{r}: {e}"))?;
        refs.extend(segment_references(&r, &b)?);
        files.insert(sealed.name, (r, sealed));
    }
    let (slot, lc, _) = scan_of(head, log, more)?;
    refs.extend(log_references(&slot, &lc.scan, head));
    let mut named = BTreeSet::new();
    let mut failures = Vec::new();
    for r in &refs {
        let Some((path, f)) = files.get(&r.file) else {
            continue;
        };
        named.insert(r.file);
        let checks = [
            ("total_len", r.total_len, f.total_len),
            ("upto_lsn", r.upto_lsn, f.upto_lsn),
            ("from_lsn", r.from_lsn, f.from_lsn),
        ];
        for (what, got, want) in checks {
            if let Some(g) = got
                && g != want
            {
                failures.push(format!(
                    "{}: {what} {g} for {path}, whose header says {want}",
                    r.holder
                ));
            }
        }
        if let Some(d) = r.digest16
            && d != f.digest16
        {
            failures.push(format!(
                "{}: a digest that is not {path}'s recorded digest",
                r.holder
            ));
        }
    }
    for (n, (path, _)) in &files {
        if !named.contains(n) {
            failures.push(format!(
                "{path}: no HEAD, log record or FILES row of the store names it"
            ));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// [F09 §17.1] V-8: stores A, B and F reference their sealed files consistently.
#[test]
fn hex_store_references() {
    let mut failures = Vec::new();
    for (dir, head, log, more) in [
        (
            "store-a",
            "head/two-slot/new-new.bin",
            "store-a/log.1.bin",
            &[][..],
        ),
        (
            "store-b",
            "store-b/HEAD.bin",
            "store-b/log.1.bin",
            &["store-b/log.2.bin"][..],
        ),
        (
            "store-f",
            "store-f/HEAD.bin",
            "store-f/log.1.bin",
            &["store-f/log.2.bin"][..],
        ),
    ] {
        if let Err(e) = check_store(dir, head, log, more) {
            failures.push(format!("{dir}:\n{e}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The base and delta files of a main set ([F04 §4.1]: base first, then the deltas oldest first; the dictionary is no
/// layer).
fn main_set(segs: &[moirai_format_oracle::head::SegRef]) -> Vec<FileName> {
    segs.iter()
        .filter(|s| matches!(s.kind, 1 | 2))
        .map(segref_file)
        .collect()
}

/// [F09 §17.1] V-12 and the set-wide name checks over one store, with the symbols of every `SYMTAB` of its segments
/// ([F09 §17.1] last paragraph): every main set a `Checkpoint` record publishes ([F05 §9.9] bit 0) and the `HEAD`
/// names ([F04 §4.1]); every promoted branch segment on top of the set its `Promotion.base_pin` names ([F05 §9.9]: 0 =
/// the set the record publishes; [F09 §16.3]); and every changeset a bulk commit names ([F06 §9] `cs_ref`).
fn check_views(dir: &str, head: &str, log: &str, more: &[&str]) -> Result<(), String> {
    let base = family("hex");
    let mut segs: BTreeMap<FileName, (String, segment::Segment)> = BTreeMap::new();
    for p in walk(&base.join(dir)) {
        let r = rel(&p, &base);
        let Some(name) = FileName::parse(stem(&r))
            .filter(|n| r.ends_with(".bin") && matches!(n.family, 3 | 4 | 5 | 9))
        else {
            continue;
        };
        let s = segment::decode_segment(&read(&p)).map_err(|e| format!("{r}: {e}"))?;
        segs.insert(name, (r, s));
    }
    let syms = segment::SetSymbols::of(segs.values().map(|x| &x.1)).map_err(|e| e.to_string())?;
    let (slot, lc, _) = scan_of(head, log, more)?;
    let mut stacks: Vec<Vec<FileName>> =
        vec![main_set(&slot.segments[..usize::from(slot.n_segments)])];
    let mut published: BTreeMap<u64, Vec<FileName>> = BTreeMap::new();
    let mut changesets = Vec::new();
    for rec in lc.scan.groups.iter().flat_map(|g| &g.records) {
        match &rec.payload {
            Payload::Checkpoint(ck) => {
                let own = ck.set.as_ref().map(|(_, _, s)| main_set(s));
                if let Some(set) = &own {
                    published.insert(rec.hdr.lsn, set.clone());
                    stacks.push(set.clone());
                }
                for p in ck.promotions.iter().flatten() {
                    let pin = if p.base_pin == 0 {
                        own.as_ref()
                    } else {
                        published.get(&p.base_pin)
                    };
                    let mut st = pin
                        .ok_or_else(|| {
                            format!(
                                "the Promotion at lsn {} pins a set no scanned Checkpoint publishes",
                                rec.hdr.lsn
                            )
                        })?
                        .clone();
                    st.push(FileName {
                        family: 5,
                        ref_id: p.ref_id,
                        file_no: p.seg_file,
                    });
                    stacks.push(st);
                }
            }
            Payload::Commit(c) => {
                if let Some((f, _, _)) = c.cs_ref {
                    changesets.push(FileName {
                        family: 9,
                        ref_id: 0,
                        file_no: f,
                    });
                }
            }
            _ => {}
        }
    }
    stacks.sort();
    stacks.dedup();
    let get = |n: &FileName| {
        segs.get(n)
            .map(|(p, s)| (p.as_str(), s))
            .ok_or_else(|| format!("{dir}/{} is named by the store but not a fixture", n.name()))
    };
    let mut failures = Vec::new();
    let mut checked = BTreeSet::new();
    for st in &stacks {
        let layers = st.iter().map(get).collect::<Result<Vec<_>, _>>()?;
        checked.extend(st.iter().copied());
        if let Err(e) = segment::check_stack(&layers, &syms) {
            failures.push(e.to_string());
        }
    }
    for n in &changesets {
        let (p, s) = get(n)?;
        checked.insert(*n);
        if let Err(e) = segment::check_changeset(p, s, &syms) {
            failures.push(e.to_string());
        }
    }
    for (n, (p, _)) in &segs {
        if !checked.contains(n) {
            failures.push(format!("{p}: in no set, promotion or cs_ref of the store"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// [F09 §17.1] V-12 and the set-wide name order: stores A, B and F.
#[test]
fn hex_store_views() {
    let mut failures = Vec::new();
    for (dir, head, log, more) in [
        (
            "store-a",
            "head/two-slot/new-new.bin",
            "store-a/log.1.bin",
            &[][..],
        ),
        (
            "store-b",
            "store-b/HEAD.bin",
            "store-b/log.1.bin",
            &["store-b/log.2.bin"][..],
        ),
        (
            "store-f",
            "store-f/HEAD.bin",
            "store-f/log.1.bin",
            &["store-f/log.2.bin"][..],
        ),
    ] {
        if let Err(e) = check_views(dir, head, log, more) {
            failures.push(format!("{dir}:\n{e}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// [F05 §10.3] into [F11 §13.4] and §13.5 over one store: every main set the `HEAD` and the scanned `Checkpoint` records
/// name is pushed layer by layer, base first, into the view of the layers under the next ([`fixture::TableView`]);
/// each layer whose window `[from_lsn, upto_lsn)` the scanned records cover has its `DROPPED` and `HARVEST` sections
/// checked against the fold of that window ([`fixture::check_segment_folds`]), a layer without them for their absence.
/// The segment `named` must be one of the checked layers.
fn check_store_folds(
    dir: &str,
    (head, log, more): (&str, &str, &[&str]),
    named: &str,
) -> Result<(), String> {
    let base = family("hex");
    let mut segs: BTreeMap<FileName, (String, segment::Segment)> = BTreeMap::new();
    for p in walk(&base.join(dir)) {
        let r = rel(&p, &base);
        let Some(name) =
            FileName::parse(stem(&r)).filter(|n| r.ends_with(".bin") && matches!(n.family, 3 | 4))
        else {
            continue;
        };
        let s = segment::decode_segment(&read(&p)).map_err(|e| format!("{r}: {e}"))?;
        segs.insert(name, (r, s));
    }
    let (slot, lc, _) = scan_of(head, log, more)?;
    let records = fixture::FoldRecords::of_scan(&lc.scan);
    let mut sets = vec![main_set(&slot.segments[..usize::from(slot.n_segments)])];
    for rec in lc.scan.groups.iter().flat_map(|g| &g.records) {
        if let Payload::Checkpoint(ck) = &rec.payload
            && let Some((_, _, s)) = &ck.set
        {
            sets.push(main_set(s));
        }
    }
    sets.sort();
    sets.dedup();
    let mut failures = Vec::new();
    let mut checked = false;
    for set in &sets {
        let mut view = fixture::TableView::default();
        for n in set {
            let (path, seg) = segs.get(n).ok_or_else(|| {
                format!("{dir}/{} is named by the store but not a fixture", n.name())
            })?;
            if records.start <= seg.hdr.from_lsn && seg.hdr.upto_lsn <= records.end {
                if let Err(e) = fixture::check_segment_folds(seg, &view, &records) {
                    failures.push(format!("{path}: {e}"));
                }
                checked |= n.name() == named;
            }
            view.push_segment(seg).map_err(|e| format!("{path}: {e}"))?;
        }
    }
    if !checked {
        failures.push(format!(
            "{dir}/{named}: in no main set of the store whose window the records [{}, {}) cover",
            records.start, records.end
        ));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// [F05 §10.3] into [F11 §13.4] and §13.5 (spec sync 3): store F's `DROPPED` and `HARVEST` sections, which `seg.d2`
/// carries (INDEX.md §3.11), are the fold of its log over the segment's window.
#[test]
fn hex_store_table_folds() {
    if let Err(e) = check_store_folds(
        "store-f",
        (
            "store-f/HEAD.bin",
            "store-f/log.1.bin",
            &["store-f/log.2.bin"],
        ),
        "seg.d2",
    ) {
        panic!("store-f: {e}");
    }
}

/// [F01 §8.2–§8.3], [F08 §4], [F09 §5.3]: two adjacent CREATOR rows at the full widths.
#[test]
fn creator_column_preserves_full_widths() {
    use moirai_format_oracle::prim::Reader;
    use moirai_format_oracle::value::Creator;

    let bytes = [
        0x67, 0x45, 0x23, 0x81, 0xCD, 0xAB, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    ];
    let rows = [
        Creator {
            actor: 0x8123_4567,
            role: 0xABCD,
        },
        Creator {
            actor: u32::MAX,
            role: u16::MAX,
        },
    ];
    let mut reader = Reader::new(&bytes);
    for expected in rows {
        assert_eq!(
            Creator::decode(&mut reader).expect("six-byte CREATOR"),
            expected
        );
    }
    assert!(reader.is_empty(), "CREATOR consumes six bytes per row");
    assert_eq!(
        segment::encode_sec(&segment::Sec::Creator(rows.to_vec())),
        bytes,
        "CREATOR must encode all actor and role bytes",
    );
}

/// [F08 §4], [F09 §4.7, §5.3]: Store A's main #7 retains c1's creator through c16 and the rollup.
#[test]
fn item_1a_known_locator_witness() {
    use moirai_format_oracle::commit::{Commit, Op, OpFrame};
    use moirai_format_oracle::log::{Record, Stop};
    use moirai_format_oracle::prim::Reader;
    use std::ops::Range;

    fn owner_run(commit: &Commit, owner: u32) -> Range<usize> {
        let mut positions = commit
            .ops
            .iter()
            .enumerate()
            .filter_map(|(i, f)| (f.prev_owner() == Some(owner)).then_some(i));
        let first = positions.next().expect("owner has a prev-bearing frame");
        let mut end = first + 1;
        for i in positions {
            assert_eq!(i, end, "c{} owner #{owner} has multiple runs", commit.seq);
            end += 1;
        }
        let frames = &commit.ops[first..end];
        for (i, frame) in frames.iter().enumerate() {
            assert_eq!((frame.more, frame.cont), (i + 1 != frames.len(), i != 0));
        }
        first..end
    }

    fn decode_span(bytes: &[u8]) -> Result<Vec<OpFrame>, moirai_format_oracle::prim::Error> {
        let mut r = Reader::new(bytes);
        let mut frames = Vec::new();
        while !r.is_empty() {
            frames.push(OpFrame::decode(&mut r)?);
        }
        Ok(frames)
    }

    fn pair(range: Range<usize>) -> (u32, u32) {
        (
            range.start.try_into().unwrap(),
            range.len().try_into().unwrap(),
        )
    }

    fn exact_run(raw: &[u8], locator: (u32, u32), span: Range<usize>, want: &[OpFrame]) -> bool {
        let start = locator.0 as usize;
        let size = locator.1 as usize;
        start == span.start
            && size == span.len()
            && decode_span(&raw[span]).is_ok_and(|got| {
                got.first().is_some_and(|f| !f.cont)
                    && got.last().is_some_and(|f| !f.more)
                    && got == want
            })
    }

    fn previous(from: &Record, to: &Record, frame: &OpFrame) {
        let prev = from
            .hdr
            .lsn
            .checked_sub(to.hdr.lsn)
            .expect("earlier Commit");
        assert!(prev > 0);
        assert_eq!(
            frame.op.prev(),
            Some(prev),
            "previous owner record of lsn {}",
            from.hdr.lsn
        );
        assert!(!frame.cont);
    }

    let (slot, log, extents) =
        scan_of("head/two-slot/new-new.bin", "store-a/log.1.bin", &[]).expect("decode Store A log");
    assert_eq!(
        (log.scan.groups.len(), log.scan.end, log.zero_tail),
        (52, slot.committed_lsn, true),
        "{:?}",
        log.scan.stop,
    );
    assert!(matches!(log.scan.stop, Stop::End(_)), "{:?}", log.scan.stop);
    let extent = &extents[0].1;
    let commit = |seq, ref_id| {
        let mut matched = log
            .scan
            .groups
            .iter()
            .flat_map(|group| &group.records)
            .filter_map(|record| match &record.payload {
                Payload::Commit(commit) if commit.seq == seq => Some((record, commit.as_ref())),
                _ => None,
            });
        let (record, commit) = matched.next().unwrap_or_else(|| panic!("missing c{seq}"));
        assert!(matched.next().is_none(), "multiple records for c{seq}");
        assert_eq!(commit.ref_id, ref_id, "c{seq}");
        (record, commit)
    };
    let raw = |record: &Record| {
        let start = usize::try_from(record.hdr.lsn).expect("LSN in Store A log.1");
        &extent[start..start + record.hdr.len as usize]
    };
    let known = |from: &Record, to: &Record, c: &Commit, f: &OpFrame, run: Range<usize>| {
        previous(from, to, f);
        let locator @ (at, len) = f.locator.expect("known locator field");
        assert!(at >= 32 && (1..=4096).contains(&len));
        assert!(u64::from(at) + u64::from(len) <= f.op.prev().unwrap());
        let target = raw(to);
        let ranges =
            fixture::commit_frame_ranges(to, target).expect("byte-identical Commit record");
        let span = ranges[run.start].start..ranges[run.end - 1].end;
        assert!(
            exact_run(target, locator, span.clone(), &c.ops[run]),
            "locator {locator:?} did not cover {span:?} in c{}",
            c.seq,
        );
        (ranges, span)
    };

    let (r1, c1) = commit(1, 0);
    let (r2, c2) = commit(2, 0);
    let (r3, c3) = commit(3, 0);
    assert_eq!(owner_run(c3, 1), 0..1);
    let [single] = c3.ops.as_slice() else {
        panic!("c3 carries the singleton owner run");
    };
    assert!(matches!(single.op, Op::SetStatus { id: 1, .. }));

    let run2 = owner_run(c2, 1);
    assert_eq!(run2, 0..10);
    assert!(matches!(c2.ops[9].op, Op::SetBody { id: 1, .. }));
    assert_eq!(c2.ops[10].prev_owner(), Some(2));
    let (ranges, span) = known(r3, r2, c2, single, run2.clone());
    let short = ranges[0].clone();
    let late = ranges[1].start..span.end;
    let target = raw(r2);
    assert_eq!(decode_span(&target[short.clone()]).unwrap(), &c2.ops[..1]);
    assert_eq!(decode_span(&target[late.clone()]).unwrap(), &c2.ops[1..10]);
    for partial in [short, late] {
        assert!(!exact_run(
            target,
            pair(partial),
            span.clone(),
            &c2.ops[run2.clone()]
        ));
    }

    let run1 = owner_run(c1, 1);
    assert_eq!(run1, 1..6);
    assert!(matches!(c1.ops[0].op, Op::Schema { .. }));
    assert!(
        c1.ops[run1.clone()]
            .iter()
            .all(|f| f.op.prev() == Some(0) && f.locator.is_none())
    );
    known(r2, r1, c1, &c2.ops[0], run1);

    let ck_record = &log.scan.groups[21].records[0];
    let Payload::Checkpoint(checkpoint) = &ck_record.payload else {
        panic!("g22 starts with its checkpoint");
    };
    let (bound, _, _) = checkpoint
        .set
        .as_ref()
        .expect("g22 publishes a segment set");
    assert!(r2.hdr.lsn < *bound);
    for (seq, owner) in [(13, 5), (16, 7)] {
        let (record, c) = commit(seq, 0);
        assert!(record.hdr.lsn > ck_record.hdr.lsn);
        let f = &c.ops[owner_run(c, owner).start];
        previous(record, r2, f);
        assert_eq!(f.locator, Some((0, 0)), "c{seq} owner #{owner}");
    }

    let (r6, c6) = commit(6, 0);
    let (r7, c7) = commit(7, 0);
    let (r11, c11) = commit(11, 2);
    let (r12, c12) = commit(12, 2);
    assert_eq!(c11.ref_seq, 1);
    assert_eq!((c12.ref_seq, c12.prev_on_ref), (2, Some(r11.hdr.lsn)));
    assert_eq!(owner_run(c11, 1), 0..1);
    let violation = &c11.ops[1];
    let Op::Violation { key: Some(key), .. } = &violation.op else {
        panic!("c11's second frame is the keyed Violation");
    };
    assert_eq!(key.owner(), Some(1));
    assert_eq!(
        (
            violation.more,
            violation.cont,
            violation.op.prev(),
            violation.locator
        ),
        (false, false, None, None)
    );
    for (owner, prior, prior_commit) in [(1, r6, c6), (11, r7, c7)] {
        let staging = owner_run(c11, owner);
        let first = &c11.ops[staging.start];
        assert!(matches!(first.op, Op::Conflict { .. }));
        known(
            r11,
            prior,
            prior_commit,
            first,
            owner_run(prior_commit, owner),
        );
        let resolve = &c12.ops[owner_run(c12, owner).start];
        assert!(matches!(resolve.op, Op::Resolve { .. }));
        known(r12, r11, c11, resolve, staging);
    }
}

// [F13 §3.3 I10] on Store A's ordinary commit c2.
#[test]
fn store_a_g6_pins_commit_provenance_and_ordered_frames() {
    use moirai_format_oracle::commit::{Op, kind};
    use moirai_format_oracle::prim::Oid;
    use moirai_format_oracle::value::Value;

    const START: usize = 4244;
    const END: usize = 5641;
    let (_, log, extents) =
        scan_of("head/two-slot/new-new.bin", "store-a/log.1.bin", &[]).expect("decode Store A log");
    let group = log
        .scan
        .groups
        .iter()
        .find(|group| group.lsn == START as u64)
        .expect("Store A group g6");
    assert_eq!(group.lsn + group.len, END as u64, "g6 end");
    let [record] = group.records.as_slice() else {
        panic!("g6 must contain exactly one record");
    };
    assert_eq!(record.hdr.lsn, START as u64, "g6 record start");
    assert_eq!(
        record.hdr.lsn + u64::from(record.hdr.len),
        END as u64,
        "g6 record end"
    );
    assert_eq!(
        (record.hdr.kind, record.hdr.flags),
        (1, 0x06),
        "g6 raw header"
    );
    let Payload::Commit(commit) = &record.payload else {
        panic!("g6 must be a Commit");
    };

    assert_eq!((commit.seq, commit.kind), (2, kind::ORDINARY));
    assert_eq!((commit.actor, commit.role, commit.session), (2, 2, 1));
    assert_eq!((commit.ref_sym, commit.ref_id), (1, 0));
    let git = commit.git.as_ref().expect("c2 Git provenance");
    assert_eq!(git.algo, 1);
    assert_eq!(
        git.head,
        Some(Oid::Sha1([
            0x9e, 0x8d, 0x7c, 0x6b, 0x5a, 0x49, 0x38, 0x27, 0x16, 0x05, 0x1f, 0x2e, 0x3d, 0x4c,
            0x5b, 0x6a, 0x79, 0x88, 0x12, 0x03,
        ])),
        "c2 Git HEAD",
    );
    assert_eq!((git.branch, git.worktree), (1, 1));
    assert_eq!(
        commit.idem.map(|(key, _)| key),
        Some([
            0x6d, 0xfd, 0xa6, 0xc3, 0xb6, 0xa4, 0x9e, 0x6a, 0xa9, 0x37, 0x60, 0xf8, 0x3a, 0x53,
            0xd3, 0x9d,
        ]),
    );
    assert_eq!(commit.msg.as_deref(), Some("retune the flush path"));

    assert_eq!(commit.ops.len(), 20);
    assert!(matches!(
        commit.ops[0].op,
        Op::SetStatus {
            id: 1,
            old: (0, 0),
            new: (1, 0),
            ..
        }
    ));
    assert!(matches!(
        commit.ops[1].op,
        Op::SetField {
            id: 1,
            name: 4,
            old: Value::Int(3),
            new: Value::Int(-3),
            ..
        }
    ));
    let [(1, extent)] = extents.as_slice() else {
        panic!("expected Store A log.1 extent");
    };
    let ranges = fixture::commit_frame_ranges(record, &extent[START..END])
        .expect("byte-identical g6 Commit record");
    assert_eq!(ranges[..2], [342..355, 355..365]);
}

// [F05 §9.4] Store A's durable lease identities across g42–g45.
#[test]
fn store_a_g42_g45_pins_lease_identity_and_token_continuity() {
    use moirai_format_oracle::log::LeaseEvent;

    let (_, log, _) =
        scan_of("head/two-slot/new-new.bin", "store-a/log.1.bin", &[]).expect("decode Store A log");
    let mut groups = log.scan.groups.iter().skip_while(|group| group.lsn < 16153);
    let [role_claim, renew, release, task_claim] = [
        (42, 16153, 16342, (2, 2)),
        (43, 16342, 16459, (2, 2)),
        (44, 16459, 16518, (2, 2)),
        (45, 16518, 16725, (3, 3)),
    ]
    .map(|(number, start, end, identity)| {
        let group = groups.next().unwrap_or_else(|| panic!("missing g{number}"));
        assert_eq!(
            (group.lsn, group.lsn + group.len),
            (start, end),
            "g{number} span"
        );
        let [record] = group.records.as_slice() else {
            panic!("g{number} must contain exactly one record");
        };
        assert_eq!(
            (record.hdr.lsn, record.hdr.lsn + u64::from(record.hdr.len)),
            (start, end),
            "g{number} record span"
        );
        let Payload::Lease(lease) = &record.payload else {
            panic!("g{number} must be a Lease");
        };
        assert_eq!(
            (lease.lease_id, lease.token),
            identity,
            "g{number} lease identity"
        );
        &lease.event
    });

    let LeaseEvent::Claim(role) = role_claim else {
        panic!("g42 must be a Claim");
    };
    assert_eq!(
        (role.node, role.lkind, role.lflags),
        (0, 2, 1),
        "g42 session role"
    );
    assert!(
        matches!(renew, LeaseEvent::Renew(..)),
        "g43 must be a Renew"
    );
    assert_eq!(*release, LeaseEvent::Release(1), "g44 explicit Release");
    let LeaseEvent::Claim(task) = task_claim else {
        panic!("g45 must be a Claim");
    };
    assert_eq!((task.node, task.lkind, task.lflags), (11, 1, 0), "g45 task");
}

#[test]
fn store_a_creator_survives_updates_and_rollup() {
    use moirai_format_oracle::commit::{Op, OpFrame};
    use moirai_format_oracle::segment::{Sec, Segment};

    fn section(seg: &Segment, tag: u16) -> &Sec {
        seg.sections
            .iter()
            .find_map(|(entry, contents)| (entry.tag == tag).then_some(contents))
            .unwrap_or_else(|| panic!("missing section {tag:#06x}"))
    }

    fn upper_row(seg: &Segment, id: u32) -> Option<usize> {
        let Sec::Ids(ids) = section(seg, 0x0001) else {
            panic!("expected IDS column");
        };
        ids.iter().position(|&candidate| candidate == id)
    }

    let (_, log, _) =
        scan_of("head/two-slot/new-new.bin", "store-a/log.1.bin", &[]).expect("decode Store A log");
    let records = || log.scan.groups.iter().flat_map(|group| &group.records);
    let main_commit = |seq| {
        records()
            .find_map(|record| match &record.payload {
                Payload::Commit(commit) if commit.ref_id == 0 && commit.seq == seq => Some(commit),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing main commit c{seq}"))
    };
    let c1 = main_commit(1);
    let births: Vec<_> = c1
        .ops
        .iter()
        .filter_map(|frame| match &frame.op {
            Op::Create {
                id: 7,
                c_actor,
                c_role,
                ..
            } => Some((*c_actor, *c_role)),
            _ => None,
        })
        .collect();
    assert_eq!(
        births,
        [(1, 1)],
        "c1 creates #7 under its own actor and role"
    );
    let origin = births[0];
    assert_eq!(origin, (c1.actor, c1.role));

    let c16 = main_commit(16);
    assert_eq!((c16.actor, c16.role), (2, 2));
    assert_ne!((c16.actor, c16.role), origin);
    assert!(matches!(
        c16.ops.as_slice(),
        [
            OpFrame {
                op: Op::SetField { id: 7, .. },
                ..
            },
            OpFrame {
                op: Op::SetField { id: 7, .. },
                ..
            }
        ]
    ));

    let checkpoint = |bit: u32| {
        let mut found = records().filter_map(|record| match &record.payload {
            Payload::Checkpoint(checkpoint) if checkpoint.ckflags & (1u16 << bit) != 0u16 => {
                let (_, _, refs) = checkpoint
                    .set
                    .as_ref()
                    .expect("selected checkpoint has a set");
                let names = main_set(refs)
                    .iter()
                    .map(FileName::name)
                    .collect::<Vec<_>>();
                Some((record.hdr.lsn, names))
            }
            _ => None,
        });
        let selected = found
            .next()
            .unwrap_or_else(|| panic!("missing checkpoint with bit {bit}"));
        assert!(
            found.next().is_none(),
            "multiple checkpoints with bit {bit}"
        );
        selected
    };
    let (runtime, deltas) = checkpoint(2);
    assert_eq!(deltas, ["seg.d1", "seg.d7", "seg.d8"]);
    let (rollup_lsn, rollup) = checkpoint(9);
    assert!(runtime < rollup_lsn);
    assert_eq!(rollup, ["seg.base.10"]);

    let dir = family("hex").join("store-a");
    let load = |name: &str| read(&dir.join(format!("{name}.bin")));
    let d1_bytes = load(deltas[0].as_str());
    let d7_bytes = load(deltas[1].as_str());
    let d8_bytes = load(deltas[2].as_str());
    let base_bytes = load(rollup[0].as_str());
    let d1 = segment::decode_segment(&d1_bytes).expect("decode seg.d1");
    let d7 = segment::decode_segment(&d7_bytes).expect("decode seg.d7");
    let d8 = segment::decode_segment(&d8_bytes).expect("decode seg.d8");
    let base = segment::decode_segment(&base_bytes).expect("decode seg.base.10");

    let id = 7;
    let d1_row = upper_row(&d1, id).expect("#7 in seg.d1");
    let d7_row = upper_row(&d7, id).expect("#7 in seg.d7");
    let base_row = usize::try_from(id - 1).expect("base row ordinal");
    assert_eq!((d1_row, d7_row, base_row), (6, 1, 6));
    assert!(matches!(section(&d8, 0x0001), Sec::Ids(ids) if ids.is_empty()));
    assert!(matches!(section(&d8, 0x0003), Sec::Creator(rows) if rows.is_empty()));
    let (newest, newest_row) = [(&deltas[2], &d8), (&deltas[1], &d7), (&deltas[0], &d1)]
        .into_iter()
        .find_map(|(name, seg)| upper_row(seg, id).map(|row| (name, row)))
        .expect("resolve #7 in pre-rollup main set");
    assert_eq!((newest.as_str(), newest_row), ("seg.d7", d7_row));

    for (name, bytes, decoded, row) in [
        ("seg.d1", &d1_bytes, &d1, d1_row),
        ("seg.d7", &d7_bytes, &d7, d7_row),
        ("seg.base.10", &base_bytes, &base, base_row),
    ] {
        let container = segment::decode_container(bytes).expect("decode CREATOR container");
        let (entry, (payload, _)) = container
            .entries
            .iter()
            .zip(container.sections)
            .find(|(entry, _)| entry.tag == 0x0003)
            .expect("CREATOR section");
        assert_eq!(
            payload.len() / 6,
            entry.count as usize,
            "{name} CREATOR count"
        );
        assert_eq!(payload.len() % 6, 0, "{name} CREATOR stride");
        assert_eq!(
            &payload[row * 6..(row + 1) * 6],
            &[1, 0, 0, 0, 1, 0],
            "{name} #7 raw CREATOR",
        );
        let Sec::Creator(creators) = section(decoded, 0x0003) else {
            panic!("{name} expects a CREATOR column");
        };
        let observed = (creators[row].actor, creators[row].role);
        assert_eq!(observed, origin, "{name} #7 CREATOR must match c1");
    }
}

/// [F09 §§13.5, 15.2], [F11 §§11, 12.4, 12.13]: typed Store A segment rows and all three settle epoch kinds.
#[test]
fn store_a_r4_segment_rows() {
    use moirai_format_oracle::prim::Oid;
    use moirai_format_oracle::runtime::{Epoch, Row, Slice};

    const GLOBIDX: u16 = 0x0084;
    const TREES: u16 = 0x0210;
    const ANCHORRES: u16 = 0x021a;

    fn section(seg: &segment::Segment, tag: u16) -> (&segment::SecEnt, &runtime::Section) {
        let (entry, segment::Sec::Runtime(table)) = seg
            .sections
            .iter()
            .find(|(entry, _)| entry.tag == tag)
            .unwrap()
        else {
            panic!("expected runtime section 0x{tag:04x}");
        };
        (entry, table)
    }

    let dir = family("hex").join("store-a");
    let delta_bytes = read(&dir.join("seg.d8.bin"));
    let delta = segment::decode_segment(&delta_bytes).expect("Store A seg.d8");
    let base =
        segment::decode_segment(&read(&dir.join("seg.base.10.bin"))).expect("Store A seg.base.10");

    let (_, delta_globs) = section(&delta, GLOBIDX);
    assert_eq!(delta_globs.hdr.form, 2);
    assert!(delta_globs.rows.is_empty());
    let (_, base_globs) = section(&base, GLOBIDX);
    assert_eq!(base_globs.hdr.form, 1);
    let [glob] = base_globs.rows.as_slice() else {
        panic!("expected one base GLOBIDX row");
    };
    assert_eq!(glob.u("n"), 11, "base GLOBIDX node");
    assert_eq!(glob.u("field"), 37);
    assert_eq!(glob.u("prefix_len"), 13);
    assert!(matches!(glob.slice("glob"), Slice::Text(text) if text == "crates/store/**"));

    let edited_uid = 0x0967_1df7_6134_862a_7644_c1c0_51e1_85dcu128.to_be_bytes();
    let fresh_uid = 0x2018_1b65_78a1_1c10_3486_13b2_6319_bb8bu128.to_be_bytes();
    let live_oid = Oid::Sha1([
        0xa9, 0x36, 0xe3, 0x7c, 0x01, 0xd6, 0x43, 0xcb, 0x4e, 0x9d, 0xf7, 0x7e, 0x93, 0xec, 0x3d,
        0x4f, 0x89, 0xfd, 0x77, 0xae,
    ]);
    let dead_oid = Oid::Sha1([
        0xd9, 0x4d, 0xb1, 0xaf, 0xfb, 0x1b, 0xdd, 0xd9, 0x49, 0x1c, 0xd7, 0x66, 0x62, 0x32, 0xdf,
        0xce, 0x91, 0x5c, 0x31, 0x10,
    ]);
    let check_anchor = |row: &Row, uid, oid, values| {
        assert_eq!(row.bytes("anchor"), &uid);
        assert_eq!(row.get("oid"), &FV::Oid(oid));
        assert_eq!(row.u("resolver_version"), 1);
        let fields = [
            "state",
            "detail",
            "flags",
            "first_line",
            "last_line",
            "score_num",
            "score_den",
        ];
        for (field, expected) in fields.into_iter().zip(values) {
            assert_eq!(row.u(field), expected, "ANCHORRES {field}");
        }
    };
    let (entry, anchors) = section(&delta, ANCHORRES);
    assert_eq!(entry.flags, 1);
    assert_eq!(anchors.hdr.form, 2);
    let [edited, dead, fresh] = anchors.rows.as_slice() else {
        panic!("expected three delta ANCHORRES rows");
    };
    check_anchor(edited, edited_uid, live_oid, [3, 62, 0, 6, 9, 17, 20]);
    check_anchor(dead, edited_uid, dead_oid, [0, 0, 0x80, 0, 0, 0, 0]);
    check_anchor(fresh, fresh_uid, live_oid, [1, 0, 0, 4, 4, 0, 1]);
    let (entry, anchors) = section(&base, ANCHORRES);
    assert_eq!(entry.flags, 1);
    assert_eq!(anchors.hdr.form, 1);
    let [edited, fresh] = anchors.rows.as_slice() else {
        panic!("expected two base ANCHORRES rows");
    };
    check_anchor(edited, edited_uid, live_oid, [3, 62, 0, 6, 9, 17, 20]);
    check_anchor(fresh, fresh_uid, live_oid, [1, 0, 0, 4, 4, 0, 1]);

    let tree_key = 0x1772_a51f_398d_0528_e157_f2f3_1bbf_f4acu128.to_be_bytes();
    let dirty_head = FV::Oid(Oid::Sha1([
        0x83, 0xbc, 0xc6, 0xa1, 0x14, 0xfc, 0x80, 0x22, 0x5d, 0x02, 0xce, 0x95, 0xee, 0xc8, 0x0e,
        0x37, 0x69, 0xb5, 0xf0, 0x74,
    ]));
    let full_tree = Epoch {
        scope_kind: 0,
        scope_ref: 0,
        digest: [0; 16],
        hlc: 0x01a0_c454_1d50_0000,
    };
    let lane_owned = Epoch {
        scope_kind: 1,
        scope_ref: 1,
        digest: 0xb0b8_a334_a9d1_824e_7c9b_a563_c3de_3c9au128.to_be_bytes(),
        hlc: 0x01a0_c454_1d50_0001,
    };
    for seg in [&delta, &base] {
        let (_, trees) = section(seg, TREES);
        assert_eq!(trees.hdr.form, 1);
        assert_eq!(trees.hdr.row_size, 201);
        let [tree] = trees.rows.as_slice() else {
            panic!("expected one TREES row");
        };
        assert_eq!(tree.bytes("key"), tree_key);
        assert_eq!(tree.u("flags"), 0x0d);
        assert_eq!(tree.u("last_settle_hlc"), 0x01a0_c454_1d50_0001);
        assert_eq!(tree.u("dirty_count"), 2);
        assert_eq!(tree.get("dirty_head"), &dirty_head);
        assert_eq!(tree.u("dirty_hlc"), 0x01a0_c454_1d50_0002);
        assert!(
            matches!(tree.slice("epochs"), Slice::Epochs(epochs) if epochs == &[full_tree, lane_owned])
        );
    }

    // Extend only the TREES body. F11 §2.1 gives the 24-byte RtHdr and §12.4 gives the row and epoch offsets.
    let container = segment::decode_container(&delta_bytes).expect("Store A seg.d8 container");
    let index = container
        .entries
        .iter()
        .position(|entry| entry.tag == TREES)
        .unwrap();
    let (body, at) = container.sections[index];
    let mut body = body.to_vec();
    const ROW: usize = 24;
    const EPOCH_REF: usize = ROW + 193;
    const PARTIAL_HLC: u64 = 0x1112_1314_1516_1718;
    assert_eq!(&body[16..24], &90u64.to_le_bytes());
    assert_eq!(&body[EPOCH_REF..EPOCH_REF + 4], &26u32.to_le_bytes());
    assert_eq!(&body[EPOCH_REF + 4..EPOCH_REF + 8], &64u32.to_le_bytes());
    body[16..24].copy_from_slice(&122u64.to_le_bytes());
    body[ROW + 124..ROW + 132].copy_from_slice(&PARTIAL_HLC.to_le_bytes());
    body[EPOCH_REF + 4..EPOCH_REF + 8].copy_from_slice(&96u32.to_le_bytes());
    let mut epoch = [0; 32];
    epoch[0] = 2;
    epoch[24..].copy_from_slice(&PARTIAL_HLC.to_le_bytes());
    body.extend_from_slice(&epoch);

    let trees = runtime::decode_section(Table::Trees, &body, at, SegKind::Delta)
        .expect("partial epoch TREES body");
    let [tree] = trees.rows.as_slice() else {
        panic!("expected one TREES row with the partial epoch");
    };
    let partial = Epoch {
        scope_kind: 2,
        scope_ref: 0,
        digest: [0; 16],
        hlc: PARTIAL_HLC,
    };
    assert_eq!(tree.u("last_settle_hlc"), PARTIAL_HLC);
    assert_eq!(
        tree.slice("epochs"),
        &Slice::Epochs(vec![full_tree, lane_owned, partial])
    );
    assert_eq!(runtime::encode_section(&trees), body);
}

/// [F04 §6], [F05 §10.2]: every valid slot of store A's `HEAD` fixtures (`init`, the two-slot states, the flag
/// publishes, `absent-zero`) is the fold of store A's log up to that slot's `committed_lsn` (INDEX.md §3.3: `init.hex`
/// holds the fold of g1–g2; the other states are store A at the end of `log.1`).
#[test]
fn store_a_heads_are_folds_of_its_log() {
    use moirai_format_oracle::head::SlotClass;
    let base = family("hex");
    let (_, lc, _) = scan_of("head/two-slot/new-new.bin", "store-a/log.1.bin", &[])
        .unwrap_or_else(|e| panic!("store-a/log.1.bin: {e}"));
    let mut failures = Vec::new();
    let mut slots = 0usize;
    for p in walk(&base.join("head")) {
        let r = rel(&p, &base);
        if !r.ends_with(".bin") || r.starts_with("head/fatal/") {
            continue;
        }
        let h = fixture::check_head(&read(&p)).unwrap_or_else(|e| panic!("{r}: {e}"));
        for (which, s) in [("A", &h.a), ("B", &h.b)] {
            if let SlotClass::Valid(slot) = s {
                slots += 1;
                if let Err(e) = fixture::check_head_fold(slot, &lc.scan) {
                    failures.push(format!("{r} slot {which}: {e}"));
                }
            }
        }
    }
    assert!(slots > 0, "no valid slot among the store A HEAD fixtures");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
