//! Synthetic F04/F05/F16 publication fixtures and their paired native replay probes.

#[cfg(test)]
mod placement;

use super::*;
use crate::arm::{Arm, ArmError, Ticker};
use crate::condition::Condition;
use crate::host::CommandRunner;
use crate::m1::driver::{self, Args, EXIT_DONE, EXIT_FAILED, EXIT_USAGE};
use crate::m6::codec::{Codec, Lz4};
use crate::m6_body::System;
#[cfg(test)]
use crate::overlay::Probe;
use crate::overlay::{
    AllocRow, Base, Builder, Key, NodeEntry, Overlay, UidxRow, Value, kind_key, sets,
};
use crate::run::{Context, RunSpec, measure};
use crate::tail::commit::{
    Affected, Body, BodyVerification, Image, Op, Parent, StoredBody, TValue, blake3_16,
};
use crate::tail::head::{self, HeadSlot, SLOT_LEN, SlotFile};
use crate::tail::{HEAD_LEN, PrevLoc, ROTATION_RESERVE};
use crate::units::Unit;
use moirai_vfs::Meter;
use serde_json::{Value as Json, json};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::tail::Params;
use crate::tail::enc::{put_u16, put_u32, put_u64, put_uvar, uvar_len};
use crate::tail::rec::{self, InitParams, SymDef, encode_symdefs, epoch_seed, raw_group};

const EPOCH: u64 = 0x1122_3344_5566_7788;
const SHA1: u8 = 1;
const H0: u64 = 0x01a0_0000_0000_0000;
const REF_UPDATE: u8 = 2;
const REF_TABLE: u8 = 10;
const ACTOR: u8 = 1;
const REF: u8 = 4;
const UPDATE_LSN: u64 = 138;
const TABLE_LSN: u64 = 255;
const INIT_END: u64 = 387;
const CHUNK: usize = 97;

fn init_expect() -> Expect {
    let params = Params::TEST;
    Expect {
        geo: params.geometry(),
        epoch: EPOCH,
        epoch_lsn: 0,
        init: InitParams {
            log_extent_bytes: params.e,
            hist_frame_commits: params.hist_frame_commits,
            hist_frame_bytes: params.hist_frame_bytes,
            store_id: [0x47; 16],
        }
        .encode(),
        project_oid_algo: SHA1,
        locator: Locator::A1,
    }
}

fn empty_extent(expect: &Expect) -> ExtentHead {
    ExtentHead {
        epoch_lsn: 0,
        chain_in: epoch_seed(expect.epoch),
        init: expect.init,
        project_oid_algo: expect.project_oid_algo,
        hflags: 0,
        commit_seq: 0,
        next_id: 1,
        next_anchor: 1,
        fence: 0,
        next_file_no: 1,
        next_ref_id: 0,
        hlc_seq: 0,
        hlc_commit: 0,
    }
}

fn symbol(class: u8, text: &str) -> SymDef<'_> {
    SymDef {
        class,
        id: 1,
        text: text.into(),
    }
}

fn append_bootstrap_record(bytes: &mut Vec<u8>, kind: u8, payload: &[u8], group_end: bool) {
    let start = bytes.len();
    let len = rec::record_len(payload.len(), group_end) as usize;
    let header = RecHdr {
        len: len.try_into().unwrap(),
        kind,
        flags: flag::SYMDEFS | if group_end { flag::GROUP_END } else { 0 },
        reserved: 0,
        lsn: start as u64,
        epoch: EPOCH,
        xxh3: 0,
    };
    bytes.extend_from_slice(&header.encode());
    bytes.extend_from_slice(payload);
    bytes.resize(start + len, 0);
    let sum = record_checksum(&bytes[start..], group_end);
    bytes[start + 24..start + 32].copy_from_slice(&sum.to_le_bytes());
}

fn bootstrap(ref_seq_next: u32) -> Vec<u8> {
    let expect = init_expect();
    let mut payload = Vec::new();
    let head = empty_extent(&expect);
    head.encode(&mut payload);
    let mut bytes = raw_group(kind::EXTENT_HEAD, &payload, 0, EPOCH, head.chain_in).unwrap();
    let group_start = bytes.len();
    let seed = trailer(&bytes);

    // F05 §9.2: create, ref 0, actor 1, HLC, two empty tips and no absorbed entries.
    payload.clear();
    encode_symdefs(&[symbol(ACTOR, "owner")], &mut payload).unwrap();
    payload.extend_from_slice(&[1, 0, 1]);
    put_u64(&mut payload, H0);
    payload.extend_from_slice(&[0; 65]);
    append_bootstrap_record(&mut bytes, REF_UPDATE, &payload, false);

    // F05 §9.10: one upsert of work ref 0/name 1, no flags, tip, fork or base pin.
    payload.clear();
    encode_symdefs(&[symbol(REF, "main")], &mut payload).unwrap();
    payload.extend_from_slice(&[1, 1, 0, 1, 1, 0]);
    payload.extend_from_slice(&[0; 32 + 2 + 32 + 4]);
    put_uvar(&mut payload, u64::from(ref_seq_next));
    // No promotion, generation, absorptions, fork pointers or trunk marks.
    payload.extend_from_slice(&[0; 7]);
    append_bootstrap_record(&mut bytes, REF_TABLE, &payload, true);
    let trailer_at = bytes.len() - TRAILER_LEN;
    let checksum = chain(&bytes[group_start..trailer_at], seed);
    bytes[trailer_at..].copy_from_slice(&checksum.to_le_bytes());
    bytes
}

fn trailer(group: &[u8]) -> u64 {
    u64::from_le_bytes(group[group.len() - TRAILER_LEN..].try_into().unwrap())
}

fn fixture_kind(hdr: &RecHdr) -> Result<(), String> {
    match (hdr.kind, hdr.lsn, hdr.flags) {
        (REF_UPDATE, UPDATE_LSN, flag::SYMDEFS) => Ok(()),
        (REF_TABLE, TABLE_LSN, flags) if flags == flag::SYMDEFS | flag::GROUP_END => Ok(()),
        (REF_UPDATE | REF_TABLE, _, _) => {
            Err("bootstrap record outside its exact position or flags".into())
        }
        _ => check_kind(hdr),
    }
}

#[derive(Debug, Eq, PartialEq)]
struct EmptyMain {
    ref_id: u32,
    ref_sym: u32,
    tip: [u8; 32],
    tip_lsn: u64,
    generation: u32,
    ref_seq_next: u32,
    hlc: u64,
    refs_lsn: u64,
}

fn read_extent_head(group: &GroupView<'_>) -> Result<ExtentHead, ScanError> {
    let mut records = group.records();
    let raw = records.next().unwrap();
    if (group.start, group.end(), raw.hdr.kind) != (0, 138, kind::EXTENT_HEAD)
        || records.next().is_some()
    {
        return Err(at(group.start, "expected the epoch ExtentHead group"));
    }
    ExtentHead::decode(raw.payload).map_err(|err| at(raw.hdr.lsn, err.to_string()))
}

fn check_fields(r: &mut Reader<'_>, fields: &[(&str, u64)]) -> Result<(), DecodeError> {
    for &(name, expected) in fields {
        if r.uvar64()? != expected {
            return Err(r.err(format!("expected {name} = {expected}")));
        }
    }
    Ok(())
}

fn read_update(raw: &RawRecord<'_>) -> Result<u64, DecodeError> {
    let mut r = Reader::new(raw.payload);
    if decode_symdefs(&mut r)? != [symbol(ACTOR, "owner")] {
        return Err(r.err("expected the owner actor definition"));
    }
    if r.u8()? != 1 {
        return Err(r.err("expected create reason 1"));
    }
    check_fields(&mut r, &[("ref_id", 0), ("actor", 1)])?;
    let hlc = r.u64()?;
    if hlc != H0 || r.array::<64>()? != [0; 64] {
        return Err(r.err("expected the initial HLC and two empty tips"));
    }
    check_fields(&mut r, &[("n_absorbed", 0)])?;
    r.end()?;
    Ok(hlc)
}

fn read_table(raw: &RawRecord<'_>, hlc: u64) -> Result<EmptyMain, DecodeError> {
    let mut r = Reader::new(raw.payload);
    if decode_symdefs(&mut r)? != [symbol(REF, "main")] {
        return Err(r.err("expected the main ref definition"));
    }
    check_fields(&mut r, &[("n", 1)])?;
    if r.u8()? != 1 {
        return Err(r.err("expected the main ref upsert"));
    }
    let ref_id = r.uvar32()?;
    let ref_sym = r.uvar32()?;
    let work_kind = r.u8()?;
    let eflags = r.u8()?;
    let tip = r.array::<32>()?;
    let tip_lsn = r.uvar64()?;
    let base_pin = r.uvar64()?;
    let fork = r.array::<32>()?;
    if (
        ref_id, ref_sym, work_kind, eflags, tip, tip_lsn, base_pin, fork,
    ) != (0, 1, 1, 0, [0; 32], 0, 0, [0; 32])
    {
        return Err(r.err("expected the empty main work ref"));
    }
    check_fields(
        &mut r,
        &[
            ("fork_seq", 0),
            ("ops_since_fork", 0),
            ("overlay_ops", 0),
            ("overlay_bytes", 0),
        ],
    )?;
    let ref_seq_next = r.uvar32()?;
    if ref_seq_next != 1 {
        return Err(r.err("expected ref_seq_next = 1"));
    }
    check_fields(&mut r, &[("promoted_seg", 0)])?;
    let generation = r.uvar32()?;
    if generation != 0 {
        return Err(r.err("expected gen = 0"));
    }
    check_fields(
        &mut r,
        &[
            ("n_absorbed", 0),
            ("fork_lsn", 0),
            ("fork_ref_id", 0),
            ("trunk_mark_ops", 0),
            ("trunk_mark_bytes", 0),
        ],
    )?;
    r.end()?;
    Ok(EmptyMain {
        ref_id,
        ref_sym,
        tip,
        tip_lsn,
        generation,
        ref_seq_next,
        hlc,
        refs_lsn: raw.hdr.lsn,
    })
}

fn read_empty_main(group: &GroupView<'_>) -> Result<EmptyMain, ScanError> {
    let mut records = group.records();
    match (records.next(), records.next(), records.next()) {
        (Some(update), Some(table), None)
            if (
                update.hdr.kind,
                update.hdr.lsn,
                table.hdr.kind,
                table.hdr.lsn,
                group.end(),
            ) == (REF_UPDATE, 138, REF_TABLE, 255, 387) =>
        {
            let hlc = read_update(&update).map_err(|err| at(update.hdr.lsn, err.to_string()))?;
            read_table(&table, hlc).map_err(|err| at(table.hdr.lsn, err.to_string()))
        }
        _ => Err(at(
            group.start,
            "expected exactly RefUpdate then RefTable in the main group",
        )),
    }
}

#[cfg(test)]
fn scan_bootstrap(bytes: &[u8]) -> Result<(ExtentHead, EmptyMain, u64), ScanError> {
    let mut log = MemLog::new(0, bytes);
    let expect = init_expect();
    let mut head = None;
    let mut main = None;
    let chain_out = scan_using(
        &mut log,
        &expect,
        0..bytes.len() as u64,
        epoch_seed(EPOCH),
        CHUNK,
        fixture_kind,
        &mut |group| {
            match group.start {
                0 => head = Some(read_extent_head(group)?),
                UPDATE_LSN => main = Some(read_empty_main(group)?),
                _ => return Err(at(group.start, "group beyond the empty-main prefix")),
            }
            Ok(())
        },
    )?;
    let head = head.ok_or_else(|| at(0, "missing ExtentHead"))?;
    let main = main.ok_or_else(|| at(UPDATE_LSN, "missing empty main group"))?;
    Ok((head, main, chain_out))
}

#[test]
fn empty_main_prefix_is_fixture_only() {
    let bytes = bootstrap(1);
    let expect = init_expect();
    let (head, main, chain_out) = scan_bootstrap(&bytes).unwrap();
    assert_eq!(bytes.len() as u64, INIT_END);
    assert_eq!(head, empty_extent(&expect));
    assert_eq!(
        main,
        EmptyMain {
            ref_id: 0,
            ref_sym: 1,
            tip: [0; 32],
            tip_lsn: 0,
            generation: 0,
            ref_seq_next: 1,
            hlc: H0,
            refs_lsn: TABLE_LSN,
        }
    );
    assert_eq!(chain_out, trailer(&bytes));
    let err = scan(
        &mut MemLog::new(0, &bytes),
        &expect,
        0,
        INIT_END,
        epoch_seed(EPOCH),
        CHUNK,
        &mut |_| Ok(()),
    )
    .unwrap_err();
    assert_eq!(
        err,
        at(UPDATE_LSN, "record kind 2: outside the probe's subset")
    );
}

#[test]
fn empty_main_prefix_requires_exact_membership() {
    let bytes = bootstrap(1);
    assert!(scan_bootstrap(&bytes).is_ok());

    let prefix = &bytes[..UPDATE_LSN as usize];
    let unexpected = raw_group(kind::NOOP, &[], UPDATE_LSN, EPOCH, trailer(prefix)).unwrap();
    let err = scan_bootstrap(&[prefix, &unexpected].concat()).unwrap_err();
    assert_eq!(
        err,
        at(
            UPDATE_LSN,
            "expected exactly RefUpdate then RefTable in the main group"
        )
    );

    let err = scan_bootstrap(&bootstrap(2)).unwrap_err();
    assert_eq!(err, at(TABLE_LSN, "expected ref_seq_next = 1 (at byte 85)"));
}

const TITLE: &str = "Fixture owner";
const UID: [u8; 16] = [0x51; 16];
const OWNER: u32 = 1;
const NAME: u8 = 10;
const TASK: u8 = 1;
const PARENT_END: u64 = 590;
const RAW_CHILD_END: u64 = 1622;
const H1: u64 = H0 + 1;
const H2: u64 = H1 + 1;
const BODY_LEN: usize = 800;

fn normalized_body() -> String {
    "published commit fixture\n".repeat(32)
}

// F01/F07 canonical lp uses a fixed u32, independently of the F06 wire format.
fn lp(bytes: &mut Vec<u8>, value: &[u8]) {
    put_u32(bytes, value.len().try_into().unwrap());
    bytes.extend_from_slice(value);
}

fn changeset_digest(owner_uid: [u8; 16], body: Option<[u8; 16]>) -> [u8; 32] {
    let mut bytes = Vec::new();
    lp(&mut bytes, b"klotho-changeset-v1");
    bytes.push(1); // node entry
    bytes.extend(owner_uid);
    let count = if let Some(hash) = body {
        bytes.extend([8, 0, 1]); // body, plain, present
        bytes.extend(hash);
        1
    } else {
        bytes.extend([1, 0, 1]); // existence, plain, live
        lp(&mut bytes, b"task");
        bytes.push(0); // no conflict snapshot
        bytes.push(1); // second node entry
        bytes.extend(owner_uid);
        bytes.push(4); // field
        lp(&mut bytes, b"title");
        bytes.extend([0, 7]); // plain, text
        lp(&mut bytes, TITLE.as_bytes());
        2
    };
    put_u64(&mut bytes, count);
    *blake3::hash(&bytes).as_bytes()
}

fn commit_id(parent: Option<[u8; 32]>, hlc: u64, digest: [u8; 32]) -> [u8; 32] {
    let mut bytes = Vec::new();
    lp(&mut bytes, b"klotho-commit-v1");
    lp(&mut bytes, b"ordinary");
    put_u32(&mut bytes, u32::from(parent.is_some()));
    if let Some(parent) = parent {
        bytes.extend(parent);
    }
    put_u64(&mut bytes, hlc);
    lp(&mut bytes, b"owner");
    bytes.extend([0; 8 + 20 + 4]); // role/session, five Git fields, message
    put_u32(&mut bytes, 1); // schema version
    bytes.extend([0; 12]); // origin and two foreign Git fields
    bytes.extend(digest);
    *blake3::hash(&bytes).as_bytes()
}

fn statement_hash(body: Option<(&str, [u8; 16])>) -> [u8; 16] {
    let mut bytes = Vec::new();
    lp(&mut bytes, b"klotho-lq-ast-v1");
    put_u16(&mut bytes, 1);
    bytes.extend([0x70, 0, 0, 0]); // TX without guards or message
    put_u32(&mut bytes, 1); // one statement
    if let Some((text, uid)) = body {
        // TX { SET #1.body = ... }: SMUTS, MSET, NODE(bound uid), TEXT.
        bytes.push(0x72);
        put_u32(&mut bytes, 1);
        bytes.push(0x80);
        put_u32(&mut bytes, 1);
        bytes.push(0x57);
        bytes.extend(uid);
        lp(&mut bytes, b"body");
        bytes.push(0x54);
        lp(&mut bytes, text.as_bytes());
    } else {
        // TX { CREATE (n:task {title: ...}) }: SCREATE variable 0, one TEXT property.
        bytes.push(0x73);
        put_u32(&mut bytes, 0);
        lp(&mut bytes, b"task");
        put_u32(&mut bytes, 1);
        lp(&mut bytes, b"title");
        bytes.push(0x54);
        lp(&mut bytes, TITLE.as_bytes());
        bytes.extend([0; 4 + 1 + 1]); // no edges, UNDER or UNLESS
    }
    blake3_16(&bytes)
}

fn create_owner() -> Op<'static> {
    Op::Create {
        id: OWNER,
        prev: 0,
        uid: UID,
        kind: TASK,
        c_actor: 1,
        c_role: 0,
        image: Image {
            status: None,
            body: None,
            fields: vec![(1, TValue::text(TITLE))],
        },
    }
}

