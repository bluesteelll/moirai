//! WP-54's resident direct-reference fetch over admitted synthetic sealed-body images.
//!
//! One operation verifies 48 references in their original order, including repeats. Results are nanoseconds per
//! 48-reference sweep. With batch k > 1, each sample is the integral mean of k sweeps and percentiles describe
//! those means. Compare policy percentiles within a common recorded k for otherwise matching runs.

use super::image::{self, Admitted, Emitted, Image, Location};
use super::{Class, Key, Occurrence, PROFILE, Policy, System, Workload, hash_counted};
use crate::arm::{Arm, ArmError, Ticker, TimedFn};
use crate::host::{CommandRunner, HostKind};
use crate::m1::driver::{self, Args, EXIT_DONE, EXIT_FAILED, EXIT_USAGE};
use crate::m6::{MEASUREMENT, RealCodecs, corpus::MAX_INPUT};
use crate::run::{Context, RunSpec, measure};
use moirai_vfs::Meter;
use ruzstd::decoding::FrameDecoder;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::hint::black_box;
use std::io::Write;
use std::path::Path;

const DRIVER: &str = "m6-body-fetch";
const GEOMETRY_TAG: &str = "m6-body-fetch.geometry.v1";
const TRACE_TAG: &[u8] = b"m6-body-fetch.trace.v1";
const ARM_NAME: &str = "blob-fetch-sweep";
const SWEEP_LEN: usize = 48;
const QUANTITIES: [(Policy, &str); 3] = [
    (Policy::Raw, "blob-fetch.raw.resident"),
    (Policy::Lz4, "blob-fetch.lz4.resident"),
    (Policy::Zstd, "blob-fetch.zstd.resident"),
];

struct Prepared {
    images: Emitted,
    geometry: Value,
}

impl Prepared {
    fn synthetic(policy: Policy) -> Result<Self, String> {
        let workload = Workload::synthetic()?;
        let digest = workload.check_digest()?;
        let mut images = image::emit(&workload, policy, &RealCodecs)?;
        let admitted = image::admit(&workload, &images, policy, &RealCodecs)?;
        images
            .references
            .retain(|reference| matches!(reference.occurrence, Occurrence::Body(_)));
        let geometry = preparation_geometry(&images, &admitted, policy, digest)?;
        #[cfg(test)]
        tests::admitted(&images, &admitted);
        Ok(Self { images, geometry })
    }
}

#[derive(Default)]
struct CodecTally {
    occurrences: usize,
    raw_bytes: u64,
    stored_bytes: u64,
}

impl CodecTally {
    fn add(&mut self, location: Location) {
        self.occurrences += 1;
        self.raw_bytes += u64::from(location.raw_len);
        self.stored_bytes += u64::from(location.stored_len);
    }

    fn audit(&self) -> Value {
        json!({
            "occurrences": self.occurrences,
            "raw_bytes": self.raw_bytes,
            "stored_bytes": self.stored_bytes,
        })
    }
}

fn preparation_geometry(
    images: &Emitted,
    admitted: &Admitted,
    policy: Policy,
    digest: blake3::Hash,
) -> Result<Value, String> {
    if images.references.len() != SWEEP_LEN {
        return Err("resident body trace is not 48 references".into());
    }
    let mut trace = blake3::Hasher::new();
    hash_counted(&mut trace, TRACE_TAG);
    trace.update(&(SWEEP_LEN as u64).to_le_bytes());
    let mut total = CodecTally::default();
    let mut by_codec: [CodecTally; 4] = std::array::from_fn(|_| CodecTally::default());
    let mut prior_hits = 0;
    let mut max_raw_len = 0;
    for (ordinal, (reference, id)) in images
        .references
        .iter()
        .zip((0u32..44).chain([17, 3, 41, 0]))
        .enumerate()
    {
        let at = reference.location;
        if reference.occurrence != Occurrence::Body(id) || at.key.class != Class::Body {
            return Err("resident body trace differs from admitted occurrence order".into());
        }
        let image = images
            .image_for(at.file)
            .ok_or("invalid admitted body file")?;
        let &flag = image
            .payload(at)?
            .first()
            .ok_or("missing admitted codec byte")?;
        by_codec
            .get_mut(usize::from(flag))
            .ok_or("invalid admitted codec byte")?
            .add(at);
        total.add(at);
        prior_hits += usize::from(std::ptr::eq(image, &images.prior));
        max_raw_len = max_raw_len.max(at.raw_len as usize);
        trace.update(&(ordinal as u32).to_le_bytes());
        trace.update(&id.to_le_bytes());
        trace.update(&[at.file]);
        trace.update(&at.key.hash);
        trace.update(&at.raw_len.to_le_bytes());
    }
    if prior_hits != 3 || max_raw_len != MAX_INPUT {
        return Err(
            "resident body trace differs from admitted prior or maximum-length geometry".into(),
        );
    }
    let image_geometry = |image: &Image, section_bytes| {
        json!({
            "index_bytes": image.index.len(),
            "data_bytes": image.data.len(),
            "section_bytes": section_bytes,
            "section_digest": image.digest().to_hex().as_str(),
        })
    };
    Ok(json!({
        "measurement": MEASUREMENT,
        "workload": PROFILE,
        "workload_digest": digest.to_hex().as_str(),
        "trace_digest": trace.finalize().to_hex().as_str(),
        "policy": policy.name(),
        "arm": ARM_NAME,
        "unit": "ns",
        "operation": "48-reference sweep",
        "occurrences_per_sweep": SWEEP_LEN,
        "prior_hits": prior_hits,
        "max_raw_len": max_raw_len,
        "raw_bytes_per_sweep": total.raw_bytes,
        "stored_bytes_per_sweep": total.stored_bytes,
        "codecs": {
            "raw": by_codec[0].audit(),
            "lz4": by_codec[1].audit(),
            "zstd": by_codec[3].audit(),
        },
        "scratch_bytes": scratch_bytes(policy),
        "prior": image_geometry(&images.prior, admitted.prior.section_bytes()),
        "new": image_geometry(&images.fresh, admitted.fresh.section_bytes()),
    }))
}

