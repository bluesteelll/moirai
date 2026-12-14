//! Exact synthetic F04/F05/F16 initialization and published Commit fixtures.

use super::*;
use crate::tail::Params;
use crate::tail::enc::{put_u64, put_uvar};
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
