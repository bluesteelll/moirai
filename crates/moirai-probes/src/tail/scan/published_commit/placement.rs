//! Synthetic placement evidence from checked F05 groups and selected F04 slots.

use super::*;
use crate::m6::codec::{PlacementCodec, Wire};
use crate::tail::commit::{Commit, Spans, loc_len};
use crate::tail::rec::{Appender, sequence};
use crate::tail::synth::{self, Measures, Tail, Target};
use crate::tail::{BODY_RAW_CAP, in_k_rt};
use std::collections::{BTreeMap, BTreeSet};

// Diagnostic labels bind these probe calls and wire checks. Actual dependency
// features and minimum encoder modes require source qualification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity {
    codec: PlacementCodec,
    package: &'static str,
    features: &'static str,
    setting: &'static str,
}

impl Identity {
    fn synthetic(codec: PlacementCodec) -> Self {
        let (package, setting) = match codec {
            PlacementCodec::Lz4 => ("synthetic:lz4", "standalone-compress-into"),
            PlacementCodec::Zstd => ("synthetic:zstd", "standalone-fastest-frame"),
        };
        Self {
            codec,
            package,
            features: "synthetic:dictionary-free",
            setting,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Use {
    Synthetic,
    Production,
}

fn qualify(
    codec: PlacementCodec,
    identity: Option<Identity>,
    use_for: Use,
    data: &[u8],
    raw_len: usize,
) -> Result<Wire, String> {
    let supplied = identity.ok_or("missing encoder identity")?;
    let expected = Identity::synthetic(codec);
    if supplied.codec != expected.codec || supplied.package != expected.package {
        return Err("encoder package identity mismatch".into());
    }
    if supplied.features != expected.features {
        return Err("encoder feature identity mismatch".into());
    }
    if supplied.setting != expected.setting {
        return Err("encoder setting identity mismatch".into());
    }
    if use_for == Use::Production {
        return Err("synthetic identity cannot qualify a production encoder".into());
    }
    let wire = codec.inspect(data, raw_len)?;
    check_wire_bound(
        wire,
        raw_len.saturating_sub(1).min(u16::MAX as usize) as u16,
    )?;
    Ok(wire)
}

fn check_wire_bound(wire: Wire, offset_limit: u16) -> Result<(), String> {
    match wire {
        Wire::Lz4 { max_offset } if max_offset > offset_limit => {
            Err("LZ4 offset exceeds the qualified bound".into())
        }
        Wire::Zstd { window } if window != 131_072 => {
            Err(format!("unexpected zstd window {window}"))
        }
        _ => Ok(()),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Arm {
    Raw,
    Compressed(PlacementCodec),
}

impl Arm {
    fn codec(self) -> Option<PlacementCodec> {
        match self {
            Self::Raw => None,
            Self::Compressed(codec) => Some(codec),
        }
    }
}

struct Image {
    arm: Arm,
    identity: Option<Identity>,
    bytes: Vec<u8>,
    records: Vec<Record<'static>>,
}

struct Relocated {
    lsn: u64,
    owners: BTreeMap<u32, PrevLoc>,
}

fn rebase(
    old: &Record<'static>,
    new_lsn: u64,
    start: u64,
    locations: &BTreeMap<u64, Relocated>,
) -> Result<Record<'static>, String> {
    let mut record = old.clone();
    record.lsn = new_lsn;
    let Payload::Commit(commit) = &mut record.payload else {
        return Err("placement rebase needs a Commit".into());
    };
    let new_prev = |lsn| {
        if lsn < start {
            Ok(lsn)
        } else {
            locations
                .get(&lsn)
                .map(|p| p.lsn)
                .ok_or("previous LSN is outside the logical stream")
        }
    };
    if let Some(parent) = &mut commit.parent {
        parent.lsn = new_prev(parent.lsn)?;
    }
    if let Some(lsn) = &mut commit.prev_on_ref {
        *lsn = new_prev(*lsn)?;
    }
    for op in &mut commit.ops {
        if op.prev() == 0 {
            continue;
        }
        let previous = old
            .lsn
            .checked_sub(op.prev())
            .ok_or("invalid logical previous delta")?;
        op.set_prev(new_lsn - new_prev(previous)?);
        if commit.form != Locator::None
            && previous >= start
            && let Some((_, loc)) = commit
                .locs
                .iter_mut()
                .find(|(owner, _)| *owner == op.owner())
        {
            *loc = *locations[&previous]
                .owners
                .get(&op.owner())
                .ok_or("previous owner has no physical span")?;
        }
    }
    Ok(record)
}

fn spans_for(record: &Record<'_>, commit: &Commit<'_>) -> Result<BTreeMap<u32, PrevLoc>, String> {
    let mut defs = Vec::new();
    if !record.symdefs.is_empty() {
        encode_symdefs(&record.symdefs, &mut defs)?;
    }
    let head = (REC_HDR_LEN + defs.len()) as u32;
    Ok(commit
        .op_spans()?
        .into_iter()
        .map(|(owner, at, len)| (owner, PrevLoc { at: head + at, len }))
        .collect())
}

fn create_image(logical: &Tail, p05: u64, arm: Arm) -> Result<Image, String> {
    for record in &logical.records {
        if let Payload::Commit(commit) = &record.payload
            && commit.raw_changeset_len()? > p05
        {
            return Err("raw changeset above P05 in matched inline workload".into());
        }
    }
    let Some(codec) = arm.codec() else {
        return Ok(Image {
            arm,
            identity: None,
            bytes: logical.bytes.clone(),
            records: logical.records.clone(),
        });
    };
    let Some(Record {
        payload: Payload::ExtentHead(head),
        ..
    }) = logical.records.first()
    else {
        return Err("placement workload has no initial ExtentHead".into());
    };
    let mut app = Appender::new(
        logical.expect.geo,
        logical.expect.epoch,
        logical.start,
        logical.chain_in,
        *head,
    );
    let mut compressor = codec.encoder(BODY_RAW_CAP as usize);
    let mut records = Vec::new();
    let mut locations = BTreeMap::new();
    for group in logical.records.split_inclusive(|r| r.group_end) {
        match &group[0].payload {
            Payload::ExtentHead(_) | Payload::Noop(_) => continue,
            Payload::Commit(logical_commit) => {
                let bodies = logical_commit
                    .placement_bodies(codec, |raw| compressor.encode(raw).map(<[u8]>::to_vec))?;
                let mut lsn = app.next_lsn();
                let mut placed = None;
                for _ in 0..4 {
                    let record = rebase(&group[0], lsn, logical.start, &locations)?;
                    let (at, _) = app.slot(record.placement_len(&bodies)?)?;
                    if at == lsn {
                        placed = Some(record);
                        break;
                    }
                    lsn = at;
                }
                let record = placed.ok_or("placement did not settle")?;
                let Payload::Commit(commit) = &record.payload else {
                    unreachable!()
                };
                if commit.raw_changeset_len()? > p05
                    || record.encoded_len()? > logical.expect.geo.e() - ROTATION_RESERVE
                {
                    return Err("rebased raw record is outside the matched inline envelope".into());
                }
                records.extend(app.append_placement(&record, &bodies)?);
                locations.insert(
                    group[0].lsn,
                    Relocated {
                        lsn,
                        owners: spans_for(&record, commit)?,
                    },
                );
                app.head.commit_seq = commit.seq;
                app.head.hlc_seq = commit.hlc;
                app.head.hlc_commit = commit.hlc;
                app.head.next_id += commit
                    .ops
                    .iter()
                    .filter(|op| matches!(op, Op::Create { .. }))
                    .count() as u32;
                records.push(record);
            }
            _ => {
                let (prelude, runtime) = app.place(|lsn| {
                    let mut runtime = group.to_vec();
                    sequence(lsn, &mut runtime)?;
                    Ok(runtime)
                })?;
                records.extend(prelude);
                records.extend(runtime);
            }
        }
    }
    Ok(Image {
        arm,
        identity: Some(Identity::synthetic(codec)),
        bytes: app.into_bytes(),
        records,
    })
}

struct Extents {
    files: BTreeMap<u64, File>,
    geo: Geometry,
    reads: u64,
}

impl LogSource for Extents {
    fn read_at(&mut self, lsn: u64, buf: &mut [u8]) -> Result<usize, String> {
        let file = self
            .files
            .get_mut(&self.geo.extent(lsn))
            .ok_or("selected extent is missing")?;
        let offset = self.geo.offset(lsn);
        if offset + buf.len() as u64 > self.geo.e() {
            return Err("read crosses the selected extent".into());
        }
        read_exact_at(file, offset, buf).map_err(|error| error.to_string())?;
        self.reads += buf.len() as u64;
        Ok(buf.len())
    }
}

struct Fixture<'a> {
    log: Extents,
    head: File,
    root: ScratchDir,
    logical: &'a Tail,
    image: &'a Image,
    initial: HeadSlot,
    end: u64,
    writes: u64,
}

impl<'a> Fixture<'a> {
    fn new(logical: &'a Tail, image: &'a Image, quiet: bool) -> Result<Self, String> {
        let mut root =
            ScratchDir::acquire(&std::env::temp_dir()).map_err(|error| error.to_string())?;
        let mut head = root
            .create_file("HEAD")
            .map_err(|error| error.to_string())?;
        let geo = logical.expect.geo;
        let Some(Record {
            payload: Payload::ExtentHead(extent),
            ..
        }) = image.records.first()
        else {
            return Err("synthetic image lacks its initial ExtentHead".into());
        };
        let initial = HeadSlot {
            format: 1,
            slot_seq: 2,
            flags: if quiet { head::flags::QUIET } else { 0 },
            epoch: logical.expect.epoch,
            epoch_lsn: logical.expect.epoch_lsn,
            checkpoint_lsn: logical.start,
            durable_lsn: logical.start,
            committed_lsn: logical.start,
            active_log: 1,
            init: logical.expect.init,
            project_oid_algo: logical.expect.project_oid_algo,
            commit_seq: extent.commit_seq,
            next_id: extent.next_id,
            next_anchor: extent.next_anchor,
            next_file_no: extent.next_file_no,
            next_ref_id: extent.next_ref_id,
            fence: extent.fence,
            hlc_seq: extent.hlc_seq,
            hlc_commit: extent.hlc_commit,
            segments: vec![head::SegRef {
                kind: head::seg_kind::BASE,
                file_no: 1,
                upto_lsn: logical.start,
                blake3_16: blake3_16(&logical.base.n.to_le_bytes()),
            }],
            ..HeadSlot::default()
        };
        let older = HeadSlot {
            slot_seq: 1,
            ..initial.clone()
        };
        head.write_all(&head::image(&older, &initial)?)
            .map_err(|error| error.to_string())?;
        let log = Extents {
            files: BTreeMap::new(),
            geo,
            reads: 0,
        };
        Ok(Self {
            log,
            head,
            root,
            logical,
            image,
            initial,
            end: logical.start,
            writes: 0,
        })
    }

    fn write_through(&mut self, bound: u64) -> Result<(), String> {
        if bound < self.end || bound > self.logical.start + self.image.bytes.len() as u64 {
            return Err("write bound is outside the synthetic image".into());
        }
        while self.end < bound {
            let geo = self.log.geo;
            let extent = geo.extent(self.end);
            let file = match self.log.files.entry(extent) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => entry.insert(
                    self.root
                        .create_file(&format!("log.{extent}"))
                        .map_err(|error| error.to_string())?,
                ),
            };
            let end = bound.min(geo.extent_end(self.end));
            let image =
                (self.end - self.logical.start) as usize..(end - self.logical.start) as usize;
            write_all_at(file, geo.offset(self.end), &self.image.bytes[image])
                .map_err(|error| error.to_string())?;
            self.writes += end - self.end;
            self.end = end;
        }
        Ok(())
    }

    fn selected(&mut self) -> Result<(usize, HeadSlot), String> {
        let mut bytes = [0; HEAD_LEN];
        read_exact_at(&mut self.head, 0, &mut bytes).map_err(|error| error.to_string())?;
        head::select(&bytes)
    }

    fn verify(&mut self, bound: u64) -> Result<Verified, ScanError> {
        verify_prefix(
            &mut self.log,
            self.logical,
            self.image,
            self.initial.clone(),
            bound,
        )
    }

    fn publish(&mut self, bound: u64) -> Result<(), String> {
        let checked = self.verify(bound).map_err(|error| error.to_string())?;
        if bound != checked.slot.committed_lsn || bound > self.end {
            return Err("the fixture publishes through an actual Commit group".into());
        }
        let (index, current) = self.selected()?;
        if bound <= current.committed_lsn {
            return Err("the synthetic publication must advance the selected slot".into());
        }
        let mut events = Vec::new();
        let mut file = SlotWriter {
            file: &mut self.head,
            old_index: index,
            events: &mut events,
        };
        head::publish(&mut file, |slot| {
            *slot = HeadSlot {
                slot_seq: slot.slot_seq,
                ..checked.slot
            };
        })?;
        Ok(())
    }

    fn read_published(&mut self) -> Result<SelectedPrefix, String> {
        let (index, slot) = self.selected()?;
        let checked = self
            .verify(slot.committed_lsn)
            .map_err(|error| error.to_string())?;
        if slot
            != (HeadSlot {
                slot_seq: slot.slot_seq,
                ..checked.slot.clone()
            })
        {
            return Err("selected HEAD differs from its verified prefix fold".into());
        }
        Ok(SelectedPrefix {
            index,
            slot,
            checked,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Physical {
    kind: u8,
    end: u64,
    chain: u64,
    measures: Measures,
}

#[derive(Default)]
struct Bodies {
    tags: BTreeMap<u8, u64>,
    unique: BTreeSet<[u8; 16]>,
    raw_bytes: u64,
    unique_bytes: u64,
}

struct Verified {
    slot: HeadSlot,
    physical: Vec<Physical>,
    digest: blake3::Hash,
    physical_digest: blake3::Hash,
    bodies: Bodies,
}

struct SelectedPrefix {
    index: usize,
    slot: HeadSlot,
    checked: Verified,
}

struct References {
    start: u64,
    tip: Option<(u64, [u8; 16])>,
    owners: BTreeMap<u32, (u64, PrevLoc)>,
}

impl References {
    fn commit(
        &mut self,
        lsn: u64,
        commit: &Commit<'_>,
        spans: &Spans,
        header: usize,
    ) -> Result<(), ScanError> {
        let parent = commit.parent.as_ref().map(|p| (p.lsn, p.id16));
        if self.tip.is_some() && self.tip != parent
            || parent.map(|p| p.0) != commit.prev_on_ref
            || parent.map(|p| p.1) != commit.ref_old
            || parent.is_none_or(|p| p.0 >= lsn)
        {
            return Err(at(lsn, "invalid selected predecessor or ref link"));
        }
        if self.tip.is_none() && parent.is_none_or(|p| p.0 != self.start - 1) {
            return Err(at(lsn, "the first Commit does not name its fixture base"));
        }
        for op in &commit.ops {
            let previous = self.owners.get(&op.owner());
            if matches!(op, Op::Create { .. }) {
                if previous.is_some() || op.prev() != 0 {
                    return Err(at(
                        lsn,
                        "created owner already appears in the verified range",
                    ));
                }
                continue;
            }
            let (prev_lsn, wanted) = previous
                .copied()
                .unwrap_or((self.start - 1, PrevLoc::default()));
            let actual = commit
                .locs
                .iter()
                .find(|(owner, _)| *owner == op.owner())
                .map(|(_, loc)| *loc);
            if lsn.checked_sub(op.prev()) != Some(prev_lsn)
                || (commit.form != Locator::None && actual != Some(wanted))
            {
                return Err(at(
                    lsn,
                    "previous owner LSN or locator differs from verified frames",
                ));
            }
        }
        for &(owner, offset, len) in spans {
            self.owners.insert(
                owner,
                (
                    lsn,
                    PrevLoc {
                        at: header as u32 + offset,
                        len,
                    },
                ),
            );
        }
        self.tip = Some((lsn, id16(&commit.commit_id)));
        Ok(())
    }
}

fn verify_prefix(
    source: &mut impl LogSource,
    logical: &Tail,
    image: &Image,
    mut slot: HeadSlot,
    bound: u64,
) -> Result<Verified, ScanError> {
    let mut measures = Measures::default();
    let mut physical = Vec::new();
    let mut expected = image.records.iter();
    let mut builder = Builder::new(logical.start, logical.base);
    let mut bodies = Bodies::default();
    let mut scratch = vec![0; BODY_RAW_CAP as usize];
    let codec = image.arm.codec();
    let mut decoder = codec.map(|codec| codec.encoder(BODY_RAW_CAP as usize));
    let mut references = References {
        start: logical.start,
        tip: None,
        owners: BTreeMap::new(),
    };
    let mut digest = blake3::Hasher::new();
    let mut physical_digest = blake3::Hasher::new();
    scan(
        source,
        &logical.expect,
        logical.start,
        bound,
        logical.chain_in,
        CHUNK,
        &mut |group| {
            physical_digest.update(group.bytes);
            let mut group_kind = 0;
            let mut saw_runtime = false;
            for raw in group.records() {
                let lsn = raw.hdr.lsn;
                if group_kind == 0 {
                    group_kind = raw.hdr.kind;
                }
                let want = expected
                    .next()
                    .ok_or_else(|| at(lsn, "extra record in selected bytes"))?;
                let len = u64::from(raw.hdr.len);
                let mut stored_bytes = 0;
                let mut spans = Vec::new();
                let mut entries = Vec::new();
                let (mut record, header) = decode_record_using(&raw, |payload, form| {
                    let (commit, stored) =
                        Commit::decode_placement(payload, form, &mut spans, codec)?;
                    entries = stored;
                    Ok(commit)
                })?;
                let mut want = want.clone();
                if let (Payload::Commit(commit), Payload::Commit(expected_commit)) =
                    (&mut record.payload, &mut want.payload)
                {
                    if entries.len() != expected_commit.bodies.len() {
                        return Err(at(lsn, "selected body count differs from the fixture"));
                    }
                    for (entry, expected_body) in entries.into_iter().zip(&expected_commit.bodies) {
                        if entry.codec != 0 {
                            if entry.data.len() >= entry.raw_len as usize {
                                return Err(at(lsn, "compressed body did not shrink"));
                            }
                            let codec =
                                codec.ok_or_else(|| at(lsn, "unexpected compressed body"))?;
                            qualify(
                                codec,
                                image.identity,
                                Use::Synthetic,
                                entry.data,
                                entry.raw_len as usize,
                            )
                            .map_err(|why| at(lsn, why))?;
                        }
                        let raw = entry
                            .verify_placement(decoder.as_deref_mut(), &mut scratch)
                            .map_err(|err| body_verification_error(lsn, err))?;
                        if raw != expected_body.data.as_ref() || entry.hash != expected_body.hash {
                            return Err(at(lsn, "inline body differs from the immutable fixture"));
                        }
                        let raw_len = u64::from(entry.raw_len);
                        stored_bytes += entry.data.len() as u64;
                        measures.body_bytes += entry.data.len() as u64;
                        bodies.raw_bytes += raw_len;
                        *bodies.tags.entry(entry.codec).or_default() += 1;
                        if bodies.unique.insert(entry.hash) {
                            bodies.unique_bytes += raw_len;
                        }
                        digest.update(&raw_len.to_le_bytes());
                        digest.update(raw);
                    }
                    expected_commit.bodies.clear();
                    references.commit(lsn, commit, &spans, header)?;
                    measures.ops += commit.ops.len() as u64;
                    measures.loc_bytes += commit
                        .locs
                        .iter()
                        .map(|(_, loc)| loc_len(commit.form, *loc))
                        .sum::<u64>();
                    measures.commits += 1;
                    CommitFold::from_record(&raw, commit).apply(&mut slot);
                }
                if record != want {
                    return Err(at(lsn, "selected metadata differs from the staged record"));
                }
                builder.apply(&record);
                if let Payload::Commit(commit) = &mut record.payload {
                    if let Some(parent) = &mut commit.parent {
                        parent.lsn = 0;
                    }
                    commit.prev_on_ref = commit.prev_on_ref.map(|_| 0);
                    for op in &mut commit.ops {
                        op.set_prev(0);
                    }
                    commit.form = Locator::None;
                    commit.locs.clear();
                }
                match record.payload {
                    Payload::ExtentHead(_) | Payload::Noop(_) => {}
                    _ => {
                        let mut canonical = Vec::new();
                        record
                            .encode_payload(&mut canonical)
                            .map_err(|why| at(lsn, why))?;
                        digest.update(&[raw.hdr.kind]);
                        digest.update(&(canonical.len() as u64).to_le_bytes());
                        digest.update(&canonical);
                    }
                }
                if in_k_rt(raw.hdr.kind) {
                    saw_runtime = true;
                    measures.rt_bytes += len;
                } else {
                    measures.rec_bytes += len - stored_bytes;
                }
                measures.records += 1;
            }
            measures.settles += u64::from(saw_runtime);
            measures.groups += 1;
            measures.ovl = builder.charge();
            measures.bytes = group.end() - logical.start;
            let end = group.end();
            physical.push(Physical {
                kind: group_kind,
                end,
                chain: trailer(group.bytes),
                measures,
            });
            Ok(())
        },
    )?;
    Ok(Verified {
        slot,
        physical,
        digest: digest.finalize(),
        physical_digest: physical_digest.finalize(),
        bodies,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Client {
    Cli,
    Hook,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Request {
    Read,
    Writes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    McpBoundary(Request),
    OwnAcknowledgedPhase3(Client),
    ReadOnly(Client),
    MaintenanceStep,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Limits {
    ops: u64,
    rec: u64,
    body: u64,
    overlay: u64,
    rt: u64,
}

impl Limits {
    fn charges(m: Measures) -> Self {
        Self {
            ops: m.ops,
            rec: m.rec_bytes,
            body: m.body_bytes,
            overlay: m.ovl,
            rt: m.rt_bytes,
        }
    }

    fn excess(self, cap: Self) -> Self {
        Self {
            ops: self.ops.saturating_sub(cap.ops),
            rec: self.rec.saturating_sub(cap.rec),
            body: self.body.saturating_sub(cap.body),
            overlay: self.overlay.saturating_sub(cap.overlay),
            rt: self.rt.saturating_sub(cap.rt),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Effective {
    params: Params,
    quiet_slot_flag: bool,
    m: u64,
    q: u64,
    cap: Limits,
}

impl Effective {
    fn from_event(params: Params, event: Event, flags: u16) -> Option<Self> {
        if matches!(event, Event::ReadOnly(_)) {
            return None;
        }
        let quiet_slot_flag = flags & head::flags::QUIET != 0;
        let m = if !quiet_slot_flag && matches!(event, Event::OwnAcknowledgedPhase3(_)) {
            params.p13
        } else {
            1
        };
        let q = if quiet_slot_flag { params.p11 } else { 1 };
        let multiplier = m * q;
        let cap = Limits {
            ops: multiplier * params.p06,
            rec: multiplier * params.p07,
            body: multiplier * params.p08,
            overlay: if quiet_slot_flag {
                params.p10
            } else {
                params.p09
            },
            rt: multiplier * params.p12,
        };
        Some(Self {
            params,
            quiet_slot_flag,
            m,
            q,
            cap,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    Continue,
    RuntimeFold,
    Checkpoint,
    YieldCheckpoint,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Observation {
    ordinal: usize,
    event: Event,
    index: usize,
    slot: HeadSlot,
    effective: Effective,
    measures: Measures,
    chain: u64,
    clauses: Vec<synth::Clause>,
    excess: Limits,
    action: Action,
}

impl Observation {
    fn qualifies_open_for(&self, next: &Self) -> bool {
        self.clauses.is_empty()
            && self.effective == next.effective
            && self.slot.epoch == next.slot.epoch
            && self.slot.epoch_lsn == next.slot.epoch_lsn
            && self.slot.config_gen == next.slot.config_gen
            && self.slot.init == next.slot.init
            && self.slot.segments == next.slot.segments
            && self.slot.checkpoint_lsn == next.slot.checkpoint_lsn
            && self.slot.committed_lsn < next.slot.committed_lsn
    }
}

#[derive(Default)]
struct Decisions {
    ordinal: usize,
    last_open: Option<Observation>,
    first_checkpoint: Option<CheckpointWindow>,
}

struct CheckpointWindow {
    open: Option<Observation>,
    triggered: Observation,
}

impl Decisions {
    fn observe(
        &mut self,
        fixture: &mut Fixture<'_>,
        params: Params,
        event: Event,
    ) -> Result<Option<Observation>, String> {
        self.ordinal += 1;
        if matches!(event, Event::ReadOnly(_)) {
            return Ok(None);
        }
        let selected = fixture.read_published()?;
        let effective =
            Effective::from_event(params, event, selected.slot.flags).expect("eligible event");
        let (measures, chain) = selected.checked.physical.last().map_or_else(
            || (Measures::default(), fixture.logical.chain_in),
            |p| (p.measures, p.chain),
        );
        let excess = Limits::charges(measures).excess(effective.cap);
        let clauses = [
            (excess.ops, synth::Clause::Ops),
            (excess.rec, synth::Clause::Rec),
            (excess.body, synth::Clause::Body),
            (excess.overlay, synth::Clause::Ovl),
        ]
        .into_iter()
        .filter_map(|(over, clause)| (over != 0).then_some(clause))
        .collect::<Vec<_>>();
        let action = if event == Event::MaintenanceStep {
            if clauses.is_empty() {
                Action::Continue
            } else {
                Action::YieldCheckpoint
            }
        } else if !clauses.is_empty() {
            Action::Checkpoint
        } else if excess.rt != 0 {
            Action::RuntimeFold
        } else {
            Action::Continue
        };
        let observation = Observation {
            ordinal: self.ordinal,
            event,
            index: selected.index,
            slot: selected.slot,
            effective,
            measures,
            chain,
            clauses,
            excess,
            action,
        };
        if event != Event::MaintenanceStep && self.first_checkpoint.is_none() {
            if action == Action::Checkpoint {
                let open = self
                    .last_open
                    .take()
                    .filter(|open| open.qualifies_open_for(&observation));
                self.first_checkpoint = Some(CheckpointWindow {
                    open,
                    triggered: observation.clone(),
                });
            } else {
                self.last_open = Some(observation.clone());
            }
        }
        Ok(Some(observation))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::m6::codec::Zstd;
    use crate::tail::synth::Clause;

    const LZ4: Arm = Arm::Compressed(PlacementCodec::Lz4);
    const ZSTD: Arm = Arm::Compressed(PlacementCodec::Zstd);

    fn target(params: Params) -> Target {
        Target {
            clause: Clause::Body,
            threshold: params.p08,
            mult: 1,
            n: 512,
            seed: 54,
            params,
            rt_bound: None,
        }
    }

    fn series(params: Params, texts: &[&str]) -> Tail {
        synth::generate_placement(&target(params), texts).unwrap()
    }

    fn full_fixture<'a>(
        tail: &'a Tail,
        image: &'a Image,
        quiet: bool,
    ) -> (Fixture<'a>, Vec<Physical>) {
        let mut fixture = Fixture::new(tail, image, quiet).unwrap();
        let end = tail.start + image.bytes.len() as u64;
        fixture.write_through(end).unwrap();
        let physical = fixture.verify(end).unwrap().physical;
        assert_eq!(fixture.writes, image.bytes.len() as u64);
        assert_eq!(fixture.log.reads, fixture.writes);
        assert_eq!(physical.last().unwrap().end, end);
        (fixture, physical)
    }

    fn commits(physical: &[Physical]) -> impl Iterator<Item = &Physical> {
        physical.iter().filter(|p| p.kind == kind::COMMIT)
    }

    fn roomy() -> Params {
        Params {
            p05: 8 * 1024,
            p06: 100_000,
            p07: 512 * 1024,
            p08: 8 * 1024,
            p09: 512 * 1024,
            p10: 1024 * 1024,
            p12: 1024,
            shape: crate::tail::Shape::A1,
            ..Params::TEST
        }
    }

    #[test]
    fn matched_stream_uses_real_candidate_bytes_and_fallback() {
        let params = Params {
            e: 1 << 20,
            p05: 1 << 17,
            ..roomy()
        };
        let source = format!("{}é\r\n!\r", "same body ".repeat(6553));
        let raw_text = Commit::normalize_placement_text(&source).unwrap();
        assert_eq!(raw_text.len(), 65_535);
        assert_eq!(&raw_text[raw_text.len() - 5..], "é\n!\n".as_bytes());
        let mut texts = vec![source.as_str(); 19];
        texts.insert(1, "x");
        let tail = series(params, &texts);
        let mut receipts = Vec::new();
        for arm in [Arm::Raw, LZ4, ZSTD] {
            let image = create_image(&tail, params.p05, arm).unwrap();
            let (mut fixture, physical) = full_fixture(&tail, &image, false);
            let final_group = commits(&physical).last().unwrap();
            fixture.publish(final_group.end).unwrap();
            let selected = fixture.read_published().unwrap();
            assert_eq!(selected.slot.committed_lsn, final_group.end);
            assert_eq!(selected.checked.physical.last(), Some(final_group));
            let checked = selected.checked;
            assert_eq!(checked.bodies.raw_bytes, 19 * 65_535 + 1);
            assert_eq!(checked.bodies.unique_bytes, 65_536);
            assert_eq!(checked.bodies.unique.len(), 2);
            let m = final_group.measures;
            assert_eq!(m.rec_bytes + m.rt_bytes + m.body_bytes, m.bytes);
            assert_eq!(m.commits, 20);
            assert!(m.loc_bytes > 0);
            assert!(m.settles > 0);
            let tags = match arm.codec() {
                None => BTreeMap::from([(0, 20)]),
                Some(codec) => BTreeMap::from([(0, 1), (codec.tag(), 19)]),
            };
            assert_eq!(checked.bodies.tags, tags);
            receipts.push((checked.digest, checked.physical_digest, m));
        }
        let [raw, lz4, zstd] = receipts.as_slice() else {
            unreachable!()
        };
        assert_eq!(raw.0, lz4.0);
        assert_eq!(raw.0, zstd.0);
        assert_ne!(raw.1, lz4.1);
        assert_ne!(lz4.1, zstd.1);
        assert!(raw.2.bytes > params.e && lz4.2.bytes < params.e && zstd.2.bytes < params.e);
        assert_eq!(raw.2.body_bytes, 19 * 65_535 + 1);
        assert!(lz4.2.body_bytes < raw.2.body_bytes && zstd.2.body_bytes < raw.2.body_bytes);
        assert_eq!((raw.2.ops, raw.2.ovl), (lz4.2.ops, lz4.2.ovl));
        assert_eq!((raw.2.ops, raw.2.ovl), (zstd.2.ops, zstd.2.ovl));

        let commit = tail
            .records
            .iter()
            .find_map(|r| match &r.payload {
                Payload::Commit(c) => Some(c),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            commit
                .placement_bodies(PlacementCodec::Lz4, |_| Err(
                    "injected encode failure".into()
                ))
                .unwrap_err(),
            "injected encode failure"
        );
        let equal = commit
            .placement_bodies(PlacementCodec::Lz4, |raw| Ok(vec![0; raw.len()]))
            .unwrap();
        let mut payload = Vec::new();
        commit.encode_placement(&equal, &mut payload).unwrap();
        let (_, entries) =
            Commit::decode_placement(&payload, commit.form, &mut Vec::new(), LZ4.codec()).unwrap();
        assert_eq!(
            (entries[0].codec, entries[0].data),
            (0, raw_text.as_slice())
        );
        assert_eq!(
            create_image(&tail, 4 * 1024, LZ4).err().unwrap(),
            "raw changeset above P05 in matched inline workload"
        );
    }

    fn single_commit_image(
        tail: &Tail,
        arm: Arm,
        encode: impl FnMut(&[u8]) -> Result<Vec<u8>, String>,
        patch: impl FnOnce(&mut Vec<u8>),
    ) -> Image {
        let mut image = create_image(tail, roomy().p05, Arm::Raw).unwrap();
        image.arm = arm;
        image.identity = arm.codec().map(Identity::synthetic);
        let record = image.records.last().unwrap();
        let Payload::Commit(commit) = &record.payload else {
            unreachable!()
        };
        let mut payload = Vec::new();
        if !record.symdefs.is_empty() {
            encode_symdefs(&record.symdefs, &mut payload).unwrap();
        }
        if let Some(codec) = arm.codec() {
            let stored = commit.placement_bodies(codec, encode).unwrap();
            commit.encode_placement(&stored, &mut payload).unwrap();
        } else {
            commit.encode(&mut payload).unwrap();
        }
        patch(&mut payload);
        image.bytes.truncate((record.lsn - tail.start) as usize);
        let chain = trailer(&image.bytes);
        let mut group =
            raw_group(kind::COMMIT, &payload, record.lsn, tail.expect.epoch, chain).unwrap();
        if !record.symdefs.is_empty() {
            let mut hdr = RecHdr::decode(group[..REC_HDR_LEN].try_into().unwrap());
            hdr.flags |= flag::SYMDEFS;
            group[..REC_HDR_LEN].copy_from_slice(&hdr.encode());
            hdr.xxh3 = record_checksum(&group, true);
            group[..REC_HDR_LEN].copy_from_slice(&hdr.encode());
            let end = group.len() - TRAILER_LEN;
            let trailer = rec::chain(&group[..end], chain);
            group[end..].copy_from_slice(&trailer.to_le_bytes());
        }
        image.bytes.extend(group);
        image
    }

    fn be_refused(tail: &Tail, image: &Image, reason: &str) {
        let mut fixture = Fixture::new(tail, image, false).unwrap();
        let end = tail.start + image.bytes.len() as u64;
        fixture.write_through(end).unwrap();
        let error = fixture
            .verify(end)
            .err()
            .expect("mutated image must fail")
            .to_string();
        assert!(error.contains(reason), "expected {reason:?}, got {error:?}");
        assert_eq!(fixture.selected().unwrap().1.committed_lsn, tail.start);
    }

    #[test]
    fn stored_body_policy_rejects_bad_codec_frame_length_hash_and_chain() {
        let text = "repeat\n".repeat(500);
        let tail = series(roomy(), &[&text]);
        for arm in [Arm::Raw, LZ4, ZSTD] {
            let image = create_image(&tail, roomy().p05, arm).unwrap();
            let (mut fixture, physical) = full_fixture(&tail, &image, false);
            let commit = commits(&physical).last().unwrap();
            fixture.publish(commit.end).unwrap();
            let checked = fixture.read_published().unwrap();
            assert_eq!(
                checked.checked.bodies.tags,
                BTreeMap::from([(arm.codec().map_or(0, PlacementCodec::tag), 1)])
            );
        }
        let hash = blake3_16(text.as_bytes());
        let entry_start = |payload: &[u8]| {
            payload
                .windows(hash.len())
                .rposition(|window| window == hash)
                .unwrap()
        };
        let mut zstd = Zstd::new(text.len());
        let zstd = zstd.encode(text.as_bytes()).unwrap().to_vec();
        let mut lz4 = Lz4::new(text.len());
        let lz4 = lz4.encode(text.as_bytes()).unwrap().to_vec();
        for (tag, reason) in [(2, "body codec 2"), (1, "body codec 1")] {
            let image = single_commit_image(
                &tail,
                ZSTD,
                |_| Ok(zstd.clone()),
                |payload| {
                    let tag_at = entry_start(payload) + hash.len();
                    payload[tag_at] = tag;
                },
            );
            be_refused(&tail, &image, reason);
        }
        for reason in [
            "nonzero zstd dictionary ID",
            "skippable zstd frame",
            "trailing bytes after one zstd frame",
            "unexpected zstd window",
            "zstd frame content size differs",
            "truncated zstd block",
        ] {
            let mut encoded = zstd.clone();
            assert_eq!(&encoded[..4], &[0x28, 0xb5, 0x2f, 0xfd]);
            assert_eq!(
                encoded[4] & 0xe3,
                0,
                "fixture uses an explicit window without content size"
            );
            match reason {
                "nonzero zstd dictionary ID" => {
                    encoded[4] |= 1;
                    encoded.insert(6, 1);
                }
                "skippable zstd frame" => {
                    encoded[..4].copy_from_slice(&0x184d_2a50u32.to_le_bytes())
                }
                "trailing bytes after one zstd frame" => encoded.extend_from_slice(&zstd),
                "unexpected zstd window" => encoded[5] ^= 8,
                "zstd frame content size differs" => {
                    encoded[4] |= 0x40;
                    encoded.splice(6..6, [0, 0]);
                }
                _ => {
                    encoded.pop();
                }
            }
            let image = single_commit_image(&tail, ZSTD, |_| Ok(encoded.clone()), |_| {});
            be_refused(&tail, &image, reason);
        }
        let mut no_dictionary = zstd.clone();
        no_dictionary[4] |= 0x41;
        let size = (text.len() as u16 - 256).to_le_bytes();
        no_dictionary.splice(6..6, [0, size[0], size[1]]);
        let accepted = single_commit_image(&tail, ZSTD, |_| Ok(no_dictionary.clone()), |_| {});
        let (_, accepted_physical) = full_fixture(&tail, &accepted, false);
        assert_eq!(
            accepted_physical.last().unwrap().measures.body_bytes,
            no_dictionary.len() as u64
        );
        let mut single = zstd.clone();
        single[4] = 0x60;
        single.splice(5..6, size);
        assert_eq!(
            PlacementCodec::Zstd.inspect(&single, text.len()).unwrap(),
            Wire::Zstd {
                window: text.len() as u64
            }
        );
        let different_mode = single_commit_image(&tail, ZSTD, |_| Ok(single.clone()), |_| {});
        be_refused(&tail, &different_mode, "unexpected zstd window");

        let bad_length = single_commit_image(
            &tail,
            LZ4,
            |_| Ok(lz4.clone()),
            |payload| {
                let raw_len_at = entry_start(payload) + hash.len() + 1;
                payload[raw_len_at] += 1;
            },
        );
        be_refused(&tail, &bad_length, "LZ4 decoded length differs");
        let bad_hash = single_commit_image(
            &tail,
            ZSTD,
            |_| Ok(zstd.clone()),
            |payload| {
                let at = entry_start(payload);
                payload[at] ^= 1;
            },
        );
        be_refused(&tail, &bad_hash, "inline body hash does not match");
        let outside_history = single_commit_image(&tail, LZ4, |_| Ok(vec![0, 1, 0, 0]), |_| {});
        be_refused(
            &tail,
            &outside_history,
            "LZ4 offset is outside this body's history",
        );

        let mut image = create_image(&tail, roomy().p05, LZ4).unwrap();
        *image.bytes.last_mut().unwrap() ^= 1;
        be_refused(&tail, &image, "chain trailer does not match");
        let image = create_image(&tail, roomy().p05, ZSTD).unwrap();
        let (mut fixture, physical) = full_fixture(&tail, &image, false);
        fixture.publish(physical.last().unwrap().end).unwrap();
        let (index, _) = fixture.selected().unwrap();
        let mut events = Vec::new();
        let mut slot = SlotWriter {
            file: &mut fixture.head,
            old_index: index,
            events: &mut events,
        };
        head::publish(&mut slot, |s| s.commit_seq += 1).unwrap();
        assert_eq!(
            fixture.read_published().err().unwrap(),
            "selected HEAD differs from its verified prefix fold"
        );
    }

    fn observe(
        fixture: &mut Fixture<'_>,
        decisions: &mut Decisions,
        params: Params,
        event: Event,
    ) -> Observation {
        decisions.observe(fixture, params, event).unwrap().unwrap()
    }

    fn observe_next(
        fixture: &mut Fixture<'_>,
        decisions: &mut Decisions,
        prefix: &Physical,
        params: Params,
        event: Event,
    ) -> Observation {
        fixture.publish(prefix.end).unwrap();
        let observed = observe(fixture, decisions, params, event);
        assert_eq!(
            (
                observed.slot.checkpoint_lsn,
                observed.slot.committed_lsn,
                observed.chain
            ),
            (fixture.logical.start, prefix.end, prefix.chain)
        );
        assert_eq!(observed.measures, prefix.measures);
        observed
    }

    #[test]
    fn cap_witness_records_actual_first_crossings_and_ties() {
        let params = roomy();
        let text = "r".repeat(4096);
        let tail = series(params, &[text.as_str(); 6]);
        let raw = create_image(&tail, params.p05, Arm::Raw).unwrap();
        let mcp = Event::McpBoundary(Request::Writes);
        let (mut fixture, physical) = full_fixture(&tail, &raw, false);
        let physical: Vec<_> = commits(&physical).copied().collect();
        let mut decisions = Decisions::default();
        let equal = observe_next(&mut fixture, &mut decisions, &physical[1], params, mcp);
        assert_eq!(equal.measures.body_bytes, params.p08);
        assert_eq!(equal.action, Action::Continue);
        let crossing = observe_next(&mut fixture, &mut decisions, &physical[2], params, mcp);
        assert_eq!(crossing.clauses, [Clause::Body]);
        assert_eq!(crossing.excess.body, 4096);
        let window = decisions.first_checkpoint.unwrap();
        assert_eq!(window.open, Some(equal.clone()));
        assert_eq!(window.triggered, crossing);

        let mut decisions = Decisions::default();
        let tied = Params {
            p07: equal.measures.rec_bytes,
            ..params
        };
        let crossing = observe(&mut fixture, &mut decisions, tied, mcp);
        assert_eq!(crossing.clauses, [Clause::Rec, Clause::Body]);
        assert!(decisions.first_checkpoint.unwrap().open.is_none());

        let candidate = create_image(&tail, params.p05, LZ4).unwrap();
        let (mut compressed, scanned) = full_fixture(&tail, &candidate, false);
        let stored: Vec<_> = commits(&scanned).copied().collect();
        let mut dense = Decisions::default();
        let same_operations = observe_next(&mut compressed, &mut dense, &stored[2], params, mcp);
        assert_eq!(same_operations.measures.commits, 3);
        assert_eq!(same_operations.action, Action::Continue);
        assert!(same_operations.measures.body_bytes < params.p08);
        let final_cap = Params {
            p08: stored[3].measures.body_bytes,
            p12: u64::MAX / 4,
            ..params
        };
        let mut dense = Decisions::default();
        let at_cap = observe_next(&mut compressed, &mut dense, &stored[3], final_cap, mcp);
        assert_eq!(at_cap.action, Action::Continue);
        let first = observe_next(&mut compressed, &mut dense, &stored[4], final_cap, mcp);
        assert_eq!(first.clauses, [Clause::Body]);
        assert_eq!(dense.first_checkpoint.unwrap().open, Some(at_cap));
        let (mut raw_at_same_cap, _) = full_fixture(&tail, &raw, false);
        let earlier = observe_next(
            &mut raw_at_same_cap,
            &mut Decisions::default(),
            &physical[0],
            final_cap,
            mcp,
        );
        assert_eq!(earlier.clauses, [Clause::Body]);
        assert!(earlier.measures.commits < first.measures.commits);

        let (mut no_prior, _) = full_fixture(&tail, &raw, false);
        let p = Params { p08: 1, ..params };
        let mut none = Decisions::default();
        let first = observe_next(&mut no_prior, &mut none, &physical[0], p, mcp);
        assert_eq!(first.excess.body, 4095);
        assert!(none.first_checkpoint.unwrap().open.is_none());

        for event in [
            Event::McpBoundary(Request::Read),
            Event::OwnAcknowledgedPhase3(Client::Cli),
            Event::OwnAcknowledgedPhase3(Client::Hook),
        ] {
            let (mut quiet, _) = full_fixture(&tail, &raw, true);
            let mut decision = Decisions::default();
            let equal = observe_next(&mut quiet, &mut decision, &physical[3], params, event);
            assert_eq!(equal.measures.body_bytes, 16 * 1024);
            assert_eq!(equal.effective.cap.body, 16 * 1024);
            assert_eq!(equal.action, Action::Continue);
            let first = observe_next(&mut quiet, &mut decision, &physical[4], params, event);
            assert_eq!(first.clauses, [Clause::Body]);
            assert_eq!((first.effective.m, first.effective.q), (1, 2));
            assert!(first.measures.body_bytes <= params.p13 * first.effective.cap.body);
            let window = decision.first_checkpoint.unwrap();
            assert_eq!(window.open, Some(equal));
            assert_eq!(window.triggered, first);

            let rt = physical[5].measures.rt_bytes;
            let rt_policy = Params {
                p08: 100_000,
                p12: rt / 3,
                ..params
            };
            let mut c2 = Decisions::default();
            let runtime = observe_next(&mut quiet, &mut c2, &physical[5], rt_policy, event);
            assert!(rt > 2 * rt_policy.p12 && rt <= 4 * rt_policy.p12);
            assert_eq!(runtime.action, Action::RuntimeFold);
            assert!(runtime.clauses.is_empty());
            let both = observe(
                &mut quiet,
                &mut c2,
                Params {
                    p08: params.p08,
                    ..rt_policy
                },
                event,
            );
            assert_eq!(both.action, Action::Checkpoint);
            assert_eq!(both.clauses, [Clause::Body]);
            assert!(both.excess.rt > 0);
            let mut long = Decisions::default();
            let yield_only = observe(&mut quiet, &mut long, params, Event::MaintenanceStep);
            assert_eq!(yield_only.action, Action::YieldCheckpoint);
            let no_runtime_fold = observe(&mut quiet, &mut long, rt_policy, Event::MaintenanceStep);
            assert_eq!(no_runtime_fold.action, Action::Continue);
            assert!(long.first_checkpoint.is_none() && long.last_open.is_none());
        }

        for client in [Client::Cli, Client::Hook] {
            let (mut ordinary, _) = full_fixture(&tail, &raw, false);
            let mut decision = Decisions::default();
            let event = Event::OwnAcknowledgedPhase3(client);
            let within = observe_next(&mut ordinary, &mut decision, &physical[2], params, event);
            assert!(
                (params.p08 + 1..=params.p13 * params.p08).contains(&within.measures.body_bytes)
            );
            assert_eq!((within.effective.m, within.effective.q), (2, 1));
            assert_eq!(within.action, Action::Continue);
        }

        let prior = &physical[1];
        let later = &physical[2];
        let overlay = Params {
            p08: 100_000,
            p09: prior.measures.ovl - 1,
            p10: prior.measures.ovl,
            ..params
        };
        let (mut quiet, _) = full_fixture(&tail, &raw, true);
        let mut decision = Decisions::default();
        let equal = observe_next(&mut quiet, &mut decision, prior, overlay, mcp);
        assert_eq!(equal.measures.ovl, overlay.p10);
        assert_eq!(equal.action, Action::Continue);
        let above = observe_next(&mut quiet, &mut decision, later, overlay, mcp);
        assert!(above.measures.ovl <= overlay.p11 * overlay.p10);
        assert_eq!(above.clauses, [Clause::Ovl]);
        assert_eq!(above.excess.overlay, later.measures.ovl - overlay.p10);
        assert_eq!(decision.first_checkpoint.unwrap().open, Some(equal));
    }

    #[test]
    fn cap_witness_ignores_unpublished_rotation_prefixes() {
        let params = roomy();
        let text = "r".repeat(4096);
        let tail = series(params, &[text.as_str(); 24]);
        let raw = create_image(&tail, params.p05, Arm::Raw).unwrap();
        let (_, physical) = full_fixture(&tail, &raw, false);
        let pad_index = physical.iter().position(|p| p.kind == kind::NOOP).unwrap();
        let pad = physical[pad_index];
        let head = physical[pad_index + 1];
        let prior = *commits(&physical[..pad_index]).last().unwrap();
        let next = *commits(&physical[pad_index + 2..]).next().unwrap();
        assert_eq!(head.kind, kind::EXTENT_HEAD);
        assert!(prior.end < pad.end && pad.end < head.end && head.end < next.end);
        let p = Params {
            p07: pad.measures.rec_bytes - 1,
            p08: pad.measures.body_bytes,
            ..params
        };
        assert!(prior.measures.rec_bytes <= p.p07);
        assert_eq!(pad.measures.body_bytes, prior.measures.body_bytes);
        assert_eq!(pad.measures.rec_bytes - p.p07, 1);
        let mut fixture = Fixture::new(&tail, &raw, false).unwrap();
        fixture.write_through(prior.end).unwrap();
        let mut decision = Decisions::default();
        let prior_open = observe_next(
            &mut fixture,
            &mut decision,
            &prior,
            p,
            Event::McpBoundary(Request::Read),
        );
        assert_eq!(prior_open.action, Action::Continue);
        fixture.write_through(pad.end).unwrap();
        let collected = fixture.verify(pad.end).unwrap();
        assert_eq!(collected.physical.last(), Some(&pad));
        assert!(fixture.publish(pad.end).is_err());
        fixture.write_through(head.end).unwrap();
        for client in [Client::Cli, Client::Hook] {
            assert!(
                decision
                    .observe(&mut fixture, p, Event::ReadOnly(client))
                    .unwrap()
                    .is_none()
            );
        }
        assert!(decision.first_checkpoint.is_none());
        assert_eq!(
            fixture.read_published().unwrap().slot.committed_lsn,
            prior.end
        );
        fixture.write_through(next.end).unwrap();
        let crossed = observe_next(
            &mut fixture,
            &mut decision,
            &next,
            p,
            Event::McpBoundary(Request::Writes),
        );
        assert_eq!(crossed.clauses, [Clause::Rec, Clause::Body]);
        assert_eq!(crossed.ordinal, 4);
        assert_ne!(crossed.index, prior_open.index);
        assert_eq!(crossed.slot.slot_seq, prior_open.slot.slot_seq + 1);
        assert_eq!(crossed.excess.body, next.measures.body_bytes - p.p08);
        let window = decision.first_checkpoint.unwrap();
        assert_eq!(window.open, Some(prior_open));
        assert_eq!(window.triggered, crossed);
    }

    #[test]
    fn lz4_window_qualification_binds_exact_encoder_mode() {
        let codec = PlacementCodec::Lz4;
        let identity = Identity::synthetic(codec);

        let boundary = [0x13, b'x', 1, 0, 0x50, b'a', b'b', b'c', b'd', b'e'];
        let mut unused_final_nibble = boundary;
        unused_final_nibble[4] |= 0x0f;
        for block in [&boundary, &unused_final_nibble] {
            assert_eq!(
                qualify(codec, Some(identity), Use::Synthetic, block, 13),
                Ok(Wire::Lz4 { max_offset: 1 })
            );
        }
        assert_eq!(codec.inspect(&[0], 0), Ok(Wire::Lz4 { max_offset: 0 }));
        assert_eq!(
            codec.inspect(&[0x4f, b'a', b'b', b'c', b'd'], 4),
            Ok(Wire::Lz4 { max_offset: 0 })
        );

        let short_literals = [0x18, b'x', 1, 0, 0];
        let late_match = [0x12, b'x', 1, 0, 0x50, b'a', b'b', b'c', b'd', b'e'];
        let malformed = [(short_literals.as_slice(), 13), (late_match.as_slice(), 12)];
        assert_eq!(
            malformed.map(|(block, raw_len)| qualify(
                codec,
                Some(identity),
                Use::Synthetic,
                block,
                raw_len
            )),
            [
                Err("LZ4 final sequence has fewer than five literals after a match".into()),
                Err("LZ4 last match starts fewer than twelve bytes before the end".into()),
            ],
            "independent qualification must reject both malformed endings"
        );

        let raw = b"dictionary-free independent body ".repeat(1900);
        let mut encoder = codec.encoder(raw.len());
        let encoded = encoder.encode(&raw).unwrap().to_vec();
        let mut decoded = vec![0; raw.len()];
        assert_eq!(encoder.decode(&encoded, &mut decoded).unwrap(), raw.len());
        assert_eq!(decoded, raw);
        assert!(
            matches!(qualify(codec, Some(identity), Use::Synthetic, &encoded, raw.len()).unwrap(), Wire::Lz4 { max_offset } if max_offset > 0)
        );
        for (supplied, use_for, reason) in [
            (None, Use::Synthetic, "missing encoder identity"),
            (
                Some(Identity {
                    package: "stale",
                    ..identity
                }),
                Use::Synthetic,
                "encoder package identity mismatch",
            ),
            (
                Some(Identity {
                    features: "stale",
                    ..identity
                }),
                Use::Synthetic,
                "encoder feature identity mismatch",
            ),
            (
                Some(Identity {
                    setting: "stale",
                    ..identity
                }),
                Use::Synthetic,
                "encoder setting identity mismatch",
            ),
            (
                Some(identity),
                Use::Production,
                "synthetic identity cannot qualify a production encoder",
            ),
        ] {
            assert_eq!(
                qualify(codec, supplied, use_for, &encoded, raw.len()).unwrap_err(),
                reason
            );
        }

        let tail = series(
            roomy(),
            &["independent body independent body independent body"],
        );
        let mut image = create_image(&tail, roomy().p05, LZ4).unwrap();
        image.identity = None;
        be_refused(&tail, &image, "missing encoder identity");
        image.identity = Some(Identity {
            setting: "stale",
            ..identity
        });
        be_refused(&tail, &image, "encoder setting identity mismatch");

        // A complete, independently specified near-limit block. Its four-byte
        // match points to the first literal, and twelve final literals finish it.
        const OFFSET: u16 = 65_519;
        let extension = usize::from(OFFSET) - 15;
        let mut near_limit = vec![0xf0];
        near_limit.extend(std::iter::repeat_n(255, extension / 255));
        near_limit.push((extension % 255) as u8);
        near_limit.extend(std::iter::repeat_n(b'a', usize::from(OFFSET)));
        near_limit.extend(OFFSET.to_le_bytes());
        near_limit.push(12 << 4);
        near_limit.extend_from_slice(b"twelve bytes");
        let wire = qualify(codec, Some(identity), Use::Synthetic, &near_limit, 65_535).unwrap();
        assert_eq!(wire, Wire::Lz4 { max_offset: OFFSET });
        assert_eq!(
            check_wire_bound(wire, OFFSET - 1).unwrap_err(),
            "LZ4 offset exceeds the qualified bound"
        );
        let mut decoded = vec![0; 65_535];
        let mut encoder = codec.encoder(decoded.len());
        assert_eq!(encoder.decode(&near_limit, &mut decoded).unwrap(), 65_535);
        assert!(decoded[..65_523].iter().all(|&b| b == b'a'));
        assert_eq!(&decoded[65_523..], b"twelve bytes");
    }
}