fn root_commit() -> Commit<'static> {
    let digest = changeset_digest(UID, None);
    Commit {
        commit_id: commit_id(None, H1, digest),
        parent: None,
        gen_no: 1,
        seq: 1,
        ref_sym: 1,
        ref_id: 0,
        ref_old: None,
        prev_on_ref: None,
        ref_seq: 1,
        hlc: H1,
        actor: 1,
        role: 0,
        session: 0,
        schema_version: 1,
        git: None,
        idem: None,
        stmt_origin: 2,
        actor_src: 4, // declared
        stmt_sym: 0,
        stmt_hash: Some(statement_hash(None)),
        msg: None,
        affected: Some(Affected {
            complete: true,
            ids: vec![OWNER],
        }),
        changeset_digest: digest,
        ops: vec![create_owner()],
        form: Locator::A1,
        locs: Vec::new(),
        bodies: Vec::new(),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Captured {
    hdr: RecHdr,
    payload: Vec<u8>,
}

impl Captured {
    fn raw(&self) -> RawRecord<'_> {
        RawRecord {
            hdr: self.hdr,
            payload: &self.payload,
            locator: Locator::A1,
        }
    }
}

fn one_commit_record<'g>(group: &GroupView<'g>) -> Result<RawRecord<'g>, ScanError> {
    let mut records = group.records();
    let raw = records.next().unwrap();
    if raw.hdr.kind != kind::COMMIT
        || raw.hdr.lsn != group.start
        || !raw.hdr.group_end()
        || raw.hdr.lsn + u64::from(raw.hdr.len) != group.end()
        || records.next().is_some()
    {
        return Err(at(group.start, "expected one Commit in the group"));
    }
    Ok(raw)
}

fn one_commit(group: &GroupView<'_>) -> Result<Captured, ScanError> {
    let raw = one_commit_record(group)?;
    Ok(Captured {
        hdr: raw.hdr,
        payload: raw.payload.to_vec(),
    })
}

fn staged_record(group: &[u8]) -> RawRecord<'_> {
    let hdr = RecHdr::decode(group[..REC_HDR_LEN].try_into().unwrap());
    assert_eq!(hdr.len as usize, group.len());
    RawRecord {
        hdr,
        payload: &group[REC_HDR_LEN..group.len() - TRAILER_LEN],
        locator: Locator::A1,
    }
}

struct Stored<'a> {
    record: Record<'a>,
    entries: Vec<StoredBody<'a>>,
    cs_bytes: usize,
}

fn stored_commit<'a>(raw: &RawRecord<'a>) -> Result<Stored<'a>, ScanError> {
    let mut entries = Vec::new();
    let mut spans = Vec::new();
    let (record, header) = decode_record_using(raw, |rest, form| {
        let (commit, bodies) = Commit::decode_stored(rest, form, &mut spans)?;
        entries = bodies;
        Ok(commit)
    })?;
    let [(OWNER, frame_at, frame_len)] = spans.as_slice() else {
        return Err(at(raw.hdr.lsn, "expected one owner operation frame"));
    };
    // Spans are relative to the Commit payload. Move the first frame back to
    // RawRecord.payload, then back one byte to the independently checked n_ops.
    let cs_at = header - REC_HDR_LEN + *frame_at as usize - 1;
    let changeset = &raw.payload[cs_at..];
    assert_eq!(changeset[0], 1);
    assert!(changeset.len() > 1 + *frame_len as usize);
    assert!(changeset.len() <= 4096);
    Ok(Stored {
        record,
        entries,
        cs_bytes: changeset.len(),
    })
}

#[derive(Debug, Eq, PartialEq)]
struct MainTip {
    id: [u8; 32],
    lsn: u64,
    generation: u32,
    next_ref_seq: u32,
    owner_frame: PrevLoc,
    owner_uid: [u8; 16],
    hlc: u64,
}

fn check_local_metadata(commit: &Commit<'_>, stmt_hash: [u8; 16]) {
    assert_eq!(
        (
            commit.actor,
            commit.role,
            commit.session,
            commit.schema_version
        ),
        (1, 0, 0, 1)
    );
    assert!(
        commit.git.is_none() && commit.idem.is_none() && commit.msg.is_none(),
        "expected the synthetic local no-dedupe transaction metadata"
    );
    assert_eq!(
        (
            commit.stmt_origin,
            commit.actor_src,
            commit.stmt_sym,
            commit.stmt_hash
        ),
        (2, 4, 0, Some(stmt_hash))
    );
    assert_eq!(commit.form, Locator::A1);
    // F06 ordinary local decoding already required append_delta=0.
}

fn verify_root(raw: &RawRecord<'_>, main: &EmptyMain) -> Result<MainTip, ScanError> {
    let stored = stored_commit(raw)?;
    assert_eq!(stored.cs_bytes, 43);
    assert!(stored.entries.is_empty());
    let (record, spans) = decode_record_spans(raw)?;
    assert_eq!(stored.record, record);
    assert_eq!(record.symdefs, [symbol(NAME, "title")]);
    let Payload::Commit(commit) = record.payload else {
        unreachable!()
    };
    check_local_metadata(&commit, statement_hash(None));
    assert_eq!((commit.seq, commit.gen_no, commit.hlc), (1, 1, H1));
    assert_eq!(
        (commit.parent, commit.ref_old, commit.prev_on_ref),
        (None, None, None)
    );
    assert_eq!(
        commit.affected,
        Some(Affected {
            complete: true,
            ids: vec![OWNER]
        })
    );
    assert!(commit.locs.is_empty());
    assert!(commit.bodies.is_empty());
    let [
        Op::Create {
            id: OWNER,
            prev: 0,
            uid,
            kind: TASK,
            c_actor: 1,
            c_role: 0,
            image,
        },
    ] = commit.ops.as_slice()
    else {
        return Err(at(
            record.lsn,
            "expected the sole Create of the synthetic owner",
        ));
    };
    assert_eq!(*uid, UID);
    assert_eq!((image.status, image.body), (None, None));
    assert_eq!(image.fields, [(1, TValue::text(TITLE))]);
    assert_eq!(commit.changeset_digest, changeset_digest(*uid, None));
    assert_eq!(
        commit.commit_id,
        commit_id(None, commit.hlc, commit.changeset_digest)
    );
    assert_eq!(
        (record.lsn, record.lsn + u64::from(raw.hdr.len)),
        (387, 590)
    );
    assert_eq!(
        (commit.ref_id, commit.ref_sym, commit.ref_seq),
        (main.ref_id, main.ref_sym, main.ref_seq_next)
    );
    assert_eq!((main.tip, main.tip_lsn, main.generation), ([0; 32], 0, 0));
    assert!(commit.hlc > main.hlc);
    let [(OWNER, frame_at, frame_len)] = spans.as_slice() else {
        return Err(at(
            record.lsn,
            "expected the earlier owner's complete frame run",
        ));
    };
    assert_eq!((*frame_at, *frame_len), (153, 41));
    Ok(MainTip {
        id: commit.commit_id,
        lsn: record.lsn,
        generation: commit.gen_no,
        next_ref_seq: commit.ref_seq + 1,
        owner_frame: PrevLoc {
            at: *frame_at,
            len: *frame_len,
        },
        owner_uid: *uid,
        hlc: commit.hlc,
    })
}

fn id16(id: &[u8; 32]) -> [u8; 16] {
    id[..16].try_into().unwrap()
}

