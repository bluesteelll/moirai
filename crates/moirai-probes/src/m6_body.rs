//! WP-54's synthetic sealed-body image size comparison (F10 §§3.2–3.4, 5.2–5.5).
//!
//! A bytes arm reads the admitted new BLOBIDX and BLOBDATA section total. The
//! process readings can include preparation in private peak, before the runner
//! resets the heap high-water counter. Smoke reports the parsed geometry.

mod image;

/// Resident verified fetch timing over the same sealed-body images.
pub mod fetch;

use crate::arm::{Arm, ArmError, Ticker, ValueFn};
use crate::host::{CommandRunner, HostKind};
use crate::m1::driver::{self, Args, EXIT_DONE, EXIT_FAILED, EXIT_USAGE};
use crate::m6::codec::CodecKind;
use crate::m6::{MEASUREMENT, RealCodecs, corpus};
use crate::run::{Context, RunSpec, measure};
use crate::units::Unit;
use moirai_vfs::Meter;
use serde_json::json;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write;

const PROFILE: &str = "m6-body.synthetic.v1";
const NORMALIZATION: &str = "crlf-lf.v1";
const NOTES_SEED: u64 = 6;
const CONTROL_SEED: u64 = 0x6d6f_6972_6169_0006;
const WORKLOAD_PIN: &str = "c3d910b6e55b3b98bd38e6bc06d21afeb1609ebf2070be81ae8b9370ce130466";
const GEOMETRY_TAG: &str = "m6-body.geometry.v1";
const ARM_NAME: &str = "blob-image";
const EMPTY_FINGERPRINT: [u8; 20] = [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
enum Class {
    Body = 1,
    Fingerprint = 2,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Source {
    class: Class,
    id: u32,
}

impl Source {
    fn body(id: u32) -> Self {
        Self {
            class: Class::Body,
            id,
        }
    }

    fn fingerprint(id: u32) -> Self {
        Self {
            class: Class::Fingerprint,
            id,
        }
    }

    fn hash_into(self, digest: &mut blake3::Hasher) {
        digest.update(&[self.class as u8]);
        digest.update(&self.id.to_le_bytes());
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Occurrence {
    Body(u32),
    Fingerprint { id: u32, oid: [u8; 16] },
}

impl Occurrence {
    fn source(self) -> Source {
        match self {
            Self::Body(id) => Source::body(id),
            Self::Fingerprint { id, .. } => Source::fingerprint(id),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Key {
    hash: [u8; 16],
    class: Class,
}

impl Key {
    fn new(class: Class, bytes: &[u8]) -> Self {
        let hash = blake3::hash(bytes).as_bytes()[..16]
            .try_into()
            .expect("BLAKE3-128 width");
        Self { hash, class }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Policy {
    Raw,
    Lz4,
    Zstd,
}

impl Policy {
    fn codec(self) -> Option<(u8, CodecKind)> {
        match self {
            Self::Raw => None,
            Self::Lz4 => Some((1, CodecKind::Lz4)),
            Self::Zstd => Some((3, CodecKind::Zstd)),
        }
    }

    fn name(self) -> &'static str {
        match self.codec() {
            None => "raw",
            Some((_, kind)) => kind.name(),
        }
    }
}

const QUANTITIES: [(Policy, &str); 3] = [
    (Policy::Raw, "blob-image.raw.synthetic"),
    (Policy::Lz4, "blob-image.lz4.synthetic"),
    (Policy::Zstd, "blob-image.zstd.synthetic"),
];

#[derive(Clone)]
struct Workload {
    sources: BTreeMap<Source, Vec<u8>>,
    prior: Vec<Source>,
    batch: Vec<Occurrence>,
}

impl Workload {
    fn synthetic() -> Result<Self, String> {
        let mut sources = BTreeMap::new();
        for (id, note) in (0u32..).zip(corpus::synthetic_notes(NOTES_SEED)) {
            sources.insert(Source::body(id), normalize_body(&note.bytes)?);
        }
        let mut state = CONTROL_SEED;
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let control: Vec<u8> = (0..4096)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                alphabet[(state & 63) as usize]
            })
            .collect();
        sources.insert(Source::body(41), normalize_body(&control)?);
        sources.insert(
            Source::body(42),
            normalize_body(b"synthetic body\nalias\n")?,
        );
        sources.insert(
            Source::body(43),
            normalize_body(b"synthetic body\r\nalias\r\n")?,
        );
        sources.insert(Source::fingerprint(0), EMPTY_FINGERPRINT.to_vec());
        let prior = vec![Source::body(0), Source::body(1)];
        let mut batch: Vec<_> = (0..44)
            .chain([17, 3, 41, 0])
            .map(Occurrence::Body)
            .collect();
        for suffix in [1, 2] {
            let mut oid = [0; 16];
            oid[15] = suffix;
            batch.push(Occurrence::Fingerprint { id: 0, oid });
        }
        Ok(Self {
            sources,
            prior,
            batch,
        })
    }

    fn bytes(&self, source: Source) -> Result<&[u8], String> {
        self.sources
            .get(&source)
            .map(Vec::as_slice)
            .ok_or_else(|| format!("missing source {source:?}"))
    }

    fn digest(&self) -> blake3::Hash {
        let mut h = blake3::Hasher::new();
        hash_counted(&mut h, PROFILE.as_bytes());
        hash_counted(&mut h, NORMALIZATION.as_bytes());
        h.update(&NOTES_SEED.to_le_bytes());
        h.update(&CONTROL_SEED.to_le_bytes());
        h.update(&(self.sources.len() as u64).to_le_bytes());
        for (&source, bytes) in &self.sources {
            source.hash_into(&mut h);
            hash_counted(&mut h, bytes);
        }
        h.update(&(self.prior.len() as u64).to_le_bytes());
        for &source in &self.prior {
            source.hash_into(&mut h);
        }
        h.update(&(self.batch.len() as u64).to_le_bytes());
        for &occurrence in &self.batch {
            occurrence.source().hash_into(&mut h);
            if let Occurrence::Fingerprint { oid, .. } = occurrence {
                h.update(&oid);
            }
        }
        h.finalize()
    }

    fn check_digest(&self) -> Result<blake3::Hash, String> {
        let digest = self.digest();
        if digest.to_hex().as_str() != WORKLOAD_PIN {
            return Err(format!(
                "workload digest mismatch: {digest}, expected {WORKLOAD_PIN}"
            ));
        }
        Ok(digest)
    }
}

fn hash_counted(h: &mut blake3::Hasher, bytes: &[u8]) {
    h.update(&(bytes.len() as u64).to_le_bytes());
    h.update(bytes);
}

fn normalize_body(body: &[u8]) -> Result<Vec<u8>, String> {
    let mut normalized = Vec::new();
    let mut bytes = body.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte == b'\r' && bytes.peek() == Some(&b'\n') {
            bytes.next();
            normalized.push(b'\n');
        } else {
            normalized.push(byte);
        }
        if normalized.len() > corpus::MAX_INPUT {
            return Err("body exceeds normalized size limit".into());
        }
    }
    Ok(normalized)
}

#[derive(Default)]
struct Counts {
    body_occurrences: usize,
    distinct_body_keys: usize,
    prior_hits: usize,
    prior_body_keys: usize,
    new_body_keys: usize,
    new_body_raw_bytes: u64,
    fingerprint_references: usize,
    new_fingerprint_keys: usize,
    new_fingerprint_raw_bytes: u64,
}

impl Counts {
    fn audit(&self) -> serde_json::Value {
        json!({
            "body_occurrences": self.body_occurrences,
            "distinct_body_keys": self.distinct_body_keys,
            "prior_hits": self.prior_hits,
            "prior_body_keys": self.prior_body_keys,
            "new_body_keys": self.new_body_keys,
            "new_body_raw_bytes": self.new_body_raw_bytes,
            "fingerprint_references": self.fingerprint_references,
            "new_fingerprint_keys": self.new_fingerprint_keys,
            "new_fingerprint_raw_bytes": self.new_fingerprint_raw_bytes,
        })
    }
}

/// Platform process meter, clock, host information and per-quantity process spawner.
pub struct System<'a, M, T, R> {
    /// Supplies process readings to the measurement framework.
    pub meter: &'a M,
    /// Supplies measurement framework ticks.
    pub ticker: T,
    /// Supplies the host snapshot.
    pub runner: R,
    /// Runs this driver with one quantity selected.
    pub spawn: &'a mut dyn FnMut(&[OsString]) -> Result<u8, String>,
}

fn usage(out: &mut dyn Write) {
    let _ = write!(
        out,
        "usage: m6-body --host laptop|hosted --condition idle|loaded|synthetic [--load-log <file>]
          [--quantity <name>] --commit <sha> --toolchain <text> --out <directory>
       m6-body --smoke [--quantity <name>] --commit <sha> --toolchain <text>
       m6-body --help
Quantities in run order:
"
    );
    for (_, name) in QUANTITIES {
        let _ = writeln!(out, "  {name}");
    }
}

fn admitted(
    workload: &Workload,
    policy: Policy,
) -> Result<(blake3::Hash, image::Admitted), String> {
    let digest = workload.check_digest()?;
    let emitted = image::emit(workload, policy, &RealCodecs)?;
    Ok((
        digest,
        image::admit(workload, &emitted, policy, &RealCodecs)?,
    ))
}

fn arm(value: u64) -> ValueFn<impl FnMut() -> Result<u64, ArmError>> {
    ValueFn::new(ARM_NAME, Unit::Bytes, move || Ok(value))
}

fn smoke_geometry(workload: &Workload, policy: Policy, out: &mut dyn Write) -> Result<(), String> {
    let (digest, admitted) = admitted(workload, policy)?;
    let mut arm = arm(admitted.section_bytes());
    arm.begin_block(1).map_err(|e| e.to_string())?;
    let value = arm.sample().map_err(|e| e.to_string())?;
    if value != admitted.fresh.section_bytes() {
        return Err("smoke arm value differs from checked section bytes".into());
    }
    let geometry = json!({
        "mode": "smoke",
        "workload": PROFILE,
        "workload_digest": digest.to_hex().as_str(),
        "policy": policy.name(),
        "arm": ARM_NAME,
        "unit": arm.unit().as_str(),
        "value": value,
        "counts": admitted.counts.audit(),
        "prior": admitted.prior.audit(),
        "new": admitted.fresh.audit(),
    });
    writeln!(out, "{GEOMETRY_TAG} {geometry}")
        .and_then(|()| out.flush())
        .map_err(|e| format!("writing smoke geometry: {e}"))
}

fn smoke(selected: &[(Policy, &str)], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let workload = match Workload::synthetic() {
        Ok(workload) => workload,
        Err(e) => {
            let _ = writeln!(err, "m6-body smoke: {e}");
            return EXIT_FAILED;
        }
    };
    let mut code = EXIT_DONE;
    for &(policy, name) in selected {
        if let Err(e) = smoke_geometry(&workload, policy, out) {
            let _ = writeln!(err, "m6-body smoke {name}: {e}");
            code = EXIT_FAILED;
        }
    }
    code
}

fn run_one<M: Meter, T: Ticker, R: CommandRunner>(
    sys: System<'_, M, T, R>,
    args: &Args,
    (policy, name): (Policy, &str),
    err: &mut dyn Write,
) -> u8 {
    let fail = |err: &mut dyn Write, code, error: String| {
        let _ = writeln!(err, "m6-body {name}: {error}");
        code
    };
    let condition = match driver::condition(args) {
        Ok(condition) => condition,
        Err((code, e)) => return fail(err, code, e),
    };
    let admitted_value = Workload::synthetic()
        .and_then(|workload| admitted(&workload, policy))
        .map(|(_, admitted)| admitted.section_bytes());
    let value = match admitted_value {
        Ok(value) => value,
        Err(e) => return fail(err, EXIT_FAILED, e),
    };
    let spec = RunSpec {
        measurement: MEASUREMENT,
        quantity: name.to_string(),
        condition,
        min_tier: None,
    };
    let mut ctx = Context {
        meter: sys.meter,
        ticker: sys.ticker,
        runner: sys.runner,
        host: args.host.unwrap_or(HostKind::Laptop),
        toolchain: args.toolchain.clone().unwrap_or_default(),
        commit: args.commit.clone().unwrap_or_default(),
    };
    let mut arm = arm(value);
    let start = driver::now_ms();
    let result = measure(&mut ctx, &spec, &mut [&mut arm]);
    let end = driver::now_ms();
    let mut record = match result {
        Ok(record) => record,
        Err(e) => return fail(err, EXIT_FAILED, e.to_string()),
    };
    driver::set_load_verdict(
        args,
        &mut record,
        start,
        end,
        err,
        &format!("m6-body {name}"),
    );
    let dir = args
        .out
        .as_deref()
        .unwrap_or_else(|| std::path::Path::new("."));
    match driver::write_record(&record, dir) {
        Ok(_) => EXIT_DONE,
        Err(e) => fail(
            err,
            EXIT_FAILED,
            format!("the record could not be written: {e}"),
        ),
    }
}

/// Runs the standalone size driver with arguments excluding the executable name.
pub fn cli<M: Meter, T: Ticker, R: CommandRunner>(
    args: &[OsString],
    sys: System<'_, M, T, R>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let names = QUANTITIES.map(|(_, name)| name);
    let parsed = match driver::parse(args, &names) {
        Ok(parsed) => parsed,
        Err(e) => {
            let _ = writeln!(err, "m6-body: {e}");
            usage(err);
            return EXIT_USAGE;
        }
    };
    if parsed.help {
        usage(out);
        return EXIT_DONE;
    }
    let selected = parsed
        .quantity
        .as_deref()
        .and_then(|asked| QUANTITIES.iter().find(|(_, name)| *name == asked));
    if parsed.smoke {
        return smoke(
            selected.map_or(QUANTITIES.as_slice(), std::slice::from_ref),
            out,
            err,
        );
    }
    if let Some(&quantity) = selected {
        return run_one(sys, &parsed, quantity, err);
    }
    driver::each_in_own_process(args, &names, sys.spawn, out, err, "m6-body")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::condition::Condition;
    use crate::host::tests::Canned;
    use crate::m6::Factory;
    use crate::m6::codec::{Codec, Op};
    use crate::record::RunRecord;
    use crate::testkit::{FakeMeter, FakeTicker, scratch_dir};
    use image::{Emitted, Image, Location};
    use serde_json::Value;
    use std::cell::{Cell, RefCell};
    use std::path::Path;
    use std::rc::Rc;
    use std::sync::atomic::Ordering;

    const NAMES: [&str; 3] = [
        "blob-image.raw.synthetic",
        "blob-image.lz4.synthetic",
        "blob-image.zstd.synthetic",
    ];
    const COMMIT: &str = "c0ffee";
    const TOOLCHAIN: &str = "rustc 1.98.1";
    const TEST_ARGS: [&str; 4] = ["--commit", COMMIT, "--toolchain", TOOLCHAIN];

    fn shrink_block() -> Vec<u8> {
        let mut block = vec![0xff, 34];
        block.extend([b'a'; 49]);
        block.extend([1, 0, 27, 0x50]);
        block.extend([b'a'; 5]);
        assert_eq!(block.len(), 60);
        block
    }

    fn exact_tie() -> Vec<u8> {
        let mut block = vec![0x40];
        block.extend([b'a'; 4]);
        block.extend([1, 0, 0x80]);
        block.extend([b'a'; 8]);
        assert_eq!(block.len(), 16);
        block
    }

    fn fingerprint_four_entries() -> Vec<u8> {
        let mut bytes = vec![1, 0, 4, 0];
        for field in [4u32, 32, 24, 4, 13, 25, 30, 77] {
            bytes.extend_from_slice(&field.to_le_bytes());
        }
        assert_eq!(bytes.len(), 36);
        bytes
    }

    fn workload(bodies: Vec<Vec<u8>>, fingerprints: Vec<Vec<u8>>, prior: &[u32]) -> Workload {
        let mut sources = BTreeMap::new();
        let mut batch = Vec::new();
        for (id, body) in (0u32..).zip(bodies) {
            sources.insert(Source::body(id), body);
            batch.push(Occurrence::Body(id));
        }
        for (id, fingerprint) in (0u32..).zip(fingerprints) {
            sources.insert(Source::fingerprint(id), fingerprint);
            let mut oid = [0; 16];
            oid[..4].copy_from_slice(&id.to_le_bytes());
            batch.push(Occurrence::Fingerprint { id, oid });
        }
        Workload {
            sources,
            prior: prior.iter().copied().map(Source::body).collect(),
            batch,
        }
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct Call {
        instance: usize,
        op: Op,
        bytes: Vec<u8>,
    }

    #[derive(Clone, Copy, Default)]
    enum Decoding {
        #[default]
        Real,
        WrongBytes,
        Short,
    }

    #[derive(Default)]
    struct SpyFactory {
        instances: Cell<usize>,
        calls: Rc<RefCell<Vec<Call>>>,
        encodings: BTreeMap<Vec<u8>, Vec<u8>>,
        decoding: Decoding,
    }

    struct Spy<'a> {
        instance: usize,
        calls: Rc<RefCell<Vec<Call>>>,
        encodings: BTreeMap<Vec<u8>, Vec<u8>>,
        decoding: Decoding,
        real: Box<dyn Codec<'a> + 'a>,
    }

    impl Factory for SpyFactory {
        fn make<'a>(
            &self,
            kind: CodecKind,
            dict: &[u8],
            max_input: usize,
        ) -> Box<dyn Codec<'a> + 'a> {
            assert!(dict.is_empty());
            assert_eq!(max_input, corpus::MAX_INPUT);
            let instance = self.instances.get();
            self.instances.set(instance + 1);
            Box::new(Spy {
                instance,
                calls: Rc::clone(&self.calls),
                encodings: self.encodings.clone(),
                decoding: self.decoding,
                real: RealCodecs.make(kind, dict, max_input),
            })
        }
    }

    impl<'a> Codec<'a> for Spy<'a> {
        fn kind(&self) -> CodecKind {
            self.real.kind()
        }

        fn encode(&mut self, input: &'a [u8]) -> Result<&[u8], String> {
            self.calls.borrow_mut().push(Call {
                instance: self.instance,
                op: Op::Encode,
                bytes: input.to_vec(),
            });
            match self.encodings.get(input) {
                Some(encoded) => Ok(encoded),
                None => self.real.encode(input),
            }
        }

        fn decode(&mut self, payload: &[u8], out: &mut [u8]) -> Result<usize, String> {
            self.calls.borrow_mut().push(Call {
                instance: self.instance,
                op: Op::Decode,
                bytes: payload.to_vec(),
            });
            match self.decoding {
                Decoding::Real => self.real.decode(payload, out),
                Decoding::WrongBytes => {
                    out.fill(0x20);
                    Ok(out.len())
                }
                Decoding::Short => Ok(out.len() - 1),
            }
        }
    }

    fn literal_row(key: Key, offset: u64, stored_len: u32, raw_len: u32) -> Vec<u8> {
        let mut row = vec![0; 36];
        row[..16].copy_from_slice(&key.hash);
        row[16] = key.class as u8;
        row[20..28].copy_from_slice(&offset.to_le_bytes());
        row[28..32].copy_from_slice(&stored_len.to_le_bytes());
        row[32..36].copy_from_slice(&raw_len.to_le_bytes());
        row
    }

    fn section_digest(image: &Image) -> blake3::Hash {
        let mut bytes = [19u64.to_le_bytes().as_slice(), b"m6-body.sections.v1"].concat();
        for (base, section) in [
            (image.index_base, &image.index),
            (image.data_base, &image.data),
        ] {
            bytes.extend(base.to_le_bytes());
            bytes.extend((section.len() as u64).to_le_bytes());
            bytes.extend(section);
        }
        blake3::hash(&bytes)
    }

    #[test]
    fn profile_refuses_changed_prepared_workload() {
        let profile = Workload::synthetic().unwrap();
        let (digest, result) = admitted(&profile, Policy::Raw).unwrap();
        assert_eq!(digest.to_hex().as_str(), WORKLOAD_PIN);
        let counts = result.counts;
        assert_eq!(
            (
                counts.body_occurrences,
                counts.distinct_body_keys,
                counts.prior_hits,
                counts.prior_body_keys,
                counts.new_body_keys
            ),
            (48, 43, 3, 2, 41),
        );
        assert_eq!(
            (counts.fingerprint_references, counts.new_fingerprint_keys),
            (2, 1)
        );
        assert_eq!(counts.new_fingerprint_raw_bytes, 20);
        assert_eq!(result.prior.audit()["row_count"], 2);
        assert_eq!(result.fresh.audit()["row_count"], 42);
        assert_eq!(profile.bytes(Source::body(17)).unwrap().len(), 65_536);
        assert_eq!(
            profile.bytes(Source::body(42)).unwrap(),
            profile.bytes(Source::body(43)).unwrap()
        );

        let mut changed = profile.clone();
        changed.sources.get_mut(&Source::body(42)).unwrap()[0] ^= 1;
        assert!(
            admitted(&changed, Policy::Raw)
                .err()
                .is_some_and(|error| error.starts_with("workload digest mismatch")),
            "changed workload must fail its original digest pin"
        );
        let mut reordered = profile.clone();
        reordered.batch.swap(0, 1);
        assert!(
            admitted(&reordered, Policy::Lz4)
                .err()
                .is_some_and(|error| error.starts_with("workload digest mismatch")),
            "changed workload must fail its original digest pin"
        );

        let mut at_limit = vec![b'x'; 65_535];
        at_limit.extend_from_slice(b"\r\n");
        assert_eq!(normalize_body(&at_limit).unwrap().len(), 65_536);
        at_limit.push(b'x');
        assert!(normalize_body(&at_limit).is_err());
        assert_eq!(normalize_body(b"\r\r\nx\r").unwrap(), b"\r\nx\r");

        let repeated = Key::new(Class::Body, b"one");
        let mut blobs = BTreeMap::new();
        image::insert_blob(&mut blobs, repeated, b"one").unwrap();
        image::insert_blob(&mut blobs, repeated, b"one").unwrap();
        assert_eq!(
            image::insert_blob(&mut blobs, repeated, b"two").unwrap_err(),
            "unequal bytes at an equal key"
        );

        let same_bytes = workload(
            vec![EMPTY_FINGERPRINT.to_vec()],
            vec![EMPTY_FINGERPRINT.to_vec()],
            &[0],
        );
        let emitted = image::emit(&same_bytes, Policy::Raw, &RealCodecs).unwrap();
        let accepted = image::admit(&same_bytes, &emitted, Policy::Raw, &RealCodecs).unwrap();
        let body = &accepted.prior.audit()["rows"][0];
        let fingerprint = &accepted.fresh.audit()["rows"][0];
        assert_eq!(body["hash"], fingerprint["hash"]);
        assert_eq!(
            (body["class"].as_u64(), fingerprint["class"].as_u64()),
            (Some(1), Some(2))
        );

        let mut duplicate = profile.clone();
        duplicate.batch.push(Occurrence::Body(17));
        let base = image::emit(&profile, Policy::Raw, &RealCodecs).unwrap();
        let twice = image::emit(&duplicate, Policy::Raw, &RealCodecs).unwrap();
        image::admit(&duplicate, &twice, Policy::Raw, &RealCodecs).unwrap();
        assert_eq!(twice.references.len(), base.references.len() + 1);
        assert_eq!(twice.fresh.index, base.fresh.index);
        assert_eq!(twice.fresh.data, base.fresh.data);
    }

    #[test]
    fn image_charges_exact_section_bytes() {
        let shrink = vec![b'a'; 100];
        let tie = vec![b'b'; 128];
        let expansion = vec![b'c'; 64];
        let fingerprint = fingerprint_four_entries();
        let spy = SpyFactory {
            encodings: BTreeMap::from([
                (shrink.clone(), shrink_block()),
                (tie.clone(), vec![b'?'; 128]),
                (expansion.clone(), vec![b'?'; 70]),
            ]),
            ..SpyFactory::default()
        };
        for expand in [false, true] {
            let prior_body = vec![b'p'; 30];
            let mut bodies = vec![shrink.clone(), tie.clone(), prior_body.clone()];
            if expand {
                bodies.push(expansion.clone());
            }
            let mut workload = workload(bodies, vec![fingerprint.clone()], &[2]);
            workload
                .batch
                .extend([Occurrence::Body(0), Occurrence::Body(2)]);
            for policy in [Policy::Raw, Policy::Lz4] {
                spy.calls.borrow_mut().clear();
                spy.instances.set(0);
                let result = image::emit(&workload, policy, &spy).unwrap();
                let mut expected = BTreeMap::from([
                    (
                        Key::new(Class::Body, &shrink),
                        (
                            100u32,
                            if policy == Policy::Lz4 { 1 } else { 0 },
                            if policy == Policy::Lz4 {
                                shrink_block()
                            } else {
                                shrink.clone()
                            },
                        ),
                    ),
                    (Key::new(Class::Body, &tie), (128, 0, tie.clone())),
                    (
                        Key::new(Class::Fingerprint, &fingerprint),
                        (36, 0, fingerprint.clone()),
                    ),
                ]);
                if expand {
                    expected.insert(
                        Key::new(Class::Body, &expansion),
                        (64, 0, expansion.clone()),
                    );
                }

                let calls = spy.calls.borrow().clone();
                if policy == Policy::Raw {
                    assert!(calls.is_empty());
                    assert_eq!(spy.instances.get(), 0);
                } else {
                    assert_eq!(
                        calls[0],
                        Call {
                            instance: 0,
                            op: Op::Encode,
                            bytes: prior_body.clone()
                        }
                    );
                    let expected_calls: Vec<_> = expected
                        .iter()
                        .filter(|(key, _)| key.class == Class::Body)
                        .map(|(_, (n, codec, bytes))| Call {
                            instance: 1,
                            op: Op::Encode,
                            bytes: if *codec == 1 {
                                vec![b'a'; *n as usize]
                            } else {
                                bytes.clone()
                            },
                        })
                        .collect();
                    assert_eq!(calls[1..], expected_calls);
                }

                let accepted = image::admit(&workload, &result, policy, &spy).unwrap();
                let geometry = accepted.fresh.audit();
                let (index, data, total, base, gap) = match (policy, expand) {
                    (Policy::Raw, false) => (108, 267, 375, 4208, 4),
                    (Policy::Lz4, false) => (108, 227, 335, 4208, 4),
                    (Policy::Raw, true) => (144, 332, 476, 4240, 0),
                    (Policy::Lz4, true) => (144, 292, 436, 4240, 0),
                    (Policy::Zstd, _) => unreachable!(),
                };
                assert_eq!(
                    (
                        geometry["index_bytes"].as_u64(),
                        geometry["data_bytes"].as_u64(),
                        accepted.section_bytes(),
                        result.fresh.data_base,
                        geometry["gap"].as_u64()
                    ),
                    (Some(index), Some(data), total, base, Some(gap)),
                );
                assert_eq!(result.fresh.index_base, 4096);
                assert_eq!(geometry["row_count"], expected.len());
                let fallbacks = if policy == Policy::Lz4 {
                    1 + usize::from(expand)
                } else {
                    0
                };
                assert_eq!(geometry["fallback_rows"], fallbacks);
                let mut offset = base;
                let mut index_bytes = Vec::new();
                let mut data_bytes = Vec::new();
                for (key, (raw_len, codec, payload)) in expected {
                    let stored_len = 1 + payload.len() as u32;
                    index_bytes.extend(literal_row(key, offset, stored_len, raw_len));
                    data_bytes.push(codec);
                    data_bytes.extend(payload);
                    offset += u64::from(stored_len);
                }
                assert_eq!(result.fresh.index, index_bytes);
                assert_eq!(result.fresh.data, data_bytes);
                if policy == Policy::Lz4 {
                    let calls = spy.calls.borrow();
                    assert_eq!(spy.instances.get(), 4);
                    for (emitter, recheck) in [(0, 2), (1, 3)] {
                        let encodes = |instance| {
                            calls
                                .iter()
                                .filter(|c| c.instance == instance && c.op == Op::Encode)
                                .map(|c| c.bytes.clone())
                                .collect::<Vec<_>>()
                        };
                        assert_eq!(encodes(emitter), encodes(recheck));
                    }
                }
            }
        }
    }

    fn raw_image(file: u8, blobs: &BTreeMap<Key, &[u8]>) -> (Image, BTreeMap<Key, Location>) {
        let mut image = Image::new(blobs.len()).unwrap();
        let mut locations = BTreeMap::new();
        for (&key, &bytes) in blobs {
            locations.insert(key, image.push(file, key, bytes.len(), 0, bytes).unwrap());
        }
        (image, locations)
    }

    fn replace_span(emitted: &Emitted, codec: u8, payload: &[u8]) -> Emitted {
        let mut emitted = emitted.clone();
        assert_eq!(emitted.references.len(), 1);
        let at = emitted.references[0].location;
        let mut replacement = Image::new(1).unwrap();
        emitted.references[0].location = replacement
            .push(at.file, at.key, at.raw_len as usize, codec, payload)
            .unwrap();
        emitted.fresh = replacement;
        emitted
    }

    fn failure(
        workload: &Workload,
        emitted: &Emitted,
        policy: Policy,
        factory: &dyn Factory,
    ) -> String {
        image::admit(workload, emitted, policy, factory)
            .err()
            .expect("expected image admission failure")
    }

    #[test]
    fn admission_rejects_bad_rows_refs_and_same_length_bytes() {
        let original = workload(
            vec![vec![b'a'; 100], vec![b'b'; 128], b"fresh".to_vec()],
            vec![EMPTY_FINGERPRINT.to_vec()],
            &[0],
        );
        let raw = image::emit(&original, Policy::Raw, &RealCodecs).unwrap();
        let prior_key = Key::new(Class::Body, &original.sources[&Source::body(0)]);
        let exchange_key = Key::new(Class::Body, &original.sources[&Source::body(2)]);
        let raw_keys: BTreeMap<_, _> = original
            .sources
            .iter()
            .map(|(src, bytes)| (Key::new(src.class, bytes), bytes.as_slice()))
            .collect();
        let (mut original_prior, mut original_fresh) = (BTreeMap::new(), raw_keys.clone());
        original_prior.insert(prior_key, original_fresh.remove(&prior_key).unwrap());
        let mut swapped_fresh = original_fresh.clone();
        let exchanged = swapped_fresh.remove(&exchange_key).unwrap();
        swapped_fresh.insert(prior_key, original_prior[&prior_key]);
        let swapped_prior = BTreeMap::from([(exchange_key, exchanged)]);
        let (prior, mut locations) = raw_image(1, &swapped_prior);
        let (fresh, fresh_locations) = raw_image(2, &swapped_fresh);
        locations.extend(fresh_locations);
        let mut swapped = Emitted {
            prior,
            fresh,
            references: raw.references.clone(),
        };
        for reference in &mut swapped.references {
            reference.location = locations[&reference.location.key];
        }
        assert_eq!(swapped.prior.index.len(), raw.prior.index.len());
        assert_eq!(swapped.fresh.index.len(), raw.fresh.index.len());
        assert_ne!(
            swapped.fresh.index.len() + swapped.fresh.data.len(),
            raw.fresh.index.len() + raw.fresh.data.len()
        );
        assert_eq!(
            locations.keys().copied().collect::<Vec<_>>(),
            raw_keys.keys().copied().collect::<Vec<_>>()
        );
        for (file, image) in [(1, &swapped.prior), (2, &swapped.fresh)] {
            let audit = image::walk(image, file, Policy::Raw).unwrap();
            image::verify_payloads(image, &audit, &raw_keys, Policy::Raw, &RealCodecs).unwrap();
        }
        for reference in &swapped.references {
            let at = reference.location;
            let image = if at.file == 1 {
                &swapped.prior
            } else {
                &swapped.fresh
            };
            let row = literal_row(at.key, at.offset, at.stored_len, at.raw_len);
            assert!(
                image
                    .index
                    .as_chunks::<36>()
                    .0
                    .iter()
                    .any(|bytes| bytes.as_slice() == row)
            );
            assert_eq!(&image.payload(at).unwrap()[1..], raw_keys[&at.key]);
        }
        assert_eq!(
            failure(&original, &swapped, Policy::Raw, &RealCodecs),
            "file 1 key membership differs from workload"
        );

        let mut redirected = raw.clone();
        redirected.references[1] = redirected.references[2];
        assert_eq!(
            failure(&original, &redirected, Policy::Raw, &RealCodecs),
            "reference source binding differs from ordered batch"
        );
        let mut wrong_oid = raw.clone();
        wrong_oid.references[3].occurrence = Occurrence::Fingerprint {
            id: 0,
            oid: [0xff; 16],
        };
        assert_eq!(
            failure(&original, &wrong_oid, Policy::Raw, &RealCodecs),
            "reference source binding differs from ordered batch"
        );
        let mut missing = raw.clone();
        missing.references.pop();
        assert_eq!(
            failure(&original, &missing, Policy::Raw, &RealCodecs),
            "reference count differs from ordered batch"
        );
        let mut extra = raw.clone();
        extra.references.push(extra.references[0]);
        assert_eq!(
            failure(&original, &extra, Policy::Raw, &RealCodecs),
            "reference count differs from ordered batch"
        );

        for (field, value, reason) in [
            (16, 3, "unknown blob class"),
            (17, 1, "nonzero reserved row bytes"),
            (20, 0, "payload offset is not contiguous"),
            (28, 255, "payload outside data section"),
            (32, 255, "raw payload length differs from row"),
        ] {
            let mut corrupt = raw.clone();
            assert_ne!(corrupt.prior.index[field], value);
            corrupt.prior.index[field] = value;
            assert_eq!(
                failure(&original, &corrupt, Policy::Raw, &RealCodecs),
                reason
            );
        }
        let mut short_index = raw.clone();
        short_index.prior.index.pop();
        short_index.prior.data_base = 4136;
        assert_eq!(
            failure(&original, &short_index, Policy::Raw, &RealCodecs),
            "incomplete index row"
        );
        let mut bad_order = raw.clone();
        bad_order.fresh.index.copy_within(..16, 36);
        bad_order.fresh.index[52] = bad_order.fresh.index[16];
        assert_eq!(
            failure(&original, &bad_order, Policy::Raw, &RealCodecs),
            "index key order is not strictly increasing"
        );
        let mut extra_data = raw.clone();
        extra_data.fresh.data.push(0);
        assert_eq!(
            failure(&original, &extra_data, Policy::Raw, &RealCodecs),
            "section bytes differ from parsed row extents"
        );
        let overflowing = Location {
            offset: u64::MAX,
            stored_len: 1,
            ..raw.references[0].location
        };
        assert_eq!(
            raw.prior.payload(overflowing).unwrap_err(),
            "payload extent overflow"
        );
        if usize::BITS > 32 {
            let mut image = Image::new(1).unwrap();
            let too_long = usize::try_from(u64::from(u32::MAX) + 1).unwrap();
            assert_eq!(
                image.push(1, prior_key, too_long, 0, &[]).unwrap_err(),
                "raw byte length overflow"
            );
        }

        let mut changed = raw.clone();
        changed.prior.data[1] ^= 1;
        let hash_error = "reconstructed payload hash differs from row and reference";
        assert_eq!(
            failure(&original, &changed, Policy::Raw, &RealCodecs),
            hash_error
        );
        let mut changed_fingerprint = raw.clone();
        let at = raw.references[3].location;
        let offset = usize::try_from(at.offset - raw.fresh.data_base).unwrap();
        changed_fingerprint.fresh.data[offset + 1] ^= 1;
        assert_eq!(
            failure(&original, &changed_fingerprint, Policy::Raw, &RealCodecs),
            hash_error
        );
        let body = vec![b'a'; 100];
        let one = workload(vec![body.clone()], vec![], &[]);
        let spy = SpyFactory {
            encodings: BTreeMap::from([(body, shrink_block())]),
            ..SpyFactory::default()
        };
        let compressed = image::emit(&one, Policy::Lz4, &spy).unwrap();
        image::admit(&one, &compressed, Policy::Lz4, &spy).unwrap();
        let mut bad_reference = compressed.clone();
        bad_reference.references[0].occurrence = Occurrence::Body(1);
        spy.calls.borrow_mut().clear();
        let error = failure(&one, &bad_reference, Policy::Lz4, &spy);
        let calls: Vec<_> = spy.calls.borrow().iter().map(|call| call.op).collect();
        assert_eq!(
            (error.as_str(), calls.as_slice()),
            (
                "reference source binding differs from ordered batch",
                [].as_slice()
            ),
        );
        let wrong_decode = SpyFactory {
            decoding: Decoding::WrongBytes,
            ..SpyFactory::default()
        };
        assert_eq!(
            failure(&one, &compressed, Policy::Lz4, &wrong_decode),
            hash_error
        );
        let short_decode = SpyFactory {
            decoding: Decoding::Short,
            ..SpyFactory::default()
        };
        assert!(
            failure(&one, &compressed, Policy::Lz4, &short_decode)
                .contains("decoded 99 bytes of 100")
        );
        assert_eq!(
            wrong_decode
                .calls
                .borrow()
                .iter()
                .map(|c| c.op)
                .collect::<Vec<_>>(),
            [Op::Decode]
        );

        let mut bytes = fingerprint_four_entries();
        bytes[24..28].copy_from_slice(&13u32.to_le_bytes());
        let bad_sketch = workload(vec![], vec![bytes], &[]);
        let image = image::emit(&bad_sketch, Policy::Raw, &RealCodecs).unwrap();
        assert!(
            failure(&bad_sketch, &image, Policy::Raw, &RealCodecs)
                .starts_with("invalid fingerprint")
        );
        let empty_body = workload(vec![vec![]], vec![], &[]);
        let empty = image::emit(&empty_body, Policy::Lz4, &RealCodecs).unwrap();
        assert_eq!(empty.fresh.data, [0]);
        assert_eq!(
            image::admit(&empty_body, &empty, Policy::Lz4, &RealCodecs)
                .unwrap()
                .section_bytes(),
            37
        );
    }

    #[test]
    fn admission_enforces_the_requested_policy() {
        let shrink = vec![b'a'; 100];
        let one = workload(vec![shrink.clone()], vec![], &[]);
        let real_raw = image::emit(&one, Policy::Raw, &RealCodecs).unwrap();
        let spy = SpyFactory {
            encodings: BTreeMap::from([(shrink.clone(), shrink_block())]),
            ..SpyFactory::default()
        };
        let lz4 = image::emit(&one, Policy::Lz4, &spy).unwrap();
        assert_eq!(
            failure(&one, &real_raw, Policy::Lz4, &spy),
            "candidate policy requires the canonical compressed payload"
        );
        for policy in [Policy::Raw, Policy::Zstd] {
            assert_eq!(
                failure(&one, &lz4, policy, &RealCodecs),
                "codec not admitted for class and policy"
            );
        }
        let mut alternate = shrink_block();
        alternate[54] |= 0x0f;
        assert_eq!(image::lz4_block(&alternate, 100), Ok(60));
        let other_encoding = replace_span(&lz4, 1, &alternate);
        assert_eq!(
            failure(&one, &other_encoding, Policy::Lz4, &spy),
            "candidate policy requires the canonical compressed payload"
        );

        let tie = vec![b'a'; 16];
        let tie_bytes = exact_tie();
        let fallback = workload(vec![tie.clone()], vec![], &[]);
        let tie_spy = SpyFactory {
            encodings: BTreeMap::from([(tie, tie_bytes.clone())]),
            ..SpyFactory::default()
        };
        let lz4_tie = image::emit(&fallback, Policy::Lz4, &tie_spy).unwrap();
        assert_eq!(lz4_tie.fresh.data[0], 0);
        image::admit(&fallback, &lz4_tie, Policy::Lz4, &tie_spy).unwrap();
        let mut actual = [0; 16];
        assert_eq!(image::lz4_block(&tie_bytes, 16), Ok(16));
        assert_eq!(
            RealCodecs
                .make(CodecKind::Lz4, &[], corpus::MAX_INPUT)
                .decode(&tie_bytes, &mut actual)
                .unwrap(),
            16
        );
        assert_eq!(actual, [b'a'; 16]);
        let forced_tie = replace_span(&lz4_tie, 1, &tie_bytes);
        assert_eq!(
            failure(&fallback, &forced_tie, Policy::Lz4, &tie_spy),
            "compressed payload is not strictly shorter"
        );

        let invalid = SpyFactory {
            encodings: BTreeMap::from([(shrink, vec![])]),
            ..SpyFactory::default()
        };
        assert_eq!(
            image::emit(&one, Policy::Lz4, &invalid).unwrap_err(),
            "encoder returned no bytes for a nonempty body"
        );
        let fingerprint = workload(vec![], vec![EMPTY_FINGERPRINT.to_vec()], &[]);
        let raw_fingerprint = image::emit(&fingerprint, Policy::Raw, &RealCodecs).unwrap();
        let forced_fingerprint = replace_span(&raw_fingerprint, 1, &[0; 3]);
        assert_eq!(
            failure(&fingerprint, &forced_fingerprint, Policy::Lz4, &spy),
            "codec not admitted for class and policy"
        );
    }

    fn zstd_blocks(header: &[u8], blocks: &[(u32, u32, bool, usize)]) -> Vec<u8> {
        let mut bytes = vec![0x28, 0xb5, 0x2f, 0xfd];
        bytes.extend_from_slice(header);
        for &(kind, size, last, physical) in blocks {
            let block = (size << 3) | (kind << 1) | u32::from(last);
            bytes.extend_from_slice(&block.to_le_bytes()[..3]);
            bytes.extend(std::iter::repeat_n(b'a', physical));
        }
        bytes
    }

    #[test]
    fn framing_consumes_exactly_one_real_payload() {
        let synthetic = Workload::synthetic().unwrap();
        let max_body = vec![b'a'; corpus::MAX_INPUT];
        for (kind, policy) in [
            (CodecKind::Lz4, Policy::Lz4),
            (CodecKind::Zstd, Policy::Zstd),
        ] {
            let (_, admitted) = admitted(&synthetic, policy).unwrap();
            assert!(
                admitted.fresh.audit()["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["codec"] != 0)
            );
            let mut codec = RealCodecs.make(kind, &[], corpus::MAX_INPUT);
            let block = codec.encode(&max_body).unwrap().to_vec();
            assert!(block.len() < max_body.len());
            let framed = |bytes: &[u8]| match policy {
                Policy::Lz4 => image::lz4_block(bytes, max_body.len()),
                Policy::Zstd => image::zstd_frame(bytes, max_body.len()).map(|(len, _)| len),
                Policy::Raw => unreachable!(),
            };
            assert_eq!(framed(&block), Ok(block.len()));
            assert!(framed(&block[..block.len() - 1]).is_err());
            let mut suffixed = block.clone();
            suffixed.push(0);
            match policy {
                Policy::Lz4 => assert_eq!(framed(&suffixed), Err("truncated extent")),
                Policy::Zstd => assert_eq!(framed(&suffixed), Err("trailing bytes after frame")),
                Policy::Raw => unreachable!(),
            }
            if policy == Policy::Zstd {
                assert_eq!(
                    image::zstd_frame(&[block.as_slice(), &block].concat(), max_body.len()),
                    Err("trailing bytes after frame")
                );
            }
            let mut decoded = vec![0; max_body.len()];
            assert_eq!(codec.decode(&block, &mut decoded).unwrap(), max_body.len());
            assert_eq!(decoded, max_body);
        }

        let reference = shrink_block();
        assert_eq!(image::lz4_block(&reference, 100), Ok(60));
        let mut offset = reference.clone();
        offset[51] = 0;
        assert_eq!(image::lz4_block(&offset, 100), Err("invalid match offset"));
        offset[51] = 50;
        assert_eq!(image::lz4_block(&offset, 100), Err("invalid match offset"));
        assert_eq!(
            image::lz4_block(&[0xf0, 0xff], 100),
            Err("truncated length extension")
        );
        assert_eq!(
            image::lz4_block(&reference[..53], 100),
            Err("truncated length extension")
        );
        assert_eq!(image::lz4_block(&[0x1f, 42], 1), Ok(2));
        let bad_last_match = [0x10, b'a', 1, 0, 0x50, b'a', b'a', b'a', b'a', b'a'];
        assert_eq!(
            image::lz4_block(&bad_last_match, 10),
            Err("invalid terminal literal or last-match length")
        );

        for kind in [1, 0, 2] {
            let physical = |size| if kind == 1 { 1 } else { size as usize };
            let max_block = zstd_blocks(&[0, 0], &[(kind, 1024, true, physical(1024))]);
            let over_limit = zstd_blocks(&[0, 0], &[(kind, 1025, true, physical(1025))]);
            assert_eq!(
                image::zstd_frame(&max_block, 1024),
                Ok((max_block.len(), false))
            );
            assert_eq!(
                image::zstd_frame(&over_limit, 1025),
                Err("declared block size exceeds Block_Maximum_Size")
            );
            assert_eq!(
                image::zstd_frame(&max_block[..max_block.len() - 1], 1024),
                Err("truncated extent")
            );
        }

        let window_from_mantissa = zstd_blocks(&[0, 1], &[(1, 1152, true, 1)]);
        assert_eq!(
            image::zstd_frame(&window_from_mantissa, 1152),
            Ok((window_from_mantissa.len(), false))
        );
        let cap = zstd_blocks(&[0, 8 << 3], &[(1, 131_073, true, 1)]);
        assert_eq!(
            image::zstd_frame(&cap, 131_073),
            Err("declared block size exceeds Block_Maximum_Size")
        );
        let preceding = zstd_blocks(&[0, 0], &[(1, 1025, false, 1), (0, 1, true, 1)]);
        assert_eq!(
            image::zstd_frame(&preceding, 1025),
            Err("declared block size exceeds Block_Maximum_Size")
        );
        let single = zstd_blocks(&[0x20, 17], &[(1, 17, true, 1)]);
        let over_single = zstd_blocks(&[0x20, 17], &[(1, 18, true, 1)]);
        assert_eq!(image::zstd_frame(&single, 17), Ok((single.len(), false)));
        assert_eq!(
            image::zstd_frame(&single, 16),
            Err("frame content size differs from row")
        );
        assert_eq!(
            image::zstd_frame(&over_single, 17),
            Err("declared block size exceeds Block_Maximum_Size")
        );
        let biased = zstd_blocks(&[0x60, 1, 0], &[(1, 257, true, 1)]);
        assert_eq!(image::zstd_frame(&biased, 257), Ok((biased.len(), false)));
        for (descriptor, width) in [(1, 1), (2, 2), (3, 4)] {
            let mut header = vec![descriptor, 0];
            header.extend(std::iter::repeat_n(0, width));
            let dictionary_zero = zstd_blocks(&header, &[(1, 17, true, 1)]);
            assert_eq!(
                image::zstd_frame(&dictionary_zero, 17),
                Ok((dictionary_zero.len(), false))
            );
            header[2] = 1;
            let dictionary_one = zstd_blocks(&header, &[(1, 17, true, 1)]);
            assert_eq!(
                image::zstd_frame(&dictionary_one, 17),
                Err("nonzero dictionary ID")
            );
        }
        let mut skippable = single.clone();
        skippable[..4].copy_from_slice(&[0x50, 0x2a, 0x4d, 0x18]);
        assert_eq!(
            image::zstd_frame(&skippable, 17),
            Err("invalid frame magic")
        );
        let mut reserved = single.clone();
        reserved[4] |= 0x08;
        assert_eq!(image::zstd_frame(&reserved, 17), Err("reserved frame bit"));
        let reserved_block = zstd_blocks(&[0, 0], &[(3, 0, true, 0)]);
        assert_eq!(
            image::zstd_frame(&reserved_block, 17),
            Err("reserved block type")
        );
        let mut checksummed = zstd_blocks(&[0x04, 0], &[(1, 100, true, 1)]);
        assert_eq!(
            image::zstd_frame(&checksummed, 100),
            Err("truncated extent")
        );
        checksummed.extend([0; 4]);
        assert_eq!(
            image::zstd_frame(&checksummed, 100),
            Ok((checksummed.len(), true))
        );

        let mut lz4_suffix = reference;
        lz4_suffix.push(0);
        let mut zstd_suffix = zstd_blocks(&[0, 0], &[(1, 1024, true, 1)]);
        zstd_suffix.push(0);
        let oversized_rle = zstd_blocks(&[0, 0], &[(1, 1025, true, 1)]);
        for (policy, len, malformed, expected) in [
            (
                Policy::Lz4,
                100,
                lz4_suffix,
                "LZ4 framing: truncated extent",
            ),
            (
                Policy::Zstd,
                1024,
                zstd_suffix,
                "zstd framing: trailing bytes after frame",
            ),
            (
                Policy::Zstd,
                1025,
                oversized_rle,
                "zstd framing: declared block size exceeds Block_Maximum_Size",
            ),
            (
                Policy::Zstd,
                100,
                checksummed,
                "zstd framing: unexpected content checksum",
            ),
        ] {
            let one = workload(vec![vec![b'a'; len]], vec![], &[]);
            let raw = image::emit(&one, Policy::Raw, &RealCodecs).unwrap();
            let bad = replace_span(&raw, policy.codec().unwrap().0, &malformed);
            image::walk(&bad.fresh, 2, policy).unwrap();
            let spy = SpyFactory::default();
            let error = failure(&one, &bad, policy, &spy);
            let calls: Vec<_> = spy.calls.borrow().iter().map(|call| call.op).collect();
            assert_eq!(
                (error.as_str(), calls.as_slice()),
                (expected, [].as_slice())
            );
        }
    }

    fn no_spawn(_: &[OsString]) -> Result<u8, String> {
        panic!("this case should run entirely inside the driver")
    }

    fn call(
        args: &[&str],
        spawn: &mut dyn FnMut(&[OsString]) -> Result<u8, String>,
        out: &mut dyn Write,
    ) -> (u8, String) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let meter = FakeMeter::new(8_000_000_000);
        let mut steps = vec![60_000_000; 997];
        steps[0] = 1;
        let mut err = Vec::new();
        let code = cli(
            &args,
            System {
                meter: &meter,
                ticker: FakeTicker::stepping(&steps),
                runner: Canned::good(),
                spawn,
            },
            out,
            &mut err,
        );
        if args.iter().any(|arg| arg == "--smoke") {
            assert_eq!(meter.resets.load(Ordering::Relaxed), 0);
        }
        (code, String::from_utf8(err).unwrap())
    }

    fn geometries(bytes: &[u8]) -> Vec<Value> {
        std::str::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|line| {
                serde_json::from_str(line.strip_prefix("m6-body.geometry.v1 ").unwrap()).unwrap()
            })
            .collect()
    }

    struct BrokenOutput {
        on_flush: bool,
    }

    impl Write for BrokenOutput {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            if self.on_flush {
                Ok(data.len())
            } else {
                Err(std::io::Error::other("write failure"))
            }
        }

        fn flush(&mut self) -> std::io::Result<()> {
            assert!(self.on_flush);
            Err(std::io::Error::other("flush failure"))
        }
    }

    #[test]
    fn cli_default_roster_and_smoke_geometry() {
        let smoke = [&TEST_ARGS[..], &["--smoke"]].concat();
        let mut first = Vec::new();
        let mut again = Vec::new();
        for output in [&mut first, &mut again] {
            assert_eq!(
                call(&smoke, &mut no_spawn, output),
                (EXIT_DONE, String::new())
            );
        }
        assert_eq!(first, again);
        let output = geometries(&first);
        assert_eq!(
            output.len(),
            3,
            "default smoke must report all three policies"
        );
        let workload = Workload::synthetic().unwrap();
        for ((geometry, policy), name) in output
            .iter()
            .zip([Policy::Raw, Policy::Lz4, Policy::Zstd])
            .zip(NAMES)
        {
            assert_eq!(geometry["mode"], "smoke");
            assert_eq!(geometry["workload"], PROFILE);
            assert_eq!(geometry["workload_digest"], WORKLOAD_PIN);
            assert_eq!(geometry["policy"], policy.name());
            assert_eq!(name, format!("blob-image.{}.synthetic", policy.name()));
            assert_eq!(geometry["arm"], "blob-image");
            assert_eq!(geometry["unit"], Unit::Bytes.as_str());
            assert_eq!(geometry["counts"]["body_occurrences"], 48);
            assert_eq!(geometry["counts"]["fingerprint_references"], 2);
            let emitted = image::emit(&workload, policy, &RealCodecs).unwrap();
            let value = emitted.fresh.index.len() + emitted.fresh.data.len();
            assert_eq!(geometry["value"], value);
            for (file, image, rows, section) in [
                (1, emitted.prior, 2, "prior"),
                (2, emitted.fresh, 42, "new"),
            ] {
                let info = &geometry[section];
                assert_eq!(info["file"], file);
                assert_eq!(info["row_count"], rows);
                assert_eq!(
                    info["section_digest"],
                    section_digest(&image).to_hex().as_str()
                );
                assert_eq!(info["data_bytes"], image.data.len());
                let index_bytes: u32 = 36 * rows;
                assert_eq!(info["index_bytes"], index_bytes);
                assert_eq!(info["index_base"], 4096);
                let mut next = (4096 + index_bytes).next_multiple_of(8);
                assert_eq!(info["data_base"], next);
                assert_eq!(info["gap"], next - 4096 - index_bytes);
                for (bytes, row) in image
                    .index
                    .as_chunks::<36>()
                    .0
                    .iter()
                    .zip(info["rows"].as_array().unwrap())
                {
                    assert_eq!(row["offset"], next);
                    assert_eq!(row["class"], bytes[16]);
                    let stored = u32::from_le_bytes(bytes[28..32].try_into().unwrap());
                    let raw = u32::from_le_bytes(bytes[32..36].try_into().unwrap());
                    assert_eq!(row["stored_len"], stored);
                    assert_eq!(row["raw_len"], raw);
                    assert_eq!(
                        row["codec"],
                        image.data[next as usize - image.data_base as usize]
                    );
                    next += stored;
                }
                assert_eq!(u64::from(next), image.data_base + image.data.len() as u64);
                let digest = image.digest();
                let mut changed_byte = image.clone();
                changed_byte.data[0] ^= 1;
                let mut changed_base = image.clone();
                changed_base.data_base += 8;
                for alternate in [changed_byte, changed_base] {
                    assert_eq!(alternate.digest(), section_digest(&alternate));
                    assert_ne!(alternate.digest(), digest);
                }
            }
        }

        let selected = [&smoke[..], &["--quantity", NAMES[1]]].concat();
        let mut one = Vec::new();
        assert_eq!(
            call(&selected, &mut no_spawn, &mut one),
            (EXIT_DONE, String::new())
        );
        assert_eq!(geometries(&one), output[1..2]);
        for on_flush in [false, true] {
            let (code, message) = call(&selected, &mut no_spawn, &mut BrokenOutput { on_flush });
            assert_eq!(code, EXIT_FAILED);
            assert!(message.contains(if on_flush {
                "flush failure"
            } else {
                "write failure"
            }));
        }
        let dest = scratch_dir("m6-body-no-smoke-record");
        let dest = dest.join("records");
        let wrong_mode = [&selected[..], &["--out", dest.to_str().unwrap()]].concat();
        assert_eq!(
            call(&wrong_mode, &mut no_spawn, &mut Vec::new()).0,
            EXIT_USAGE
        );
        assert!(!dest.exists());

        let recording = [
            &TEST_ARGS[..],
            &[
                "--condition",
                "idle",
                "--host",
                "laptop",
                "--out",
                dest.to_str().unwrap(),
            ],
        ]
        .concat();
        let mut spawned = Vec::new();
        let mut spawn = |args: &[OsString]| {
            assert_eq!(args[args.len() - 2], "--quantity");
            spawned.push(args.last().unwrap().to_string_lossy().to_string());
            Ok(if spawned.len() == 2 {
                EXIT_USAGE
            } else {
                EXIT_DONE
            })
        };
        assert_eq!(
            call(&recording, &mut spawn, &mut Vec::new()),
            (EXIT_USAGE, String::new())
        );
        assert_eq!(spawned, NAMES);
        assert!(!dest.exists());
    }

    fn read_record(dir: &Path) -> (std::path::PathBuf, Vec<u8>, RunRecord) {
        let files = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        let [file] = files.as_slice() else {
            panic!("expected one record: {files:?}");
        };
        let raw = std::fs::read(file).unwrap();
        let json: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(json["schema"], "moirai-probes/run/1");
        let record = RunRecord::from_json(&json).unwrap();
        (file.clone(), raw, record)
    }

    #[test]
    fn record_readback_contains_the_verified_section_scalar() {
        let root = scratch_dir("m6-body-record");
        let load = root.join("synthetic.log");
        let header = json!({
            "schema": "moirai-probes/replay/1",
            "source": {"kind": "synthetic", "spec": "seconds=300,cpu=50"},
            "interval_ms": 1000, "sample_ms": 1000, "started": 0,
        });
        std::fs::write(&load, format!("{header}\n")).unwrap();
        let workload = Workload::synthetic().unwrap();
        for (quantity, policy) in NAMES
            .into_iter()
            .zip([Policy::Raw, Policy::Lz4, Policy::Zstd])
        {
            for condition in ["idle", "synthetic"] {
                let dest = root.join(format!("{quantity}-{condition}"));
                let mut opts = [
                    &TEST_ARGS[..],
                    &[
                        "--host",
                        "laptop",
                        "--condition",
                        condition,
                        "--quantity",
                        quantity,
                        "--out",
                        dest.to_str().unwrap(),
                    ],
                ]
                .concat();
                if condition == "synthetic" {
                    opts.extend(["--load-log", load.to_str().unwrap()]);
                }
                let (code, err) = call(&opts, &mut no_spawn, &mut BrokenOutput { on_flush: false });
                assert_eq!(code, EXIT_DONE, "{err}");
                assert!(err.is_empty(), "{err}");
                let (file, raw, record) = read_record(&dest);
                assert_eq!(
                    (record.measurement, record.quantity.as_str()),
                    (6, quantity)
                );
                let filename = record.raw_file_name().unwrap();
                assert_eq!(file.file_name().unwrap(), filename.as_str());
                assert_eq!(
                    (
                        record.commit.as_str(),
                        record.toolchain.as_str(),
                        record.host.kind
                    ),
                    (COMMIT, TOOLCHAIN, HostKind::Laptop)
                );
                let expected_condition = if condition == "idle" {
                    Condition::Idle
                } else {
                    Condition::Synthetic {
                        description:
                            "moirai-probes-bin loadgen, synthetic profile seconds=300,cpu=50".into(),
                    }
                };
                assert_eq!(record.condition, expected_condition);
                assert!(record.valid(), "{:?}", record.disqualifications());
                assert!(record.reasons.is_empty());
                assert_eq!(record.load_replay_valid, None);
                assert_eq!(record.arms.len(), 1);
                let arm = &record.arms[0];
                assert_eq!((arm.name.as_str(), arm.unit), ("blob-image", Unit::Bytes));
                let emitted = image::emit(&workload, policy, &RealCodecs).unwrap();
                let bytes = (emitted.fresh.index.len() + emitted.fresh.data.len()) as u64;
                assert!(!arm.reps.is_empty());
                for repeat in &arm.reps {
                    let samples = repeat.samples.as_ref().unwrap();
                    assert!(!samples.is_empty());
                    assert!(
                        samples.iter().all(|&sample| sample == bytes),
                        "MP samples must equal {bytes} admitted section bytes"
                    );
                }
                let collision = driver::write_record(&record, &dest).unwrap_err();
                assert_eq!(collision.kind(), std::io::ErrorKind::AlreadyExists);
                assert_eq!(std::fs::read(&file).unwrap(), raw);
            }
        }
        assert_eq!(
            call(
                &[
                    &TEST_ARGS[..],
                    &[
                        "--host",
                        "laptop",
                        "--condition",
                        "loaded",
                        "--quantity",
                        NAMES[0],
                        "--out",
                        root.to_str().unwrap(),
                        "--load-log",
                        load.to_str().unwrap()
                    ]
                ]
                .concat(),
                &mut no_spawn,
                &mut Vec::new()
            )
            .0,
            EXIT_USAGE,
        );
    }

    #[test]
    fn wrapper_registers_standalone_body_driver() {
        let manifest = include_str!("../../moirai-probes-bin/Cargo.toml");
        let expected = ["m6", "m6-hist", "m6-body"];
        let own_bins: Vec<_> = manifest
            .split("[[bin]]")
            .skip(1)
            .filter_map(|block| {
                let name = block
                    .lines()
                    .find_map(|line| line.strip_prefix("name = \""))?
                    .strip_suffix('"')?;
                if !expected.contains(&name) {
                    return None;
                }
                let path = block
                    .lines()
                    .find_map(|line| line.strip_prefix("path = \""))?
                    .strip_suffix('"')?;
                assert!(block.lines().any(|line| line == "test = false"));
                assert!(block.lines().any(|line| line == "bench = false"));
                Some((name, path))
            })
            .collect();
        assert_eq!(
            own_bins,
            [
                ("m6", "src/bin/m6.rs"),
                ("m6-hist", "src/bin/m6-hist.rs"),
                ("m6-body", "src/bin/m6-body.rs"),
            ],
            "standalone body driver registration"
        );
    }
}
