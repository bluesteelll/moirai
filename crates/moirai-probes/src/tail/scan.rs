//! The scan of [F05 §5]: from a group boundary whose chain value it knows, it
//! reads the log through a fixed buffer, checks every record ([F05 §5.2]) and group ([F05 §4.6]), the two placement
//! defects of [F05 §5.4] and the `ExtentHead` rules of [F05 §9.28], and hands each valid group to its
//! caller in log order ([F05 §10.1]).
//!
//! The probe's tail lies wholly below `HEAD.durable_lsn`, so every invalid record or group is corruption, never the end
//! of the log ([F05 §5.3]): the scan returns an error. A kind outside the probe's subset is refused with an
//! error that says so.

mod published_commit;

pub use published_commit::{body_cli, cli as metadata_cli};

use std::ops::Range;

use super::rec::{
    ExtentHead, Payload, RecHdr, Record, chain, decode_symdefs, lazy_kind, record_checksum,
};
use super::{
    EXTENT_HEAD_GROUP_LEN, Geometry, INIT_PARAMS_LEN, Locator, MIN_GROUP_LEN, REC_HDR_LEN,
    TRAILER_LEN, flag, kind,
};
use crate::tail::commit::{Commit, NoSpans, SpanSink, Spans};
use crate::tail::enc::{DecodeError, Reader};
use crate::tail::rt::{RowBatch, TreeReg};

/// Where the scan reads the log: positional reads by lsn, each inside one extent.
pub trait LogSource {
    /// Reads up to `buf.len()` bytes at `lsn`; the caller never asks across the end of `lsn`'s extent. Returns the
    /// bytes read, fewer only at the end of the log's bytes (0 there).
    fn read_at(&mut self, lsn: u64, buf: &mut [u8]) -> Result<usize, String>;
}

/// A log held in memory: `bytes[0]` is lsn `start`. It records each read's lsn and length.
#[derive(Clone, Debug)]
pub struct MemLog<'a> {
    start: u64,
    bytes: &'a [u8],
    /// Every read: (lsn, bytes asked).
    pub reads: Vec<(u64, usize)>,
}

impl<'a> MemLog<'a> {
    /// A log whose first byte is lsn `start`.
    pub fn new(start: u64, bytes: &'a [u8]) -> MemLog<'a> {
        MemLog {
            start,
            bytes,
            reads: Vec::new(),
        }
    }
}

impl LogSource for MemLog<'_> {
    fn read_at(&mut self, lsn: u64, buf: &mut [u8]) -> Result<usize, String> {
        self.reads.push((lsn, buf.len()));
        let Some(off) = lsn.checked_sub(self.start) else {
            return Err(format!("lsn {lsn} lies before the log's start"));
        };
        let off = usize::try_from(off).map_err(|_| "offset out of range".to_string())?;
        let n = self.bytes.len().saturating_sub(off).min(buf.len());
        buf[..n]
            .copy_from_slice(&self.bytes[off.min(self.bytes.len())..off.min(self.bytes.len()) + n]);
        Ok(n)
    }
}

/// What the scan checks the log against: the extent length and the fields of the `HEAD` slot it uses
/// ([F05 §5.2] rule 6, [F05 §9.28]).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Expect {
    /// E.
    pub geo: Geometry,
    /// `HEAD.epoch`.
    pub epoch: u64,
    /// `HEAD.epoch_lsn`.
    pub epoch_lsn: u64,
    /// `HEAD.init`.
    pub init: [u8; INIT_PARAMS_LEN],
    /// `HEAD.project_oid_algo`.
    pub project_oid_algo: u8,
    /// The form of item 1a's locator in the tail's op frames (u20 cut §3.1): the probe's store parameter, not a `HEAD`
    /// field. Every record is decoded in it.
    pub locator: Locator,
}

/// Why the scan stopped: the lsn of the record or group and the rule it breaks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScanError {
    /// The lsn of the offending record or group.
    pub lsn: u64,
    /// The rule, or the subset feature met.
    pub what: String,
}

impl core::fmt::Display for ScanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "lsn {}: {}", self.lsn, self.what)
    }
}

impl std::error::Error for ScanError {}

fn at(lsn: u64, what: impl Into<String>) -> ScanError {
    ScanError {
        lsn,
        what: what.into(),
    }
}

/// One valid record of a group: its header and its payload `[32, len − t)`.
#[derive(Copy, Clone, Debug)]
pub struct RawRecord<'g> {
    /// The header.
    pub hdr: RecHdr,
    /// The payload, the `SymDefs` block included, without the trailer.
    pub payload: &'g [u8],
    /// The form its op frames are in.
    pub locator: Locator,
}

/// One valid group, as the scan hands it over.
#[derive(Copy, Clone, Debug)]
pub struct GroupView<'g> {
    /// The group's boundary.
    pub start: u64,
    /// The group's bytes.
    pub bytes: &'g [u8],
    recs: &'g [(RecHdr, u32)],
    locator: Locator,
}

impl<'g> GroupView<'g> {
    /// The group's records in order.
    pub fn records(&self) -> impl Iterator<Item = RawRecord<'g>> + 'g {
        let (bytes, locator) = (self.bytes, self.locator);
        self.recs.iter().map(move |&(hdr, off)| {
            let off = off as usize;
            let t = if hdr.group_end() { TRAILER_LEN } else { 0 };
            RawRecord {
                hdr,
                payload: &bytes[off + REC_HDR_LEN..off + hdr.len as usize - t],
                locator,
            }
        })
    }

    /// The group's end.
    pub fn end(&self) -> u64 {
        self.start + self.bytes.len() as u64
    }
}

/// The class rule of [F05 §6.1] and the registry of [F05 §7] for one header: `Ok` for a kind of the subset whose
/// `lazy` bit agrees with its class.
fn check_kind(h: &RecHdr) -> Result<(), String> {
    if h.kind == 0 || h.kind > kind::MAX_VALID {
        return Err(format!("record kind {} is not in the registry", h.kind));
    }
    if !matches!(
        h.kind,
        kind::COMMIT | kind::NOOP | kind::FILE_OBS | kind::TREE_REG | kind::EXTENT_HEAD
    ) {
        return Err(format!(
            "record kind {}: outside the probe's subset",
            h.kind
        ));
    }
    if (h.flags & flag::LAZY != 0) != lazy_kind(h.kind) {
        return Err(format!(
            "record kind {} with lazy = {}, against its class",
            h.kind,
            h.flags & flag::LAZY
        ));
    }
    if matches!(h.kind, kind::NOOP | kind::EXTENT_HEAD) && h.flags & flag::SYMDEFS != 0 {
        return Err("a Noop or ExtentHead with symdefs set".into());
    }
    Ok(())
}

/// The chunked reader: a window of at most one chunk over the log.
struct Window<'s, S: LogSource> {
    source: &'s mut S,
    geo: Geometry,
    to: u64,
    buf: Vec<u8>,
    lsn: u64,
    len: usize,
}

impl<S: LogSource> Window<'_, S> {
    /// Appends the bytes `[lsn, lsn + n)` to `dst`, reading through the window.
    fn fetch(&mut self, mut lsn: u64, mut n: usize, dst: &mut Vec<u8>) -> Result<(), ScanError> {
        while n > 0 {
            if !(self.lsn <= lsn && lsn < self.lsn + self.len as u64) {
                let want = (self.buf.len() as u64)
                    .min(self.geo.extent_end(lsn) - lsn)
                    .min(self.to - lsn) as usize;
                let got = self
                    .source
                    .read_at(lsn, &mut self.buf[..want])
                    .map_err(|e| at(lsn, format!("a failed read: {e}")))?;
                if got == 0 {
                    return Err(at(lsn, "the log's bytes end inside a group"));
                }
                self.lsn = lsn;
                self.len = got;
            }
            let off = (lsn - self.lsn) as usize;
            let k = n.min(self.len - off);
            dst.extend_from_slice(&self.buf[off..off + k]);
            lsn += k as u64;
            n -= k;
        }
        Ok(())
    }
}