fn body_commit<'a>(base: &Readback, tip: &MainTip, text: &'a str) -> Commit<'a> {
    let parent_id = id16(&tip.id);
    let hash = blake3_16(text.as_bytes());
    let digest = changeset_digest(tip.owner_uid, Some(hash));
    Commit {
        commit_id: commit_id(Some(tip.id), H2, digest),
        parent: Some(Parent {
            id16: parent_id,
            lsn: tip.lsn,
        }),
        gen_no: tip.generation + 1,
        seq: 2,
        ref_sym: base.main.ref_sym,
        ref_id: base.main.ref_id,
        ref_old: Some(parent_id),
        prev_on_ref: Some(tip.lsn),
        ref_seq: tip.next_ref_seq,
        hlc: H2,
        stmt_hash: Some(statement_hash(Some((text, tip.owner_uid)))),
        affected: None,
        changeset_digest: digest,
        ops: vec![Op::SetBody {
            id: OWNER,
            prev: base.selected.state.committed_lsn - tip.lsn,
            old: None,
            new: Some(hash),
        }],
        locs: vec![(OWNER, tip.owner_frame)],
        bodies: vec![Body {
            hash,
            data: text.as_bytes().into(),
        }],
        ..root_commit()
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Selected {
    index: usize,
    state: HeadSlot,
    bytes: [u8; HEAD_LEN],
}

impl Selected {
    fn from_read(file: &mut File) -> Self {
        let mut bytes = [0; HEAD_LEN];
        let count = read_at(file, 0, &mut bytes).unwrap();
        assert_eq!(count, HEAD_LEN);
        let (index, state) = head::select(&bytes).unwrap();
        Self {
            index,
            state,
            bytes,
        }
    }

    fn slot_bytes(&self, index: usize) -> &[u8] {
        &self.bytes[index * SLOT_LEN..(index + 1) * SLOT_LEN]
    }

    fn expect(&self) -> Expect {
        let state = &self.state;
        let geo = Geometry::new(u64::from_le_bytes(state.init[..8].try_into().unwrap())).unwrap();
        let fixture = Expect {
            geo,
            epoch: state.epoch,
            epoch_lsn: state.epoch_lsn,
            init: state.init,
            project_oid_algo: state.project_oid_algo,
            locator: Locator::A1,
        };
        assert_eq!(fixture, init_expect());
        assert_eq!((state.active_log, state.checkpoint_lsn), (1, 0));
        assert!(state.segments.is_empty());
        assert_eq!(state.durable_lsn, state.committed_lsn);
        fixture
    }
}

fn read_at(file: &mut File, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    file.seek(SeekFrom::Start(offset))?;
    file.read(buf)
}

fn read_exact_at(file: &mut File, offset: u64, buf: &mut [u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(buf)
}

fn write_all_at(file: &mut File, offset: u64, data: &[u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(data)
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CleanupEvent {
    ReaderClosed,
    ScratchDeletionStarted,
}

#[cfg(test)]
type CleanupTrace = std::rc::Rc<std::cell::RefCell<Vec<CleanupEvent>>>;

#[cfg(test)]
struct ReaderCloseMarker(CleanupTrace);

#[cfg(test)]
impl Drop for ReaderCloseMarker {
    fn drop(&mut self) {
        self.0.borrow_mut().push(CleanupEvent::ReaderClosed);
    }
}

struct ScratchDir {
    path: PathBuf,
    files: Vec<String>,
    #[cfg(test)]
    deletion_trace: Option<CleanupTrace>,
}

impl ScratchDir {
    fn acquire(root: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = root.join(format!(
                "moirai-published-commit-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    return Ok(Self {
                        path,
                        files: Vec::new(),
                        #[cfg(test)]
                        deletion_trace: None,
                    });
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            }
        }
    }

    fn create_file(&mut self, name: &str) -> io::Result<File> {
        let file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(self.path.join(name))?;
        self.files.push(name.to_owned());
        Ok(file)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        #[cfg(test)]
        if let Some(trace) = &self.deletion_trace {
            trace
                .borrow_mut()
                .push(CleanupEvent::ScratchDeletionStarted);
        }
        for name in &self.files {
            let _ = fs::remove_file(self.path.join(name));
        }
        let _ = fs::remove_dir(&self.path);
    }
}

struct FixtureFiles {
    log: File,
    head: File,
    // These writers drop before their directory.
    root: ScratchDir,
}

#[derive(Debug, Eq, PartialEq)]
enum IoEvent {
    DataSync,
    SlotWrite { offset: u64, len: usize },
}

struct SlotWriter<'a> {
    file: &'a mut File,
    old_index: usize,
    events: &'a mut Vec<IoEvent>,
}

impl SlotFile for SlotWriter<'_> {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, String> {
        assert_eq!((offset, buf.len()), (0, HEAD_LEN));
        read_at(self.file, offset, buf).map_err(|err| err.to_string())
    }

    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<(), String> {
        assert_eq!(
            (offset, bytes.len()),
            (((1 - self.old_index) * SLOT_LEN) as u64, SLOT_LEN)
        );
        assert!(matches!(head::classify(bytes), head::Class::Valid(_)));
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(|err| err.to_string())?;
        let len = self.file.write(bytes).map_err(|err| err.to_string())?;
        if len != SLOT_LEN {
            return Err(format!("HEAD single-slot write returned {len} bytes"));
        }
        self.events.push(IoEvent::SlotWrite { offset, len });
        Ok(())
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReplayEvent {
    Prepared,
    TickStart(u64),
    Read {
        lsn: u64,
        len: usize,
    },
    Applied(u64),
    InlineBodyChildFramed {
        lsn: u64,
        end: u64,
    },
    InlineBodyVerified {
        lsn: u64,
        codec: u8,
        len: usize,
        hash: [u8; 16],
    },
    Finished,
    TerminalVerified(u64),
    TickEnd(u64),
    Observed,
    Dropped,
}

#[cfg(test)]
type ReplayTrace = std::rc::Rc<std::cell::RefCell<Vec<ReplayEvent>>>;

#[cfg(test)]
fn assert_native_replay_trace(traces: [&[ReplayEvent]; 2]) {
    for (events, (end, trailer)) in traces.iter().zip([
        (RAW_CHILD_END, 0x90d7_c4d9_8122_0bad),
        (LZ4_CHILD_END, 0xa3ea_cb77_10b0_84cb),
    ]) {
        let mut read_end = INIT_END;
        let mut applies = Vec::new();
        let mut terminals = Vec::new();
        let mut finishes = 0;
        for event in *events {
            match *event {
                ReplayEvent::Read { lsn, len } => {
                    assert_eq!(lsn, read_end);
                    assert!((1..=CHUNK).contains(&len));
                    read_end += len as u64;
                }
                ReplayEvent::Applied(lsn) => applies.push(lsn),
                ReplayEvent::Finished => finishes += 1,
                ReplayEvent::TerminalVerified(chain) => terminals.push(chain),
                _ => {}
            }
        }
        assert_eq!(read_end, end);
        assert_eq!(applies, [INIT_END, PARENT_END]);
        assert_eq!(finishes, 1);
        assert_eq!(terminals, [trailer]);
    }

    fn timed(events: &[ReplayEvent]) -> bool {
        matches!(
            events,
            [
                ReplayEvent::Prepared,
                ReplayEvent::TickStart(start),
                work @ ..,
                ReplayEvent::TickEnd(end),
                ReplayEvent::Observed,
                ReplayEvent::Dropped,
            ] if start <= end && work.iter().all(|event| matches!(
                event,
                ReplayEvent::Read { .. } | ReplayEvent::Applied(_) |
                ReplayEvent::Finished | ReplayEvent::TerminalVerified(_)
            ))
        )
    }

    let tick_counts = traces.map(|events| {
        (
            events
                .iter()
                .filter(|e| matches!(e, ReplayEvent::TickStart(_)))
                .count(),
            events
                .iter()
                .filter(|e| matches!(e, ReplayEvent::TickEnd(_)))
                .count(),
        )
    });
    assert!(
        traces.into_iter().all(timed),
        "TAIL-META-NATIVE-TIMED-SPAN: (start, end) tick counts {tick_counts:?}; raw={:?}; lz4={:?}",
        traces[0],
        traces[1],
    );
}

struct ExtentReader {
    file: File,
    // Struct fields drop in declaration order. Observe the actual File's close.
    #[cfg(test)]
    close_marker: Option<ReaderCloseMarker>,
    bounds: Range<u64>,
    read_end: Option<u64>,
    // Admission keeps a receipt. Samples need only the complete-consumption check.
    reads: Option<Vec<(u64, usize)>>,
    #[cfg(test)]
    trace: Option<ReplayTrace>,
}

impl ExtentReader {
    fn check_complete(&self) -> Result<(), ScanError> {
        if self.read_end != Some(self.bounds.end) {
            return Err(at(
                self.bounds.end,
                "incomplete read of the selected extent window",
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    fn trace(&self, event: ReplayEvent) {
        if let Some(trace) = &self.trace {
            trace.borrow_mut().push(event);
        }
    }
}

impl LogSource for ExtentReader {
    fn read_at(&mut self, lsn: u64, buf: &mut [u8]) -> Result<usize, String> {
        let end = lsn + buf.len() as u64;
        if lsn < self.bounds.start || end > self.bounds.end {
            return Err(format!(
                "read at {lsn} of {} bytes outside {:?}",
                buf.len(),
                self.bounds
            ));
        }
        read_exact_at(&mut self.file, lsn, buf).map_err(|err| err.to_string())?;
        self.read_end = (self.read_end == Some(lsn)).then_some(end);
        if let Some(reads) = &mut self.reads {
            reads.push((lsn, buf.len()));
        }
        #[cfg(test)]
        self.trace(ReplayEvent::Read {
            lsn,
            len: buf.len(),
        });
        Ok(buf.len())
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Readback {
    selected: Selected,
    extent: ExtentHead,
    main: EmptyMain,
    bootstrap_chain: u64,
    parent: Captured,
    child: Option<Captured>,
    chain: u64,
    reads: Vec<(u64, usize)>,
}

#[derive(Clone, Copy)]
struct CommitFold {
    start: u64,
    end: u64,
    seq: u64,
    hlc: u64,
    creates: u32,
}

impl CommitFold {
    fn from_record(raw: &RawRecord<'_>, commit: &Commit<'_>) -> Self {
        Self {
            start: raw.hdr.lsn,
            end: raw.hdr.lsn + u64::from(raw.hdr.len),
            seq: commit.seq,
            hlc: commit.hlc,
            creates: commit
                .ops
                .iter()
                .filter(|op| matches!(op, Op::Create { .. }))
                .count() as u32,
        }
    }

    fn apply(self, slot: &mut HeadSlot) {
        slot.committed_lsn = self.end;
        slot.durable_lsn = self.end;
        slot.commit_seq = slot.commit_seq.max(self.seq);
        slot.seq_ring[(self.seq % 32) as usize] = (self.seq, self.start);
        // F06 ordinary local decode has already required append_delta=0.
        slot.hlc_seq = slot.hlc_seq.max(self.hlc);
        slot.hlc_commit = slot.hlc_commit.max(self.hlc);
        slot.next_id += self.creates;
    }
}

impl FixtureFiles {
    #[cfg(test)]
    fn new() -> Self {
        Self::create(&std::env::temp_dir()).unwrap()
    }

    fn create(root: &Path) -> io::Result<Self> {
        let mut root = ScratchDir::acquire(root)?;
        let mut log = root.create_file("log.1")?;
        let mut head = root.create_file("HEAD")?;
        let expect = init_expect();
        log.set_len(expect.geo.e())?;

        let prefix = bootstrap(1);
        write_all_at(&mut log, 0, &prefix)?;
        log.sync_all()?;
        let init_a = HeadSlot {
            format: 1,
            epoch: EPOCH,
            slot_seq: 1,
            committed_lsn: prefix.len() as u64,
            durable_lsn: prefix.len() as u64,
            next_id: 1,
            next_anchor: 1,
            active_log: 1,
            refs_lsn: TABLE_LSN,
            init: expect.init,
            next_file_no: 1,
            next_ref_id: 1,
            project_oid_algo: SHA1,
            hlc_seq: H0,
            ..HeadSlot::default()
        };
        let init_b = HeadSlot {
            slot_seq: 2,
            ..init_a.clone()
        };
        head.write_all(&head::image(&init_a, &init_b).unwrap())?;
        head.sync_all()?;

        let mut fixture = Self { log, head, root };
        let parent = root_commit();
        let root_bytes = rec::encode(
            &[Record {
                lsn: init_b.committed_lsn,
                group_end: true,
                symdefs: vec![symbol(NAME, "title")],
                payload: Payload::Commit(Box::new(parent.clone())),
            }],
            expect.geo,
            init_b.committed_lsn,
            EPOCH,
            trailer(&prefix),
        )
        .unwrap();
        let raw = staged_record(&root_bytes);
        let stored = stored_commit(&raw).unwrap();
        assert_eq!(stored.cs_bytes, 43);
        assert!(stored.entries.is_empty());
        let fold = CommitFold::from_record(&raw, &parent);
        assert_eq!(fold.end, PARENT_END);
        write_all_at(&mut fixture.log, fold.start, &root_bytes)?;
        fixture.log.sync_data()?;
        let selected = fixture.fresh_select();
        assert_eq!((selected.index, &selected.state), (1, &init_b));
        fixture
            .publish(&selected, fold, &mut Vec::new())
            .map_err(io::Error::other)?;
        Ok(fixture)
    }

    fn open_read(&self, name: &str) -> File {
        File::open(self.root.path.join(name)).unwrap()
    }

    fn fresh_select(&self) -> Selected {
        let mut file = self.open_read("HEAD");
        assert_eq!(file.metadata().unwrap().len(), HEAD_LEN as u64);
        Selected::from_read(&mut file)
    }

    fn extent_for(&self, geo: Geometry, bounds: Range<u64>) -> ExtentReader {
        let file = self.open_read("log.1");
        assert_eq!(file.metadata().unwrap().len(), geo.e());
        ExtentReader {
            file,
            #[cfg(test)]
            close_marker: None,
            read_end: Some(bounds.start),
            bounds,
            reads: Some(Vec::new()),
            #[cfg(test)]
            trace: None,
        }
    }

    fn readback(&self) -> Result<Readback, ScanError> {
        self.readback_with_source().map(|(receipt, _)| receipt)
    }

    fn readback_with_source(&self) -> Result<(Readback, ExtentReader), ScanError> {
        let selected = self.fresh_select();
        let expect = selected.expect();
        let bounds = selected.state.checkpoint_lsn..selected.state.committed_lsn;
        let mut source = self.extent_for(expect.geo, bounds.clone());
        let (mut extent, mut main, mut parent, mut child) = (None, None, None, None);
        let chain = scan_using(
            &mut source,
            &expect,
            bounds.clone(),
            epoch_seed(expect.epoch),
            CHUNK,
            fixture_kind,
            &mut |group| {
                match (group.start, &parent, &child) {
                    (0, _, _) => extent = Some(read_extent_head(group)?),
                    (UPDATE_LSN, _, _) => {
                        main = Some((read_empty_main(group)?, trailer(group.bytes)));
                    }
                    (INIT_END, None, _) => parent = Some(one_commit(group)?),
                    (_, Some(root), None)
                        if group.start == root.hdr.lsn + u64::from(root.hdr.len) =>
                    {
                        child = Some(one_commit(group)?);
                    }
                    _ => {
                        return Err(at(
                            group.start,
                            "unexpected group in the selected fixture prefix",
                        ));
                    }
                }
                Ok(())
            },
        )?;
        let mut trailer_bytes = [0; TRAILER_LEN];
        read_exact_at(
            &mut source.file,
            bounds.end - TRAILER_LEN as u64,
            &mut trailer_bytes,
        )
        .unwrap();
        let selected_trailer = u64::from_le_bytes(trailer_bytes);
        assert_eq!(chain, selected_trailer);
        source.check_complete()?;
        let (main, bootstrap_chain) =
            main.ok_or_else(|| at(UPDATE_LSN, "missing empty main group"))?;
        let receipt = Readback {
            selected,
            extent: extent.ok_or_else(|| at(0, "missing extent head"))?,
            main,
            bootstrap_chain,
            parent: parent.ok_or_else(|| at(INIT_END, "missing parent Commit"))?,
            child,
            chain: selected_trailer,
            reads: source.reads.take().unwrap(),
        };
        Ok((receipt, source))
    }

    fn publish(
        &mut self,
        old: &Selected,
        fold: CommitFold,
        events: &mut Vec<IoEvent>,
    ) -> Result<head::Published, String> {
        let published = head::publish(
            &mut SlotWriter {
                file: &mut self.head,
                old_index: old.index,
                events,
            },
            |state| {
                assert_eq!(*state, old.state);
                fold.apply(state);
            },
        )?;
        assert_eq!(published.slot, 1 - old.index);
        Ok(published)
    }

    fn bytes_at(&self, offset: u64, len: usize) -> Vec<u8> {
        let mut bytes = vec![0; len];
        read_exact_at(&mut self.open_read("log.1"), offset, &mut bytes).unwrap();
        bytes
    }

    #[cfg(test)]
    fn write_control_slots(&mut self, a: &HeadSlot, b: &HeadSlot) {
        write_all_at(&mut self.head, 0, &head::image(a, b).unwrap()).unwrap();
    }
}

fn require_base(old: &Readback) -> Result<MainTip, ScanError> {
    let h = &old.extent;
    assert_eq!(
        (
            h.hflags,
            h.commit_seq,
            h.next_id,
            h.next_anchor,
            h.next_file_no
        ),
        (0, 0, 1, 1, 1),
    );
    assert_eq!(
        (h.fence, h.next_ref_id, h.hlc_seq, h.hlc_commit),
        (0, 0, 0, 0)
    );
    let state = &old.selected.state;
    let tip = verify_root(&old.parent.raw(), &old.main)?;
    assert!(old.child.is_none());
    assert_eq!((old.selected.index, state.slot_seq), (0, 3));
    let init = HeadSlot {
        format: 1,
        slot_seq: 2,
        epoch: old.parent.hdr.epoch,
        committed_lsn: old.parent.hdr.lsn,
        durable_lsn: old.parent.hdr.lsn,
        next_id: h.next_id,
        next_anchor: h.next_anchor,
        active_log: 1,
        refs_lsn: old.main.refs_lsn,
        init: h.init,
        epoch_lsn: h.epoch_lsn,
        next_file_no: h.next_file_no,
        next_ref_id: old.main.ref_id + 1,
        project_oid_algo: h.project_oid_algo,
        hlc_seq: old.main.hlc,
        ..HeadSlot::default()
    };
    assert!(
        matches!(head::classify(old.selected.slot_bytes(1)), head::Class::Valid(s) if *s == init)
    );

    let mut expected = init;
    let end = tip.lsn + u64::from(old.parent.hdr.len);
    expected.slot_seq = 3;
    expected.committed_lsn = end;
    expected.durable_lsn = end;
    expected.next_id = h.next_id + 1; // the observed root's sole Create
    expected.commit_seq = 1;
    expected.hlc_seq = tip.hlc;
    expected.hlc_commit = tip.hlc;
    expected.seq_ring[1] = (1, tip.lsn);
    if state.next_id != expected.next_id {
        return Err(at(
            tip.lsn,
            "old HEAD next_id disagrees with the allocated owner",
        ));
    }
    if state.seq_ring[1] != expected.seq_ring[1] {
        return Err(at(
            tip.lsn,
            "old HEAD ring disagrees with the parent record start",
        ));
    }
    assert_eq!(*state, expected);
    Ok(tip)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Encoding {
    Raw,
    Lz4,
}

impl Encoding {
    fn check(self, raw: &RawRecord<'_>, stored: &Stored<'_>) -> (usize, u64) {
        let [entry] = stored.entries.as_slice() else {
            panic!("expected exactly one inline body");
        };
        let size = entry.data.len();
        assert_eq!(u32::try_from(BODY_LEN).unwrap(), entry.raw_len);
        let (cs_bytes, end) = match self {
            Self::Raw => {
                assert_eq!((entry.codec, size), (0, 800));
                (848, RAW_CHILD_END)
            }
            Self::Lz4 => {
                assert_eq!(entry.codec, 1);
                assert!((1..800).contains(&size));
                let stored_field = uvar_len(size as u64) + size;
                assert!(46 + stored_field <= 847);
                (46 + stored_field, 820 + stored_field as u64)
            }
        };
        assert_eq!(stored.cs_bytes, cs_bytes);
        assert_eq!(raw.hdr.lsn + u64::from(raw.hdr.len), end);
        (size, end)
    }
}

fn lz4_block(raw: &[u8]) -> Result<Vec<u8>, String> {
    Lz4::new(raw.len()).encode(raw).map(<[u8]>::to_vec)
}

struct Staged {
    start: u64,
    end: u64,
    bytes: Vec<u8>,
}

#[cfg(test)]
fn prepare_child(
    old: &Readback,
    tip: &MainTip,
    text: &str,
    encoding: Encoding,
    substituted_body: Option<&[u8]>,
) -> Staged {
    prepare_child_with(old, tip, text, encoding, |raw| {
        let input = substituted_body.unwrap_or(raw);
        assert_eq!(input.len(), raw.len());
        lz4_block(input)
    })
}

fn prepare_child_with(
    old: &Readback,
    tip: &MainTip,
    text: &str,
    encoding: Encoding,
    compress: impl FnMut(&[u8]) -> Result<Vec<u8>, String>,
) -> Staged {
    assert_eq!(text.len(), BODY_LEN);
    let commit = body_commit(old, tip, text);
    let payload = match encoding {
        Encoding::Raw => {
            let mut payload = Vec::new();
            commit.encode(&mut payload).unwrap();
            payload
        }
        Encoding::Lz4 => commit.encode_candidate(&[text], compress).unwrap(),
    };

    let geo = old.selected.expect().geo;
    let start = old.selected.state.committed_lsn;
    let len = (REC_HDR_LEN as u64)
        .checked_add(payload.len() as u64)
        .unwrap()
        .checked_add(TRAILER_LEN as u64)
        .unwrap();
    let end = start.checked_add(len).unwrap();
    assert!(len <= geo.e() - ROTATION_RESERVE);
    assert_eq!(geo.extent(start), geo.extent(end - 1));
    assert!(geo.extent_end(end - 1) - end >= MIN_GROUP_LEN);

    let bytes = raw_group(
        kind::COMMIT,
        &payload,
        start,
        old.selected.state.epoch,
        old.chain,
    )
    .unwrap();
    let raw = staged_record(&bytes);
    assert_eq!(raw.hdr.xxh3, record_checksum(&bytes, true));
    encoding.check(&raw, &stored_commit(&raw).unwrap());
    assert_eq!(bytes.len() as u64, len);
    Staged { start, end, bytes }
}

fn staged_fold(fixture: &FixtureFiles, old: &Readback, staged: &Staged) -> CommitFold {
    let expect = old.selected.expect();
    let bounds = staged.start..staged.end;
    let mut source = fixture.extent_for(expect.geo, bounds.clone());
    let mut observed = None;
    let out = scan_using(
        &mut source,
        &expect,
        bounds,
        old.chain,
        CHUNK,
        fixture_kind,
        &mut |group| {
            assert!(observed.is_none());
            let record = one_commit(group)?;
            let raw = record.raw();
            let Payload::Commit(commit) = stored_commit(&raw)?.record.payload else {
                unreachable!()
            };
            observed = Some(CommitFold::from_record(&raw, &commit));
            Ok(())
        },
    )
    .unwrap();
    let fold = observed.unwrap();
    assert_eq!((fold.start, fold.end), (staged.start, staged.end));
    assert_eq!(out, trailer(&staged.bytes));
    fold
}

fn verify_child_fold(old: &Readback, new: &Readback) -> Result<(), ScanError> {
    assert_eq!(new.extent, old.extent);
    assert_eq!(new.main, old.main);
    assert_eq!(new.parent, old.parent);
    assert_eq!(new.selected.index, 1);
    assert_eq!(new.selected.slot_bytes(0), old.selected.slot_bytes(0));
    let child = new.child.as_ref().unwrap();
    let Payload::Commit(commit) = stored_commit(&child.raw())?.record.payload else {
        unreachable!()
    };
    assert_eq!((commit.seq, commit.hlc), (2, H2));
    let mut expected = old.selected.state.clone();
    let end = child.hdr.lsn + u64::from(child.hdr.len);
    expected.slot_seq = 4;
    expected.committed_lsn = end;
    expected.durable_lsn = end;
    expected.commit_seq = 2;
    expected.seq_ring[2] = (2, child.hdr.lsn);
    expected.hlc_seq = commit.hlc;
    expected.hlc_commit = commit.hlc;
    if new.selected.state.seq_ring[2] != expected.seq_ring[2] {
        return Err(at(
            child.hdr.lsn,
            "child HEAD ring disagrees with the Commit record start",
        ));
    }
    assert_eq!(new.selected.state, expected);
    Ok(())
}

#[derive(Debug, Eq, PartialEq)]
struct BodyWitness {
    bytes: Vec<u8>,
    hash: [u8; 16],
    digest: [u8; 32],
    id: [u8; 32],
}

fn verify_child(
    old: &Readback,
    tip: &MainTip,
    child: &Captured,
    text: &str,
    encoding: Encoding,
) -> Result<BodyWitness, ScanError> {
    let raw = child.raw();
    let stored = stored_commit(&raw)?;
    let lsn = raw.hdr.lsn;
    assert_eq!(lsn, old.selected.state.committed_lsn);
    assert!(stored.record.group_end);
    assert!(stored.record.symdefs.is_empty());
    encoding.check(&raw, &stored);
    let Payload::Commit(commit) = stored.record.payload else {
        unreachable!()
    };
    check_local_metadata(&commit, statement_hash(Some((text, tip.owner_uid))));
    assert!(commit.affected.is_none());
    assert!(commit.bodies.is_empty()); // this view keeps descriptors separate
    let parent_id = id16(&tip.id);
    assert_eq!(
        commit.parent,
        Some(Parent {
            id16: parent_id,
            lsn: tip.lsn
        })
    );
    assert_eq!(
        (commit.ref_old, commit.prev_on_ref),
        (Some(parent_id), Some(tip.lsn))
    );
    assert_eq!(
        (commit.ref_id, commit.ref_sym),
        (old.main.ref_id, old.main.ref_sym)
    );
    assert_eq!(
        (commit.gen_no, commit.ref_seq, commit.hlc),
        (tip.generation + 1, tip.next_ref_seq, H2)
    );
    assert_eq!(
        (commit.seq, commit.gen_no, commit.ref_seq, lsn - tip.lsn),
        (2, 2, 2, 203),
    );

    let body = stored.entries[0];
    let [
        Op::SetBody {
            id: OWNER,
            prev,
            old: None,
            new: Some(hash),
        },
    ] = commit.ops.as_slice()
    else {
        return Err(at(lsn, "expected the owner's first body edit"));
    };
    assert_eq!(body.hash, *hash);
    assert_eq!(lsn - prev, tip.lsn);
    assert_eq!(commit.locs, [(OWNER, tip.owner_frame)]);
    let verified = body.verify(&mut Lz4::new(BODY_LEN));
    let bytes = verified.map_err(|err| body_verification_error(lsn, err))?;
    if bytes.as_ref() != text.as_bytes() {
        return Err(at(lsn, "decoded body differs from the fixture text"));
    }
    assert_eq!(
        commit.changeset_digest,
        changeset_digest(tip.owner_uid, Some(blake3_16(&bytes)))
    );
    assert_eq!(
        commit.commit_id,
        commit_id(Some(tip.id), commit.hlc, commit.changeset_digest)
    );

    match encoding {
        Encoding::Raw => {
            let decoded = decode_record(&raw)?;
            let Payload::Commit(decoded) = decoded.payload else {
                unreachable!()
            };
            assert_eq!(
                decoded.bodies,
                [Body {
                    hash: body.hash,
                    data: bytes.as_ref().into()
                }]
            );
        }
        Encoding::Lz4 => {
            assert_eq!(
                decode_record(&raw).unwrap_err(),
                at(
                    lsn,
                    "body codec 1: outside the probe's subset (at byte 188)"
                )
            );
        }
    }

    Ok(BodyWitness {
        bytes: bytes.into_owned(),
        hash: body.hash,
        digest: commit.changeset_digest,
        id: commit.commit_id,
    })
}

fn body_verification_error(lsn: u64, err: BodyVerification) -> ScanError {
    match err {
        BodyVerification::Hash => at(lsn, "inline body hash does not match the stored descriptor"),
        err @ (BodyVerification::Codec(_) | BodyVerification::Length { .. }) => {
            at(lsn, format!("inline body verification: {err:?}"))
        }
    }
}

fn decode_metadata_child<'a>(raw: &RawRecord<'a>) -> Result<Record<'a>, ScanError> {
    // Admission already verified this retained extent's body. F05 still checks
    // the exact stored group bytes on each reread.
    Ok(decode_record_using(raw, Commit::decode_verified_fixture_prefix)?.0)
}

fn check_published(
    old: &Readback,
    new: &Readback,
    staged: &Staged,
    expected_trailer: u64,
) -> Result<(), ScanError> {
    assert!(
        new.child.is_some(),
        "selected window exposes zero body Commits after staged sync"
    );
    assert_eq!(new.selected.state.committed_lsn, staged.end);
    assert_eq!(new.chain, expected_trailer);
    verify_child_fold(old, new)
}

fn sync_staged(fixture: &FixtureFiles, events: &mut Vec<IoEvent>) -> io::Result<()> {
    fixture.log.sync_data()?;
    events.push(IoEvent::DataSync);
    Ok(())
}

struct PublishedArm {
    old: Readback,
    new: Readback,
    body: BodyWitness,
    codec: u8,
    stored_len: usize,
    #[cfg(test)]
    events: Vec<IoEvent>,
    ordered: bool,
}

#[cfg(test)]
fn publish_clean(fixture: &mut FixtureFiles, encoding: Encoding) -> PublishedArm {
    publish_clean_with(fixture, encoding, |arm, _, _| arm)
}

#[cfg(test)]
fn publish_clean_with<T>(
    fixture: &mut FixtureFiles,
    encoding: Encoding,
    after_validation: impl FnOnce(PublishedArm, &MainTip, &mut ExtentReader) -> T,
) -> T {
    let (arm, tip, mut source) = admit_published(fixture, encoding, publish_clean_child).unwrap();
    after_validation(arm, &tip, &mut source)
}

struct ChildPublication {
    staged: Staged,
    slot_bytes: [u8; SLOT_LEN],
    events: Vec<IoEvent>,
}

fn publish_clean_child(
    fixture: &mut FixtureFiles,
    old: &Readback,
    tip: &MainTip,
    text: &str,
    encoding: Encoding,
) -> Result<ChildPublication, ScanError> {
    let staged = prepare_child_with(old, tip, text, encoding, lz4_block);
    let io_error = |err: io::Error| at(staged.start, err.to_string());
    write_all_at(&mut fixture.log, staged.start, &staged.bytes).map_err(io_error)?;
    let mut events = Vec::new();
    sync_staged(fixture, &mut events).map_err(io_error)?;

    let staged_old = fixture.readback()?;
    assert_eq!(staged_old, *old);
    assert_eq!(
        fixture.bytes_at(staged.start, staged.bytes.len()),
        staged.bytes
    );

    let fold = staged_fold(fixture, old, &staged);
    let written = fixture
        .publish(&old.selected, fold, &mut events)
        .map_err(|err| at(staged.start, err))?;
    Ok(ChildPublication {
        staged,
        slot_bytes: written.bytes,
        events,
    })
}

fn admit_published(
    fixture: &mut FixtureFiles,
    encoding: Encoding,
    publish_child: impl FnOnce(
        &mut FixtureFiles,
        &Readback,
        &MainTip,
        &str,
        Encoding,
    ) -> Result<ChildPublication, ScanError>,
) -> Result<(PublishedArm, MainTip, ExtentReader), ScanError> {
    let old = fixture.readback()?;
    let tip = require_base(&old)?;
    let text = normalized_body();
    let ChildPublication {
        staged,
        slot_bytes,
        events,
    } = publish_child(fixture, &old, &tip, &text, encoding)?;
    let ordered = events
        == [
            IoEvent::DataSync,
            IoEvent::SlotWrite {
                offset: SLOT_LEN as u64,
                len: SLOT_LEN,
            },
        ];
    let (new, source) = fixture.readback_with_source()?;
    check_published(&old, &new, &staged, trailer(&staged.bytes))?;
    assert_eq!(slot_bytes, new.selected.slot_bytes(1));
    let child = new.child.as_ref().unwrap();
    let body = verify_child(&old, &tip, child, &text, encoding)?;

    let raw = child.raw();
    let stored = stored_commit(&raw)?;
    let (stored_len, _) = encoding.check(&raw, &stored);
    let codec = stored.entries[0].codec;
    Ok((
        PublishedArm {
            old,
            new,
            body,
            codec,
            stored_len,
            #[cfg(test)]
            events,
            ordered,
        },
        tip,
        source,
    ))
}

#[cfg(test)]
fn control_slot(old: &Readback, staged: &Staged) -> HeadSlot {
    let mut slot = old.selected.state.clone();
    slot.slot_seq = 4;
    slot.committed_lsn = staged.end;
    slot.durable_lsn = staged.end;
    slot.commit_seq = 2;
    slot.seq_ring[2] = (2, staged.start);
    slot.hlc_seq = H2;
    slot.hlc_commit = H2;
    slot
}

#[cfg(test)]
fn install_control(fixture: &mut FixtureFiles, old: &Readback, new: &HeadSlot) {
    fixture.write_control_slots(&old.selected.state, new);
    let observed = fixture.fresh_select();
    assert_eq!((observed.index, &observed.state), (1, new));
    assert_eq!(observed.slot_bytes(0), old.selected.slot_bytes(0));
}

#[test]
fn selected_slot_exposes_exactly_the_synced_commit_pair() {
    let mut raw = FixtureFiles::new();
    let mut lz4 = FixtureFiles::new();
    assert_ne!(raw.root.path, lz4.root.path);
    let raw_arm = publish_clean(&mut raw, Encoding::Raw);
    let lz4_arm = publish_clean(&mut lz4, Encoding::Lz4);
    assert_eq!(raw_arm.old, lz4_arm.old);
    let p = raw_arm.old.selected.state.committed_lsn as usize;
    assert_eq!(raw.bytes_at(0, p), lz4.bytes_at(0, p));
    assert_eq!(raw_arm.body, lz4_arm.body);
    let (raw_record, lz4_record) = (raw_arm.new.child.unwrap(), lz4_arm.new.child.unwrap());
    assert_eq!(raw_record.hdr.lsn, lz4_record.hdr.lsn);
    assert_ne!(raw_record.payload, lz4_record.payload);
    assert!(lz4_arm.new.selected.state.committed_lsn < raw_arm.new.selected.state.committed_lsn);
    assert_ne!(raw_arm.new.chain, lz4_arm.new.chain);
    assert!(
        raw_arm.ordered && lz4_arm.ordered,
        "actual successful data sync must precede the selective HEAD write: raw={:?}, LZ4={:?}",
        raw_arm.events,
        lz4_arm.events,
    );
    assert_preparation_cleanup_on_failure();
}

#[cfg(test)]
fn assert_preparation_cleanup_on_failure() {
    fn missing_sync_event(
        fixture: &mut FixtureFiles,
        old: &Readback,
        tip: &MainTip,
        text: &str,
        encoding: Encoding,
    ) -> Result<ChildPublication, ScanError> {
        let mut publication = publish_clean_child(fixture, old, tip, text, encoding)?;
        assert_eq!(publication.events.remove(0), IoEvent::DataSync);
        Ok(publication)
    }

    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let order = PreparationProbe {
        trace: CleanupTrace::default(),
        fail_bindings: false,
    };
    let Err(err) = Prepared::build(&root.path, Encoding::Raw, missing_sync_event, Some(&order))
    else {
        panic!("unordered publication reached the arm handoff");
    };
    assert_eq!(
        err,
        at(
            PARENT_END,
            "fixture publication did not sync data before writing the selected slot",
        )
    );

    let bindings = PreparationProbe {
        trace: CleanupTrace::default(),
        fail_bindings: true,
    };
    let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Prepared::build(
            &root.path,
            Encoding::Lz4,
            publish_clean_child,
            Some(&bindings),
        )
    })) else {
        panic!("the physical-binding sentinel did not unwind");
    };
    let message = panic.downcast_ref::<String>().unwrap();
    assert!(
        message.contains(&format!("left: ({BINDING_SENTINEL}, {PARENT_END})"))
            && message.contains(&format!("right: ({INIT_END}, {PARENT_END})")),
        "unrelated physical-binding panic: {message}",
    );

    let expected = [
        CleanupEvent::ReaderClosed,
        CleanupEvent::ScratchDeletionStarted,
    ];
    assert_eq!(
        [
            order.trace.borrow().as_slice(),
            bindings.trace.borrow().as_slice()
        ],
        [expected.as_slice(), expected.as_slice()],
        "TAIL-META-PREPARATION-CLEANUP: order refusal, physical-binding unwind",
    );
    assert!(root.path.read_dir().unwrap().next().is_none());
}

const EMPTY_BASE: Base = Base {
    n: 0,
    kind: TASK,
    statuses: 0,
};
const LZ4_CHILD_END: u64 = 860;
#[cfg(test)]
const CODEC_REFUSAL: &str = "body codec 1: outside the probe's subset (at byte 188)";
const TRAILER_MISMATCH: &str = "metadata replay chain differs from selected trailer";

struct ReplayWindow<'a> {
    arm: &'a PublishedArm,
    tip: &'a MainTip,
    expect: Expect,
    from: u64,
    child: u64,
    to: u64,
}

#[derive(Debug, Eq, PartialEq)]
struct MetadataReplay {
    overlay: Overlay,
    parent_lsn: u64,
    parent_id: [u8; 32],
    child_lsn: u64,
    child_id: [u8; 32],
    body_hash: [u8; 16],
}

impl<'a> ReplayWindow<'a> {
    fn new(arm: &'a PublishedArm, tip: &'a MainTip) -> Self {
        let from = arm.new.parent.hdr.lsn;
        let child = arm.new.child.as_ref().unwrap().hdr.lsn;
        let to = arm.new.selected.state.committed_lsn;
        assert_eq!(tip.lsn, from);
        assert_eq!(arm.old.selected.state.committed_lsn, child);
        assert_eq!(arm.new.selected.state.durable_lsn, to);
        Self {
            arm,
            tip,
            expect: arm.new.selected.expect(),
            from,
            child,
            to,
        }
    }

    fn prepare_source(&self, source: &mut ExtentReader) {
        source.bounds = self.from..self.to;
        source.read_end = Some(self.from);
        #[cfg(test)]
        source.trace(ReplayEvent::Prepared);
    }

    fn replay(
        &self,
        source: &mut ExtentReader,
        expected_trailer: u64,
    ) -> Result<MetadataReplay, ScanError> {
        self.replay_using(
            source,
            expected_trailer,
            #[cfg(test)]
            false,
            decode_metadata_child,
        )
    }

    fn replay_using(
        &self,
        source: &mut ExtentReader,
        expected_trailer: u64,
        #[cfg(test)] trace_inline_body: bool,
        mut decode_child: impl for<'r> FnMut(&RawRecord<'r>) -> Result<Record<'r>, ScanError>,
    ) -> Result<MetadataReplay, ScanError> {
        let mut builder = Builder::new(self.from, EMPTY_BASE);
        let mut parent = None;
        let mut child = None;
        #[cfg(test)]
        let trace = source.trace.clone();
        let chain = scan(
            source,
            &self.expect,
            self.from,
            self.to,
            self.arm.new.bootstrap_chain,
            CHUNK,
            &mut |group| {
                let raw = one_commit_record(group)?;
                let record = match (parent, child) {
                    (None, None)
                        if raw.hdr.lsn == self.from
                            && group.end() == self.child
                            && trailer(group.bytes) == self.arm.old.chain =>
                    {
                        decode_record(&raw)?
                    }
                    (Some(_), None) if raw.hdr.lsn == self.child && group.end() == self.to => {
                        #[cfg(test)]
                        if trace_inline_body && let Some(trace) = &trace {
                            trace.borrow_mut().push(ReplayEvent::InlineBodyChildFramed {
                                lsn: raw.hdr.lsn,
                                end: group.end(),
                            });
                        }
                        decode_child(&raw)?
                    }
                    _ => return Err(at(group.start, "unexpected group in metadata replay")),
                };
                let Payload::Commit(commit) = &record.payload else {
                    return Err(at(record.lsn, "metadata replay did not decode a Commit"));
                };
                if parent.is_none() {
                    parent = Some((record.lsn, commit.commit_id));
                } else {
                    let [
                        Op::SetBody {
                            id: OWNER,
                            old: None,
                            new: Some(hash),
                            ..
                        },
                    ] = commit.ops.as_slice()
                    else {
                        return Err(at(
                            record.lsn,
                            "metadata replay did not decode the owner's SetBody",
                        ));
                    };
                    child = Some((record.lsn, commit.commit_id, *hash));
                }
                builder.apply(&record);
                #[cfg(test)]
                if let Some(trace) = &trace {
                    trace.borrow_mut().push(ReplayEvent::Applied(raw.hdr.lsn));
                }
                Ok(())
            },
        )?;
        let (Some((parent_lsn, parent_id)), Some((child_lsn, child_id, body_hash))) =
            (parent, child)
        else {
            return Err(at(self.to, "metadata replay did not observe both Commits"));
        };
        if chain != expected_trailer {
            return Err(at(self.to, TRAILER_MISMATCH));
        }
        #[cfg(test)]
        source.trace(ReplayEvent::TerminalVerified(chain));
        let overlay = builder.finish();
        #[cfg(test)]
        source.trace(ReplayEvent::Finished);
        Ok(MetadataReplay {
            overlay,
            parent_lsn,
            parent_id,
            child_lsn,
            child_id,
            body_hash,
        })
    }

    fn verify_inline_body<'r>(
        &self,
        raw: &RawRecord<'r>,
        decoder: &mut Lz4,
        #[cfg(test)] trace: Option<&ReplayTrace>,
    ) -> Result<Record<'r>, ScanError> {
        let lsn = raw.hdr.lsn;
        let Stored {
            record, entries, ..
        } = stored_commit(raw)?;
        let Payload::Commit(commit) = &record.payload else {
            return Err(at(lsn, "inline body replay did not decode a Commit"));
        };
        let [
            Op::SetBody {
                id: OWNER,
                old: None,
                new: Some(hash),
                ..
            },
        ] = commit.ops.as_slice()
        else {
            return Err(at(lsn, "expected the owner's first body edit"));
        };
        let [body] = entries.as_slice() else {
            return Err(at(lsn, "expected one inline body descriptor"));
        };
        if body.hash != *hash
            || body.hash != self.arm.body.hash
            || body.codec != self.arm.codec
            || body.data.len() != self.arm.stored_len
            || body.raw_len as usize != BODY_LEN
        {
            return Err(at(
                lsn,
                "inline body descriptor differs from the admitted fixture",
            ));
        }
        let bytes = body
            .verify(decoder)
            .map_err(|err| body_verification_error(lsn, err))?;
        if bytes.as_ref() != self.arm.body.bytes.as_slice() {
            return Err(at(lsn, "decoded body differs from the fixture text"));
        }
        std::hint::black_box(bytes.as_ref());
        #[cfg(test)]
        if let Some(trace) = trace {
            trace.borrow_mut().push(ReplayEvent::InlineBodyVerified {
                lsn,
                codec: body.codec,
                len: bytes.len(),
                hash: body.hash,
            });
        }
        Ok(record)
    }

    fn verify_decoded_metadata(&self) -> Result<(), ScanError> {
        let parent = decode_record(&self.arm.new.parent.raw())?;
        self.observe_parent(&parent);
        let raw_child = self.arm.new.child.as_ref().unwrap().raw();
        let (child, _) = decode_record_using(&raw_child, Commit::decode_verified_fixture_prefix)?;
        self.observe_child(&child)?;
        Ok(())
    }

    fn observe_parent(&self, record: &Record<'_>) {
        let Payload::Commit(commit) = &record.payload else {
            unreachable!()
        };
        assert_eq!(record.lsn, self.tip.lsn);
        assert_eq!(record.symdefs, [symbol(NAME, "title")]);
        assert_eq!(commit.commit_id, self.tip.id);
        assert_eq!(commit.ops, [create_owner()]);
        let effects = sets(&commit.ops[0]);
        assert_eq!(
            effects,
            [
                (Key::Exist, Value::Live(TASK)),
                (Key::Field(1), Value::Field(TValue::text(TITLE).0.to_vec())),
            ]
        );
    }

    fn observe_child(&self, record: &Record<'_>) -> Result<[u8; 16], ScanError> {
        let Payload::Commit(commit) = &record.payload else {
            unreachable!()
        };
        assert_eq!(record.lsn, self.child);
        assert!(record.group_end && record.symdefs.is_empty());
        assert_eq!(commit.form, Locator::A1);
        assert!(commit.bodies.is_empty());
        assert_eq!(commit.locs, [(OWNER, self.tip.owner_frame)]);
        let parent_id = id16(&self.tip.id);
        assert_eq!(
            (commit.parent, commit.ref_old, commit.prev_on_ref),
            (
                Some(Parent {
                    id16: parent_id,
                    lsn: self.tip.lsn
                }),
                Some(parent_id),
                Some(self.tip.lsn),
            )
        );
        let main = &self.arm.old.main;
        assert_eq!((commit.ref_id, commit.ref_sym), (main.ref_id, main.ref_sym));
        assert_eq!(
            (commit.seq, commit.gen_no, commit.ref_seq, commit.hlc),
            (
                self.arm.new.selected.state.commit_seq,
                self.tip.generation + 1,
                self.tip.next_ref_seq,
                H2
            )
        );
        assert_eq!(commit.commit_id, self.arm.body.id);
        assert_eq!(commit.changeset_digest, self.arm.body.digest);
        let [
            op @ Op::SetBody {
                id: OWNER,
                prev,
                old: None,
                new: Some(hash),
            },
        ] = commit.ops.as_slice()
        else {
            return Err(at(
                record.lsn,
                "metadata replay did not decode the owner's SetBody",
            ));
        };
        assert_eq!(*prev, record.lsn - self.tip.lsn);
        assert_eq!(*hash, self.arm.body.hash);
        assert_eq!(sets(op), [(Key::Body, Value::Body(Some(*hash)))]);
        Ok(*hash)
    }

    #[cfg(test)]
    fn ordinary_controls(&self, source: &mut ExtentReader, body_hash: [u8; 16]) {
        for replay in [Overlay::replay::<ExtentReader>, Overlay::replay_at] {
            self.prepare_source(source);
            let actual = replay(
                source,
                &self.expect,
                self.from,
                self.to,
                self.arm.new.bootstrap_chain,
                EMPTY_BASE,
                CHUNK,
            );
            source.check_complete().unwrap();
            match self.arm.codec {
                0 => assert_eq!(
                    actual.unwrap().get(source, OWNER, &Key::Body).unwrap(),
                    Probe::Tail(Value::Body(Some(body_hash)))
                ),
                1 => assert_eq!(actual.unwrap_err(), at(self.child, CODEC_REFUSAL)),
                codec => panic!("unexpected fixture codec {codec}"),
            }
        }
    }

    fn assert_physical_bindings(&self, codec: u8, stored_len: usize, end: u64, chain: u64) {
        assert_eq!((self.from, self.child), (INIT_END, PARENT_END));
        assert_eq!((self.arm.codec, self.arm.stored_len), (codec, stored_len));
        assert_eq!((self.to, self.arm.new.chain), (end, chain));
        assert_eq!(self.arm.old.chain, 0x82aa_d90a_4873_a44a);
        assert_eq!(self.arm.old.bootstrap_chain, self.arm.new.bootstrap_chain);
    }

    fn check_result(
        &self,
        source: &ExtentReader,
        actual: &MetadataReplay,
    ) -> Result<(), ScanError> {
        source.check_complete()?;
        if (
            actual.parent_lsn,
            actual.parent_id,
            actual.child_lsn,
            actual.child_id,
            actual.body_hash,
        ) != (
            self.from,
            self.tip.id,
            self.child,
            self.arm.body.id,
            self.arm.body.hash,
        ) {
            return Err(at(
                self.to,
                "metadata replay changed the admitted Commit identities",
            ));
        }
        let overlay = &actual.overlay;
        let matching_kind = matches!(
            overlay.plus_minus(),
            [entry] if entry.key == kind_key(TASK)
                && entry.plus.as_ref() == [OWNER] && entry.minus.is_empty()
        );
        let matching_symbol = matches!(
            overlay.symbols(),
            [entry] if (entry.class, entry.id, entry.text.as_ref()) == (NAME, 1, "title")
        );
        if overlay.nodes()
            != [NodeEntry {
                n: OWNER,
                lsn: actual.child_lsn,
            }]
            || overlay.alloc()
                != (
                    OWNER,
                    [AllocRow {
                        uid: self.tip.owner_uid,
                        ref_id: self.arm.old.main.ref_id,
                        create_seq: 1,
                    }]
                    .as_slice(),
                )
            || overlay.uidx()
                != [UidxRow {
                    uid: self.tip.owner_uid,
                    n: OWNER,
                }]
            || !matching_kind
            || !matching_symbol
            || !overlay.at().is_empty()
        {
            return Err(at(
                self.to,
                "metadata replay changed the fixture overlay effects",
            ));
        }
        Ok(())
    }

    fn replay_with_selected_trailer(
        &self,
        source: &mut ExtentReader,
    ) -> Result<MetadataReplay, ScanError> {
        self.verify_decoded_metadata()?;
        self.prepare_source(source);
        let actual = self.replay(source, self.arm.new.chain)?;
        self.check_result(source, &actual)?;
        Ok(actual)
    }
}

