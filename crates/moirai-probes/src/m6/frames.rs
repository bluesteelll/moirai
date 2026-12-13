//! Measurement 6's `hist` frames (cut D-3): the records of the probe's synthetic log tails, cut into frames by
//! [F10 §4.2], as the inputs of the `hist` quantities.
//!
//! - **The tails**: four tails of measurement 10's `rec` family at the profile ([`crate::tail::synth::generate`]):
//!   threshold P07 (4 MiB in production), N = 1e6, seeds `xxh3_64("m6.hist.<j>")` for j = 0 to 3.
//! - **The records**: each tail is walked from its first byte one `RecHdr` at a time, and its `Noop` records (the
//!   rotation pads) are dropped, since retirement keeps every record but the pad ([F10 §4.1]).
//! - **The cut**: `m6` cuts each tail together, and `m6-hist` cuts each physical source extent independently.
//!   Before a record joins the current frame, the frame is closed if it
//!   is not empty and its raw bytes plus the record's would exceed P04, or the record is a `Commit` and the frame
//!   already holds P03 of them. A record longer than P04 is a split frame of its own, of ⌈len / P04⌉ blocks, all but
//!   the last of exactly P04 bytes. Every other frame is one block. P03 and P04 are 256 and 1 MiB in production, 4 and
//!   4 KiB in the test profile ([`crate::tail::Params`]).
//!
//! The measured inputs are the blocks, each at most 1 MiB raw ([F10 §4.2]), and every frame is measured:
//! a `hist` frame never uses a dictionary ([F10 §3.4]). They follow the generator (its filler text and
//! random body bytes), not real logs, so `F10-hist-codec` gets no real-log evidence from them.

use super::corpus::Input;
use crate::tail::rec::RecHdr;
use crate::tail::synth::{Clause, Target, generate};
use crate::tail::{Params, REC_HDR_LEN, kind};
use std::ops::Range;

/// The tails a `hist` corpus is cut from.
pub const TAILS: u64 = 4;
/// The node count of their base.
pub const N: u32 = 1_000_000;

/// The kept records of a tail's bytes, in order: every record but the `Noop` pads.
pub fn records(bytes: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let hdr: &[u8; REC_HDR_LEN] = bytes
            .get(at..at + REC_HDR_LEN)
            .and_then(|h| h.try_into().ok())
            .ok_or_else(|| format!("a record header cut short at offset {at}"))?;
        let h = RecHdr::decode(hdr);
        let len = h.len as usize;
        if len < REC_HDR_LEN || at + len > bytes.len() {
            return Err(format!("a record of {len} bytes at offset {at}"));
        }
        if h.kind != kind::NOOP {
            out.push(&bytes[at..at + len]);
        }
        at += len;
    }
    Ok(out)
}

/// The frames of `records` by F10 §4.2 with P03 = `commits` and P04 = `bytes`: each frame as its blocks.
pub fn cut(records: &[&[u8]], commits: u32, bytes: u32) -> Vec<Vec<Vec<u8>>> {
    let p04 = bytes as usize;
    let mut frames = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    let mut held = 0u32;
    for r in records {
        let commit = r[4] == kind::COMMIT;
        if !cur.is_empty() && (cur.len() + r.len() > p04 || (commit && held >= commits)) {
            frames.push(vec![std::mem::take(&mut cur)]);
            held = 0;
        }
        if r.len() > p04 {
            frames.push(r.chunks(p04).map(<[u8]>::to_vec).collect());
            continue;
        }
        cur.extend_from_slice(r);
        held += u32::from(commit);
    }
    if !cur.is_empty() {
        frames.push(vec![cur]);
    }
    frames
}

/// The `hist` corpus: every block as an input, ids `hist/<j>/<frame>.<block>` in cut order, and each frame's range
/// of blocks.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Frames {
    /// The blocks, in order.
    pub blocks: Vec<Input>,
    /// Each frame's blocks.
    pub frames: Vec<Range<usize>>,
}

impl Frames {
    /// Every input a frame of its own: the notes and the plan sections.
    pub fn singles(blocks: Vec<Input>) -> Frames {
        let frames = (0..blocks.len()).map(|i| i..i + 1).collect();
        Frames { blocks, frames }
    }