fn scratch_bytes(policy: Policy) -> usize {
    if policy == Policy::Raw { 0 } else { MAX_INPUT }
}

struct Scratch {
    out: Vec<u8>,
    zstd: Option<FrameDecoder>,
}

impl Scratch {
    fn new(policy: Policy) -> Self {
        Self {
            out: vec![0; scratch_bytes(policy)],
            zstd: (policy == Policy::Zstd).then(FrameDecoder::new),
        }
    }

    fn decode(&mut self, flag: u8, input: &[u8], raw_len: usize) -> Result<&[u8], ArmError> {
        let out = self
            .out
            .get_mut(..raw_len)
            .ok_or_else(|| ArmError("decode scratch is too small".into()))?;
        let written = match flag {
            1 => {
                let written = lz4_flex::block::decompress_into(input, out);
                #[cfg(test)]
                tests::decoded(1, input, out, written.as_ref().ok().copied());
                written.map_err(|e| ArmError(e.to_string()))?
            }
            3 => {
                let decoder = self
                    .zstd
                    .as_mut()
                    .ok_or_else(|| ArmError("missing Zstd decoder".into()))?;
                let written = decoder.decode_all(input, out);
                #[cfg(test)]
                tests::decoded(3, input, out, written.as_ref().ok().copied());
                written.map_err(|e| ArmError(e.to_string()))?
            }
            _ => return Err(ArmError("unexpected decode flag".into())),
        };
        if written != raw_len {
            return Err(ArmError(
                "decoded length differs from body reference".into(),
            ));
        }
        Ok(out)
    }
}

fn fetch_one(
    images: &Emitted,
    at: Location,
    policy: Policy,
    scratch: &mut Scratch,
) -> Result<[u8; 16], ArmError> {
    let (images, at, policy) = black_box((images, at, policy));
    if at.key.class != Class::Body {
        return Err(ArmError("direct fetch requires a body reference".into()));
    }
    let image = images
        .image_for(at.file)
        .ok_or_else(|| ArmError("unknown body file".into()))?;
    let raw_len = at.raw_len as usize;
    if raw_len > MAX_INPUT {
        return Err(ArmError("body reference exceeds raw length limit".into()));
    }
    let tagged = black_box(image.payload(at).map_err(ArmError)?);
    let (&flag, stored) = tagged
        .split_first()
        .ok_or_else(|| ArmError("missing codec byte".into()))?;
    #[cfg(test)]
    tests::selected(at, &image.data, tagged, flag);
    let raw = if flag == 0 {
        if stored.len() != raw_len {
            return Err(ArmError(
                "raw payload length differs from body reference".into(),
            ));
        }
        stored
    } else {
        if policy.codec().map(|(allowed, _)| allowed) != Some(flag) {
            return Err(ArmError("codec not admitted for body fetch policy".into()));
        }
        if stored.len() >= raw_len {
            return Err(ArmError(
                "compressed payload is not strictly shorter".into(),
            ));
        }
        scratch.decode(flag, stored, raw_len)?
    };
    let raw = black_box(raw);
    let computed = black_box(Key::new(Class::Body, raw).hash);
    let same_key = computed == at.key.hash;
    #[cfg(test)]
    tests::hashed(raw, at.key.hash, computed, same_key);
    if !same_key {
        return Err(ArmError("body hash differs from reference".into()));
    }
    Ok(computed)
}

fn sweep(images: &Emitted, policy: Policy, scratch: &mut Scratch) -> Result<[u8; 16], ArmError> {
    let mut last = None;
    for reference in &images.references {
        #[cfg(test)]
        tests::occurrence(&images.references, reference);
        last = Some(fetch_one(images, reference.location, policy, scratch)?);
    }
    last.ok_or_else(|| ArmError("empty body fetch sweep".into()))
}