const DRIVER: &str = "m6-tail-metadata";
const QUANTITY: &str = "tail-metadata.published-pair";
const GEOMETRY_TAG: &str = "tail-metadata-geometry";

#[derive(Clone, Copy)]
enum Operation {
    Metadata,
    InlineBody,
}

#[derive(Clone, Copy)]
struct ReplayDriver {
    name: &'static str,
    quantity: &'static str,
    geometry_tag: &'static str,
    operation: Operation,
    usage_operation: &'static str,
    geometry_operation: &'static str,
}

const METADATA_DRIVER: ReplayDriver = ReplayDriver {
    name: DRIVER,
    quantity: QUANTITY,
    geometry_tag: GEOMETRY_TAG,
    operation: Operation::Metadata,
    usage_operation: "two-group same-process resident reread, including scanner and builder allocations",
    geometry_operation: "two-group metadata replay, including scanner and builder allocations",
};

const BODY_DRIVER: ReplayDriver = ReplayDriver {
    name: "m6-tail-body",
    quantity: "tail-body.published-pair",
    geometry_tag: "tail-body-geometry",
    operation: Operation::InlineBody,
    usage_operation: "two-group same-process resident reread and inline body verification, including scanner and builder allocations",
    geometry_operation: "two-group replay and inline body verification, including scanner and builder allocations",
};

