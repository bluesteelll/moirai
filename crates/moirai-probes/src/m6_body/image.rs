//! Emit and admit the two F10 sections and their probe-local references.

use super::{Class, Counts, Key, Occurrence, Policy, Workload, hash_counted};
use crate::m6::Factory;
use crate::m6::codec::{Codec, stored};
use crate::m6::corpus::MAX_INPUT;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

const ROW_WIDTH: usize = 36;
const INDEX_BASE: u64 = 4096;
const PRIOR_FILE: u8 = 1;
const NEW_FILE: u8 = 2;
const SECTIONS_TAG: &[u8] = b"m6-body.sections.v1";

type Blobs<'a> = BTreeMap<Key, &'a [u8]>;

#[derive(Clone, Debug)]
pub(super) struct Image {
    pub(super) index_base: u64,
    pub(super) data_base: u64,
    pub(super) index: Vec<u8>,
    pub(super) data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Location {
    pub(super) file: u8,
    pub(super) key: Key,
    pub(super) offset: u64,
    pub(super) stored_len: u32,
    pub(super) raw_len: u32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Row {
    pub(super) location: Location,
    pub(super) codec: u8,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Reference {
    pub(super) occurrence: Occurrence,
    pub(super) location: Location,
}

#[derive(Clone, Debug)]
pub(super) struct Emitted {
    pub(super) prior: Image,
    pub(super) fresh: Image,
    pub(super) references: Vec<Reference>,
}

impl Emitted {
    pub(super) fn image_for(&self, file: u8) -> Option<&Image> {
        match file {
            PRIOR_FILE => Some(&self.prior),
            NEW_FILE => Some(&self.fresh),
            _ => None,
        }
    }
}

pub(super) struct ImageAudit {
    file: u8,
    index_base: u64,
    data_base: u64,
    index_bytes: u64,
    data_bytes: u64,
    gap: u64,
    section_bytes: u64,
    digest: blake3::Hash,
    fallback_rows: usize,
    rows: Vec<Row>,
}

impl ImageAudit {
    pub(super) fn section_bytes(&self) -> u64 {
        self.section_bytes
    }

    pub(super) fn audit(&self) -> Value {
        let rows: Vec<_> = self
            .rows
            .iter()
            .map(|row| {
                let at = row.location;
                let hash: String = at
                    .key
                    .hash
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                json!({
                    "hash": hash,
                    "class": at.key.class as u8,
                    "offset": at.offset,
                    "stored_len": at.stored_len,
                    "raw_len": at.raw_len,
                    "codec": row.codec,
                })
            })
            .collect();
        json!({
            "file": self.file,
            "index_base": self.index_base,
            "data_base": self.data_base,
            "index_bytes": self.index_bytes,
            "data_bytes": self.data_bytes,
            "gap": self.gap,
            "section_bytes": self.section_bytes,
            "section_digest": self.digest.to_hex().as_str(),
            "row_count": rows.len(),
            "fallback_rows": self.fallback_rows,
            "rows": rows,
        })
    }

    fn lookup(&self, key: Key) -> Result<Location, String> {
        let at = self
            .rows
            .binary_search_by_key(&key, |row| row.location.key)
            .map_err(|_| format!("expected key missing from file {}", self.file))?;
        Ok(self.rows[at].location)
    }
}

pub(super) struct Admitted {
    pub(super) prior: ImageAudit,
    pub(super) fresh: ImageAudit,
    pub(super) counts: Counts,
}

impl Admitted {
    pub(super) fn section_bytes(&self) -> u64 {
        self.fresh.section_bytes()
    }
}

fn data_base(index_base: u64, index_len: usize) -> Result<u64, String> {
    index_base
        .checked_add(index_len as u64)
        .and_then(|end| end.checked_add(7))
        .map(|padded| padded & !7)
        .ok_or_else(|| "index extent or data alignment overflow".into())
}

impl Image {
    pub(super) fn new(row_count: usize) -> Result<Self, String> {
        let index_len = row_count
            .checked_mul(ROW_WIDTH)
            .ok_or("index byte length overflow")?;
        let mut index = Vec::new();
        index
            .try_reserve_exact(index_len)
            .map_err(|e| format!("reserving index bytes: {e}"))?;
        Ok(Self {
            index_base: INDEX_BASE,
            data_base: data_base(INDEX_BASE, index_len)?,
            index,
            data: Vec::new(),
        })
    }

    pub(super) fn push(
        &mut self,
        file: u8,
        key: Key,
        raw_len: usize,
        codec: u8,
        payload: &[u8],
    ) -> Result<Location, String> {
        let offset = self
            .data_base
            .checked_add(self.data.len() as u64)
            .ok_or("payload offset overflow")?;
        let stored_len = payload
            .len()
            .checked_add(1)
            .and_then(|len| u32::try_from(len).ok())
            .ok_or("payload byte length overflow")?;
        offset
            .checked_add(u64::from(stored_len))
            .ok_or("payload extent overflow")?;
        let raw_len = u32::try_from(raw_len).map_err(|_| "raw byte length overflow")?;
        self.index.extend_from_slice(&key.hash);
        self.index.extend_from_slice(&[key.class as u8, 0, 0, 0]);
        self.index.extend_from_slice(&offset.to_le_bytes());
        self.index.extend_from_slice(&stored_len.to_le_bytes());
        self.index.extend_from_slice(&raw_len.to_le_bytes());
        self.data.push(codec);
        self.data.extend_from_slice(payload);
        Ok(Location {
            file,
            key,
            offset,
            stored_len,
            raw_len,
        })
    }

    pub(super) fn payload(&self, location: Location) -> Result<&[u8], String> {
        location
            .offset
            .checked_add(u64::from(location.stored_len))
            .ok_or("payload extent overflow")?;
        let start = location
            .offset
            .checked_sub(self.data_base)
            .ok_or("payload before data base")?;
        let start = usize::try_from(start).map_err(|_| "payload offset too large")?;
        let end = start
            .checked_add(location.stored_len as usize)
            .ok_or("payload length overflow")?;
        self.data
            .get(start..end)
            .ok_or_else(|| "payload outside data section".into())
    }

    pub(super) fn digest(&self) -> blake3::Hash {
        let mut h = blake3::Hasher::new();
        hash_counted(&mut h, SECTIONS_TAG);
        h.update(&self.index_base.to_le_bytes());
        hash_counted(&mut h, &self.index);
        h.update(&self.data_base.to_le_bytes());
        hash_counted(&mut h, &self.data);
        h.finalize()
    }
}

pub(super) fn insert_blob<'a>(
    blobs: &mut Blobs<'a>,
    key: Key,
    bytes: &'a [u8],
) -> Result<(), String> {
    match blobs.entry(key) {
        Entry::Vacant(at) => {
            at.insert(bytes);
        }
        Entry::Occupied(at) if *at.get() != bytes => {
            return Err("unequal bytes at an equal key".into());
        }
        Entry::Occupied(_) => {}
    }
    Ok(())
}

pub(super) fn emit(
    workload: &Workload,
    policy: Policy,
    factory: &dyn Factory,
) -> Result<Emitted, String> {
    let mut prior = BTreeMap::new();
    for &source in &workload.prior {
        let raw = workload.bytes(source)?;
        insert_blob(&mut prior, Key::new(source.class, raw), raw)?;
    }
    let mut fresh = BTreeMap::new();
    let mut references = Vec::new();
    for &occurrence in &workload.batch {
        let source = occurrence.source();
        let raw = workload.bytes(source)?;
        let key = Key::new(source.class, raw);
        if prior.contains_key(&key) {
            insert_blob(&mut prior, key, raw)?;
        } else {
            insert_blob(&mut fresh, key, raw)?;
        }
        references.push((occurrence, key));
    }

    let mut locations = BTreeMap::new();
    let prior = emit_image(PRIOR_FILE, &prior, policy, factory, &mut locations)?;
    let fresh = emit_image(NEW_FILE, &fresh, policy, factory, &mut locations)?;
    let references = references
        .into_iter()
        .map(|(occurrence, key)| Reference {
            occurrence,
            location: locations[&key],
        })
        .collect();
    Ok(Emitted {
        prior,
        fresh,
        references,
    })
}

fn emit_image(
    file: u8,
    blobs: &Blobs<'_>,
    policy: Policy,
    factory: &dyn Factory,
    locations: &mut BTreeMap<Key, Location>,
) -> Result<Image, String> {
    let mut image = Image::new(blobs.len())?;
    let mut encoder = policy
        .codec()
        .map(|(flag, kind)| (flag, factory.make(kind, &[], MAX_INPUT)));
    for (&key, &raw) in blobs {
        let (codec, payload) = match (&mut encoder, key.class) {
            (Some((flag, encoder)), Class::Body) => {
                let encoded = encoder.encode(raw)?;
                if encoded.is_empty() && !raw.is_empty() {
                    return Err("encoder returned no bytes for a nonempty body".into());
                }
                if encoded.len() < raw.len() {
                    (*flag, encoded)
                } else {
                    (0, raw)
                }
            }
            _ => (0, raw),
        };
        let location = image.push(file, key, raw.len(), codec, payload)?;
        locations.insert(key, location);
    }
    Ok(image)
}

struct Expected<'a> {
    prior: Blobs<'a>,
    fresh: Blobs<'a>,
    counts: Counts,
}

fn expected_placement(workload: &Workload) -> Result<Expected<'_>, String> {
    let mut prior = BTreeMap::new();
    for &source in &workload.prior {
        let bytes = workload.bytes(source)?;
        insert_blob(&mut prior, Key::new(source.class, bytes), bytes)?;
    }