    /// Appends the frames of `tail`'s records, cut with `p`'s P03 and P04.
    pub fn push_tail(&mut self, j: u64, bytes: &[u8], p: &Params) -> Result<(), String> {
        let recs = records(bytes)?;
        for (f, frame) in cut(&recs, p.hist_frame_commits, p.hist_frame_bytes)
            .into_iter()
            .enumerate()
        {
            self.push_frame(j, f, frame);
        }
        Ok(())
    }

    fn push_frame(&mut self, tail: u64, frame: usize, blocks: Vec<Vec<u8>>) {
        let first = self.blocks.len();
        for (block, bytes) in blocks.into_iter().enumerate() {
            self.blocks.push(Input {
                id: format!("hist/{tail}/{frame:06}.{block:04}"),
                bytes,
            });
        }
        self.frames.push(first..self.blocks.len());
    }
}

/// The generator's target of tail `j` at `p`.
pub fn target(j: u64, p: Params) -> Target {
    Target {
        clause: Clause::Rec,
        threshold: p.p07,
        mult: 1,
        n: N,
        seed: xxhash_rust::xxh3::xxh3_64(format!("m6.hist.{j}").as_bytes()),
        params: p,
        rt_bound: None,
    }
}

/// The `hist` corpus at `p`: the frames of [`TAILS`] tails.
pub fn hist(p: Params) -> Result<Frames, String> {
    let mut f = Frames::default();
    each_tail(p, |j, _, _, bytes| f.push_tail(j, bytes, &p))?;
    Ok(f)
}