type PublishChild = fn(
    &mut FixtureFiles,
    &Readback,
    &MainTip,
    &str,
    Encoding,
) -> Result<ChildPublication, ScanError>;

struct Prepared {
    // Drop the admitted read handle before deleting its extent, even on failure.
    source: ExtentReader,
    _root: ScratchDir,
    arm: PublishedArm,
    tip: MainTip,
    encoding: Encoding,
    #[cfg(test)]
    trailer_override: Option<u64>,
}

#[cfg(test)]
const BINDING_SENTINEL: u64 = u64::MAX;

#[cfg(test)]
struct PreparationProbe {
    trace: CleanupTrace,
    fail_bindings: bool,
}

impl Prepared {
    fn build(
        root: &Path,
        encoding: Encoding,
        publish: PublishChild,
        #[cfg(test)] cleanup_probe: Option<&PreparationProbe>,
    ) -> Result<Self, ScanError> {
        let mut fixture = FixtureFiles::create(root).map_err(|err| {
            at(
                0,
                format!("creating the fixture under {}: {err}", root.display()),
            )
        })?;
        let (arm, tip, source) = admit_published(&mut fixture, encoding, publish)?;
        #[cfg(test)]
        let source = {
            let mut source = source;
            if let Some(probe) = cleanup_probe {
                fixture.root.deletion_trace = Some(probe.trace.clone());
                source.close_marker = Some(ReaderCloseMarker(probe.trace.clone()));
            }
            source
        };
        if !arm.ordered {
            return Err(at(
                PARENT_END,
                "fixture publication did not sync data before writing the selected slot",
            ));
        }
        let window = ReplayWindow::new(&arm, &tip);
        #[cfg(test)]
        let window = {
            let mut window = window;
            if cleanup_probe.is_some_and(|probe| probe.fail_bindings) {
                window.from = BINDING_SENTINEL;
            }
            window
        };
        match encoding {
            Encoding::Raw => {
                window.assert_physical_bindings(0, BODY_LEN, RAW_CHILD_END, 0x90d7_c4d9_8122_0bad)
            }
            Encoding::Lz4 => {
                window.assert_physical_bindings(1, 39, LZ4_CHILD_END, 0xa3ea_cb77_10b0_84cb)
            }
        }
        // Keep the scratch owner in the fixture until the admitted reader is ready for handoff.
        let FixtureFiles { log, head, root } = fixture;
        drop((log, head));
        Ok(Self {
            source,
            _root: root,
            arm,
            tip,
            encoding,
            #[cfg(test)]
            trailer_override: None,
        })
    }

    fn name(&self) -> &'static str {
        match self.encoding {
            Encoding::Raw => "raw",
            Encoding::Lz4 => "lz4",
        }
    }

    fn geometry(&self) -> Json {
        let window = ReplayWindow::new(&self.arm, &self.tip);
        fn hex(bytes: &[u8]) -> String {
            use std::fmt::Write as _;
            let mut out = String::with_capacity(bytes.len() * 2);
            for b in bytes {
                write!(out, "{b:02x}").unwrap();
            }
            out
        }
        json!({
            "arm": self.name(),
            "from_lsn": window.from,
            "to_lsn": window.to,
            "read_bytes": window.to - window.from,
            "extent_bytes": window.expect.geo.e(),
            "chunk_bytes": CHUNK,
            "codec": self.arm.codec,
            "raw_body_bytes": BODY_LEN,
            "stored_body_bytes": self.arm.stored_len,
            "parent_id": hex(&self.tip.id),
            "parent_lsn": window.from,
            "child_id": hex(&self.arm.body.id),
            "child_lsn": window.child,
            "bootstrap_chain": format!("{:016x}", self.arm.new.bootstrap_chain),
            "predecessor": format!("{:016x}", self.arm.old.chain),
            "terminal_trailer": format!("{:016x}", self.arm.new.chain),
            "commit_groups": 2,
        })
    }
}

fn prepare_pair(root: &Path, publish: PublishChild) -> Result<[Prepared; 2], ScanError> {
    let mut raw = Prepared::build(
        root,
        Encoding::Raw,
        publish,
        #[cfg(test)]
        None,
    )?;
    let mut lz4 = Prepared::build(
        root,
        Encoding::Lz4,
        publish,
        #[cfg(test)]
        None,
    )?;
    if raw.arm.old != lz4.arm.old || raw.arm.body != lz4.arm.body {
        return Err(at(
            PARENT_END,
            "the two published fixtures differ in admitted metadata or body",
        ));
    }
    let warm = |arm: &mut Prepared| {
        ReplayWindow::new(&arm.arm, &arm.tip).replay_with_selected_trailer(&mut arm.source)
    };
    if warm(&mut raw)? != warm(&mut lz4)? {
        return Err(at(
            PARENT_END,
            "the two published fixtures produced different metadata overlays",
        ));
    }
    Ok([raw, lz4])
}

struct ReplayArm<'a, T> {
    prepared: &'a mut Prepared,
    ticker: T,
    operation: Operation,
}

impl<T: Ticker> Arm for ReplayArm<'_, T> {
    fn name(&self) -> &str {
        self.prepared.name()
    }

    fn unit(&self) -> Unit {
        Unit::Ns
    }

    // Batch stays at 1. The runner refuses a pilot below the batch-1 resolution threshold.
    fn sample(&mut self) -> Result<u64, ArmError> {
        let prepared = &mut self.prepared;
        let window = ReplayWindow::new(&prepared.arm, &prepared.tip);
        let source = &mut prepared.source;
        let expected_trailer = prepared.arm.new.chain;
        #[cfg(test)]
        let expected_trailer = prepared.trailer_override.unwrap_or(expected_trailer);

        match self.operation {
            Operation::Metadata => sample_replay(
                &window,
                source,
                expected_trailer,
                &mut self.ticker,
                #[cfg(test)]
                false,
                decode_metadata_child,
            ),
            Operation::InlineBody => {
                let mut decoder = Lz4::new(BODY_LEN);
                #[cfg(test)]
                let trace = source.trace.clone();
                sample_replay(
                    &window,
                    source,
                    expected_trailer,
                    &mut self.ticker,
                    #[cfg(test)]
                    true,
                    |raw| {
                        window.verify_inline_body(
                            raw,
                            &mut decoder,
                            #[cfg(test)]
                            trace.as_ref(),
                        )
                    },
                )
            }
        }
    }
}

fn sample_replay(
    window: &ReplayWindow<'_>,
    source: &mut ExtentReader,
    expected_trailer: u64,
    ticker: &mut impl Ticker,
    #[cfg(test)] trace_inline_body: bool,
    decode_child: impl for<'r> FnMut(&RawRecord<'r>) -> Result<Record<'r>, ScanError>,
) -> Result<u64, ArmError> {
    window.prepare_source(source);
    let start = ticker.now_ns();
    let actual = std::hint::black_box(window.replay_using(
        source,
        expected_trailer,
        #[cfg(test)]
        trace_inline_body,
        decode_child,
    ));
    let end = ticker.now_ns();

    let actual = actual.map_err(|err| ArmError(err.to_string()))?;
    window
        .check_result(source, &actual)
        .map_err(|err| ArmError(err.to_string()))?;
    #[cfg(test)]
    source.trace(ReplayEvent::Observed);
    drop(actual);
    #[cfg(test)]
    source.trace(ReplayEvent::Dropped);
    Ok(end.saturating_sub(start))
}

fn usage(replay: ReplayDriver, out: &mut dyn Write) {
    let ReplayDriver {
        name,
        quantity,
        usage_operation,
        ..
    } = replay;
    let _ = writeln!(
        out,
        "usage: {name} --host laptop|hosted --condition idle|loaded|synthetic [--load-log <file>]
          [--quantity {quantity}] --commit <sha> --toolchain <text> --out <directory>
       {name} --smoke [--quantity {quantity}] --commit <sha> --toolchain <text>
       {name} --help
Quantity {quantity}: ns per {usage_operation}."
    );
}

fn write_geometry(
    replay: ReplayDriver,
    out: &mut dyn Write,
    geometry: &Json,
) -> Result<(), String> {
    writeln!(out, "{} {geometry}", replay.geometry_tag)
        .and_then(|()| out.flush())
        .map_err(|err| format!("writing replay geometry: {err}"))
}

fn geometry(replay: ReplayDriver, arms: &[Prepared; 2], args: &Args) -> Json {
    json!({
        "measurement": 6,
        "quantity": replay.quantity,
        "commit": args.commit,
        "toolchain": args.toolchain,
        "unit": "ns",
        "operation": replay.geometry_operation,
        "residency": "same-process resident reread",
        "batch": 1,
        "arms": arms.each_ref().map(Prepared::geometry),
    })
}

fn smoke<T: Ticker + Clone>(
    replay: ReplayDriver,
    arms: &mut [Prepared; 2],
    ticker: T,
    args: &Args,
    out: &mut dyn Write,
) -> Result<(), String> {
    let mut geometry = geometry(replay, arms, args);
    for prepared in arms {
        let mut arm = ReplayArm {
            prepared,
            ticker: ticker.clone(),
            operation: replay.operation,
        };
        arm.begin_block(1).map_err(|err| err.to_string())?;
        arm.sample()
            .map_err(|err| format!("arm {}: {err}", arm.name()))?;
    }
    geometry["mode"] = json!("smoke");
    write_geometry(replay, out, &geometry)
}

fn record<M: Meter, T: Ticker + Clone, R: CommandRunner>(
    replay: ReplayDriver,
    arms: &mut [Prepared; 2],
    sys: System<'_, M, T, R>,
    args: &Args,
    condition: Condition,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<(), String> {
    let mut geometry = geometry(replay, arms, args);
    let spec = RunSpec {
        measurement: 6,
        quantity: replay.quantity.into(),
        condition,
        min_tier: None,
    };
    let mut ctx = Context {
        meter: sys.meter,
        ticker: sys.ticker,
        runner: sys.runner,
        host: args.host.expect("recording host validated by driver"),
        toolchain: args
            .toolchain
            .clone()
            .expect("toolchain validated by driver"),
        commit: args.commit.clone().expect("commit validated by driver"),
    };
    let [raw, lz4] = arms;
    let mut raw_arm = ReplayArm {
        prepared: raw,
        ticker: ctx.ticker.clone(),
        operation: replay.operation,
    };
    let mut lz4_arm = ReplayArm {
        prepared: lz4,
        ticker: ctx.ticker.clone(),
        operation: replay.operation,
    };
    let start = driver::now_ms();
    let result = measure(&mut ctx, &spec, &mut [&mut raw_arm, &mut lz4_arm]);
    let end = driver::now_ms();
    let mut record = result.map_err(|err| err.to_string())?;
    driver::set_load_verdict(args, &mut record, start, end, err, replay.name);
    geometry["mode"] = json!("record");
    geometry["record"] = json!({
        "file": record.raw_file_name().map_err(|err| err.to_string())?,
        "condition": record.condition.to_json(),
        "started": record.started,
        "host": args.host.map(|host| host.as_str()),
        "valid": record.valid(),
    });
    write_geometry(replay, out, &geometry)?;
    let dir = args
        .out
        .as_deref()
        .expect("output directory validated by driver");
    driver::write_record(&record, dir)
        .map_err(|err| format!("the record could not be written: {err}"))?;
    Ok(())
}

fn cli_with<M: Meter, T: Ticker + Clone, R: CommandRunner>(
    replay: ReplayDriver,
    args: &[OsString],
    sys: System<'_, M, T, R>,
    prepare: impl FnOnce() -> Result<[Prepared; 2], String>,
    condition: impl FnOnce(&Args) -> Result<Condition, (u8, String)>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let fail = |err: &mut dyn Write, code, error: String| {
        let _ = writeln!(err, "{}: {error}", replay.name);
        code
    };
    let parsed = match driver::parse(args, &[replay.quantity]) {
        Ok(parsed) => parsed,
        Err(error) => {
            fail(err, EXIT_USAGE, error);
            usage(replay, err);
            return EXIT_USAGE;
        }
    };
    if parsed.help {
        usage(replay, out);
        return EXIT_DONE;
    }
    if !parsed.smoke && parsed.quantity.is_none() {
        return driver::each_in_own_process(
            args,
            &[replay.quantity],
            sys.spawn,
            out,
            err,
            replay.name,
        );
    }
    let condition = if parsed.smoke {
        None
    } else {
        match condition(&parsed) {
            Ok(condition) => Some(condition),
            Err((code, error)) => return fail(err, code, error),
        }
    };
    let mut arms = match prepare() {
        Ok(arms) => arms,
        Err(error) => return fail(err, EXIT_FAILED, error),
    };
    let result = match condition {
        Some(condition) => record(replay, &mut arms, sys, &parsed, condition, out, err),
        None => smoke(replay, &mut arms, sys.ticker, &parsed, out),
    };
    match result {
        Ok(()) => EXIT_DONE,
        Err(error) => fail(err, EXIT_FAILED, error),
    }
}

/// Runs the standalone paired metadata replay driver with arguments excluding the executable name.
pub fn cli<M: Meter, T: Ticker + Clone, R: CommandRunner>(
    args: &[OsString],
    sys: System<'_, M, T, R>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    run_cli(METADATA_DRIVER, args, sys, out, err)
}

/// Runs the standalone paired replay and inline body verification driver.
pub fn body_cli<M: Meter, T: Ticker + Clone, R: CommandRunner>(
    args: &[OsString],
    sys: System<'_, M, T, R>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    run_cli(BODY_DRIVER, args, sys, out, err)
}

fn run_cli<M: Meter, T: Ticker + Clone, R: CommandRunner>(
    replay: ReplayDriver,
    args: &[OsString],
    sys: System<'_, M, T, R>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    cli_with(
        replay,
        args,
        sys,
        || {
            let root = std::env::current_dir().map_err(|err| err.to_string())?;
            prepare_pair(&root, publish_clean_child).map_err(|err| err.to_string())
        },
        driver::condition,
        out,
        err,
    )
}