    let mut batch = BTreeMap::new();
    let mut counts = Counts::default();
    let mut prior_hits = BTreeSet::new();
    for &occurrence in &workload.batch {
        let source = occurrence.source();
        let bytes = workload.bytes(source)?;
        let key = Key::new(source.class, bytes);
        insert_blob(&mut batch, key, bytes)?;
        match source.class {
            Class::Body => {
                counts.body_occurrences += 1;
                if let Some(&prior_bytes) = prior.get(&key) {
                    if prior_bytes != bytes {
                        return Err("unequal bytes at an equal key in prior image".into());
                    }
                    counts.prior_hits += 1;
                    prior_hits.insert(key);
                }
            }
            Class::Fingerprint => counts.fingerprint_references += 1,
        }
    }

    let mut fresh = BTreeMap::new();
    counts.prior_body_keys = prior_hits.len();
    for (key, bytes) in batch {
        if key.class == Class::Body {
            counts.distinct_body_keys += 1;
        }
        if let Some(&original) = prior.get(&key) {
            if bytes != original {
                return Err("unequal bytes at an equal key in prior image".into());
            }
            continue;
        }
        match key.class {
            Class::Body => {
                counts.new_body_keys += 1;
                counts.new_body_raw_bytes += bytes.len() as u64;
            }
            Class::Fingerprint => {
                counts.new_fingerprint_keys += 1;
                counts.new_fingerprint_raw_bytes += bytes.len() as u64;
            }
        }
        fresh.insert(key, bytes);
    }
    Ok(Expected {
        prior,
        fresh,
        counts,
    })
}