/// Scans `[from, to)` from a group boundary `from` whose chain value is `chain_in`, reading through a buffer of
/// `chunk` bytes, and calls `on_group` with each valid group in log order. It holds one group and one chunk, never the
/// whole log. Returns the chain value at `to`, which must be a group boundary.
pub fn scan<S: LogSource>(
    source: &mut S,
    expect: &Expect,
    from: u64,
    to: u64,
    chain_in: u64,
    chunk: usize,
    on_group: &mut dyn FnMut(&GroupView<'_>) -> Result<(), ScanError>,
) -> Result<u64, ScanError> {
    scan_using(
        source,
        expect,
        from..to,
        chain_in,
        chunk,
        check_kind,
        on_group,
    )
}

fn scan_using<S: LogSource>(
    source: &mut S,
    expect: &Expect,
    bounds: Range<u64>,
    chain_in: u64,
    chunk: usize,
    validate_kind: impl Fn(&RecHdr) -> Result<(), String>,
    on_group: &mut dyn FnMut(&GroupView<'_>) -> Result<(), ScanError>,
) -> Result<u64, ScanError> {
    let Range {
        start: from,
        end: to,
    } = bounds;
    let geo = expect.geo;
    let mut w = Window {
        source,
        geo,
        to,
        buf: vec![0u8; chunk.max(1)],
        lsn: 0,
        len: 0,
    };
    let mut group: Vec<u8> = Vec::new();
    let mut recs: Vec<(RecHdr, u32)> = Vec::new();
    let mut p = from;
    let mut chain_at = chain_in;
    while p < to {
        group.clear();
        recs.clear();
        let first_of_extent = geo.offset(p) == 0;
        loop {
            let q = p + group.len() as u64;
            if q + REC_HDR_LEN as u64 > to {
                return Err(at(q, "the scan's end falls inside a group"));
            }
            let off = group.len();
            w.fetch(q, REC_HDR_LEN, &mut group)?;
            let hdr = RecHdr::decode(group[off..off + REC_HDR_LEN].try_into().expect("32 bytes"));
            let len = u64::from(hdr.len);
            let bad = |what: String| Err(at(q, what));
            if len < REC_HDR_LEN as u64 || geo.offset(q) + len > geo.e() {
                return bad(format!("record length {len} (rule 2)"));
            }
            if hdr.group_end() && len < MIN_GROUP_LEN {
                return bad(format!("a group-ending record of {len} bytes (rule 2)"));
            }
            validate_kind(&hdr).map_err(|e| at(q, e))?;
            if hdr.flags & flag::RESERVED != 0 || hdr.reserved != 0 {
                return bad("reserved header bits are set (rule 4)".into());
            }
            if hdr.lsn != q {
                return bad(format!("the record names lsn {} (rule 5)", hdr.lsn));
            }
            if hdr.epoch != expect.epoch {
                return bad(format!("the record's epoch {} (rule 6)", hdr.epoch));
            }
            if q + len > to {
                return Err(at(q, "the scan's end falls inside a record"));
            }
            w.fetch(
                q + REC_HDR_LEN as u64,
                len as usize - REC_HDR_LEN,
                &mut group,
            )?;
            if record_checksum(&group[off..], hdr.group_end()) != hdr.xxh3 {
                return bad("the record checksum does not match (rule 7)".into());
            }
            recs.push((hdr, off as u32));
            if hdr.group_end() {
                break;
            }
            if geo.offset(q + len) == 0 {
                return Err(at(p, "the extent ends before a record carrying group_end"));
            }
        }
        let e = p + group.len() as u64;
        let trailer = u64::from_le_bytes(
            group[group.len() - TRAILER_LEN..]
                .try_into()
                .expect("8 bytes"),
        );
        if chain(&group[..group.len() - TRAILER_LEN], chain_at) != trailer {
            return Err(at(p, "the chain trailer does not match (F05 §4.6)"));
        }
        let head_group = recs.len() == 1 && recs[0].0.kind == kind::EXTENT_HEAD;
        if first_of_extent && !head_group {
            return Err(at(
                p,
                "an extent's first group is not one ExtentHead (F05 §5.4)",
            ));
        }
        let left = geo.extent_end(e - 1) - e;
        if left > 0 && left < MIN_GROUP_LEN {
            return Err(at(
                p,
                format!("a group leaves {left} bytes in its extent (G-4, F05 §5.4)"),
            ));
        }
        let view = GroupView {
            start: p,
            bytes: &group,
            recs: &recs,
            locator: expect.locator,
        };
        for raw in view.records() {
            match raw.hdr.kind {
                kind::EXTENT_HEAD => {
                    let h = ExtentHead::decode(raw.payload)
                        .map_err(|e| at(raw.hdr.lsn, e.to_string()))?;
                    check_head(&h, raw.hdr.lsn, chain_at, expect, first_of_extent)?;
                    debug_assert_eq!(group.len() as u64, EXTENT_HEAD_GROUP_LEN);
                }
                kind::NOOP if raw.payload.iter().any(|&b| b != 0) => {
                    return Err(at(
                        raw.hdr.lsn,
                        "a Noop payload byte is not zero (F05 §9.12)",
                    ));
                }
                _ => {}
            }
        }
        on_group(&view)?;
        chain_at = trailer;
        p = e;
    }
    Ok(chain_at)
}

/// The rules of [F05 §9.28].
fn check_head(
    h: &ExtentHead,
    lsn: u64,
    chain_at: u64,
    x: &Expect,
    first: bool,
) -> Result<(), ScanError> {
    if !first {
        return Err(at(
            lsn,
            "an ExtentHead that is not at an extent's first byte",
        ));
    }
    if h.chain_in != chain_at {
        return Err(at(
            lsn,
            "the ExtentHead's chain_in differs from the chain value at its lsn",
        ));
    }
    if h.epoch_lsn != x.epoch_lsn || h.init != x.init || h.project_oid_algo != x.project_oid_algo {
        return Err(at(
            lsn,
            "the ExtentHead's epoch_lsn, init or project_oid_algo differ from HEAD's",
        ));
    }
    Ok(())
}

/// Decodes one valid record's payload ([F05 §5.4]: a malformed payload of a valid record is corrupt).
pub fn decode_record<'g>(raw: &RawRecord<'g>) -> Result<Record<'g>, ScanError> {
    decode_record_with(raw, &mut NoSpans).map(|(rec, _)| rec)
}

/// [`decode_record`], and where each owner's frames lie in the record: (owner, the offset of its first frame from the
/// record's lsn, header and `SymDefs` block included, the bytes of its frames), in op order; none for a record that is
/// not a `Commit`. The overlay's offsets mode alone calls it (u20 cut D-2, I-4).
pub fn decode_record_spans<'g>(raw: &RawRecord<'g>) -> Result<(Record<'g>, Spans), ScanError> {
    let mut spans = Spans::new();
    let (rec, head) = decode_record_with(raw, &mut spans)?;
    for s in &mut spans {
        s.1 += head as u32;
    }
    Ok((rec, spans))
}

/// Decodes one record, reporting a `Commit`'s frames to `sink`; returns the record and the bytes before its commit
/// payload (the header and the `SymDefs` block).
fn decode_record_with<'g, K: SpanSink>(
    raw: &RawRecord<'g>,
    sink: &mut K,
) -> Result<(Record<'g>, usize), ScanError> {
    decode_record_using(raw, |rest, form| Commit::decode_with(rest, form, sink))
}