#[test]
fn published_pair_replays_equal_metadata() {
    let mut raw = FixtureFiles::new();
    let mut lz4 = FixtureFiles::new();
    assert_ne!(raw.root.path, lz4.root.path);
    publish_clean_with(&mut raw, Encoding::Raw, |raw, raw_tip, raw_source| {
        publish_clean_with(&mut lz4, Encoding::Lz4, |lz4, lz4_tip, lz4_source| {
            assert_eq!(raw.old, lz4.old);
            assert_eq!(raw.body, lz4.body);
            assert!(
                raw.ordered && lz4.ordered,
                "raw={:?}, LZ4={:?}",
                raw.events,
                lz4.events
            );
            let raw = ReplayWindow::new(&raw, raw_tip);
            let lz4 = ReplayWindow::new(&lz4, lz4_tip);
            raw.assert_physical_bindings(0, 800, RAW_CHILD_END, 0x90d7_c4d9_8122_0bad);
            lz4.assert_physical_bindings(1, 39, LZ4_CHILD_END, 0xa3ea_cb77_10b0_84cb);
            let raw_result = raw.replay_with_selected_trailer(raw_source).unwrap();
            raw.ordinary_controls(raw_source, raw_result.body_hash);
            lz4.ordinary_controls(lz4_source, raw_result.body_hash);
            let lz4_result = lz4.replay_with_selected_trailer(lz4_source).unwrap();
            assert_eq!(raw_result, lz4_result);
        })
    });
}

#[cfg(test)]
fn applied(events: &[ReplayEvent]) -> Vec<u64> {
    events
        .iter()
        .filter_map(|event| match event {
            ReplayEvent::Applied(lsn) => Some(*lsn),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
struct TraceTicker {
    trace: ReplayTrace,
    next: u64,
}

#[cfg(test)]
impl Ticker for TraceTicker {
    fn now_ns(&mut self) -> u64 {
        let now = self.next;
        let event = if now == 100 {
            ReplayEvent::TickStart(now)
        } else {
            ReplayEvent::TickEnd(now)
        };
        self.trace.borrow_mut().push(event);
        self.next += 200;
        now
    }
}

#[test]
fn published_pair_times_native_replay() {
    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let [mut raw, mut lz4] = prepare_pair(&root.path, publish_clean_child).unwrap();
    assert_ne!(raw._root.path, lz4._root.path);
    for prepared in [&mut raw, &mut lz4] {
        let window = ReplayWindow::new(&prepared.arm, &prepared.tip);
        window.ordinary_controls(&mut prepared.source, prepared.arm.body.hash);
    }
    let raw_trace = ReplayTrace::default();
    let lz4_trace = ReplayTrace::default();
    for (prepared, trace) in [(&mut raw, &raw_trace), (&mut lz4, &lz4_trace)] {
        prepared.source.trace = Some(trace.clone());
        let mut arm = ReplayArm {
            prepared,
            ticker: TraceTicker {
                trace: trace.clone(),
                next: 100,
            },
            operation: Operation::Metadata,
        };
        assert_eq!(arm.sample().unwrap(), 200);
    }
    assert_native_replay_trace([&raw_trace.borrow(), &lz4_trace.borrow()]);
    drop((raw, lz4));
    assert!(root.path.read_dir().unwrap().next().is_none());
}

#[cfg(test)]
fn publish_wrong_decoded_length(
    fixture: &mut FixtureFiles,
    old: &Readback,
    tip: &MainTip,
    text: &str,
    encoding: Encoding,
) -> Result<ChildPublication, ScanError> {
    if encoding == Encoding::Raw {
        return publish_clean_child(fixture, old, tip, text, encoding);
    }
    let staged = prepare_child_with(old, tip, text, encoding, |raw| {
        let block = lz4_block(&raw[..775])?;
        assert!(!block.is_empty() && block.len() < BODY_LEN);
        Ok(block)
    });
    let raw = staged_record(&staged.bytes);
    let stored = stored_commit(&raw).unwrap();
    assert_eq!(
        (stored.entries[0].codec, stored.entries[0].raw_len),
        (1, 800)
    );
    assert_eq!(stored.entries[0].hash, blake3_16(text.as_bytes()));
    let mut events = Vec::new();
    write_all_at(&mut fixture.log, staged.start, &staged.bytes).unwrap();
    sync_staged(fixture, &mut events).unwrap();
    let slot = control_slot(old, &staged);
    install_control(fixture, old, &slot);
    Ok(ChildPublication {
        staged,
        slot_bytes: slot.encode().unwrap(),
        events,
    })
}

#[cfg(test)]
mod cli_test_support {
    use super::*;
    use crate::host::SystemCommand;
    use crate::testkit::FakeMeter;
    use crate::units::SEC;
    use std::cell::Cell;
    use std::rc::Rc;

    pub(super) struct NoSnapshot;

    impl CommandRunner for NoSnapshot {
        fn run(&mut self, _: &SystemCommand) -> Result<Vec<u8>, String> {
            panic!("this invocation cannot request a host snapshot");
        }
    }

    pub(super) struct Clock {
        now: u64,
        step: u64,
        pub(super) sample_ticks: Rc<Cell<usize>>,
        pub(super) framework_ticks: Rc<Cell<usize>>,
        arm_traces: Option<[ReplayTrace; 2]>,
        next_arm: Cell<usize>,
        trace: Option<ReplayTrace>,
    }

    impl Clock {
        pub(super) fn new() -> Self {
            Self {
                now: 0,
                step: 1,
                sample_ticks: Rc::default(),
                framework_ticks: Rc::default(),
                arm_traces: None,
                next_arm: Cell::default(),
                trace: None,
            }
        }

        pub(super) fn traced(traces: &[ReplayTrace; 2]) -> Self {
            Self {
                arm_traces: Some(traces.clone()),
                ..Self::new()
            }
        }
    }

    impl Clone for Clock {
        fn clone(&self) -> Self {
            // The driver clones the clock once per arm, raw then LZ4, before
            // any samples of that arm. Each clone keeps its own tick phase.
            let trace = self.arm_traces.as_ref().map(|traces| {
                let arm = self.next_arm.get();
                self.next_arm.set(arm + 1);
                traces[arm].clone()
            });
            Self {
                step: SEC,
                sample_ticks: self.sample_ticks.clone(),
                framework_ticks: self.framework_ticks.clone(),
                trace,
                ..Self::new()
            }
        }
    }

    impl Ticker for Clock {
        fn now_ns(&mut self) -> u64 {
            let ticks = if self.step == 1 {
                &self.framework_ticks
            } else {
                &self.sample_ticks
            };
            ticks.set(ticks.get() + 1);
            let now = self.now;
            if let Some(trace) = &self.trace {
                let event = if (now / self.step).is_multiple_of(2) {
                    ReplayEvent::TickStart(now)
                } else {
                    ReplayEvent::TickEnd(now)
                };
                trace.borrow_mut().push(event);
            }
            self.now += self.step;
            now
        }
    }

    pub(super) fn refuse_spawn(_: &[OsString]) -> Result<u8, String> {
        panic!("this invocation cannot spawn");
    }

    pub(super) fn refuse_condition(_: &Args) -> Result<Condition, (u8, String)> {
        panic!("this invocation cannot read the run condition");
    }

    pub(super) fn invoke<R: CommandRunner>(
        args: &[OsString],
        clock: &Clock,
        runner: R,
        spawn: &mut dyn FnMut(&[OsString]) -> Result<u8, String>,
        prepare: impl FnOnce() -> Result<[Prepared; 2], String>,
        condition: impl FnOnce(&Args) -> Result<Condition, (u8, String)>,
    ) -> (u8, String, String) {
        invoke_for(
            METADATA_DRIVER,
            args,
            clock,
            runner,
            spawn,
            prepare,
            condition,
        )
    }

    pub(super) fn invoke_for<R: CommandRunner>(
        replay: ReplayDriver,
        args: &[OsString],
        clock: &Clock,
        runner: R,
        spawn: &mut dyn FnMut(&[OsString]) -> Result<u8, String>,
        prepare: impl FnOnce() -> Result<[Prepared; 2], String>,
        condition: impl FnOnce(&Args) -> Result<Condition, (u8, String)>,
    ) -> (u8, String, String) {
        let meter = FakeMeter::new(8_000_000_000);
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = cli_with(
            replay,
            args,
            System {
                meter: &meter,
                ticker: Clock {
                    sample_ticks: clock.sample_ticks.clone(),
                    framework_ticks: clock.framework_ticks.clone(),
                    arm_traces: clock.arm_traces.clone(),
                    ..Clock::new()
                },
                runner,
                spawn,
            },
            prepare,
            condition,
            &mut out,
            &mut err,
        );
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    pub(super) fn recording(out: &Path) -> Vec<OsString> {
        let mut args = arguments(&["--host", "laptop", "--condition", "idle", "--out"]);
        args.push(out.as_os_str().to_owned());
        args
    }

    pub(super) fn arguments(flags: &[&str]) -> Vec<OsString> {
        ["--commit", "c0ffee", "--toolchain", "rustc 1.98.1"]
            .into_iter()
            .chain(flags.iter().copied())
            .map(OsString::from)
            .collect()
    }

    pub(super) fn select(args: &mut Vec<OsString>) {
        args.extend(["--quantity", QUANTITY].map(OsString::from));
    }

    pub(super) fn idle(args: &Args) -> Result<Condition, (u8, String)> {
        assert_eq!(args.condition, Some(crate::condition::ConditionKind::Idle));
        Ok(Condition::Idle)
    }

    pub(super) fn geometry_row(output: &str) -> Json {
        let mut lines = output.lines();
        let geom: Json = serde_json::from_str(
            lines
                .next()
                .unwrap()
                .strip_prefix(GEOMETRY_TAG)
                .unwrap()
                .strip_prefix(' ')
                .unwrap(),
        )
        .unwrap();
        assert_eq!(lines.next(), None);
        assert_eq!(geom["quantity"], QUANTITY);
        assert_eq!(geom["batch"], 1);
        assert_eq!(geom["unit"], "ns");
        assert_eq!(geom["residency"], "same-process resident reread");
        assert!(
            geom["operation"]
                .as_str()
                .unwrap()
                .contains("scanner and builder allocations")
        );
        let arms = geom["arms"].as_array().unwrap();
        assert_eq!(arms.len(), 2);
        for (arm, (name, end, codec, stored, trailer)) in arms.iter().zip([
            ("raw", 1622, 0, 800, "90d7c4d981220bad"),
            ("lz4", 860, 1, 39, "a3eacb7710b084cb"),
        ]) {
            assert_eq!(arm["arm"], name);
            assert_eq!(arm["from_lsn"], 387);
            assert_eq!(arm["to_lsn"], end);
            assert_eq!(arm["read_bytes"], end - 387);
            assert_eq!(arm["parent_lsn"], 387);
            assert_eq!(arm["child_lsn"], 590);
            assert_eq!(arm["extent_bytes"], 65_536);
            assert_eq!(arm["chunk_bytes"], 97);
            assert_eq!(arm["codec"], codec);
            assert_eq!(arm["raw_body_bytes"], 800);
            assert_eq!(arm["stored_body_bytes"], stored);
            assert_eq!(arm["commit_groups"], 2);
            assert_eq!(arm["predecessor"], "82aad90a4873a44a");
            assert_eq!(arm["terminal_trailer"], trailer);
        }
        for field in ["parent_id", "child_id"] {
            assert_eq!(arms[0][field].as_str().unwrap().len(), 64);
            assert_eq!(arms[0][field], arms[1][field]);
        }
        assert_ne!(arms[0]["parent_id"], arms[0]["child_id"]);
        geom
    }
}

#[test]
fn published_pair_rejects_wrong_decoded_length() {
    use cli_test_support::*;
    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let output = root.path.join("records");
    let mut args = recording(&output);
    select(&mut args);
    let clock = Clock::new();
    let (code, stdout, stderr) = invoke(
        &args,
        &clock,
        NoSnapshot,
        &mut refuse_spawn,
        || match prepare_pair(&root.path, publish_wrong_decoded_length) {
            Ok(_) => panic!("a bad body reached the arm handoff"),
            Err(err) => {
                assert_eq!(
                    err,
                    at(
                        PARENT_END,
                        "inline body verification: Length { declared: 800, decoded: 775 }"
                    ),
                );
                Err(err.to_string())
            }
        },
        idle,
    );
    assert_eq!(code, EXIT_FAILED);
    assert!(stdout.is_empty());
    assert!(
        stderr.contains("Length { declared: 800, decoded: 775 }"),
        "{stderr}"
    );
    assert_eq!(clock.sample_ticks.get(), 0);
    assert_eq!(clock.framework_ticks.get(), 0);
    assert!(root.path.read_dir().unwrap().next().is_none());
}

#[test]
fn metadata_cli_smoke_accepts_explicit_and_default_quantity() {
    use cli_test_support::*;
    for explicit in [false, true] {
        let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
        let traces = [ReplayTrace::default(), ReplayTrace::default()];
        let clock = Clock::new();
        let mut args = arguments(&["--smoke"]);
        if explicit {
            select(&mut args);
        }
        let (code, stdout, stderr) = invoke(
            &args,
            &clock,
            NoSnapshot,
            &mut refuse_spawn,
            || {
                let mut arms = prepare_pair(&root.path, publish_clean_child).unwrap();
                for (arm, trace) in arms.iter_mut().zip(&traces) {
                    arm.source.trace = Some(trace.clone());
                }
                Ok(arms)
            },
            refuse_condition,
        );
        assert_eq!((code, stderr.as_str()), (EXIT_DONE, ""));
        let geom = geometry_row(&stdout);
        assert_eq!(geom["mode"], "smoke");
        assert!(geom.get("record").is_none());
        assert_eq!(clock.sample_ticks.get(), 4);
        assert_eq!(clock.framework_ticks.get(), 0);
        for trace in traces {
            let events = trace.borrow();
            assert_eq!(applied(&events), [INIT_END, PARENT_END]);
            assert_eq!(
                events
                    .iter()
                    .filter(|e| **e == ReplayEvent::Observed)
                    .count(),
                1
            );
        }
        assert!(root.path.read_dir().unwrap().next().is_none());
    }
}

#[test]
fn metadata_cli_record_without_quantity_spawns_one_child() {
    use cli_test_support::*;
    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let args = recording(&root.path.join("records"));
    let mut expected = args.clone();
    select(&mut expected);
    let clock = Clock::new();
    for result in [Ok(7), Err("synthetic start failure".to_owned())] {
        let mut calls = 0;
        let (code, stdout, stderr) = invoke(
            &args,
            &clock,
            NoSnapshot,
            &mut |child| {
                calls += 1;
                assert_eq!(child, expected);
                result.clone()
            },
            || panic!("a parent invocation cannot prepare local inputs"),
            refuse_condition,
        );
        assert_eq!(calls, 1);
        assert_eq!(code, result.as_ref().copied().unwrap_or(EXIT_FAILED));
        assert!(
            stdout.contains(&format!("{QUANTITY} exit {code}")),
            "{stdout}"
        );
        assert_eq!(stderr.contains("synthetic start failure"), result.is_err());
    }
    assert_eq!(clock.sample_ticks.get(), 0);
    assert_eq!(clock.framework_ticks.get(), 0);
    assert!(root.path.read_dir().unwrap().next().is_none());
}

#[cfg(test)]
struct TestRecordOutput<'a> {
    path: PathBuf,
    _root: &'a ScratchDir,
}

#[cfg(test)]
impl<'a> TestRecordOutput<'a> {
    fn new(root: &'a ScratchDir) -> Self {
        let path = root.path.join("records");
        assert!(!path.exists());
        Self { path, _root: root }
    }
}

#[cfg(test)]
impl Drop for TestRecordOutput<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn metadata_cli_record_explicit_quantity_writes_one_pair() {
    use crate::host::tests::Canned;
    use crate::record::RunRecord;
    use cli_test_support::*;
    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let output = TestRecordOutput::new(&root);
    let mut args = recording(&output.path);
    select(&mut args);
    let clock = Clock::new();
    let (code, stdout, stderr) = invoke(
        &args,
        &clock,
        Canned::good(),
        &mut refuse_spawn,
        || prepare_pair(&root.path, publish_clean_child).map_err(|err| err.to_string()),
        idle,
    );
    assert_eq!((code, stderr.as_str()), (EXIT_DONE, ""));
    let geom = geometry_row(&stdout);
    assert_eq!(geom["mode"], "record");
    let files: Vec<_> = output
        .path
        .read_dir()
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect();
    let [path] = files.as_slice() else {
        panic!("expected one paired record: {files:?}")
    };
    let value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let record = RunRecord::from_json(&value).unwrap();
    assert!(record.valid(), "{:?}", record.reasons);
    assert_eq!(record.measurement, 6);
    assert_eq!(record.quantity, QUANTITY);
    assert_eq!(
        record
            .arms
            .iter()
            .map(|arm| (arm.name.as_str(), arm.unit, arm.batch))
            .collect::<Vec<_>>(),
        [("raw", Unit::Ns, 1), ("lz4", Unit::Ns, 1)]
    );
    assert_eq!(
        geom["record"]["file"],
        path.file_name().unwrap().to_str().unwrap()
    );
    assert_eq!(geom["record"]["started"], record.started);
    assert_eq!(geom["record"]["condition"], record.condition.to_json());
    assert_eq!(geom["record"]["host"], record.host.kind.as_str());
    assert_eq!(geom["record"]["valid"], true);
    assert_eq!(geom["commit"], record.commit);
    assert_eq!(geom["toolchain"], record.toolchain);
    let samples =
        2 * (crate::run::PILOT_SAMPLES + (record.plan.n * record.plan.repetitions) as usize);
    assert_eq!(clock.sample_ticks.get(), 2 * samples);
    assert!(clock.framework_ticks.get() >= crate::arm::RESOLUTION_READINGS as usize);

    drop(output);
    assert!(root.path.read_dir().unwrap().next().is_none());

    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let output = TestRecordOutput::new(&root);
        let path = driver::write_record(&record, &output.path).unwrap();
        assert!(path.is_file());
        panic!("TAIL-META-RECORD-UNWIND");
    }));
    assert_eq!(
        unwind.unwrap_err().downcast_ref::<&str>(),
        Some(&"TAIL-META-RECORD-UNWIND"),
    );
    assert!(
        !root.path.join("records").exists(),
        "TAIL-META-RECORD-CLEANUP: a written record survived unwind",
    );
}