pub(super) fn admit(
    workload: &Workload,
    emitted: &Emitted,
    policy: Policy,
    factory: &dyn Factory,
) -> Result<Admitted, String> {
    let expected = expected_placement(workload)?;
    let prior = walk(&emitted.prior, PRIOR_FILE, policy)?;
    let fresh = walk(&emitted.fresh, NEW_FILE, policy)?;

    check_membership(&prior, &expected.prior)?;
    check_membership(&fresh, &expected.fresh)?;

    if workload.batch.len() != emitted.references.len() {
        return Err("reference count differs from ordered batch".into());
    }
    for (&occurrence, observed) in workload.batch.iter().zip(&emitted.references) {
        let source = occurrence.source();
        let bytes = workload.bytes(source)?;
        let key = Key::new(source.class, bytes);
        let (image, audit) = if expected.prior.contains_key(&key) {
            (&emitted.prior, &prior)
        } else {
            (&emitted.fresh, &fresh)
        };
        let expected_location = audit.lookup(key)?;
        if observed.occurrence != occurrence || observed.location != expected_location {
            return Err("reference source binding differs from ordered batch".into());
        }
        match occurrence {
            Occurrence::Body(_) => {
                if image.payload(observed.location)? != image.payload(expected_location)? {
                    return Err("direct body reference differs from validated row".into());
                }
            }
            Occurrence::Fingerprint { .. } => {
                // A FPRINT link uses its OID to choose a file and (hash, 2) row.
                let at = audit.lookup(Key {
                    class: Class::Fingerprint,
                    ..observed.location.key
                })?;
                if at != expected_location
                    || image.payload(at)? != image.payload(expected_location)?
                {
                    return Err("fingerprint indirection differs from validated row".into());
                }
            }
        }
    }
    verify_payloads(&emitted.prior, &prior, &expected.prior, policy, factory)?;
    verify_payloads(&emitted.fresh, &fresh, &expected.fresh, policy, factory)?;
    Ok(Admitted {
        prior,
        fresh,
        counts: expected.counts,
    })
}