/// Counts kept records, including the extent head and excluding rotation pads.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Counts {
    pub records: usize,
    pub commits: usize,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct SourceTail {
    pub seed: u64,
    pub extents: Range<usize>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct SourceExtent {
    pub lsn: u64,
    pub frames: Range<usize>,
    pub counts: Counts,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct HistGeometry {
    pub tails: Vec<SourceTail>,
    pub extents: Vec<SourceExtent>,
    pub frame_counts: Vec<Counts>,
}

impl HistGeometry {
    /// Append the kept records of one tail, cutting each physical source extent independently.
    fn push_tail(
        &mut self,
        dst: &mut Frames,
        j: u64,
        seed: u64,
        start: u64,
        bytes: &[u8],
        p: &Params,
    ) -> Result<(), String> {
        let kept = records(bytes)?;
        if !start.is_multiple_of(p.e) || kept.first().is_none_or(|r| r[4] != kind::EXTENT_HEAD) {
            return Err(format!("hist/{j}: missing aligned initial extent head"));
        }
        let first = self.extents.len();
        let mut frame_index = 0;
        let mut extent_start = start;
        // Split before each retained ExtentHead. The original LSNs still span the discarded pad.
        let ends = (1..kept.len())
            .filter(|&i| kept[i][4] == kind::EXTENT_HEAD)
            .chain(std::iter::once(kept.len()));
        let mut begin = 0;
        for end in ends {
            let extent_end = extent_start
                .checked_add(p.e)
                .ok_or("HIST extent end overflow")?;
            let recs = &kept[begin..end];
            let mut last_end = extent_start;
            for (i, &r) in recs.iter().enumerate() {
                let hdr = RecHdr::decode(r[..REC_HDR_LEN].try_into().unwrap());
                // The record bytes are subslices of the original committed tail.
                let offset = r.as_ptr() as usize - bytes.as_ptr() as usize;
                let expected_lsn = start
                    .checked_add(offset as u64)
                    .ok_or("HIST LSN overflow")?;
                let end = hdr
                    .lsn
                    .checked_add(u64::from(hdr.len))
                    .ok_or("HIST record end overflow")?;
                if hdr.lsn != expected_lsn
                    || (i == 0 && hdr.lsn != extent_start)
                    || hdr.lsn < last_end
                    || end > extent_end
                {
                    return Err(format!(
                        "hist/{j}: record at LSN {} outside its ordered extent [{extent_start}, {extent_end})",
                        hdr.lsn
                    ));
                }
                last_end = end;
            }
            let first_frame = dst.frames.len();
            let mut rest = recs;
            let mut total = Counts::default();
            for frame in cut(recs, p.hist_frame_commits, p.hist_frame_bytes) {
                let mut remaining = frame.iter().map(Vec::len).sum::<usize>();
                let mut counts = Counts::default();
                while remaining > 0 {
                    let (r, next) = rest
                        .split_first()
                        .ok_or("HIST frame exceeds extent records")?;
                    remaining = remaining
                        .checked_sub(r.len())
                        .ok_or("HIST frame divides a record")?;
                    counts.records += 1;
                    counts.commits += usize::from(r[4] == kind::COMMIT);
                    rest = next;
                }
                total.records += counts.records;
                total.commits += counts.commits;
                self.frame_counts.push(counts);
                dst.push_frame(j, frame_index, frame);
                frame_index += 1;
            }
            if !rest.is_empty() {
                return Err("HIST extent records missing from frames".into());
            }
            self.extents.push(SourceExtent {
                lsn: extent_start,
                frames: first_frame..dst.frames.len(),
                counts: total,
            });
            begin = end;
            extent_start = extent_end;
        }
        self.tails.push(SourceTail {
            seed,
            extents: first..self.extents.len(),
        });
        Ok(())
    }
}

fn each_tail(
    p: Params,
    mut append: impl FnMut(u64, u64, u64, &[u8]) -> Result<(), String>,
) -> Result<(), String> {
    for j in 0..TAILS {
        let t = target(j, p);
        let tail = generate(&t, false)?;
        let len = usize::try_from(tail.end - tail.start).map_err(|e| e.to_string())?;
        append(j, t.seed, tail.start, &tail.bytes[..len])?;
    }
    Ok(())
}

pub(super) fn hist_extents(p: Params) -> Result<(Frames, HistGeometry), String> {
    let mut frames = Frames::default();
    let mut geometry = HistGeometry::default();
    each_tail(p, |j, seed, start, bytes| {
        geometry.push_tail(&mut frames, j, seed, start, bytes, &p)
    })?;
    Ok((frames, geometry))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record of `len` bytes of `kind`: its header, then filler.
    fn rec(kind: u8, len: u32, fill: u8) -> Vec<u8> {
        let h = RecHdr {
            len,
            kind,
            flags: 0,
            reserved: 0,
            lsn: 0,
            epoch: 0,
            xxh3: 0,
        };
        let mut v = h.encode().to_vec();
        v.resize(len as usize, fill);
        v
    }

    fn lens(frames: &[Vec<Vec<u8>>]) -> Vec<Vec<usize>> {
        frames
            .iter()
            .map(|f| f.iter().map(Vec::len).collect())
            .collect()
    }

    /// The F10 §4.2 cut at P03 = 4 and P04 = 4,096: the byte bound closes a frame before a record would take it past
    /// P04, the commit bound before a fifth `Commit` (other records do not count), and a record above P04 is a split
    /// frame of its own of ⌈len / P04⌉ blocks, the frame before it closed and the next record starting a new one.
    /// Every block is at most P04 and the frames hold the records' bytes in order. On a generated tail the same holds.
    #[test]
    fn frames_follow_the_f10_cut() {
        let p = Params::TEST;
        let (c, o) = (kind::COMMIT, kind::EXTENT_HEAD);
        let recs: Vec<Vec<u8>> = vec![
            rec(o, 1_500, 1),
            rec(c, 1_500, 2),
            rec(c, 1_500, 3), // 4,500 > 4,096: a new frame
            rec(c, 100, 4),
            rec(o, 100, 5),
            rec(c, 100, 6),
            rec(c, 100, 7), // the frame now holds 4 commits
            rec(c, 100, 8), // a fifth: a new frame
            rec(o, 10_000, 9),
            rec(c, 100, 10),
        ];
        let refs: Vec<&[u8]> = recs.iter().map(Vec::as_slice).collect();
        let frames = cut(&refs, p.hist_frame_commits, p.hist_frame_bytes);
        assert_eq!(
            lens(&frames),
            [
                vec![3_000],
                vec![1_500 + 400],
                vec![100],
                vec![4_096, 4_096, 1_808],
                vec![100],
            ]
        );
        assert!(
            frames[3].len() >= 2,
            "a split frame holds at least 2 blocks"
        );
        let flat: Vec<u8> = frames.iter().flatten().flatten().copied().collect();
        assert_eq!(flat, recs.concat());
        // A record of exactly P04 fits a frame of its own as one block.
        let exact = [rec(c, 4_096, 1)];
        let refs: Vec<&[u8]> = exact.iter().map(Vec::as_slice).collect();
        assert_eq!(lens(&cut(&refs, 4, 4_096)), [vec![4_096]]);
        // A generated tail at the test profile, its threshold raised so it spans extents.
        let mut f = Frames::default();
        let mut t = target(0, p);
        t.threshold = 48 * 1_024;
        t.rt_bound = Some(u64::MAX);
        let tail = generate(&t, false).unwrap();
        let bytes = &tail.bytes[..(tail.end - tail.start) as usize];
        f.push_tail(0, bytes, &p).unwrap();
        assert!(f.frames.len() >= 12, "{} frames", f.frames.len());
        for r in &f.frames {
            let frame: Vec<u8> = f.blocks[r.clone()]
                .iter()
                .flat_map(|b| b.bytes.clone())
                .collect();
            assert!(f.blocks[r.clone()].iter().all(|b| b.bytes.len() <= 4_096));
            if r.len() == 1 {
                let recs = records(&frame).unwrap();
                let commits = recs.iter().filter(|x| x[4] == kind::COMMIT).count();
                assert!(commits <= 4 && frame.len() <= 4_096);
            }
        }
        assert!(
            f.blocks.windows(2).all(|w| w[0].id < w[1].id),
            "ids in cut order"
        );
    }

    /// The kept records are the tail's in order without its `Noop` pads: on a hand-built tail with a pad, and on a
    /// generated tail that spans extents, whose frames are its bytes minus the pads and start with its `ExtentHead`.
    #[test]
    fn frames_hold_the_tails_records_in_order() {
        let recs = [
            rec(kind::EXTENT_HEAD, 138, 1),
            rec(kind::COMMIT, 300, 2),
            rec(kind::NOOP, 40, 0),
            rec(kind::EXTENT_HEAD, 138, 3),
            rec(kind::COMMIT, 64, 4),
        ];
        let bytes = recs.concat();
        let kept = records(&bytes).unwrap();
        assert_eq!(
            kept,
            [&recs[0][..], &recs[1][..], &recs[3][..], &recs[4][..]]
        );
        assert!(records(&bytes[..bytes.len() - 1]).is_err(), "a cut record");
        assert!(
            records(&rec(kind::COMMIT, 8, 0)[..8]).is_err(),
            "a cut header"
        );
        let p = Params::TEST;
        let mut t = target(1, p);
        t.threshold = 160 * 1_024;
        t.rt_bound = Some(u64::MAX);
        let tail = generate(&t, false).unwrap();
        let bytes = &tail.bytes[..(tail.end - tail.start) as usize];
        let all = records(bytes).unwrap();
        let mut with_pads = 0;
        let mut at = 0;
        while at < bytes.len() {
            let h = RecHdr::decode(bytes[at..at + REC_HDR_LEN].try_into().unwrap());
            with_pads += 1;
            at += h.len as usize;
        }
        assert!(
            with_pads > all.len(),
            "the tail spans extents, so it holds pads"
        );
        assert_eq!(all[0][4], kind::EXTENT_HEAD);
        let mut f = Frames::default();
        f.push_tail(1, bytes, &p).unwrap();
        let flat: Vec<u8> = f.blocks.iter().flat_map(|b| b.bytes.clone()).collect();
        assert_eq!(flat, all.concat());
        let h = hist(p).unwrap();
        assert!(h.blocks.iter().any(|b| b.id.starts_with("hist/3/")));
        assert_eq!(h.frames.last().unwrap().end, h.blocks.len());
    }

    #[test]
    fn hist_decision_geometry_matches_profiles_and_stops_at_extent_heads() {
        let at = |kind, len, fill, lsn| {
            let mut r = rec(kind, len, fill);
            let mut h = RecHdr::decode(r[..REC_HDR_LEN].try_into().unwrap());
            h.lsn = lsn;
            r[..REC_HDR_LEN].copy_from_slice(&h.encode());
            r
        };
        let p = Params::TEST;
        let e = p.e;
        let planted = [
            at(kind::EXTENT_HEAD, 138, 1, e),
            at(kind::COMMIT, 64, 2, e + 138),
            at(kind::NOOP, u32::try_from(e - 202).unwrap(), 0, e + 202),
            at(kind::EXTENT_HEAD, 138, 3, 2 * e),
            at(kind::COMMIT, 72, 4, 2 * e + 138),
        ];
        let bytes = planted.concat();
        let mut frames = Frames::default();
        let mut geometry = HistGeometry::default();
        geometry
            .push_tail(&mut frames, 0, 7, e, &bytes, &p)
            .unwrap();
        assert_eq!(
            frames.frames,
            [0..1, 1..2],
            "a physical extent head must start a new frame"
        );
        assert_eq!(
            geometry.tails,
            [SourceTail {
                seed: 7,
                extents: 0..2
            }]
        );
        let counts = Counts {
            records: 2,
            commits: 1,
        };
        assert_eq!(geometry.frame_counts, [counts, counts]);
        assert_eq!(
            geometry.extents,
            [
                SourceExtent {
                    lsn: e,
                    frames: 0..1,
                    counts
                },
                SourceExtent {
                    lsn: 2 * e,
                    frames: 1..2,
                    counts
                },
            ]
        );
        assert_eq!(frames.blocks[0].bytes, planted[..2].concat());
        assert_eq!(frames.blocks[1].bytes, planted[3..].concat());
        let mut legacy = Frames::default();
        legacy.push_tail(0, &bytes, &p).unwrap();
        assert_eq!(legacy.frames.len(), 1);
        let mut broken = bytes.clone();
        broken[e as usize + 8] ^= 1;
        assert!(
            HistGeometry::default()
                .push_tail(&mut Frames::default(), 0, 7, e, &broken, &p)
                .is_err()
        );

        let mut raised = target(1, p);
        raised.threshold = 160 * 1_024;
        raised.rt_bound = Some(u64::MAX);
        let tail = generate(&raised, false).unwrap();
        let bytes = &tail.bytes[..usize::try_from(tail.end - tail.start).unwrap()];
        let mut frames = Frames::default();
        let mut geometry = HistGeometry::default();
        geometry
            .push_tail(&mut frames, 1, raised.seed, tail.start, bytes, &p)
            .unwrap();
        assert!(geometry.extents.len() > 1);
        for (i, extent) in geometry.extents.iter().enumerate() {
            let first = &frames.blocks[frames.frames[extent.frames.start].start].bytes;
            let h = RecHdr::decode(first[..REC_HDR_LEN].try_into().unwrap());
            assert_eq!(h.kind, kind::EXTENT_HEAD);
            assert_eq!(h.lsn, tail.start + i as u64 * p.e);
        }
        assert_eq!(
            frames
                .blocks
                .iter()
                .flat_map(|b| b.bytes.iter().copied())
                .collect::<Vec<_>>(),
            records(bytes).unwrap().concat()
        );

        let snapshot = |profile, frames: Frames, geo: &HistGeometry| {
            let p = crate::m6::Prepared {
                max_input: frames.blocks.iter().map(|b| b.bytes.len()).max().unwrap(),
                inputs: frames.blocks,
                frames: frames.frames,
                ..Default::default()
            };
            crate::m6::hist_geometry_snapshot(profile, &p, geo)
        };
        for profile in [crate::m6::Profile::Test, crate::m6::Profile::Production] {
            let p = profile.params();
            let (frames, geo) = hist_extents(p).unwrap();
            assert_eq!(
                frames,
                hist(p).unwrap(),
                "{profile:?}: legacy/named block bytes and frame ranges"
            );
            assert_eq!(geo.tails.len(), 4, "{profile:?}");
            assert_eq!(geo.extents.len(), 4, "{profile:?}");
            assert_eq!(geo.frame_counts.len(), frames.frames.len());
            let mut first_frame = 0;
            for (j, t) in geo.tails.iter().enumerate() {
                assert_eq!(t.extents, j..j + 1);
                assert_eq!(
                    t.seed,
                    xxhash_rust::xxh3::xxh3_64(format!("m6.hist.{j}").as_bytes())
                );
                let extent = &geo.extents[j];
                assert_eq!(extent.lsn, p.e);
                assert_eq!(extent.frames.start, first_frame);
                let mut total = Counts::default();
                for f in extent.frames.clone() {
                    let raw: Vec<u8> = frames.blocks[frames.frames[f].clone()]
                        .iter()
                        .flat_map(|b| b.bytes.iter().copied())
                        .collect();
                    let recs = records(&raw).unwrap();
                    let counts = Counts {
                        records: recs.len(),
                        commits: recs.iter().filter(|r| r[4] == kind::COMMIT).count(),
                    };
                    assert_eq!(geo.frame_counts[f], counts);
                    total.records += counts.records;
                    total.commits += counts.commits;
                }
                assert_eq!(extent.counts, total);
                first_frame = extent.frames.end;
            }
            assert_eq!(first_frame, frames.frames.len());
            let (fresh, fresh_geo) = hist_extents(p).unwrap();
            assert_eq!(
                snapshot(profile, frames, &geo),
                snapshot(profile, fresh, &fresh_geo)
            );
        }
    }
}