#[test]
fn metadata_cli_refuses_selected_trailer_mismatch_without_record() {
    use crate::host::tests::Canned;
    use cli_test_support::*;
    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let output = TestRecordOutput::new(&root);
    let mut args = recording(&output.path);
    select(&mut args);
    let clock = Clock::new();
    let trace = ReplayTrace::default();
    let (code, stdout, stderr) = invoke(
        &args,
        &clock,
        Canned::good(),
        &mut refuse_spawn,
        || {
            let mut arms = prepare_pair(&root.path, publish_clean_child).unwrap();
            let raw = &mut arms[0];
            raw.source.trace = Some(trace.clone());
            raw.trailer_override = Some(raw.arm.new.chain ^ 1);
            Ok(arms)
        },
        idle,
    );
    let events = trace.borrow();
    assert_eq!(
        applied(&events).get(..2),
        Some([INIT_END, PARENT_END].as_slice())
    );
    assert_eq!(
        code, EXIT_FAILED,
        "paired recording unexpectedly completed: {stdout}"
    );
    assert!(stderr.contains(TRAILER_MISMATCH), "{stderr}");
    assert!(stdout.is_empty());
    assert_eq!(applied(&events), [INIT_END, PARENT_END]);
    assert!(matches!(
        events.last(),
        Some(ReplayEvent::Applied(PARENT_END))
    ));
    assert_eq!(clock.sample_ticks.get(), 2);
    assert!(root.path.read_dir().unwrap().next().is_none());
}

#[test]
fn metadata_cli_refuses_invalid_args_without_work() {
    use cli_test_support::*;
    let clock = Clock::new();
    for (args, reason) in [
        (
            arguments(&["--smoke", "--quantity", "other"]),
            "unknown quantity",
        ),
        (
            arguments(&["--host", "laptop", "--condition", "idle"]),
            "needs --out",
        ),
    ] {
        let (code, stdout, stderr) = invoke(
            &args,
            &clock,
            NoSnapshot,
            &mut refuse_spawn,
            || panic!("invalid arguments cannot prepare native fixtures"),
            refuse_condition,
        );
        assert_eq!(code, EXIT_USAGE);
        assert!(stderr.contains(reason), "{stderr}");
        assert!(stdout.is_empty());
    }
    assert_eq!(clock.sample_ticks.get(), 0);
    assert_eq!(clock.framework_ticks.get(), 0);
}

#[test]
fn metadata_replay_requires_selected_trailer() {
    let mut fixture = FixtureFiles::new();
    publish_clean_with(&mut fixture, Encoding::Raw, |arm, tip, source| {
        assert!(arm.ordered);
        let replay = ReplayWindow::new(&arm, tip);
        replay.replay_with_selected_trailer(source).unwrap();
        let trace = ReplayTrace::default();
        source.trace = Some(trace.clone());
        replay.prepare_source(source);
        let actual = replay.replay(source, arm.new.chain ^ 1);
        source.check_complete().unwrap();
        assert_eq!(applied(&trace.borrow()), [replay.from, replay.child]);
        assert_eq!(actual.unwrap_err(), at(replay.to, TRAILER_MISMATCH));
    });
}

#[test]
fn selected_slot_rejects_wrong_bound_and_fold() {
    let mut clean = FixtureFiles::new();
    let PublishedArm {
        old: clean_old,
        new: clean_new,
        ..
    } = publish_clean(&mut clean, Encoding::Lz4);
    let text = normalized_body();

    for bad_field in ["next_id", "parent_ring"] {
        let mut fixture = FixtureFiles::new();
        let old = fixture.readback().unwrap();
        assert_eq!(old, clean_old);
        let mut invalid = old.selected.state.clone();
        let survivor = HeadSlot::decode(old.selected.slot_bytes(1));
        let p0 = old.parent.hdr.lsn;
        let error = if bad_field == "next_id" {
            invalid.next_id = 1;
            "old HEAD next_id disagrees with the allocated owner"
        } else {
            invalid.seq_ring[1] = (1, p0 + 1);
            "old HEAD ring disagrees with the parent record start"
        };
        fixture.write_control_slots(&invalid, &survivor);
        let old_control = fixture.readback().unwrap();
        assert_eq!(old_control.selected.state, invalid);
        assert_eq!(old_control.parent, old.parent);
        assert_eq!(old_control.chain, old.chain);
        assert_eq!(require_base(&old_control).unwrap_err(), at(p0, error));
    }

    for short in [false, true] {
        let mut fixture = FixtureFiles::new();
        let old = fixture.readback().unwrap();
        let tip = require_base(&old).unwrap();
        let staged = prepare_child(&old, &tip, &text, Encoding::Lz4, None);
        write_all_at(&mut fixture.log, staged.start, &staged.bytes).unwrap();
        fixture.log.sync_data().unwrap();
        assert_eq!(
            fixture.bytes_at(staged.start, staged.bytes.len()),
            clean.bytes_at(staged.start, staged.bytes.len())
        );
        let mut slot = control_slot(&old, &staged);
        if short {
            slot.committed_lsn -= 1;
            slot.durable_lsn -= 1;
            install_control(&mut fixture, &old, &slot);
            assert_eq!(
                fixture.readback().err(),
                Some(at(staged.start, "the scan's end falls inside a record"))
            );
        } else {
            slot.seq_ring[2] = (2, staged.start + 1);
            install_control(&mut fixture, &old, &slot);
            let observed = fixture.readback().unwrap();
            assert_eq!(observed.child, clean_new.child);
            assert_eq!(observed.chain, clean_new.chain);
            assert_eq!(
                check_published(&old, &observed, &staged, trailer(&staged.bytes)).unwrap_err(),
                at(
                    staged.start,
                    "child HEAD ring disagrees with the Commit record start"
                )
            );
        }
    }
}

#[test]
fn readback_rejects_wrong_predecessor_and_body_hash() {
    let mut clean = FixtureFiles::new();
    let clean_new = publish_clean(&mut clean, Encoding::Lz4).new;
    let text = normalized_body();
    let wrong = "fixture commit published\n".repeat(32);
    assert_eq!(wrong.len(), text.len());
    assert_ne!(blake3_16(wrong.as_bytes()), blake3_16(text.as_bytes()));

    // A real codec-1 block with the correct decoded length but another body's bytes.
    let mut fixture = FixtureFiles::new();
    let old = fixture.readback().unwrap();
    let tip = require_base(&old).unwrap();
    let staged = prepare_child(&old, &tip, &text, Encoding::Lz4, Some(wrong.as_bytes()));
    write_all_at(&mut fixture.log, staged.start, &staged.bytes).unwrap();
    fixture.log.sync_data().unwrap();
    install_control(&mut fixture, &old, &control_slot(&old, &staged));
    let new = fixture.readback().unwrap();
    check_published(&old, &new, &staged, trailer(&staged.bytes)).unwrap();
    let bad_body = verify_child(
        &old,
        &tip,
        new.child.as_ref().unwrap(),
        &text,
        Encoding::Lz4,
    );

    // Keep the clean candidate's record and checksum intact. Replace only the
    // chain trailer, using the wrong predecessor seed on this one group.
    let mut fixture = FixtureFiles::new();
    let old = fixture.readback().unwrap();
    let tip = require_base(&old).unwrap();
    let mut staged = prepare_child(&old, &tip, &text, Encoding::Lz4, None);
    let trailer_at = staged.bytes.len() - TRAILER_LEN;
    let wrong_trailer = chain(&staged.bytes[..trailer_at], old.chain ^ 1);
    assert_ne!(wrong_trailer, clean_new.chain);
    staged.bytes[trailer_at..].copy_from_slice(&wrong_trailer.to_le_bytes());
    write_all_at(&mut fixture.log, staged.start, &staged.bytes).unwrap();
    fixture.log.sync_data().unwrap();
    assert_eq!(
        fixture.bytes_at(staged.start, trailer_at),
        clean.bytes_at(staged.start, trailer_at)
    );
    assert_eq!(
        fixture.bytes_at(staged.end - TRAILER_LEN as u64, TRAILER_LEN),
        wrong_trailer.to_le_bytes()
    );
    install_control(&mut fixture, &old, &control_slot(&old, &staged));
    let result = fixture.readback().and_then(|new| {
        check_published(&old, &new, &staged, wrong_trailer)?;
        verify_child(
            &old,
            &tip,
            new.child.as_ref().unwrap(),
            &text,
            Encoding::Lz4,
        )?;
        Ok(())
    });
    assert_eq!(
        bad_body.err(),
        Some(at(
            PARENT_END,
            "inline body hash does not match the stored descriptor"
        ))
    );
    assert_eq!(
        result.unwrap_err(),
        at(staged.start, "the chain trailer does not match (F05 §4.6)")
    );
}

#[cfg(test)]
fn invoke_body<R: CommandRunner>(
    args: &[OsString],
    clock: &Clock,
    runner: R,
    spawn: &mut dyn FnMut(&[OsString]) -> Result<u8, String>,
    prepare: impl FnOnce() -> Result<[Prepared; 2], String>,
    condition: impl FnOnce(&Args) -> Result<Condition, (u8, String)>,
) -> (u8, String, String) {
    invoke_for(BODY_DRIVER, args, clock, runner, spawn, prepare, condition)
}

#[cfg(test)]
use crate::host::tests::Canned;
#[cfg(test)]
use crate::record::RunRecord;
#[cfg(test)]
use cli_test_support::*;

#[cfg(test)]
const HASH_ERROR: &str = "lsn 590: inline body hash does not match the stored descriptor";
#[cfg(test)]
const BODY_QUANTITY: &str = "tail-body.published-pair";
#[cfg(test)]
const BODY_TAG: &str = "tail-body-geometry";

#[cfg(test)]
fn locate(events: &[ReplayEvent], expected: ReplayEvent) -> usize {
    let positions: Vec<_> = events
        .iter()
        .enumerate()
        .filter_map(|(i, event)| (*event == expected).then_some(i))
        .collect();
    let [position] = positions.as_slice() else {
        panic!("TAIL-BODY-NATIVE-TIMED-SPAN: expected exactly one {expected:?}; got {positions:?}");
    };
    *position
}

#[cfg(test)]
fn assert_body_trace(events: &[ReplayEvent], codec: u8, end: u64, hash: [u8; 16]) {
    let verified: Vec<_> = events
        .iter()
        .enumerate()
        .filter(|(_, event)| matches!(event, ReplayEvent::InlineBodyVerified { .. }))
        .collect();
    let [(verified, actual)] = verified.as_slice() else {
        panic!(
            "TAIL-BODY-NATIVE-TIMED-SPAN: expected one completion for codec {codec}; got {}",
            verified.len()
        );
    };
    let start = events
        .iter()
        .position(|event| matches!(event, ReplayEvent::TickStart(_)))
        .unwrap();
    let stop = events
        .iter()
        .position(|event| matches!(event, ReplayEvent::TickEnd(_)))
        .unwrap();
    assert!(
        start < *verified && *verified < stop,
        "TAIL-BODY-NATIVE-TIMED-SPAN: codec {codec} completion outside span at {verified}, ticks at {start} and {stop}"
    );
    assert_eq!(
        **actual,
        ReplayEvent::InlineBodyVerified {
            lsn: PARENT_END,
            codec,
            len: BODY_LEN,
            hash
        },
        "TAIL-BODY-NATIVE-TIMED-SPAN: verified body payload"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ReplayEvent::InlineBodyChildFramed { .. }))
            .count(),
        1,
        "TAIL-BODY-NATIVE-TIMED-SPAN: child framing count"
    );
    let framed = locate(
        events,
        ReplayEvent::InlineBodyChildFramed {
            lsn: PARENT_END,
            end,
        },
    );
    let final_read = events
        .iter()
        .rposition(|event| matches!(event, ReplayEvent::Read { .. }))
        .unwrap();
    let parent = locate(events, ReplayEvent::Applied(INIT_END));
    let child = locate(events, ReplayEvent::Applied(PARENT_END));
    let terminal = events
        .iter()
        .position(|event| matches!(event, ReplayEvent::TerminalVerified(_)))
        .unwrap();
    let finish = locate(events, ReplayEvent::Finished);
    assert!(
        start < parent
            && parent < framed
            && final_read < framed
            && framed < *verified
            && *verified < child
            && child < terminal
            && terminal < finish
            && finish < stop,
        "TAIL-BODY-NATIVE-TIMED-SPAN: unexpected ordering {events:?}"
    );
}

#[cfg(test)]
fn assert_body_pair(events: [&[ReplayEvent]; 2], hash: [u8; 16]) {
    let projected = events.map(|arm| {
        arm.iter()
            .copied()
            .filter(|event| {
                !matches!(
                    event,
                    ReplayEvent::InlineBodyChildFramed { .. }
                        | ReplayEvent::InlineBodyVerified { .. }
                )
            })
            .collect::<Vec<_>>()
    });
    assert_native_replay_trace([&projected[0], &projected[1]]);
    let completed = events.map(|arm| {
        arm.iter()
            .filter(|event| matches!(event, ReplayEvent::InlineBodyVerified { .. }))
            .count()
    });
    assert_eq!(
        completed,
        [1, 1],
        "TAIL-BODY-NATIVE-TIMED-SPAN: verified body events by arm"
    );
    for (arm, (codec, end)) in events
        .into_iter()
        .zip([(0, RAW_CHILD_END), (1, LZ4_CHILD_END)])
    {
        assert_body_trace(arm, codec, end, hash);
    }
}

#[cfg(test)]
fn trace_sample(prepared: &mut Prepared) -> (Result<u64, ArmError>, ReplayTrace) {
    let trace = ReplayTrace::default();
    prepared.source.trace = Some(trace.clone());
    let result = ReplayArm {
        prepared,
        ticker: TraceTicker {
            trace: trace.clone(),
            next: 100,
        },
        operation: Operation::InlineBody,
    }
    .sample();
    (result, trace)
}

#[test]
fn published_pair_times_native_inline_body_replay() {
    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let [mut raw, mut lz4] = prepare_pair(&root.path, publish_clean_child).unwrap();
    assert_ne!(raw._root.path, lz4._root.path);
    for prepared in [&mut raw, &mut lz4] {
        ReplayWindow::new(&prepared.arm, &prepared.tip)
            .ordinary_controls(&mut prepared.source, prepared.arm.body.hash);
    }
    let hash = raw.arm.body.hash;
    let (raw_sample, raw_trace) = trace_sample(&mut raw);
    let (lz4_sample, lz4_trace) = trace_sample(&mut lz4);
    assert_eq!(raw_sample.unwrap(), 200);
    assert_eq!(lz4_sample.unwrap(), 200);
    assert_body_pair([&raw_trace.borrow(), &lz4_trace.borrow()], hash);
    drop((raw, lz4));
    assert!(root.path.read_dir().unwrap().next().is_none());
}