fn check_membership(audit: &ImageAudit, expected: &Blobs<'_>) -> Result<(), String> {
    if !expected
        .keys()
        .copied()
        .eq(audit.rows.iter().map(|row| row.location.key))
    {
        return Err(format!(
            "file {} key membership differs from workload",
            audit.file
        ));
    }
    Ok(())
}

fn read_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("fixed u32 field width"))
}

pub(super) fn walk(image: &Image, file: u8, policy: Policy) -> Result<ImageAudit, String> {
    if image.index_base != INDEX_BASE
        || image.data_base != data_base(image.index_base, image.index.len())?
    {
        return Err("invalid index or data base".into());
    }
    let (chunks, remainder) = image.index.as_chunks::<ROW_WIDTH>();
    if !remainder.is_empty() {
        return Err("incomplete index row".into());
    }
    let mut rows = Vec::with_capacity(chunks.len());
    let mut relative = 0u64;
    let mut previous = None;
    let mut fallback_rows = 0;
    for bytes in chunks {
        let class = match bytes[16] {
            1 => Class::Body,
            2 => Class::Fingerprint,
            _ => return Err("unknown blob class".into()),
        };
        if bytes[17..20] != [0; 3] {
            return Err("nonzero reserved row bytes".into());
        }
        let key = Key {
            hash: bytes[..16].try_into().expect("fixed hash width"),
            class,
        };
        if previous.is_some_and(|last| last >= key) {
            return Err("index key order is not strictly increasing".into());
        }
        previous = Some(key);
        let offset = u64::from_le_bytes(bytes[20..28].try_into().expect("fixed offset width"));
        let stored_len = read_u32(&bytes[28..32]);
        let raw_len = read_u32(&bytes[32..36]);
        if offset
            != image
                .data_base
                .checked_add(relative)
                .ok_or("payload offset overflow")?
        {
            return Err("payload offset is not contiguous".into());
        }
        relative = relative
            .checked_add(u64::from(stored_len))
            .ok_or("data section length overflow")?;
        let location = Location {
            file,
            key,
            offset,
            stored_len,
            raw_len,
        };
        let (&codec, payload) = image
            .payload(location)?
            .split_first()
            .ok_or("missing codec byte")?;
        if class == Class::Body && raw_len as usize > MAX_INPUT {
            return Err("body exceeds normalized size limit".into());
        }
        if codec == 0 {
            if payload.len() != raw_len as usize {
                return Err("raw payload length differs from row".into());
            }
            fallback_rows += usize::from(class == Class::Body && policy != Policy::Raw);
        } else {
            if class != Class::Body || policy.codec().map(|(flag, _)| flag) != Some(codec) {
                return Err("codec not admitted for class and policy".into());
            }
            if payload.len() >= raw_len as usize {
                return Err("compressed payload is not strictly shorter".into());
            }
        }
        rows.push(Row { location, codec });
    }
    let index_bytes = image.index.len() as u64;
    let data_bytes = image.data.len() as u64;
    let counted_index = (rows.len() as u64)
        .checked_mul(ROW_WIDTH as u64)
        .ok_or("index size overflow")?;
    if relative != data_bytes || counted_index != index_bytes {
        return Err("section bytes differ from parsed row extents".into());
    }
    let section_bytes = index_bytes
        .checked_add(data_bytes)
        .ok_or("total section size overflow")?;
    let gap = image.data_base - image.index_base - index_bytes;
    Ok(ImageAudit {
        file,
        index_base: image.index_base,
        data_base: image.data_base,
        index_bytes,
        data_bytes,
        gap,
        section_bytes,
        digest: image.digest(),
        fallback_rows,
        rows,
    })
}