fn arm<'a, T: Ticker + 'a>(images: &'a Emitted, policy: Policy, ticker: T) -> impl Arm + 'a {
    let mut scratch = Scratch::new(policy);
    TimedFn::new(ARM_NAME, ticker, move || {
        sweep(images, policy, &mut scratch)
    })
}

fn usage(out: &mut dyn Write) {
    let _ = write!(out, "usage: m6-body-fetch --host laptop|hosted --condition idle|loaded|synthetic [--load-log <file>]
          [--quantity <name>] --commit <sha> --toolchain <text> --out <directory>
       m6-body-fetch --smoke [--quantity <name>] --commit <sha> --toolchain <text>
       m6-body-fetch --help
Quantities in run order (ns per 48-reference sweep):
");
    for (_, name) in QUANTITIES {
        let _ = writeln!(out, "  {name}");
    }
}

fn write_geometry(out: &mut dyn Write, geometry: &Value) -> Result<(), String> {
    writeln!(out, "{GEOMETRY_TAG} {geometry}")
        .and_then(|()| out.flush())
        .map_err(|e| format!("writing fetch geometry: {e}"))
}

fn smoke_one<T: Ticker>(
    policy: Policy,
    name: &str,
    ticker: T,
    out: &mut dyn Write,
) -> Result<(), String> {
    let Prepared {
        images,
        mut geometry,
    } = Prepared::synthetic(policy)?;
    let mut arm = arm(&images, policy, ticker);
    arm.begin_block(1).map_err(|e| e.to_string())?;
    arm.sample().map_err(|e| e.to_string())?;
    geometry["mode"] = json!("smoke");
    geometry["quantity"] = json!(name);
    geometry["batch"] = json!(1);
    write_geometry(out, &geometry)
}

fn run_one<M: Meter, T: Ticker + Clone, R: CommandRunner>(
    sys: System<'_, M, T, R>,
    args: &Args,
    (policy, name): (Policy, &str),
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let fail = |err: &mut dyn Write, code, error: String| {
        let _ = writeln!(err, "{DRIVER} {name}: {error}");
        code
    };
    let condition = match driver::condition(args) {
        Ok(condition) => condition,
        Err((code, e)) => return fail(err, code, e),
    };
    let Prepared {
        images,
        mut geometry,
    } = match Prepared::synthetic(policy) {
        Ok(prepared) => prepared,
        Err(e) => return fail(err, EXIT_FAILED, e),
    };
    let spec = RunSpec {
        measurement: MEASUREMENT,
        quantity: name.to_string(),
        condition,
        min_tier: None,
    };
    let mut arm = arm(&images, policy, sys.ticker.clone());
    let mut ctx = Context {
        meter: sys.meter,
        ticker: sys.ticker,
        runner: sys.runner,
        host: args.host.unwrap_or(HostKind::Laptop),
        toolchain: args.toolchain.clone().unwrap_or_default(),
        commit: args.commit.clone().unwrap_or_default(),
    };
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
        &format!("{DRIVER} {name}"),
    );
    let filename = match record.raw_file_name() {
        Ok(filename) => filename,
        Err(e) => return fail(err, EXIT_FAILED, e),
    };
    geometry["mode"] = json!("record");
    geometry["quantity"] = json!(name);
    geometry["batch"] = json!(arm.batch());
    geometry["record"] = json!({
        "file": filename,
        "condition": record.condition.to_json(),
        "commit": record.commit,
        "toolchain": record.toolchain,
        "started": record.started,
    });
    if let Err(e) = write_geometry(out, &geometry) {
        return fail(err, EXIT_FAILED, e);
    }
    let dir = args.out.as_deref().unwrap_or_else(|| Path::new("."));
    match driver::write_record(&record, dir) {
        Ok(_) => EXIT_DONE,
        Err(e) => fail(
            err,
            EXIT_FAILED,
            format!("the record could not be written: {e}"),
        ),
    }
}

/// Runs the standalone resident fetch driver with arguments excluding the executable name.
pub fn cli<M: Meter, T: Ticker + Clone, R: CommandRunner>(
    args: &[OsString],
    sys: System<'_, M, T, R>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let names = QUANTITIES.map(|(_, name)| name);
    let parsed = match driver::parse(args, &names) {
        Ok(parsed) => parsed,
        Err(e) => {
            let _ = writeln!(err, "{DRIVER}: {e}");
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
        let mut code = EXIT_DONE;
        for &(policy, name) in selected.map_or(QUANTITIES.as_slice(), std::slice::from_ref) {
            if let Err(e) = smoke_one(policy, name, sys.ticker.clone(), out) {
                let _ = writeln!(err, "{DRIVER} smoke {name}: {e}");
                code = EXIT_FAILED;
            }
        }
        return code;
    }
    if let Some(&quantity) = selected {
        return run_one(sys, &parsed, quantity, out, err);
    }
    driver::each_in_own_process(args, &names, sys.spawn, out, err, DRIVER)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arm::RESOLUTION_READINGS;
    use crate::condition::Condition;
    use crate::host::{SystemCommand, tests::Canned};
    use crate::m6::Factory;
    use crate::record::RunRecord;
    use crate::run::PILOT_SAMPLES;
    use crate::testkit::{FakeMeter, scratch_dir};
    use crate::tier::Tier;
    use crate::units::{SEC, Unit};
    use std::cell::{Cell, RefCell};
    use std::fmt::Debug;
    use std::rc::Rc;
    use std::sync::atomic::Ordering;

    const NAMES: [&str; 3] = [
        "blob-fetch.raw.resident",
        "blob-fetch.lz4.resident",
        "blob-fetch.zstd.resident",
    ];
    const SECTIONS: [u64; 3] = [220_754, 141_891, 107_872];
    const COMMIT: &str = "c0ffee";
    const TOOLCHAIN: &str = "rustc 1.98.1";
    const META: [&str; 4] = ["--commit", COMMIT, "--toolchain", TOOLCHAIN];

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Address {
        start: usize,
        len: usize,
    }

    impl Address {
        fn of(bytes: &[u8]) -> Self {
            Self {
                start: bytes.as_ptr() as usize,
                len: bytes.len(),
            }
        }

        fn after_tag(self) -> Self {
            Self {
                start: self.start + 1,
                len: self.len - 1,
            }
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Extent {
        at: Location,
        buffer: Address,
        tagged: Address,
        flag: u8,
    }

    #[derive(Default)]
    struct Watch {
        expected: Vec<Extent>,
        image_digests: [String; 2],
        expected_mix: [usize; 4],
        seen_mix: [usize; 4],
        extent: Option<Extent>,
        output: Option<Address>,
        in_clock: bool,
        references: usize,
        sweeps: usize,
        sweeps_per_sample: usize,
        samples: usize,
        first_mismatch: Option<String>,
    }

    impl Watch {
        fn compare<T: Debug + PartialEq>(&mut self, step: &str, observed: T, expected: T) {
            if self.first_mismatch.is_none() && observed != expected {
                self.first_mismatch = Some(format!(
                    "in-clock {step} at sample {} occurrence {}: observed {observed:?}, expected {expected:?}",
                    self.samples, self.references,
                ));
            }
        }

        fn next(&self) -> Extent {
            self.expected[self.references % SWEEP_LEN]
        }
    }

    thread_local! {
        static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
    }

    fn observe(f: impl FnOnce(&mut Watch)) {
        WATCH.with_borrow_mut(|watch| {
            if let Some(watch) = watch {
                f(watch);
            }
        });
    }

    fn witness<T>(sweeps_per_sample: usize, run: impl FnOnce() -> T) -> (T, Watch) {
        assert!(
            WATCH
                .replace(Some(Watch {
                    sweeps_per_sample,
                    ..Watch::default()
                }))
                .is_none()
        );
        let result = run();
        (result, WATCH.take().unwrap())
    }

    // Resolve from the validated rows and original live buffers without the timed selector, slicer or decoder.
    fn expected_table(images: &Emitted, admitted: &Admitted) -> (Vec<Extent>, [String; 2]) {
        let prior = admitted.prior.audit();
        let fresh = admitted.fresh.audit();
        let digests =
            [&prior, &fresh].map(|audit| audit["section_digest"].as_str().unwrap().into());
        let expected = images
            .references
            .iter()
            .map(|reference| {
                let at = reference.location;
                let (image, audit) = if prior["file"] == at.file {
                    (&images.prior, &prior)
                } else {
                    assert_eq!(fresh["file"], at.file);
                    (&images.fresh, &fresh)
                };
                let row = audit["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["offset"] == at.offset)
                    .unwrap();
                let offset = row["offset"].as_u64().unwrap();
                let len = row["stored_len"].as_u64().unwrap() as usize;
                let relative = (offset - audit["data_base"].as_u64().unwrap()) as usize;
                let tagged = &image.data[relative..relative + len];
                assert_eq!(row["class"], Class::Body as u8);
                assert_eq!(row["raw_len"], at.raw_len);
                assert_eq!(len, at.stored_len as usize);
                assert_eq!(row["codec"], tagged[0]);
                Extent {
                    at,
                    buffer: Address::of(&image.data),
                    tagged: Address::of(tagged),
                    flag: tagged[0],
                }
            })
            .collect();
        (expected, digests)
    }

    pub(super) fn admitted(images: &Emitted, admitted: &Admitted) {
        observe(|watch| {
            let (expected, digests) = expected_table(images, admitted);
            watch.expected_mix = [0; 4];
            for extent in &expected {
                watch.expected_mix[usize::from(extent.flag)] += 1;
            }
            watch.expected = expected;
            watch.image_digests = digests;
        });
    }

    pub(super) fn occurrence(trace: &[image::Reference], reference: &image::Reference) {
        let ordinal = (std::ptr::from_ref(reference).addr() - trace.as_ptr().addr())
            / size_of::<image::Reference>();
        observe(|watch| {
            watch.compare("occurrence clock", watch.in_clock, true);
            watch.compare("body ordinal", ordinal, watch.references % SWEEP_LEN);
            watch.compare("previous extent", watch.extent, None);
            watch.compare("previous decoder output", watch.output, None);
        });
    }

    pub(super) fn selected(at: Location, buffer: &[u8], tagged: &[u8], flag: u8) {
        observe(|watch| {
            let extent = Extent {
                at,
                buffer: Address::of(buffer),
                tagged: Address::of(tagged),
                flag,
            };
            watch.compare("resident image and checked extent", extent, watch.next());
            watch.extent = Some(extent);
        });
    }

    pub(super) fn decoded(flag: u8, input: &[u8], output: &[u8], written: Option<usize>) {
        observe(|watch| {
            let expected = watch.next();
            watch.compare("decoder clock", watch.in_clock, true);
            watch.compare("backend", flag, expected.flag);
            watch.compare(
                "decoder source",
                Address::of(input),
                expected.tagged.after_tag(),
            );
            watch.compare(
                "decoder destination length",
                output.len(),
                expected.at.raw_len as usize,
            );
            watch.compare(
                "decoded length",
                written,
                Some(expected.at.raw_len as usize),
            );
            watch.compare("duplicate decoder call", watch.output, None);
            watch.output = Some(Address::of(output));
        });
    }

    pub(super) fn hashed(raw: &[u8], key: [u8; 16], computed: [u8; 16], accepted: bool) {
        observe(|watch| {
            let expected = watch.next();
            watch.compare("hash clock", watch.in_clock, true);
            let output = watch.output.take();
            let expected_raw = if expected.flag == 0 {
                watch.compare("decoder called for a raw body", output, None);
                Some(expected.tagged.after_tag())
            } else {
                output
            };
            watch.compare("hashed slice", Some(Address::of(raw)), expected_raw);
            watch.compare("compared key", key, expected.at.key.hash);
            watch.compare("computed hash", computed, expected.at.key.hash);
            watch.compare("body-key check", accepted, true);
            if let Some(extent) = watch.extent.take() {
                watch.seen_mix[usize::from(extent.flag)] += 1;
            }
            watch.references += 1;
            if watch.references % SWEEP_LEN == 0 {
                watch.compare("sweep codec tally", watch.seen_mix, watch.expected_mix);
                watch.seen_mix = [0; 4];
                watch.sweeps += 1;
            }
        });
    }

    // The CLI clones the clock for the arm. Give that copy a distinct counter and span so exact start/stop
    // intervals and MP's independent resolution reads are visible without adding a clock to the reader.
    struct Clock {
        arm: bool,
        span: u64,
        now: u64,
        arm_reads: Rc<Cell<usize>>,
        framework_reads: Rc<Cell<usize>>,
    }

    impl Clock {
        fn new(span: u64) -> Self {
            Self {
                arm: false,
                span,
                now: 0,
                arm_reads: Rc::default(),
                framework_reads: Rc::default(),
            }
        }
    }

    impl Clone for Clock {
        fn clone(&self) -> Self {
            assert!(!self.arm);
            Self {
                arm: true,
                arm_reads: self.arm_reads.clone(),
                framework_reads: self.framework_reads.clone(),
                ..Self::new(self.span)
            }
        }
    }

    impl Ticker for Clock {
        fn now_ns(&mut self) -> u64 {
            let now = self.now;
            if self.arm {
                self.arm_reads.set(self.arm_reads.get() + 1);
                self.now += self.span;
                observe(|watch| {
                    if watch.in_clock {
                        watch.compare(
                            "references per sample",
                            watch.references,
                            watch.sweeps_per_sample * SWEEP_LEN,
                        );
                        watch.compare("unfinished extent", watch.extent, None);
                        watch.samples += 1;
                    } else {
                        watch.references = 0;
                    }
                    watch.in_clock = !watch.in_clock;
                });
            } else {
                self.framework_reads.set(self.framework_reads.get() + 1);
                self.now += 1;
                observe(|watch| {
                    watch.compare("framework clock within sample", watch.in_clock, false)
                });
            }
            now
        }
    }

    fn codec_tally(geometry: &Value, expected: &[Extent]) {
        for (flag, label) in [(0, "raw"), (1, "lz4"), (3, "zstd")] {
            let mut tally = CodecTally::default();
            for extent in expected.iter().filter(|extent| extent.flag == flag) {
                tally.add(extent.at);
            }
            assert_eq!(geometry["codecs"][label], tally.audit());
        }
    }

    #[test]
    fn resident_trace_matches_all_three_admitted_images() {
        let workload = Workload::synthetic().unwrap();
        let ids = (0u32..44).chain([17, 3, 41, 0]).collect::<Vec<_>>();
        let mut common = blake3::Hasher::new();
        common.update(&22u64.to_le_bytes());
        common.update(b"m6-body-fetch.trace.v1");
        common.update(&48u64.to_le_bytes());
        for (ordinal, &id) in ids.iter().enumerate() {
            let source = super::super::Source::body(id);
            let bytes = workload.bytes(source).unwrap();
            common.update(&(ordinal as u32).to_le_bytes());
            common.update(&id.to_le_bytes());
            common.update(&[if id < 2 { 1 } else { 2 }]);
            common.update(&blake3::hash(bytes).as_bytes()[..16]);
            common.update(&(bytes.len() as u32).to_le_bytes());
        }
        let common = common.finalize();
        for ((policy, _), fresh_bytes) in QUANTITIES.into_iter().zip(SECTIONS) {
            let (prepared, watch) = witness(1, || Prepared::synthetic(policy).unwrap());
            let geometry = &prepared.geometry;
            let references = &prepared.images.references;
            assert_eq!(references.len(), 48);
            assert!(
                references
                    .iter()
                    .map(|r| r.occurrence)
                    .eq(ids.iter().copied().map(Occurrence::Body))
            );
            assert_eq!(
                references.iter().filter(|r| r.location.file == 1).count(),
                3
            );
            assert_eq!(
                references.iter().map(|r| r.location.raw_len).max(),
                Some(65_536)
            );
            for (a, b) in [(42, 43), (17, 44), (3, 45), (41, 46), (0, 47)] {
                assert_eq!(references[a].location, references[b].location);
            }
            assert_eq!(geometry["trace_digest"], common.to_hex().as_str());
            assert_eq!(geometry["workload_digest"], super::super::WORKLOAD_PIN);
            let (_, size) = super::super::admitted(&workload, policy).unwrap();
            for (audit, side) in [(size.prior.audit(), "prior"), (size.fresh.audit(), "new")] {
                assert_eq!(geometry[side]["section_bytes"], audit["section_bytes"]);
                assert_eq!(geometry[side]["section_digest"], audit["section_digest"]);
            }
            assert_eq!(geometry["new"]["section_bytes"], fresh_bytes);
            codec_tally(geometry, &watch.expected);
            assert!(watch.expected_mix[0] > 0);
            if policy == Policy::Raw {
                assert_eq!(watch.expected_mix[0], 48);
            } else {
                let (flag, _) = policy.codec().unwrap();
                assert!(watch.expected_mix[usize::from(flag)] > 0);
            }
        }
    }

    #[test]
    fn direct_fetch_rejects_bad_reference_and_wrong_codec() {
        for (policy, _) in QUANTITIES {
            let Prepared { images, .. } = Prepared::synthetic(policy).unwrap();
            let mut scratch = Scratch::new(policy);
            let at = images.references[0].location;
            let new = images.references[2].location;
            let max = images
                .references
                .iter()
                .find(|r| r.location.raw_len == 65_536)
                .unwrap()
                .location;
            let fallback = images
                .references
                .iter()
                .find(|r| {
                    let a = r.location;
                    images.image_for(a.file).unwrap().payload(a).unwrap()[0] == 0
                })
                .unwrap()
                .location;
            for location in [at, new, max, fallback] {
                assert_eq!(
                    fetch_one(&images, location, policy, &mut scratch).unwrap(),
                    location.key.hash
                );
            }
        }
        let Prepared { images, .. } = Prepared::synthetic(Policy::Raw).unwrap();
        let at = images.references[0].location;
        let key = Key {
            class: Class::Fingerprint,
            ..at.key
        };
        let past_end = images.prior.data_base + images.prior.data.len() as u64;
        let cases = [
            (
                Location { key, ..at },
                "direct fetch requires a body reference",
            ),
            (Location { file: 0, ..at }, "unknown body file"),
            (Location { file: 255, ..at }, "unknown body file"),
            (
                Location {
                    offset: images.prior.data_base - 1,
                    ..at
                },
                "payload before data base",
            ),
            (
                Location {
                    offset: u64::MAX,
                    ..at
                },
                "payload extent overflow",
            ),
            (
                Location {
                    offset: past_end,
                    ..at
                },
                "payload outside data section",
            ),
            (
                Location {
                    stored_len: 0,
                    ..at
                },
                "missing codec byte",
            ),
            (
                Location {
                    raw_len: at.raw_len + 1,
                    ..at
                },
                "raw payload length differs from body reference",
            ),
            (
                Location {
                    raw_len: 65_537,
                    ..at
                },
                "body reference exceeds raw length limit",
            ),
        ];
        let mut scratch = Scratch::new(Policy::Raw);
        for (location, message) in cases {
            assert_eq!(
                fetch_one(&images, location, Policy::Raw, &mut scratch),
                Err(ArmError(message.into()))
            );
        }
        let Prepared { images, .. } = Prepared::synthetic(Policy::Lz4).unwrap();
        let at = images
            .references
            .iter()
            .find(|r| {
                images
                    .image_for(r.location.file)
                    .unwrap()
                    .payload(r.location)
                    .unwrap()[0]
                    == 1
            })
            .unwrap()
            .location;
        let mut scratch = Scratch::new(Policy::Zstd);
        assert_eq!(
            fetch_one(&images, at, Policy::Zstd, &mut scratch),
            Err(ArmError("codec not admitted for body fetch policy".into()))
        );
        let mut scratch = Scratch::new(Policy::Lz4);
        let tied = Location {
            raw_len: at.stored_len - 1,
            ..at
        };
        assert_eq!(
            fetch_one(&images, tied, Policy::Lz4, &mut scratch),
            Err(ArmError(
                "compressed payload is not strictly shorter".into()
            ))
        );
    }

    #[test]
    fn verified_fetch_rejects_same_length_body_during_sample() {
        let mut outcomes = Vec::new();
        for (policy, _) in QUANTITIES {
            let Prepared { mut images, .. } = Prepared::synthetic(policy).unwrap();
            let flag = policy.codec().map_or(0, |(flag, _)| flag);
            let reference = *images
                .references
                .iter()
                .find(|r| {
                    images
                        .image_for(r.location.file)
                        .unwrap()
                        .payload(r.location)
                        .unwrap()[0]
                        == flag
                })
                .unwrap();
            let at = reference.location;
            images.references = vec![reference];
            let good = Clock::new(90);
            assert_eq!(arm(&images, policy, good.clone()).sample().unwrap(), 90);
            assert_eq!(good.arm_reads.get(), 2);

            let source = images.image_for(at.file).unwrap();
            let raw_len = at.raw_len as usize;
            let mut alternate = vec![b'q'; raw_len];
            if flag == 0 {
                alternate.copy_from_slice(&source.payload(at).unwrap()[1..]);
                alternate[0] ^= 1;
            }
            assert_ne!(Key::new(Class::Body, &alternate), at.key);
            let stored = if let Some((_, kind)) = policy.codec() {
                let mut codec = RealCodecs.make(kind, &[], MAX_INPUT);
                let encoded = codec.encode(&alternate).unwrap().to_vec();
                assert!(encoded.len() < raw_len);
                encoded
            } else {
                alternate
            };
            let mut substituted = Image::new(1).unwrap();
            let substitute = substituted
                .push(at.file, at.key, raw_len, flag, &stored)
                .unwrap();
            if std::ptr::eq(source, &images.prior) {
                images.prior = substituted;
            } else {
                images.fresh = substituted;
            }
            images.references[0].location = substitute;
            let bad = Clock::new(90);
            let result = arm(&images, policy, bad.clone()).sample();
            outcomes.push((policy, result, bad.arm_reads.get()));
        }
        assert_eq!(
            outcomes,
            QUANTITIES.map(|(policy, _)| (
                policy,
                Err(ArmError("body hash differs from reference".into())),
                1
            )),
            "all same-length substitutions must fail the hash check before the stop tick"
        );
    }

    #[test]
    fn time_arm_counts_complete_sweeps_and_batches() {
        for k in [1, 2] {
            let ticker = Clock::new(90);
            let (sample, watch) = witness(k as usize, || {
                let Prepared { images, .. } = Prepared::synthetic(Policy::Lz4).unwrap();
                let mut arm = arm(&images, Policy::Lz4, ticker.clone());
                assert_eq!(arm.unit(), Unit::Ns);
                arm.set_batch(k);
                arm.sample().unwrap()
            });
            assert_eq!(sample, 90 / u64::from(k));
            assert_eq!(watch.sweeps, k as usize);
            assert_eq!(watch.samples, 1);
            assert_eq!(watch.references, SWEEP_LEN * k as usize);
            assert_eq!(watch.first_mismatch, None);
            assert_eq!(ticker.arm_reads.get(), 2);
            assert_eq!(ticker.framework_reads.get(), 0);
        }
    }

    struct NoSnapshot;

    impl CommandRunner for NoSnapshot {
        fn run(&mut self, _: &SystemCommand) -> Result<Vec<u8>, String> {
            panic!("this CLI path must not capture a host snapshot");
        }
    }

    fn no_spawn(_: &[OsString]) -> Result<u8, String> {
        panic!("this CLI path must stay in the current process");
    }

    fn invoke<R: CommandRunner>(
        args: &[&str],
        runner: R,
        meter: &FakeMeter,
        ticker: &Clock,
        spawn: &mut dyn FnMut(&[OsString]) -> Result<u8, String>,
        out: &mut dyn Write,
    ) -> (u8, String) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let mut err = Vec::new();
        let ticker = Clock {
            arm_reads: ticker.arm_reads.clone(),
            framework_reads: ticker.framework_reads.clone(),
            ..Clock::new(ticker.span)
        };
        let code = cli(
            &args,
            System {
                meter,
                ticker,
                runner,
                spawn,
            },
            out,
            &mut err,
        );
        (code, String::from_utf8(err).unwrap())
    }

    fn geometries(bytes: &[u8]) -> Vec<Value> {
        std::str::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|line| {
                serde_json::from_str(
                    line.strip_prefix(GEOMETRY_TAG)
                        .unwrap()
                        .strip_prefix(' ')
                        .unwrap(),
                )
                .unwrap()
            })
            .collect()
    }

    struct BrokenAudit;

    impl Write for BrokenAudit {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            Ok(data.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("audit flush rejected"))
        }
    }

    fn recording_envelope(
        dir: &Path,
        mut geometry: Value,
        name: &str,
        watch: &Watch,
    ) -> blake3::Hash {
        let mut files = std::fs::read_dir(dir).unwrap();
        let path = files.next().unwrap().unwrap().path();
        assert!(files.next().is_none());
        let parsed: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let record = RunRecord::from_json(&parsed).unwrap();
        assert_eq!(record.measurement, 6);
        assert_eq!(record.quantity, name);
        assert_eq!(record.condition, Condition::Idle);
        assert_eq!(record.host.kind, HostKind::Laptop);
        assert_eq!(record.commit, COMMIT);
        assert_eq!(record.toolchain, TOOLCHAIN);
        assert_eq!(record.timer_resolution_ns, 1);
        assert_eq!(record.plan, Tier::T4.plan());
        assert_eq!(record.arms.len(), 1);
        let arm = &record.arms[0];
        assert_eq!(arm.name, "blob-fetch-sweep");
        assert_eq!(arm.unit, Unit::Ns);
        assert_eq!(arm.batch, 1);
        assert_eq!(arm.pilot_median, SEC);
        assert_eq!(arm.reps.len(), 3);
        for rep in &arm.reps {
            assert_eq!(rep.samples.as_deref(), Some([SEC; 20].as_slice()));
        }
        assert_eq!(geometry["mode"], "record");
        assert_eq!(geometry["measurement"], 6);
        assert_eq!(geometry["quantity"], name);
        assert_eq!(geometry["arm"], arm.name);
        assert_eq!(geometry["unit"], arm.unit.as_str());
        assert_eq!(geometry["batch"], arm.batch);
        assert_eq!(geometry["operation"], "48-reference sweep");
        assert_eq!(geometry["occurrences_per_sweep"], 48);
        assert_eq!(geometry["record"]["file"], record.raw_file_name().unwrap());
        assert_eq!(
            geometry["record"]["file"],
            path.file_name().unwrap().to_str().unwrap()
        );
        assert_eq!(geometry["record"]["started"], record.started);
        assert_eq!(geometry["record"]["condition"], record.condition.to_json());
        assert_eq!(geometry["record"]["commit"], record.commit);
        assert_eq!(geometry["record"]["toolchain"], record.toolchain);
        assert_eq!(geometry["prior"]["section_digest"], watch.image_digests[0]);
        assert_eq!(geometry["new"]["section_digest"], watch.image_digests[1]);
        codec_tally(&geometry, &watch.expected);
        geometry["record"].as_object_mut().unwrap().remove("file");
        geometry["record"]
            .as_object_mut()
            .unwrap()
            .remove("started");
        let mut envelope = record.to_json();
        envelope.as_object_mut().unwrap().remove("started");
        envelope.as_object_mut().unwrap().remove("ended");
        blake3::hash(&serde_json::to_vec(&(geometry, envelope)).unwrap())
    }

    #[test]
    fn fetch_cli_roster_smoke_and_record_have_exact_contract() {
        let dir = scratch_dir("m6-body-fetch");
        let path = dir.to_str().unwrap();
        let recording = [
            &META[..],
            &["--host", "laptop", "--condition", "idle", "--out", path],
        ]
        .concat();
        let smoke = [&META[..], &["--smoke"]].concat();
        let mut output = Vec::new();
        let meter = FakeMeter::new(8_000_000_000);
        let ticker = Clock::new(SEC);
        assert_eq!(
            invoke(
                &["--help"],
                NoSnapshot,
                &meter,
                &ticker,
                &mut no_spawn,
                &mut output
            )
            .0,
            EXIT_DONE
        );
        let help = std::str::from_utf8(&output).unwrap();
        assert!(
            help.lines()
                .filter_map(|line| line.strip_prefix("  blob-fetch."))
                .eq(NAMES.map(|name| name.strip_prefix("blob-fetch.").unwrap()))
        );
        output.clear();
        let mut spawned = Vec::new();
        let mut spawn = |args: &[OsString]| {
            spawned.push(args.to_vec());
            Ok(u8::from(spawned.len() == 2))
        };
        assert_eq!(
            invoke(
                &recording,
                NoSnapshot,
                &meter,
                &ticker,
                &mut spawn,
                &mut output
            ),
            (EXIT_FAILED, String::new())
        );
        assert_eq!(spawned.len(), 3);
        for (seen, name) in spawned.iter().zip(NAMES) {
            assert_eq!(
                *seen,
                [recording.as_slice(), &["--quantity", name]]
                    .concat()
                    .into_iter()
                    .map(OsString::from)
                    .collect::<Vec<_>>()
            );
        }
        for selected in [None, Some(NAMES[1])] {
            let mut args = smoke.clone();
            if let Some(name) = selected {
                args.extend(["--quantity", name]);
            }
            let ticker = Clock::new(SEC);
            output.clear();
            let (result, watch) = witness(1, || {
                invoke(
                    &args,
                    NoSnapshot,
                    &meter,
                    &ticker,
                    &mut no_spawn,
                    &mut output,
                )
            });
            assert_eq!(result, (EXIT_DONE, String::new()));
            assert_eq!(watch.first_mismatch, None);
            let rows = geometries(&output);
            let names = selected.map_or(NAMES.as_slice(), |_| &NAMES[1..2]);
            assert_eq!(rows.len(), names.len());
            for (row, name) in rows.iter().zip(names) {
                assert_eq!(row["mode"], "smoke");
                assert_eq!(row["quantity"], *name);
                assert_eq!(row["batch"], 1);
                for key in ["record", "value", "samples", "latency_ns", "pilot_median"] {
                    assert!(row.get(key).is_none());
                }
            }
            assert_eq!(watch.samples, rows.len());
            assert_eq!(watch.sweeps, rows.len());
            assert_eq!(ticker.arm_reads.get(), 2 * rows.len());
            assert_eq!(ticker.framework_reads.get(), 0);
            assert_eq!(meter.resets.load(Ordering::Relaxed), 0);
            assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
        }
        let invalid = [
            (
                [
                    smoke.as_slice(),
                    &["--quantity", "blob-image.raw.synthetic"],
                ]
                .concat(),
                "unknown quantity",
            ),
            (
                vec!["--smoke", "--toolchain", TOOLCHAIN],
                "--commit and --toolchain are required",
            ),
            (
                vec!["--smoke", "--commit", COMMIT],
                "--commit and --toolchain are required",
            ),
            (
                [recording.as_slice(), &["--condition", "loaded"]].concat(),
                "needs --load-log",
            ),
            (
                [smoke.as_slice(), &["--out", path]].concat(),
                "takes no --out",
            ),
        ];
        for (args, reason) in invalid {
            output.clear();
            let (code, err) = invoke(
                &args,
                NoSnapshot,
                &meter,
                &ticker,
                &mut no_spawn,
                &mut output,
            );
            assert_eq!(code, EXIT_USAGE);
            assert!(err.contains(reason), "{err}");
            assert!(output.is_empty());
            assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
        }
        let mut mismatches = Vec::new();
        for (i, name) in NAMES.into_iter().enumerate() {
            let attempt_dir = dir.join(name);
            let args = [
                &recording[..recording.len() - 1],
                &[attempt_dir.to_str().unwrap(), "--quantity", name],
            ]
            .concat();
            let ticker = Clock::new(SEC);
            output.clear();
            let (result, watch) = witness(1, || {
                invoke(
                    &args,
                    Canned::good(),
                    &meter,
                    &ticker,
                    &mut no_spawn,
                    &mut output,
                )
            });
            assert_eq!(result, (EXIT_DONE, String::new()));
            let mut rows = geometries(&output);
            assert_eq!(rows.len(), 1);
            let row = rows.remove(0);
            assert_eq!(row["new"]["section_bytes"], SECTIONS[i]);
            assert_eq!(row["scratch_bytes"], if i == 0 { 0 } else { 65_536 });
            let envelope = recording_envelope(&attempt_dir, row, name, &watch);
            let samples = PILOT_SAMPLES + 60;
            assert_eq!(watch.samples, samples);
            assert_eq!(watch.sweeps, samples);
            assert_eq!(ticker.arm_reads.get(), 2 * samples);
            assert!(ticker.framework_reads.get() >= RESOLUTION_READINGS as usize);
            assert!(!watch.in_clock);
            assert!(watch.expected_mix[0] > 0);
            if i == 0 {
                assert_eq!(watch.expected_mix[0], 48);
            } else {
                assert!(watch.expected_mix[[0, 1, 3][i]] > 0);
            }
            println!(
                "{name} normalized geometry and MP envelope {envelope} with {samples} witnessed sweeps and codec mix {:?}",
                watch.expected_mix
            );
            if let Some(mismatch) = watch.first_mismatch {
                mismatches.push((name, mismatch));
            }
        }
        let failed_dir = dir.join("failed-audit");
        let args = [
            &recording[..recording.len() - 1],
            &[failed_dir.to_str().unwrap(), "--quantity", NAMES[0]],
        ]
        .concat();
        let (code, err) = invoke(
            &args,
            Canned::good(),
            &meter,
            &ticker,
            &mut no_spawn,
            &mut BrokenAudit,
        );
        assert_eq!(code, EXIT_FAILED);
        assert!(err.contains("writing fetch geometry: audit flush rejected"));
        assert!(!failed_dir.exists());
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            mismatches.is_empty(),
            "selected recording did not fetch its admitted images: {mismatches:?}"
        );
    }
}