#[cfg(test)]
fn publish_wrong_hash(
    fixture: &mut FixtureFiles,
    old: &Readback,
    tip: &MainTip,
    text: &str,
    encoding: Encoding,
) -> Result<ChildPublication, ScanError> {
    assert_eq!(encoding, Encoding::Lz4);
    let wrong = "fixture commit published\n".repeat(32);
    assert_eq!(wrong.len(), text.len());
    assert_ne!(blake3_16(wrong.as_bytes()), blake3_16(text.as_bytes()));
    let staged = prepare_child(old, tip, text, encoding, Some(wrong.as_bytes()));
    write_all_at(&mut fixture.log, staged.start, &staged.bytes).unwrap();
    let mut events = Vec::new();
    sync_staged(fixture, &mut events).unwrap();
    let slot = control_slot(old, &staged);
    install_control(fixture, old, &slot);
    Ok(ChildPublication {
        staged,
        slot_bytes: slot.encode().unwrap(),
        events,
    })
}

#[cfg(test)]
fn prepare_bad_lz4(root: &Path, witness: &BodyWitness, publish: PublishChild) -> Prepared {
    let mut fixture = FixtureFiles::create(root).unwrap();
    let old = fixture.readback().unwrap();
    let tip = require_base(&old).unwrap();
    let text = normalized_body();
    assert_eq!(witness.bytes, text.as_bytes());
    let encoding = Encoding::Lz4;
    let ChildPublication {
        staged,
        slot_bytes,
        events,
    } = publish(&mut fixture, &old, &tip, &text, encoding).unwrap();
    assert_eq!(events, [IoEvent::DataSync]);
    let (new, source) = fixture.readback_with_source().unwrap();
    check_published(&old, &new, &staged, trailer(&staged.bytes)).unwrap();
    assert_eq!(new.selected.slot_bytes(0), old.selected.slot_bytes(0));
    assert_eq!(new.selected.slot_bytes(1), slot_bytes);
    let raw = new.child.as_ref().unwrap().raw();
    let stored = stored_commit(&raw).unwrap();
    let (stored_len, _) = encoding.check(&raw, &stored);
    assert_eq!(stored.entries[0].hash, witness.hash);
    let codec = stored.entries[0].codec;
    let arm = PublishedArm {
        old,
        new,
        body: BodyWitness {
            bytes: witness.bytes.clone(),
            hash: witness.hash,
            digest: witness.digest,
            id: witness.id,
        },
        codec,
        stored_len,
        events,
        ordered: false,
    };
    let FixtureFiles { log, head, root } = fixture;
    drop((log, head));
    let mut prepared = Prepared {
        source,
        _root: root,
        arm,
        tip,
        encoding,
        trailer_override: None,
    };
    ReplayWindow::new(&prepared.arm, &prepared.tip)
        .replay_with_selected_trailer(&mut prepared.source)
        .unwrap();
    prepared
}

#[cfg(test)]
fn assert_failed_trace(events: &[ReplayEvent], end: u64) {
    let [
        ReplayEvent::Prepared,
        ReplayEvent::TickStart(start),
        in_span @ ..,
        ReplayEvent::TickEnd(stop),
    ] = events
    else {
        panic!("unexpected failing sample trace: {events:?}");
    };
    assert!(start < stop);
    let [
        reads_and_parent @ ..,
        ReplayEvent::InlineBodyChildFramed {
            lsn: PARENT_END,
            end: framed_end,
        },
    ] = in_span
    else {
        panic!("failure did not follow native child framing: {events:?}");
    };
    assert_eq!(*framed_end, end);
    let mut read_end = INIT_END;
    let mut parents = 0;
    for event in reads_and_parent {
        match *event {
            ReplayEvent::Read { lsn, len } => {
                assert_eq!(lsn, read_end);
                assert!((1..=CHUNK).contains(&len));
                read_end += len as u64;
            }
            ReplayEvent::Applied(INIT_END) => parents += 1,
            _ => panic!("unexpected operation before body failure: {event:?}"),
        }
    }
    assert_eq!((read_end, parents), (end, 1));
}

#[cfg(test)]
fn assert_rejected(prepared: &mut Prepared, reason: &str, marker: &str) {
    let (sample, trace) = trace_sample(prepared);
    assert_eq!(
        sample.as_ref().err().map(|error| error.0.as_str()),
        Some(reason),
        "{marker}: expected timed body rejection, got {sample:?}"
    );
    assert_failed_trace(
        &trace.borrow(),
        prepared.arm.new.selected.state.committed_lsn,
    );
}

#[test]
fn inline_body_replay_rejects_wrong_hash() {
    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let raw = Prepared::build(&root.path, Encoding::Raw, publish_clean_child, None).unwrap();
    let mut bad = prepare_bad_lz4(&root.path, &raw.arm.body, publish_wrong_hash);
    assert_rejected(&mut bad, HASH_ERROR, "TAIL-BODY-NATIVE-HASH");
}

#[test]
fn inline_body_replay_rejects_wrong_decoded_length() {
    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let raw = Prepared::build(&root.path, Encoding::Raw, publish_clean_child, None).unwrap();
    let mut bad = prepare_bad_lz4(&root.path, &raw.arm.body, publish_wrong_decoded_length);
    assert_rejected(
        &mut bad,
        "lsn 590: inline body verification: Length { declared: 800, decoded: 775 }",
        "TAIL-BODY-NATIVE-LENGTH",
    );
}

#[test]
fn inline_body_replay_rejects_wrong_expected_bytes() {
    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let [mut raw, _lz4] = prepare_pair(&root.path, publish_clean_child).unwrap();
    raw.arm.body.bytes[0] ^= 1;
    assert_rejected(
        &mut raw,
        "lsn 590: decoded body differs from the fixture text",
        "TAIL-BODY-NATIVE-EXPECTED-BYTES",
    );
}

#[cfg(test)]
fn attach_traces(mut arms: [Prepared; 2], traces: &[ReplayTrace; 2]) -> [Prepared; 2] {
    for (arm, trace) in arms.iter_mut().zip(traces) {
        arm.source.trace = Some(trace.clone());
    }
    arms
}

#[cfg(test)]
fn body_args(args: &mut Vec<OsString>) {
    args.extend(["--quantity", BODY_QUANTITY].map(OsString::from));
}

#[cfg(test)]
fn geometry_parts(stdout: &str) -> (&str, Json) {
    let mut lines = stdout.lines();
    let (tag, json) = lines.next().unwrap().split_once(' ').unwrap();
    assert_eq!(lines.next(), None);
    let geom: Json = serde_json::from_str(json).unwrap();
    assert_eq!(geom["batch"], 1);
    assert_eq!(geom["measurement"], 6);
    assert_eq!(geom["unit"], "ns");
    assert_eq!(geom["residency"], "same-process resident reread");
    let arms = geom["arms"].as_array().unwrap();
    assert_eq!(arms.len(), 2);
    for (arm, (name, codec)) in arms.iter().zip([("raw", 0), ("lz4", 1)]) {
        assert_eq!(arm["arm"], name);
        assert_eq!(arm["codec"], codec);
        assert_eq!(arm["commit_groups"], 2);
    }
    (tag, geom)
}

#[cfg(test)]
fn assert_parser_refusal(
    output: (u8, String, String),
    driver: &str,
    quantity: &str,
    clock: &Clock,
) {
    let (code, stdout, stderr) = output;
    assert_eq!(code, EXIT_USAGE);
    assert!(stdout.is_empty());
    assert_eq!(
        stderr.lines().next(),
        Some(format!("{driver}: unknown quantity '{quantity}'").as_str())
    );
    assert_eq!(clock.sample_ticks.get(), 0);
    assert_eq!(clock.framework_ticks.get(), 0);
}

#[test]
fn inline_body_cli_smoke_accepts_explicit_and_default_quantity() {
    let blocked = || panic!("a rejected argument cannot prepare native fixtures");
    let clock = Clock::new();
    let mut explicit_body = arguments(&["--smoke"]);
    body_args(&mut explicit_body);
    assert_parser_refusal(
        invoke(
            &explicit_body,
            &clock,
            NoSnapshot,
            &mut refuse_spawn,
            blocked,
            refuse_condition,
        ),
        DRIVER,
        BODY_QUANTITY,
        &clock,
    );
    let mut explicit_metadata = arguments(&["--smoke"]);
    select(&mut explicit_metadata);
    assert_parser_refusal(
        invoke_body(
            &explicit_metadata,
            &clock,
            NoSnapshot,
            &mut refuse_spawn,
            blocked,
            refuse_condition,
        ),
        "m6-tail-body",
        QUANTITY,
        &clock,
    );
    let unknown = arguments(&["--smoke", "--quantity", "other"]);
    assert_parser_refusal(
        invoke(
            &unknown,
            &clock,
            NoSnapshot,
            &mut refuse_spawn,
            blocked,
            refuse_condition,
        ),
        DRIVER,
        "other",
        &clock,
    );
    assert_parser_refusal(
        invoke_body(
            &unknown,
            &clock,
            NoSnapshot,
            &mut refuse_spawn,
            blocked,
            refuse_condition,
        ),
        "m6-tail-body",
        "other",
        &clock,
    );
    let outputs = [arguments(&["--smoke"]), explicit_body].map(|args| {
        let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
        let traces = [ReplayTrace::default(), ReplayTrace::default()];
        let clock = Clock::traced(&traces);
        let (code, stdout, stderr) = invoke_body(
            &args,
            &clock,
            NoSnapshot,
            &mut refuse_spawn,
            || {
                prepare_pair(&root.path, publish_clean_child)
                    .map(|arms| attach_traces(arms, &traces))
                    .map_err(|error| error.to_string())
            },
            refuse_condition,
        );
        assert_eq!((code, stderr.as_str()), (EXIT_DONE, ""));
        let (_, geom) = geometry_parts(&stdout);
        assert_eq!(geom["mode"], "smoke");
        assert!(geom.get("record").is_none());
        assert_eq!(clock.sample_ticks.get(), 4);
        assert_eq!(clock.framework_ticks.get(), 0);
        assert_body_pair(
            [&traces[0].borrow(), &traces[1].borrow()],
            blake3_16(normalized_body().as_bytes()),
        );
        assert!(root.path.read_dir().unwrap().next().is_none());
        stdout
    });
    let labels = outputs.each_ref().map(|stdout| {
        let (tag, geom) = geometry_parts(stdout);
        (tag, geom["quantity"].as_str().unwrap().to_owned())
    });
    assert_eq!(
        labels,
        [
            (BODY_TAG, BODY_QUANTITY.to_owned()),
            (BODY_TAG, BODY_QUANTITY.to_owned())
        ],
        "TAIL-BODY-CLI-SMOKE-QUANTITY"
    );
}

#[cfg(test)]
fn record_files(path: &Path) -> Vec<PathBuf> {
    if !path.exists() {
        return Vec::new();
    }
    path.read_dir()
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect()
}

#[cfg(test)]
fn check_record(stdout: &str, files: &[PathBuf]) -> RunRecord {
    let (_, geom) = geometry_parts(stdout);
    assert_eq!(geom["mode"], "record");
    let [path] = files else {
        panic!("expected one paired record: {files:?}")
    };
    let value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let record = RunRecord::from_json(&value).unwrap();
    assert!(record.valid(), "{:?}", record.reasons);
    assert_eq!(record.measurement, 6);
    assert_eq!(geom["quantity"], record.quantity);
    assert_eq!(
        record
            .arms
            .iter()
            .map(|arm| (arm.name.as_str(), arm.unit, arm.batch))
            .collect::<Vec<_>>(),
        [("raw", Unit::Ns, 1), ("lz4", Unit::Ns, 1)]
    );
    assert_eq!(
        geom["record"]["file"],
        path.file_name().unwrap().to_str().unwrap()
    );
    assert_eq!(geom["record"]["started"], record.started);
    assert_eq!(geom["record"]["condition"], record.condition.to_json());
    assert_eq!(geom["record"]["host"], record.host.kind.as_str());
    assert_eq!(geom["record"]["valid"], true);
    assert_eq!(geom["commit"], record.commit);
    assert_eq!(geom["toolchain"], record.toolchain);
    record
}

#[cfg(test)]
fn successful_samples(events: &[ReplayEvent]) -> impl Iterator<Item = &[ReplayEvent]> {
    events.split_inclusive(|event| *event == ReplayEvent::Dropped)
}

#[test]
fn inline_body_cli_records_one_pair_per_process() {
    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let output = TestRecordOutput::new(&root);
    let args = recording(&output.path);
    let clock = Clock::new();
    let mut forwarded = Vec::new();
    for (outcome, expected_exit) in [
        (Ok(7), 7),
        (Err("synthetic start failure".to_owned()), EXIT_FAILED),
    ] {
        let mut children = Vec::new();
        let (code, stdout, stderr) = invoke_body(
            &args,
            &clock,
            NoSnapshot,
            &mut |child| {
                children.push(child.to_vec());
                outcome.clone()
            },
            || panic!("a parent invocation cannot prepare local inputs"),
            refuse_condition,
        );
        assert_eq!(code, expected_exit);
        let [child] = children.as_slice() else {
            panic!("expected exactly one child: {children:?}")
        };
        assert_eq!(&child[..args.len()], args);
        assert_eq!(child.len(), args.len() + 2);
        assert_eq!(child[args.len()], "--quantity");
        assert!(
            stdout.contains(&format!(
                "{} exit {code}",
                child[args.len() + 1].to_str().unwrap()
            )),
            "{stdout}"
        );
        assert_eq!(stderr.contains("synthetic start failure"), outcome.is_err());
        forwarded.push(child[args.len() + 1].clone());
    }
    assert_eq!(clock.sample_ticks.get(), 0);
    assert_eq!(clock.framework_ticks.get(), 0);
    assert!(root.path.read_dir().unwrap().next().is_none());

    let explicit_root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let explicit_output = TestRecordOutput::new(&explicit_root);
    let mut args = recording(&explicit_output.path);
    body_args(&mut args);
    let traces = [ReplayTrace::default(), ReplayTrace::default()];
    let clock = Clock::traced(&traces);
    let (code, stdout, stderr) = invoke_body(
        &args,
        &clock,
        Canned::good(),
        &mut refuse_spawn,
        || {
            prepare_pair(&explicit_root.path, publish_clean_child)
                .map(|arms| attach_traces(arms, &traces))
                .map_err(|error| error.to_string())
        },
        idle,
    );
    assert_eq!((code, stderr.as_str()), (EXIT_DONE, ""));
    let record = check_record(&stdout, &record_files(&explicit_output.path));
    let samples = crate::run::PILOT_SAMPLES + (record.plan.n * record.plan.repetitions) as usize;
    let raw = traces[0].borrow();
    let lz4 = traces[1].borrow();
    assert_eq!(successful_samples(&raw).count(), samples);
    assert_eq!(successful_samples(&lz4).count(), samples);
    for (raw, lz4) in successful_samples(&raw).zip(successful_samples(&lz4)) {
        assert_body_pair([raw, lz4], blake3_16(normalized_body().as_bytes()));
    }
    assert_eq!(clock.sample_ticks.get(), 4 * samples);
    assert!(clock.framework_ticks.get() >= crate::arm::RESOLUTION_READINGS as usize);
    assert_eq!(
        forwarded,
        [BODY_QUANTITY, BODY_QUANTITY],
        "TAIL-BODY-CLI-RECORD-SELECTOR"
    );
    assert_eq!(geometry_parts(&stdout).0, BODY_TAG);
    assert_eq!(record.quantity, BODY_QUANTITY);
    drop(explicit_output);
    assert!(explicit_root.path.read_dir().unwrap().next().is_none());
}

#[test]
fn inline_body_cli_refuses_failed_sample_without_record() {
    let root = ScratchDir::acquire(&std::env::temp_dir()).unwrap();
    let output = TestRecordOutput::new(&root);
    let mut args = recording(&output.path);
    body_args(&mut args);
    let traces = [ReplayTrace::default(), ReplayTrace::default()];
    let clock = Clock::traced(&traces);
    let mut bad_end = 0;
    let (code, stdout, stderr) = invoke_body(
        &args,
        &clock,
        Canned::good(),
        &mut refuse_spawn,
        || {
            let raw =
                Prepared::build(&root.path, Encoding::Raw, publish_clean_child, None).unwrap();
            let bad = prepare_bad_lz4(&root.path, &raw.arm.body, publish_wrong_hash);
            bad_end = bad.arm.new.selected.state.committed_lsn;
            Ok(attach_traces([raw, bad], &traces))
        },
        idle,
    );
    let files = record_files(&output.path);
    let wanted = format!("m6-tail-body: arm lz4 failed: {HASH_ERROR}\n");
    assert_eq!(
        (code, stdout.is_empty(), stderr.as_str(), files.len()),
        (EXIT_FAILED, true, wanted.as_str(), 0),
        "TAIL-BODY-CLI-FAILED-SAMPLE-NO-RECORD"
    );
    let raw = traces[0].borrow();
    assert_eq!(successful_samples(&raw).count(), crate::run::PILOT_SAMPLES);
    for sample in successful_samples(&raw) {
        assert!(matches!(sample.last(), Some(ReplayEvent::Dropped)));
        assert_body_trace(
            sample,
            0,
            RAW_CHILD_END,
            blake3_16(normalized_body().as_bytes()),
        );
    }
    assert_failed_trace(&traces[1].borrow(), bad_end);
    assert_eq!(
        clock.sample_ticks.get(),
        2 * (crate::run::PILOT_SAMPLES + 1)
    );
    assert!(root.path.read_dir().unwrap().next().is_none());
}