pub(super) fn verify_payloads(
    image: &Image,
    audit: &ImageAudit,
    expected: &Blobs<'_>,
    policy: Policy,
    factory: &dyn Factory,
) -> Result<(), String> {
    let mut adapter = policy
        .codec()
        .map(|(flag, kind)| (flag, factory.make(kind, &[], MAX_INPUT)));
    let mut scratch = Vec::new();
    for row in &audit.rows {
        let at = row.location;
        let payload = &image.payload(at)?[1..];
        let class = at.key.class;
        let raw = if row.codec == 0 {
            payload
        } else {
            let raw_len = at.raw_len as usize;
            check_frame(row.codec, payload, raw_len)?;
            let (_, codec) = adapter.as_mut().ok_or("missing candidate decoder")?;
            scratch.resize(raw_len, 0);
            let decoded = codec.decode(payload, &mut scratch)?;
            if decoded != raw_len {
                return Err(format!(
                    "{} decoded {decoded} bytes of {raw_len}",
                    codec.kind().name()
                ));
            }
            &scratch
        };
        if Key::new(class, raw) != at.key {
            return Err("reconstructed payload hash differs from row and reference".into());
        }
        let expected_raw = expected
            .get(&at.key)
            .ok_or("missing expected normalized bytes")?;
        if raw != *expected_raw {
            return Err("reconstructed payload differs from normalized bytes".into());
        }
        match class {
            Class::Fingerprint => fingerprint_shape(raw)?,
            Class::Body => {
                if let Some((flag, adapter)) = &mut adapter {
                    verify_policy(row.codec, payload, expected_raw, *flag, adapter.as_mut())?;
                }
            }
        }
    }
    Ok(())
}

fn verify_policy<'a>(
    observed_flag: u8,
    observed_payload: &[u8],
    raw: &'a [u8],
    flag: u8,
    adapter: &mut dyn Codec<'a>,
) -> Result<(), String> {
    let encoded = adapter.encode(raw)?;
    if encoded.is_empty() && !raw.is_empty() {
        return Err("policy encoder returned no bytes for a nonempty body".into());
    }
    if encoded.len() < raw.len() {
        if observed_flag != flag || observed_payload != encoded {
            return Err("candidate policy requires the canonical compressed payload".into());
        }
    } else if observed_flag != 0 || observed_payload != raw {
        return Err("candidate policy requires raw fallback".into());
    }
    if observed_payload.len() != stored(raw.len(), encoded.len()) {
        return Err("candidate stored length differs from length cross-check".into());
    }
    Ok(())
}

pub(super) fn fingerprint_shape(raw: &[u8]) -> Result<(), String> {
    let invalid = || "invalid fingerprint version, flags, counts or sketch shape".to_string();
    let header = raw.get(..20).ok_or_else(invalid)?;
    let entries = usize::from(header[2]);
    let flags = header[3];
    let distinct = read_u32(&header[16..20]);
    let count_valid = if flags == 1 {
        entries == 64 && distinct >= 65
    } else {
        distinct == entries as u32
    };
    if header[..2] != [1, 0]
        || entries > 64
        || flags > 1
        || !count_valid
        || read_u32(&header[12..16]) > read_u32(&header[8..12])
        || raw.len() != 20 + 4 * entries
    {
        return Err(invalid());
    }
    let mut previous = None;
    for &bytes in raw[20..].as_chunks::<4>().0 {
        let entry = u32::from_le_bytes(bytes);
        if previous.is_some_and(|last| last >= entry) {
            return Err(invalid());
        }
        previous = Some(entry);
    }
    Ok(())
}

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], &'static str> {
        let end = self.position.checked_add(len).ok_or("cursor overflow")?;
        let bytes = self
            .bytes
            .get(self.position..end)
            .ok_or("truncated extent")?;
        self.position = end;
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8, &'static str> {
        Ok(self.take(1)?[0])
    }

    fn little_endian(&mut self, width: usize) -> Result<u64, &'static str> {
        let mut bytes = [0; 8];
        bytes[..width].copy_from_slice(self.take(width)?);
        Ok(u64::from_le_bytes(bytes))
    }

    fn at_end(&self) -> bool {
        self.position == self.bytes.len()
    }
}

fn lz4_length(cursor: &mut Cursor<'_>, nibble: u8) -> Result<usize, &'static str> {
    let mut len = usize::from(nibble);
    if nibble == 15 {
        loop {
            let extension = cursor.byte().map_err(|_| "truncated length extension")?;
            len = len
                .checked_add(usize::from(extension))
                .ok_or("sequence length overflow")?;
            if extension != 255 {
                break;
            }
        }
    }
    Ok(len)
}

fn produced_length(produced: usize, len: usize, raw_len: usize) -> Result<usize, &'static str> {
    produced
        .checked_add(len)
        .filter(|&n| n <= raw_len)
        .ok_or("produced length exceeds row")
}