fn decode_record_using<'g>(
    raw: &RawRecord<'g>,
    decode_commit: impl FnOnce(&'g [u8], Locator) -> Result<Commit<'g>, DecodeError>,
) -> Result<(Record<'g>, usize), ScanError> {
    let lsn = raw.hdr.lsn;
    let shift = |e: DecodeError| at(lsn, e.to_string());
    let mut r = Reader::new(raw.payload);
    let symdefs = if raw.hdr.flags & flag::SYMDEFS != 0 {
        decode_symdefs(&mut r).map_err(shift)?
    } else {
        Vec::new()
    };
    let rest = &raw.payload[r.pos()..];
    let payload = match raw.hdr.kind {
        kind::EXTENT_HEAD => Payload::ExtentHead(ExtentHead::decode(rest).map_err(shift)?),
        kind::NOOP => Payload::Noop(rest.len() as u32),
        kind::COMMIT => Payload::Commit(Box::new(decode_commit(rest, raw.locator).map_err(shift)?)),
        kind::TREE_REG => Payload::TreeReg(TreeReg::decode(rest).map_err(shift)?),
        kind::FILE_OBS => Payload::FileObs(RowBatch::decode(rest).map_err(shift)?),
        k => {
            return Err(at(
                lsn,
                format!("record kind {k}: outside the probe's subset"),
            ));
        }
    };
    Ok((
        Record {
            lsn,
            group_end: raw.hdr.group_end(),
            symdefs,
            payload,
        },
        REC_HDR_LEN + r.pos(),
    ))
}