/// Walk one dictionary-free LZ4 block, including its terminal literal sequence.
pub(super) fn lz4_block(payload: &[u8], raw_len: usize) -> Result<usize, &'static str> {
    let mut cursor = Cursor::new(payload);
    let mut produced = 0;
    let mut last_match_start = None;
    loop {
        let token = cursor.byte()?;
        let literals = lz4_length(&mut cursor, token >> 4)?;
        produced = produced_length(produced, literals, raw_len)?;
        cursor.take(literals)?;
        if cursor.at_end() {
            if last_match_start.is_some_and(|start| literals < 5 || produced - start < 12) {
                return Err("invalid terminal literal or last-match length");
            }
            if produced != raw_len {
                return Err("produced length differs from row");
            }
            return Ok(cursor.position);
        }
        let offset = cursor.little_endian(2)? as usize;
        if offset == 0 || offset > produced {
            return Err("invalid match offset");
        }
        last_match_start = Some(produced);
        let count = lz4_length(&mut cursor, token & 15)?
            .checked_add(4)
            .ok_or("match length overflow")?;
        produced = produced_length(produced, count, raw_len)?;
    }
}

/// Walk one dictionary-free RFC 8878 frame, without decompressing any block.
/// The second result field records the advertised content checksum.
pub(super) fn zstd_frame(payload: &[u8], raw_len: usize) -> Result<(usize, bool), &'static str> {
    let mut cursor = Cursor::new(payload);
    if cursor.take(4)? != [0x28, 0xb5, 0x2f, 0xfd] {
        return Err("invalid frame magic");
    }
    let descriptor = cursor.byte()?;
    if descriptor & 0x08 != 0 {
        return Err("reserved frame bit");
    }
    let single_segment = descriptor & 0x20 != 0;
    let checksum = descriptor & 0x04 != 0;
    let window = if single_segment {
        None
    } else {
        let window_descriptor = cursor.byte()?;
        let base = 1u64
            .checked_shl(10 + u32::from(window_descriptor >> 3))
            .ok_or("window base overflow")?;
        let add = (base / 8)
            .checked_mul(u64::from(window_descriptor & 7))
            .ok_or("window mantissa overflow")?;
        Some(base.checked_add(add).ok_or("window size overflow")?)
    };
    let dictionary_width = [0, 1, 2, 4][usize::from(descriptor & 3)];
    if cursor.little_endian(dictionary_width)? != 0 {
        return Err("nonzero dictionary ID");
    }
    let content_width = [usize::from(single_segment), 2, 4, 8][usize::from(descriptor >> 6)];
    let content_size = cursor
        .little_endian(content_width)?
        .checked_add(if content_width == 2 { 256 } else { 0 })
        .ok_or("frame content size overflow")?;
    if content_width != 0 && content_size != raw_len as u64 {
        return Err("frame content size differs from row");
    }
    let max_block = window.unwrap_or(content_size).min(128 * 1024);
    loop {
        let header = cursor.little_endian(3)?;
        let kind = (header >> 1) & 3;
        let declared_size = header >> 3;
        if kind == 3 {
            return Err("reserved block type");
        }
        if declared_size > max_block {
            return Err("declared block size exceeds Block_Maximum_Size");
        }
        let physical_size = if kind == 1 { 1 } else { declared_size as usize };
        cursor.take(physical_size)?;
        if header & 1 != 0 {
            break;
        }
    }
    if checksum {
        cursor.take(4)?;
    }
    if !cursor.at_end() {
        return Err("trailing bytes after frame");
    }
    Ok((cursor.position, checksum))
}

fn check_frame(codec: u8, payload: &[u8], raw_len: usize) -> Result<(), String> {
    match codec {
        1 => lz4_block(payload, raw_len)
            .map(|_| ())
            .map_err(|e| format!("LZ4 framing: {e}")),
        3 => match zstd_frame(payload, raw_len).map_err(|e| format!("zstd framing: {e}"))? {
            (_, false) => Ok(()),
            (_, true) => Err("zstd framing: unexpected content checksum".into()),
        },
        _ => Err("unsupported framed codec".into()),
    }
}