/// Decodes every record of `bytes` (whose first byte is lsn `start`, a group boundary with chain value `chain_in`):
/// the scan over the whole buffer, then each record's payload, borrowed from `bytes`.
pub fn decode<'a>(
    bytes: &'a [u8],
    start: u64,
    expect: &Expect,
    chain_in: u64,
) -> Result<Vec<Record<'a>>, ScanError> {
    let mut spans: Vec<(u64, u32, bool)> = Vec::new();
    let mut src = MemLog::new(start, bytes);
    scan(
        &mut src,
        expect,
        start,
        start + bytes.len() as u64,
        chain_in,
        bytes.len().max(1),
        &mut |g| {
            spans.extend(
                g.records()
                    .map(|r| (r.hdr.lsn, r.hdr.len, r.hdr.group_end())),
            );
            Ok(())
        },
    )?;
    spans
        .into_iter()
        .map(|(lsn, len, end)| {
            let off = (lsn - start) as usize;
            let rec = &bytes[off..off + len as usize];
            let t = if end { TRAILER_LEN } else { 0 };
            decode_record(&RawRecord {
                hdr: RecHdr::decode(rec[..REC_HDR_LEN].try_into().expect("32 bytes")),
                payload: &rec[REC_HDR_LEN..rec.len() - t],
                locator: expect.locator,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tail::rec::{Appender, encode};
    use crate::tail::testdata::{self, CHAIN_IN, E, START};

    /// One group of one record with any kind, flags and payload, with a valid checksum and trailer for `seed`.
    fn raw(kind: u8, flags: u8, payload: &[u8], lsn: u64, epoch: u64, seed: u64) -> Vec<u8> {
        let len = REC_HDR_LEN + payload.len() + TRAILER_LEN;
        let hdr = RecHdr {
            len: len as u32,
            kind,
            flags: flags | flag::GROUP_END,
            reserved: 0,
            lsn,
            epoch,
            xxh3: 0,
        };
        let mut b = hdr.encode().to_vec();
        b.extend_from_slice(payload);
        b.extend_from_slice(&[0; TRAILER_LEN]);
        let sum = record_checksum(&b, true);
        b[24..32].copy_from_slice(&sum.to_le_bytes());
        let c = chain(&b[..len - TRAILER_LEN], seed);
        b[len - TRAILER_LEN..].copy_from_slice(&c.to_le_bytes());
        b
    }

    /// Extent 2's head alone, as the start of a stream; returns the bytes and the chain value after it.
    fn head_only(x: &Expect) -> (Vec<u8>, u64) {
        let mut app = Appender::new(x.geo, x.epoch, START, CHAIN_IN, testdata::head(x));
        app.place(|lsn| Ok(testdata::settle_group(lsn, 1, 1, 1, 1)))
            .unwrap();
        let b = app.bytes()[..EXTENT_HEAD_GROUP_LEN as usize].to_vec();
        let c = u64::from_le_bytes(b[130..138].try_into().unwrap());
        (b, c)
    }

    fn err(bytes: &[u8], x: &Expect) -> ScanError {
        decode(bytes, START, x, CHAIN_IN).unwrap_err()
    }

    /// A hand-built tail of every kind of the subset — extent heads, commits with a `SymDefs` block, a body and the
    /// eight ops, settles, a pad and a rotation at E = 2^16 — decodes to the records that built it and re-encodes byte
    /// for byte.
    #[test]
    fn decoder_reads_back_a_hand_built_tail() {
        let x = testdata::expect();
        let hb = testdata::hand_built();
        let recs = decode(&hb.bytes, START, &x, CHAIN_IN).unwrap();
        assert_eq!(recs, hb.records);
        assert_eq!(
            encode(&recs, x.geo, START, x.epoch, CHAIN_IN).unwrap(),
            hb.bytes
        );
        let kinds: Vec<u8> = recs.iter().map(Record::kind).collect();
        for k in [
            kind::EXTENT_HEAD,
            kind::COMMIT,
            kind::TREE_REG,
            kind::FILE_OBS,
            kind::NOOP,
        ] {
            assert!(kinds.contains(&k), "kind {k}");
        }
        assert!(
            recs.iter().any(|r| r.lsn >= 2 * E),
            "the tail crosses into extent 3"
        );
        assert_eq!(kinds.iter().filter(|&&k| k == kind::EXTENT_HEAD).count(), 2);
        assert!(
            !recs[1].symdefs.is_empty(),
            "the first commit defines its symbols"
        );
        assert_eq!(hb.commits.len(), 7);
    }

    /// Every rule of [F05 §5.2], the group rules of §4.6 and §5.3, the placement defects of
    /// [F05 §5.4], the `ExtentHead` rules of [F05 §9.28] and a malformed payload refuse the tail with
    /// their reason; the unmodified tail decodes.
    #[test]
    fn scan_refuses_each_invalid_record_and_group() {
        let x = testdata::expect();
        let good = testdata::hand_built().bytes;
        assert!(decode(&good, START, &x, CHAIN_IN).is_ok());
        let at_commit = START + EXTENT_HEAD_GROUP_LEN;
        let c = EXTENT_HEAD_GROUP_LEN as usize;
        type Mutation = Box<dyn Fn(&mut Vec<u8>)>;
        let cases: Vec<(&str, Mutation)> = vec![
            (
                "record length 31",
                Box::new(move |b| b[c..c + 4].copy_from_slice(&31u32.to_le_bytes())),
            ),
            (
                "record length 65536",
                Box::new(move |b| b[c..c + 4].copy_from_slice(&65_536u32.to_le_bytes())),
            ),
            (
                "group-ending record of 36",
                Box::new(move |b| b[c..c + 4].copy_from_slice(&36u32.to_le_bytes())),
            ),
            ("not in the registry", Box::new(move |b| b[c + 4] = 0)),
            ("reserved header bits", Box::new(move |b| b[c + 5] |= 0x08)),
            ("reserved header bits", Box::new(move |b| b[c + 6] = 1)),
            (
                "against its class",
                Box::new(move |b| b[c + 5] |= flag::LAZY),
            ),
            ("rule 5", Box::new(move |b| b[c + 8] ^= 1)),
            ("rule 6", Box::new(move |b| b[c + 16] ^= 1)),
            ("rule 7", Box::new(move |b| b[c + 40] ^= 1)),
            (
                "chain trailer",
                Box::new(move |b| {
                    let len = u32::from_le_bytes(b[c..c + 4].try_into().unwrap()) as usize;
                    b[c + len - 1] ^= 1;
                }),
            ),
        ];
        for (why, mutate) in cases {
            let mut b = good.clone();
            mutate(&mut b);
            let e = err(&b, &x);
            assert!(e.what.contains(why), "{why}: {e}");
            assert_eq!(e.lsn, at_commit, "{why}");
        }
        let (head, seed) = head_only(&x);
        let geo = x.geo;
        let noop = |lsn: u64, n: u32, end: bool| Record {
            lsn,
            group_end: end,
            symdefs: Vec::new(),
            payload: Payload::Noop(n),
        };
        let head_rec = |h: ExtentHead| Record {
            lsn: START,
            group_end: true,
            symdefs: Vec::new(),
            payload: Payload::ExtentHead(h),
        };
        let h0 = ExtentHead {
            chain_in: CHAIN_IN,
            ..testdata::head(&x)
        };
        let enc = |recs: &[Record<'_>]| encode(recs, geo, START, x.epoch, CHAIN_IN).unwrap();
        let after = START + EXTENT_HEAD_GROUP_LEN;
        // The extent ends before a record carrying group_end.
        let rest = (E - EXTENT_HEAD_GROUP_LEN - 32) as u32;
        let b = enc(&[head_rec(h0), noop(after, rest, false), noop(2 * E, 0, true)]);
        assert!(
            err(&b, &x)
                .what
                .contains("before a record carrying group_end")
        );
        // An extent's first group that is not one ExtentHead.
        let b = enc(&[noop(START, 0, true)]);
        assert!(err(&b, &x).what.contains("not one ExtentHead"));
        // A group that leaves 20 bytes in its extent (G-4).
        let b = enc(&[
            head_rec(h0),
            noop(after, (E - EXTENT_HEAD_GROUP_LEN - 60) as u32, true),
        ]);
        assert!(err(&b, &x).what.contains("leaves 20 bytes"));
        // The ExtentHead's chain_in and init must match.
        let b = enc(&[head_rec(ExtentHead {
            chain_in: CHAIN_IN ^ 1,
            ..h0
        })]);
        assert!(err(&b, &x).what.contains("chain_in"));
        let mut init = h0.init;
        init[0] ^= 1;
        let b = enc(&[head_rec(ExtentHead { init, ..h0 })]);
        assert!(err(&b, &x).what.contains("init"));
        // An ExtentHead that is not at an extent's first byte.
        let mut b = head.clone();
        let mut second = Vec::new();
        ExtentHead {
            chain_in: seed,
            ..h0
        }
        .encode(&mut second);
        b.extend(raw(kind::EXTENT_HEAD, 0, &second, after, x.epoch, seed));
        assert!(err(&b, &x).what.contains("not at an extent's first byte"));
        // A Noop with a non-zero payload byte.
        let mut b = head.clone();
        b.extend(raw(kind::NOOP, flag::LAZY, &[0, 1], after, x.epoch, seed));
        assert!(err(&b, &x).what.contains("Noop payload"));
        let mut b = head.clone();
        b.extend(raw(kind::NOOP, flag::LAZY, &[0, 0], after, x.epoch, seed));
        assert!(decode(&b, START, &x, CHAIN_IN).is_ok(), "the valid form");
        // A valid record whose payload is malformed is corrupt ([F05 §5.4]): a Commit with a reserved presence bit.
        let mut b = head.clone();
        b.extend(raw(kind::COMMIT, 0, &[0, 0, 0x10, 0], after, x.epoch, seed));
        assert!(err(&b, &x).what.contains("reserved bit 20-31"));
        // The scan's end inside a record.
        let short = &good[..good.len() - 1];
        assert!(err(short, &x).what.contains("inside"));
    }

    /// The scan reads through a fixed buffer ([AR §4.7], [AR §5a.3]): with a 64-byte chunk every
    /// read is at most 64 bytes, never across an extent, and the groups, the chain value and the records are those of
    /// a whole-buffer scan.
    #[test]
    fn scan_streams_through_a_fixed_buffer() {
        let x = testdata::expect();
        let b = testdata::hand_built().bytes;
        let end = START + b.len() as u64;
        let groups = |chunk: usize| {
            let mut src = MemLog::new(START, &b);
            let mut seen: Vec<(u64, Vec<u8>)> = Vec::new();
            let c = scan(&mut src, &x, START, end, CHAIN_IN, chunk, &mut |g| {
                seen.push((g.start, g.bytes.to_vec()));
                Ok(())
            })
            .unwrap();
            (seen, c, src.reads)
        };
        let (whole, c1, r1) = groups(b.len());
        let (small, c2, r2) = groups(64);
        assert_eq!(whole, small);
        assert_eq!(c1, c2);
        assert!(whole.len() > 8, "a non-empty tail");
        assert_eq!(whole.iter().map(|(_, g)| g.len()).sum::<usize>(), b.len());
        assert!(
            r2.iter().all(|&(_, n)| n <= 64),
            "every read fits the chunk"
        );
        assert!(r2.len() >= b.len() / 64);
        assert!(
            r1.len() <= 2,
            "one read per extent with a whole-buffer chunk"
        );
        let geo = x.geo;
        assert!(
            r2.iter()
                .all(|&(l, n)| geo.extent(l) == geo.extent(l + n as u64 - 1))
        );
    }

    /// A record kind outside the subset — valid in [F05 §7] but not one the probe writes — is refused as such; an
    /// unregistered kind as invalid; a `Noop` of the subset after the same head decodes.
    #[test]
    fn scan_refuses_kinds_outside_the_subset() {
        let x = testdata::expect();
        let (head, seed) = head_only(&x);
        let after = START + EXTENT_HEAD_GROUP_LEN;
        for k in [2u8, 9, 11, 19, 29, 30] {
            let lazy = if (18..=26).contains(&k) {
                flag::LAZY
            } else {
                0
            };
            let mut b = head.clone();
            b.extend(raw(k, lazy, &[0; 8], after, x.epoch, seed));
            let e = err(&b, &x);
            assert!(
                e.what.contains("outside the probe's subset"),
                "kind {k}: {e}"
            );
            assert_eq!(e.lsn, after);
        }
        for k in [0u8, 31, 255] {
            let mut b = head.clone();
            b.extend(raw(k, 0, &[0; 8], after, x.epoch, seed));
            assert!(err(&b, &x).what.contains("not in the registry"), "kind {k}");
        }
        let mut b = head;
        b.extend(raw(kind::NOOP, flag::LAZY, &[0; 8], after, x.epoch, seed));
        let recs = decode(&b, START, &x, CHAIN_IN).unwrap();
        assert_eq!(recs.last().map(Record::kind), Some(kind::NOOP));
    }

    /// A tail in A1 (u20 cut §3.1) decodes under its own form: the hand-built A1 tail's records come back with their
    /// locators and re-encode byte for byte, and some commit carries one; read in the night's form, the same bytes do
    /// not give its records.
    #[test]
    fn a1_tail_decodes_under_its_own_form() {
        let a1 = testdata::hand_built_in(Locator::A1);
        assert_eq!(a1.expect.locator, Locator::A1);
        let recs = decode(&a1.bytes, START, &a1.expect, CHAIN_IN).unwrap();
        assert_eq!(recs, a1.records);
        assert_eq!(
            encode(&recs, a1.expect.geo, START, a1.expect.epoch, CHAIN_IN).unwrap(),
            a1.bytes
        );
        let located: usize = recs
            .iter()
            .filter_map(|r| match &r.payload {
                Payload::Commit(c) => Some((c.form, c.locs.len())),
                _ => None,
            })
            .map(|(form, n)| {
                assert_eq!(form, Locator::A1);
                n
            })
            .sum();
        assert!(located >= 8, "{located} locators in the hand-built A1 tail");
        let night = testdata::hand_built();
        assert_ne!(night.bytes, a1.bytes);
        let as_night = decode(&a1.bytes, START, &testdata::expect(), CHAIN_IN);
        assert!(as_night.as_ref() != Ok(&a1.records), "{as_night:?}");
    }

    use crate::m6::codec::{Codec, Lz4};
    use crate::tail::PrevLoc;
    use crate::tail::commit::{Body, BodyVerification, Op, Parent, StoredBody, blake3_16};
    use crate::tail::enc::{put_uvar, put_vbytes};
    use crate::tail::rec::raw_group;
    use std::borrow::Cow;

    const FIRST_COMMIT: u64 = 65_674;
    const BASE_LSN: u64 = 60_000;
    const BASE_SEQ: u64 = 100;
    const BASE_HLC: u64 = 1_790_000_000_100 << 16;
    const BASE_ID: [u8; 32] = [0xa5; 32];
    const MESSAGE: &str = "body witness";
    const SYMBOLS: [&str; 4] = ["main", "fixture actor", "fixture role", "fixture session"];
    const OWNERS: [(u32, [u8; 16], u64); 3] = [
        (10, [0x33; 16], 50_000),
        (20, [0x11; 16], 51_000),
        (30, [0x22; 16], 52_000),
    ];
    const OLD_HASH: [u8; 16] = *b"\x78\x9a\x96\x5e\xc5\xed\xca\xf9\xc0\x04\xaf\x65\x4b\x36\x4d\xe7";
    const BODY_HASH: [[u8; 16]; 2] = [
        *b"\x01\x43\x8e\x30\x54\x4d\x7f\x65\xaa\x18\x72\x9b\x0b\x7c\xa7\x7d",
        *b"\x5b\x12\xc5\x39\x16\x91\x87\x03\xbd\x66\x3b\x13\x07\x61\xd7\xae",
    ];
    const CHANGESET: [[u8; 32]; 2] = [
        *b"\x43\x6f\x34\xfd\x35\x0a\x5e\x50\x58\x61\xcb\x96\x9f\xe1\x09\x40\xec\xc0\x4e\x41\x04\x52\x1c\x01\xc7\xb7\xbb\xa6\x9d\xbf\xd2\x21",
        *b"\x19\xe9\x34\xe4\xd8\x85\xb1\x42\x21\x54\x2b\x50\xd2\x8c\x8f\x23\x16\xcc\xf5\xdd\xeb\x60\x5e\xd6\xcd\x33\xe7\x03\x96\xe9\xd2\x73",
    ];
    const COMMIT_ID: [[u8; 32]; 2] = [
        *b"\x6e\x73\x20\xee\xa8\x5e\x38\x71\xa9\xbe\xf7\xfd\xf5\xff\xc9\x6d\x6f\x64\xfa\x8d\x1f\x4e\x3d\xa7\x32\xb3\x01\x5c\xd5\x9f\xf9\x74",
        *b"\x8a\xff\x30\x71\x24\xbf\xac\x8d\x14\xf7\x59\x15\x58\x6a\xc7\x2d\x44\x4d\xf9\x69\xe4\x4a\xd1\xb4\x14\x74\x00\x6f\x54\x88\x51\xde",
    ];
    const ABC_SUFFIX: &[u8] =
        b"\x01\x64\x37\xb3\xac\x38\x46\x51\x33\xff\xb6\x3b\x75\x27\x3a\x8d\xb5\x00\x03\x03abc";

    fn p08_text(index: usize) -> (String, Vec<u8>) {
        let (letter, fill, prefix) = [("é", "x", b"\xc3\xa9\n"), ("ß", "y", b"\xc3\x9f\n")][index];
        let fill = fill.repeat(1020);
        let input = format!("{letter}\r\n{fill}\r");
        let mut normalized = prefix.to_vec();
        normalized.extend_from_slice(fill.as_bytes());
        normalized.push(b'\n');
        (input, normalized)
    }

    fn id16(id: &[u8; 32]) -> [u8; 16] {
        id[..16].try_into().unwrap()
    }

    fn p08_commit(index: usize, lsn: u64, parent: Parent) -> Commit<'static> {
        let (owner, _, previous) = OWNERS[index];
        let seq = BASE_SEQ + index as u64 + 1;
        Commit {
            commit_id: COMMIT_ID[index],
            parent: Some(parent),
            gen_no: seq as u32,
            seq,
            ref_sym: 1,
            ref_id: 0,
            ref_old: Some(parent.id16),
            prev_on_ref: Some(parent.lsn),
            ref_seq: seq as u32,
            hlc: BASE_HLC + index as u64 + 1,
            actor: 2,
            role: 3,
            session: 4,
            schema_version: 1,
            git: None,
            idem: None,
            stmt_origin: 2,
            actor_src: 4,
            stmt_sym: 0,
            stmt_hash: Some([0x61; 16]),
            msg: Some(Cow::Borrowed(MESSAGE)),
            affected: None,
            changeset_digest: CHANGESET[index],
            ops: vec![Op::SetBody {
                id: owner,
                prev: lsn - previous,
                old: (index == 0).then_some(OLD_HASH),
                new: Some(BODY_HASH[index]),
            }],
            form: Locator::A1,
            locs: vec![(owner, PrevLoc::default())],
            bodies: Vec::new(),
        }
    }

    fn base_parent() -> Parent {
        Parent {
            id16: id16(&BASE_ID),
            lsn: BASE_LSN,
        }
    }

    // Fixed F06 bytes of the first write through the final op, independently of Commit/Op::encode.
    fn first_prefix(id: [u8; 32], digest: [u8; 32], new: [u8; 16]) -> Vec<u8> {
        let mut payload = vec![0x03, 0x30, 0, 0]; // ref_old, prev_on_ref, stmt_hash, msg
        payload.extend(id);
        payload.push(1); // one parent
        payload.extend([0xa5; 16]);
        payload.extend([0xe0, 0xd4, 0x03, 101, 101, 1, 0]); // parent lsn, gen, seq, ref symbol/id
        payload.extend([0xa5; 16]);
        payload.extend([0xe0, 0xd4, 0x03, 101, 0, 0]); // prev_on_ref, ref_seq, ordinary, local
        payload.extend([1, 0, 0x64, 0x6c, 0x50, 0xc4, 0xa0, 1]); // hlc
        payload.extend([2, 3, 4, 1, 2, 4, 0]); // actor, role, session, schema, stmt_origin, actor_src, stmt_sym
        payload.extend([0x61; 16]);
        payload.extend([0, 12]); // append_delta, message length
        payload.extend(b"body witness");
        payload.extend(digest);
        payload.extend([1, 7, 38, 10, 0xba, 0x7a, 0, 0, 3]); // SetBody, prev, A1, old+new
        payload.extend(OLD_HASH);
        payload.extend(new);
        payload
    }

    fn real_block(raw: &[u8]) -> Vec<u8> {
        Lz4::new(raw.len()).encode(raw).unwrap().to_vec()
    }

    struct BodyTail {
        expect: Expect,
        bytes: Vec<u8>,
        chain: u64,
        commits: usize,
    }

    impl BodyTail {
        fn new() -> Self {
            let expect = testdata::expect_in(Locator::A1);
            let mut head = testdata::head(&expect);
            head.chain_in = CHAIN_IN;
            head.commit_seq = BASE_SEQ;
            head.hlc_seq = BASE_HLC;
            head.hlc_commit = BASE_HLC;
            let mut payload = Vec::new();
            head.encode(&mut payload);
            let bytes =
                raw_group(kind::EXTENT_HEAD, &payload, START, expect.epoch, CHAIN_IN).unwrap();
            let chain = Self::trailer(&bytes);
            assert_eq!(expect.geo.e(), 65_536);
            assert_eq!(START, 65_536);
            assert_eq!(bytes.len(), 138);
            Self {
                expect,
                bytes,
                chain,
                commits: 0,
            }
        }

        fn trailer(bytes: &[u8]) -> u64 {
            u64::from_le_bytes(bytes[bytes.len() - TRAILER_LEN..].try_into().unwrap())
        }

        fn end(&self) -> u64 {
            START + self.bytes.len() as u64
        }

        fn push(&mut self, payload: &[u8]) {
            assert!(self.commits < 2);
            let lsn = self.end();
            let group =
                raw_group(kind::COMMIT, payload, lsn, self.expect.epoch, self.chain).unwrap();
            let len = group.len() as u64;
            assert_eq!(len, payload.len() as u64 + 40);
            assert!((40..=E - 178).contains(&len));
            assert!(lsn >= FIRST_COMMIT && lsn + len <= 2 * E - 40);
            self.chain = Self::trailer(&group);
            self.bytes.extend(group);
            self.commits += 1;
        }

        fn at_end(
            &self,
            end: u64,
            mut on_commit: impl FnMut(&RawRecord<'_>) -> Result<(), ScanError>,
        ) -> Result<(), ScanError> {
            let mut src = MemLog::new(START, &self.bytes);
            let chain = scan(
                &mut src,
                &self.expect,
                START,
                end,
                CHAIN_IN,
                37,
                &mut |group| {
                    let mut records = group.records();
                    let raw = records.next().unwrap();
                    assert!(records.next().is_none());
                    if raw.hdr.lsn == START {
                        assert_eq!(raw.hdr.kind, kind::EXTENT_HEAD);
                        return Ok(());
                    }
                    assert_eq!(raw.hdr.kind, kind::COMMIT);
                    assert_eq!(raw.hdr.flags, flag::GROUP_END);
                    on_commit(&raw)
                },
            )?;
            assert_eq!(chain, Self::trailer(&self.bytes[..(end - START) as usize]));
            Ok(())
        }
    }

    // The F06 suffix is written independently from a real codec-1 block and fixed length fields.
    fn first_payload_pins() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (_, normalized) = p08_text(0);
        assert_eq!(normalized.len(), 1024);
        assert_eq!(blake3_16(&normalized), BODY_HASH[0]);
        let block = real_block(&normalized);
        assert!(block.len() < 128);
        let entry_start = |codec| {
            let mut payload = first_prefix(COMMIT_ID[0], CHANGESET[0], BODY_HASH[0]);
            payload.push(1);
            payload.extend(BODY_HASH[0]);
            payload.extend([codec, 0x80, 0x08]);
            payload
        };
        let mut literal = entry_start(0);
        literal.extend([0x80, 0x08]);
        literal.extend(normalized);
        let mut candidate = entry_start(1);
        candidate.push(block.len() as u8);
        candidate.extend_from_slice(&block);
        (literal, candidate, block)
    }
    fn set_body_value(index: usize, new: Option<[u8; 16]>) -> Op<'static> {
        let (id, _, previous) = OWNERS[index];
        Op::SetBody {
            id,
            prev: FIRST_COMMIT - previous,
            old: (index == 0).then_some(OLD_HASH),
            new,
        }
    }

    fn p08_raw_payload(commit: &Commit<'_>) -> Vec<u8> {
        let mut payload = Vec::new();
        commit.encode(&mut payload).unwrap();
        payload
    }

    fn p08_candidate_payload(commit: &Commit<'_>, input: &[&str]) -> Vec<u8> {
        commit
            .encode_candidate(input, |raw| Ok(real_block(raw)))
            .unwrap()
    }

    fn with_raw_body<'a>(mut c: Commit<'a>, raw: &'a [u8]) -> Commit<'a> {
        c.bodies = vec![Body {
            hash: blake3_16(raw),
            data: Cow::Borrowed(raw),
        }];
        c
    }

    fn decoded_stored<'a>(
        raw: &RawRecord<'a>,
    ) -> Result<(Box<Commit<'a>>, Vec<StoredBody<'a>>), ScanError> {
        let mut bodies = Vec::new();
        let mut spans = Vec::new();
        let (record, header) = decode_record_using(raw, |rest, form| {
            let (commit, stored) = Commit::decode_stored(rest, form, &mut spans)?;
            bodies = stored;
            Ok(commit)
        })?;
        let Payload::Commit(commit) = record.payload else {
            unreachable!()
        };
        assert!(record.symdefs.is_empty());
        assert!(record.group_end);
        assert!(commit.bodies.is_empty());
        // These fixtures have 1–3 ops: the single byte preceding the first frame is n_ops.
        assert!((1..=3).contains(&spans.len()));
        let cs_at = spans[0].1 as usize - 1 + header - REC_HDR_LEN;
        assert_eq!(raw.payload[cs_at], commit.ops.len() as u8);
        assert!(raw.payload.len() - cs_at <= 4096);
        Ok((commit, bodies))
    }

    fn read_payload(
        payload: &[u8],
        mut check: impl FnMut(&Commit<'_>, &[StoredBody<'_>]),
    ) -> Result<(), ScanError> {
        let mut tail = BodyTail::new();
        tail.push(payload);
        let mut framed = 0;
        tail.at_end(tail.end(), |raw| {
            framed += 1;
            assert_eq!(raw.payload, payload);
            Ok(())
        })?;
        assert_eq!(framed, 1);
        tail.at_end(tail.end(), |raw| {
            let (commit, stored) = decoded_stored(raw)?;
            check(&commit, &stored);
            Ok(())
        })
    }

    // F07 lp: u32 length, followed by bytes. These narrow preimages resolve only the stipulated fixture facts.
    fn canonical_lp(out: &mut Vec<u8>, bytes: &[u8]) {
        out.extend((bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(bytes);
    }

    fn canonical_body_changeset(commit: &Commit<'_>) -> [u8; 32] {
        let mut entries: Vec<_> = commit
            .ops
            .iter()
            .map(|op| {
                let Op::SetBody { id, new, .. } = op else {
                    unreachable!()
                };
                let &(_, uid, _) = OWNERS.iter().find(|owner| owner.0 == *id).unwrap();
                (uid, new)
            })
            .collect();
        entries.sort_unstable_by_key(|(uid, _)| *uid);
        let mut bytes = b"\x13\0\0\0klotho-changeset-v1".to_vec();
        for (uid, new) in &entries {
            bytes.push(1); // node entry
            bytes.extend(uid);
            bytes.extend([8, 0, u8::from(new.is_some())]); // body, plain, present or absent
            if let Some(hash) = new {
                bytes.extend(hash);
            }
        }
        bytes.extend((entries.len() as u64).to_le_bytes());
        *blake3::hash(&bytes).as_bytes()
    }

    fn canonical_body_commit(c: &Commit<'_>, parent: [u8; 32], digest: [u8; 32]) -> [u8; 32] {
        assert_eq!(c.parent.unwrap().id16, id16(&parent));
        assert!(c.git.is_none());
        let mut bytes = b"\x10\0\0\0klotho-commit-v1\x08\0\0\0ordinary\x01\0\0\0".to_vec();
        bytes.extend(parent);
        bytes.extend(c.hlc.to_le_bytes());
        for sym in [c.actor, c.role, c.session] {
            canonical_lp(&mut bytes, SYMBOLS[(sym - 1) as usize].as_bytes());
        }
        bytes.extend([0; 20]); // five empty git fields
        canonical_lp(&mut bytes, c.msg.as_deref().unwrap_or_default().as_bytes());
        bytes.extend(c.schema_version.to_le_bytes());
        bytes.extend([0; 12]); // empty origin and foreign git fields
        bytes.extend(digest);
        *blake3::hash(&bytes).as_bytes()
    }

    fn identify_body_commit(c: &mut Commit<'_>) {
        c.changeset_digest = canonical_body_changeset(c);
        c.commit_id = canonical_body_commit(c, BASE_ID, c.changeset_digest);
    }

    fn verify_arm_commit(c: &Commit<'_>, index: usize, lsn: u64, parent: (u64, [u8; 32])) {
        let (owner, _, previous) = OWNERS[index];
        let (parent_lsn, full_id) = parent;
        let seq = BASE_SEQ + index as u64 + 1;
        assert_eq!(
            c.parent,
            Some(Parent {
                id16: id16(&full_id),
                lsn: parent_lsn
            })
        );
        assert_eq!(c.ref_old, Some(id16(&full_id)));
        assert_eq!(c.prev_on_ref, Some(parent_lsn));
        assert_eq!((SYMBOLS[(c.ref_sym - 1) as usize], c.ref_id), ("main", 0));
        assert_eq!(
            (c.seq, u64::from(c.gen_no), u64::from(c.ref_seq)),
            (seq, seq, seq)
        );
        assert_eq!(c.hlc, BASE_HLC + index as u64 + 1);
        assert_eq!(c.msg.as_deref(), Some(MESSAGE));
        assert_eq!((c.actor, c.role, c.session, c.schema_version), (2, 3, 4, 1));
        assert_eq!(
            (c.stmt_origin, c.actor_src, c.stmt_sym, c.stmt_hash),
            (2, 4, 0, Some([0x61; 16]))
        );
        assert_eq!(
            c.ops,
            [Op::SetBody {
                id: owner,
                prev: lsn - previous,
                old: (index == 0).then_some(OLD_HASH),
                new: Some(BODY_HASH[index])
            }]
        );
        assert_eq!(c.form, Locator::A1);
        assert_eq!(c.locs, [(owner, PrevLoc { at: 0, len: 0 })]);
        assert!(previous < START);
        let digest = canonical_body_changeset(c);
        assert_eq!(digest, CHANGESET[index]);
        assert_eq!(c.changeset_digest, digest);
        let id = canonical_body_commit(c, full_id, digest);
        assert_eq!(id, COMMIT_ID[index]);
        assert_eq!(c.commit_id, id);
    }

    #[test]
    fn p08_candidate_commit_uses_scanned_payload() {
        let (literal, candidate, block) = first_payload_pins();
        let (input, normalized) = p08_text(0);
        let commit = p08_commit(0, FIRST_COMMIT, base_parent());
        let raw_written = p08_raw_payload(&with_raw_body(commit.clone(), &normalized));
        let candidate_written = p08_candidate_payload(&commit, &[&input]);
        assert_eq!(blake3_16(b"previous body"), OLD_HASH);

        for (payload, pin, codec, data) in [
            (&raw_written, &literal, 0, normalized.as_slice()),
            (&candidate, &candidate, 1, block.as_slice()),
            (&candidate_written, &candidate, 1, block.as_slice()),
        ] {
            let mut tail = BodyTail::new();
            assert_eq!(tail.end(), FIRST_COMMIT);
            tail.push(payload);
            tail.at_end(tail.end(), |raw| {
                assert_eq!(raw.payload, pin);
                Ok(())
            })
            .unwrap();
            let legacy = tail.at_end(tail.end(), |raw| decode_record(raw).map(drop));
            if codec == 0 {
                legacy.unwrap();
            } else {
                assert_eq!(
                    legacy,
                    Err(at(
                        FIRST_COMMIT,
                        "body codec 1: outside the probe's subset (at byte 218)"
                    ))
                );
            }
            tail.at_end(tail.end(), |raw| {
                let (commit, bodies) = decoded_stored(raw)?;
                verify_arm_commit(&commit, 0, raw.hdr.lsn, (BASE_LSN, BASE_ID));
                assert_eq!(
                    bodies,
                    [StoredBody {
                        hash: BODY_HASH[0],
                        codec,
                        raw_len: 1024,
                        data
                    }]
                );
                assert_eq!(
                    bodies[0].verify(&mut Lz4::new(0)).unwrap().as_ref(),
                    normalized
                );
                Ok(())
            })
            .unwrap();
        }
    }

    #[test]
    fn p08_literal_body_wire_pin() {
        let mut commit = p08_commit(0, FIRST_COMMIT, base_parent());
        let abc = blake3_16(b"abc");
        commit.ops = vec![set_body_value(0, Some(abc))];
        identify_body_commit(&mut commit);
        let mut pin = first_prefix(commit.commit_id, commit.changeset_digest, abc);
        pin.extend_from_slice(ABC_SUFFIX);
        let mut tail = BodyTail::new();
        tail.push(&p08_raw_payload(&with_raw_body(commit.clone(), b"abc")));
        tail.at_end(tail.end(), |raw| {
            assert_eq!(raw.payload, pin);
            let rec = decode_record(raw)?;
            let Payload::Commit(c) = rec.payload else {
                unreachable!()
            };
            assert_eq!(
                c.bodies,
                [Body {
                    hash: abc,
                    data: Cow::Borrowed(b"abc")
                }]
            );
            assert_eq!(p08_raw_payload(&c), pin);
            Ok(())
        })
        .unwrap();

        let input = "é\r\nZ\r";
        let normalized = b"\xc3\xa9\nZ\n";
        let hash = blake3_16(normalized);
        commit.ops = vec![set_body_value(0, Some(hash))];
        identify_body_commit(&mut commit);
        read_payload(&p08_candidate_payload(&commit, &[input]), |c, bodies| {
            assert_eq!(c.ops, commit.ops);
            assert_eq!(
                bodies,
                [StoredBody {
                    hash,
                    codec: 0,
                    raw_len: 5,
                    data: normalized
                }]
            );
        })
        .unwrap();

        commit.ops = vec![set_body_value(0, None)];
        identify_body_commit(&mut commit);
        let clear = commit
            .encode_candidate(&[], |_| panic!("clearing a body must not compress"))
            .unwrap();
        assert_eq!(clear, p08_raw_payload(&commit));
        read_payload(&clear, |c, bodies| {
            assert_eq!(
                c.ops,
                [Op::SetBody {
                    id: 10,
                    prev: FIRST_COMMIT - 50_000,
                    old: Some(OLD_HASH),
                    new: None
                }]
            );
            assert!(bodies.is_empty());
        })
        .unwrap();
    }

    fn body_entry(hash: [u8; 16], codec: u8, raw_len: u32, data: &[u8]) -> Vec<u8> {
        let mut bytes = hash.to_vec();
        bytes.push(codec);
        put_uvar(&mut bytes, u64::from(raw_len));
        put_vbytes(&mut bytes, data);
        bytes
    }

    fn body_suffix(mut prefix: Vec<u8>, count: &[u8], entries: &[&[u8]]) -> Vec<u8> {
        assert_eq!(prefix.pop(), Some(0)); // replace the empty body's count with the independent fixture
        prefix.extend_from_slice(count);
        for entry in entries {
            prefix.extend_from_slice(entry);
        }
        prefix
    }

    #[test]
    fn p08_candidate_body_metadata_bounds() {
        // Owner order A,B,C; UID order B,C,A; hash order C,A,B.
        let hashes = [
            *b"\xa9\x6f\xc3\x23\x4a\xf0\x9b\xfd\xd8\x57\x2d\xbf\x77\x9f\xbf\x5e",
            *b"\xf0\x06\xb5\xee\x48\x90\xb6\x66\x56\xcf\x6c\x23\x99\x8e\x25\x19",
            *b"\x64\x37\xb3\xac\x38\x46\x51\x33\xff\xb6\x3b\x75\x27\x3a\x8d\xb5",
        ];
        let mut commit = p08_commit(0, FIRST_COMMIT, base_parent());
        commit.ops = hashes
            .iter()
            .enumerate()
            .map(|(i, hash)| set_body_value(i, Some(*hash)))
            .collect();
        commit.locs = OWNERS
            .iter()
            .map(|&(id, _, _)| (id, PrevLoc::default()))
            .collect();
        identify_body_commit(&mut commit);
        let prefix = p08_raw_payload(&commit);
        let def = real_block(b"def");
        assert!(def.len() >= 3);
        let a = body_entry(hashes[0], 1, 3, &def);
        let b = body_entry(hashes[1], 0, 3, b"xyz");
        let c = body_entry(hashes[2], 0, 3, b"abc");
        let sorted = body_suffix(prefix.clone(), &[3], &[&c, &a, &b]);
        read_payload(&sorted, |parsed, bodies| {
            assert_eq!(parsed.ops, commit.ops);
            assert_eq!(
                parsed.ops.iter().map(Op::owner).collect::<Vec<_>>(),
                [10, 20, 30]
            );
            let mut uid_order = OWNERS;
            uid_order.sort_unstable_by_key(|owner| owner.1);
            assert_eq!(uid_order.map(|owner| owner.0), [20, 30, 10]);
            assert_eq!(
                bodies.iter().map(|entry| entry.hash).collect::<Vec<_>>(),
                [hashes[2], hashes[0], hashes[1]]
            );
            for (entry, raw) in bodies.iter().zip([b"abc", b"def", b"xyz"]) {
                assert_eq!(entry.verify(&mut Lz4::new(0)).unwrap().as_ref(), raw);
            }
        })
        .unwrap();

        let make = |count, entries| body_suffix(prefix.clone(), count, entries);
        let replace_raw_len = |encoded: &[u8]| {
            let mut entry = b[..17].to_vec();
            entry.extend_from_slice(encoded);
            entry.extend_from_slice(&b[18..]);
            entry
        };
        let mut stored_noncanonical = b.clone();
        stored_noncanonical.splice(18..19, [0x83, 0]);
        let mut overrun = b.clone();
        overrun[18] = 4;
        let mut unsupported = b.clone();
        unsupported[16] = 3;
        let mut trailing = sorted;
        trailing.push(0);
        let noncanonical = "non-canonical varint";
        let order = "bodies are not strictly ascending by hash (BD-1)";
        for (payload, reason) in [
            (make(&[3], &[&b, &a, &c]), order),
            (make(&[3], &[&c, &a, &a]), order),
            (make(&[0x80], &[]), "varint is cut off"),
            (make(&[0x83, 0], &[&c, &a, &b]), noncanonical),
            (
                make(&[3], &[&c, &a, &replace_raw_len(&[0x83, 0])]),
                noncanonical,
            ),
            (make(&[3], &[&c, &a, &stored_noncanonical]), noncanonical),
            (
                make(&[3], &[&c, &a, &overrun]),
                "cut off: 4 bytes needed, 3 left",
            ),
            (
                make(&[3], &[&c, &a, &body_entry(hashes[1], 1, 65_537, &def)]),
                "raw_len of 65537, above 64 KiB",
            ),
            (
                make(&[3], &[&c, &a, &replace_raw_len(&[4])]),
                "codec none with len(data) ≠ raw_len (BD-2)",
            ),
            (
                make(&[3], &[&c, &a, &unsupported]),
                "body codec 3: outside the probe's subset",
            ),
            (trailing, "1 bytes left after the last field"),
        ] {
            let err = read_payload(&payload, |_, _| {}).expect_err(reason);
            assert_eq!(err.lsn, FIRST_COMMIT);
            assert!(
                err.what.contains(reason),
                "expected {reason:?}, got {err:?}"
            );
        }
    }

    struct ObservedLz4 {
        codec: Lz4,
        calls: Vec<(usize, usize, usize)>,
    }

    impl<'a> Codec<'a> for ObservedLz4 {
        fn kind(&self) -> crate::m6::codec::CodecKind {
            self.codec.kind()
        }
        fn encode(&mut self, input: &'a [u8]) -> Result<&[u8], String> {
            self.codec.encode(input)
        }
        fn decode(&mut self, enc: &[u8], out: &mut [u8]) -> Result<usize, String> {
            let decoded = self.codec.decode(enc, out)?;
            self.calls.push((enc.len(), out.len(), decoded));
            Ok(decoded)
        }
    }

    #[test]
    fn p08_candidate_body_verifies_real_lz4() {
        let (literal, compressed, block) = first_payload_pins();
        let (_, expected) = p08_text(0);
        let mut observe = ObservedLz4 {
            codec: Lz4::new(0),
            calls: Vec::new(),
        };
        for payload in [&literal, &compressed] {
            read_payload(payload, |_, bodies| {
                assert_eq!(bodies[0].verify(&mut observe).unwrap().as_ref(), expected);
            })
            .unwrap();
        }
        assert_eq!(observe.calls, [(block.len(), 1024, 1024)]);

        let prefix = p08_raw_payload(&p08_commit(0, FIRST_COMMIT, base_parent()));
        let wrong_body = real_block(&p08_text(1).1);
        let bad_length = body_entry(BODY_HASH[0], 1, 1025, &block);
        let bad_hash = body_entry(BODY_HASH[0], 1, 1024, &wrong_body);
        for (entry, encoded_len, raw_len, problem) in [
            (
                bad_length,
                block.len(),
                1025,
                BodyVerification::Length {
                    declared: 1025,
                    decoded: 1024,
                },
            ),
            (bad_hash, wrong_body.len(), 1024, BodyVerification::Hash),
        ] {
            let payload = body_suffix(prefix.clone(), &[1], &[&entry]);
            observe.calls.clear();
            read_payload(&payload, |_, bodies| {
                assert!(observe.calls.is_empty());
                assert_eq!(bodies[0].raw_len, raw_len as u32);
                let result = bodies[0].verify(&mut observe);
                assert_eq!(observe.calls, [(encoded_len, raw_len, 1024)]);
                assert_eq!(result.as_ref().map(|_| ()), Err(&problem));
            })
            .unwrap();
        }
    }

    #[test]
    fn p08_candidate_writer_falls_back_on_equal_length() {
        let commit = p08_commit(0, FIRST_COMMIT, base_parent());
        let (input, normalized) = p08_text(0);
        for extra in [0, 1] {
            let output = vec![0x9d; normalized.len() + extra];
            assert_ne!(output, normalized);
            let payload = commit
                .encode_candidate(&[&input], |raw| {
                    assert_eq!(raw, normalized);
                    Ok(output.clone())
                })
                .unwrap();
            read_payload(&payload, |_, bodies| {
                assert_eq!(
                    (bodies[0].codec, bodies[0].raw_len),
                    (0, 1024),
                    "equal or expanded output must choose codec 0"
                );
                assert_eq!(bodies[0].data, normalized);
            })
            .unwrap();
        }
        let block = real_block(&normalized);
        assert!(block.len() < normalized.len());
        read_payload(&p08_candidate_payload(&commit, &[&input]), |_, bodies| {
            assert_eq!((bodies[0].codec, bodies[0].raw_len), (1, 1024));
            assert_eq!(bodies[0].data, block);
        })
        .unwrap();
    }

    #[test]
    fn p08_counts_stored_data_at_prefix_bounds() {
        const P08: usize = 1024;
        let threshold = |stored| stored > P08;
        let controls = [p08_text(0), p08_text(1)];
        let blocks = controls.each_ref().map(|(_, raw)| real_block(raw));
        assert!(blocks.iter().map(Vec::len).sum::<usize>() < P08);
        for candidate in [false, true] {
            let mut tail = BodyTail::new();
            let mut parent = (BASE_LSN, BASE_ID);
            let mut endpoints = Vec::new();
            for (index, (input, normalized)) in controls.iter().enumerate() {
                let lsn = tail.end();
                let commit = p08_commit(
                    index,
                    lsn,
                    Parent {
                        id16: id16(&parent.1),
                        lsn: parent.0,
                    },
                );
                let payload = if candidate {
                    p08_candidate_payload(&commit, &[input])
                } else {
                    p08_raw_payload(&with_raw_body(commit, normalized))
                };
                tail.push(&payload);
                endpoints.push(tail.end());
                parent = (lsn, COMMIT_ID[index]);
            }
            let arm = if candidate { "lz4" } else { "literal" };
            let mut observed = [(0, false); 2];
            for (last, end) in endpoints.into_iter().enumerate() {
                let mut parent = (BASE_LSN, BASE_ID);
                let mut commits = 0;
                let mut stored = 0;
                let mut record_bytes = Vec::new();
                tail.at_end(end, |raw| {
                    let (c, bodies) = decoded_stored(raw)?;
                    verify_arm_commit(&c, commits, raw.hdr.lsn, parent);
                    let (_, normalized) = &controls[commits];
                    let expected = if candidate {
                        &blocks[commits]
                    } else {
                        normalized
                    };
                    assert_eq!(
                        bodies,
                        [StoredBody {
                            hash: BODY_HASH[commits],
                            codec: u8::from(candidate),
                            raw_len: 1024,
                            data: expected
                        }]
                    );
                    assert_eq!(
                        bodies[0].verify(&mut Lz4::new(0)).unwrap().as_ref(),
                        normalized
                    );
                    stored += bodies.iter().map(|body| body.data.len()).sum::<usize>();
                    record_bytes.push(raw.hdr.len);
                    parent = (raw.hdr.lsn, c.commit_id);
                    commits += 1;
                    Ok(())
                })
                .unwrap();
                let triggered = threshold(stored);
                println!(
                    "{arm} [{START},{end}) rec_bytes={record_bytes:?} stored_body_data={stored} P08={triggered}"
                );
                assert_eq!(commits, last + 1);
                observed[last] = (stored, triggered);
            }
            assert_eq!(
                observed.map(|(_, triggered)| triggered),
                [false, !candidate],
                "{arm} P08 at the two endpoints for stored bytes {observed:?}"
            );
            let expected = if candidate {
                [blocks[0].len(), blocks[0].len() + blocks[1].len()]
            } else {
                [1024, 2048]
            };
            assert_eq!(observed.map(|(stored, _)| stored), expected);
        }
    }
}
