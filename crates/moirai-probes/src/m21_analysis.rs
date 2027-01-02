//! Measurement 21 offline evidence, from one explicitly staged file.
//!
//! The exporter owns provenance and exact normalized record hashes. This module checks wire
//! structure and consistency, and reports what the supplied evidence supports within a window.
//!
//! V1 input is ASCII TSV with a final LF. Records follow this grammar (the leading word is
//! literal). Lane slots are A then B. Sources establish the order for each bracket's values
//! and optional CPU edges. "-" is the sole absent field. Digests are lowercase BLAKE3 hex.
//!
//! * moirai-m21-analysis-v1: kind, trial, solo/pair, plan digest, provenance digest, host/boot,
//!   monotonic domain, resolution ns, UTC ns, UTC uncertainty ns, anchor offset,
//!   planned first/last, observed first/last, maximum skew/gap, logical CPU count
//! * lane: slot, run, role, admitted binding, expected census digest/count
//! * source: ID, metric, subject (host, joint, A or B), clock, mode, method, unit, scopes,
//!   additive parent scope or "-", additive evidence digest or "-"
//! * receipt: slot, run, role, root, observed binding, start hash, terminal hash, command
//!   outcome, exit, observed census digest/count
//! * command_begin and command_end: slot, run, role, root, binding, corresponding receipt
//!   hash, status, evidence digest, clock, earliest/latest offsets
//! * bracket: sequence (1-based), first/last offsets
//! * host: stream ID, then available physical, total physical, committed and limit as four
//!   (status, read time, bytes) tuples
//! * value: stream ID, slot, run, root (all "-" for unbound/nonlane subject fields, except
//!   slot/run are mandatory for lane values), status, read time, value, epoch, scope,
//!   joint event, joint run A, joint run B
//! * cpu_edge: stream ID, from/to sequences, from epoch/scope, to epoch/scope, status,
//!   continuity evidence digest
//! * lane_end: slot, run, role, root, binding, terminal hash, command outcome, exit,
//!   collector observation, drain evidence digest, time status, clock, earliest/latest
//! * footer: total record count (including footer), bracket count, final offset, end reason
//!
//! Subjects identify one host, one joint scope or one lane. Memory scopes are single IDs;
//! lane private scopes use ID:class (owned_tree or witnessed_subset). CPU scopes list up to
//! four comma-separated ID:class pairs. A joint event is
//! unique within the packet and names the exact paired lane run IDs in slot order.
//! A joint additive scope requires an independently witnessed subset assertion per lane
//! and distinct resolved lane roots. These supply an individual lower-bound witness only.

use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{File, symlink_metadata};
use std::io::{self, Read, Write};
use std::path::Path;

const WIRE_VERSION: &str = "moirai-m21-analysis-v1";
const SUMMARY_VERSION: &str = "moirai-m21-summary-v1";
const INPUT_CAP: usize = 8 * 1024 * 1024;
const LINE_CAP: usize = 2 * 1024;
const ROW_CAP: usize = 16_384;
const OUTPUT_CAP: usize = 16 * 1024;
const TIME_CAP: u64 = 24 * 60 * 60 * 1_000_000_000;
const COVERAGE_REASONS: [&str; 7] = [
    "missing_begin_or_drain",
    "missing_command_end",
    "no_span_samples",
    "outside_observed_window",
    "span_gap",
    "span_missing_or_excluded",
    "span_skew",
];

type Decoded<T> = Result<T, InputError>;

/// Stable reasons for rejecting input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputError {
    /// The byte limit was exceeded.
    TooLarge,
    /// EOF arrived before a complete footer.
    Truncated,
    /// A finite limit or fixed wire field was invalid.
    Format,
    /// Expected and observed evidence contradict one another.
    Join,
    /// A time, count or measured value was impossible.
    Value,
    /// The supplied seal does not match the packet.
    Integrity,
}

impl InputError {
    fn tag(self) -> &'static str {
        match self {
            Self::TooLarge => "input_too_large",
            Self::Truncated => "input_truncated",
            Self::Format => "input_format",
            Self::Join => "input_join",
            Self::Value => "input_value",
            Self::Integrity => "input_integrity",
        }
    }
}

/// How the caller admitted the staged input.
#[derive(Clone, Copy)]
pub enum InputKind {
    /// A synthetic fixture.
    Fixture,
    /// An export pinned with a separately supplied BLAKE3 digest.
    Sealed(blake3::Hash),
}

impl InputKind {
    fn name(self) -> &'static str {
        match self {
            Self::Fixture => "fixture",
            Self::Sealed(_) => "sealed",
        }
    }
}

fn require(condition: bool, error: InputError) -> Decoded<()> {
    condition.then_some(()).ok_or(error)
}

fn token(s: &str) -> Decoded<&str> {
    require(
        s.len() <= 128
            && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c)),
        InputError::Format,
    )?;
    Ok(s)
}

fn hash(s: &str) -> Decoded<&str> {
    require(
        s.len() == 64
            && s.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        InputError::Format,
    )?;
    Ok(s)
}

fn number(s: &str) -> Decoded<u64> {
    require(
        !s.is_empty()
            && (s.len() == 1 || !s.starts_with('0'))
            && s.bytes().all(|c| c.is_ascii_digit()),
        InputError::Format,
    )?;
    s.parse().map_err(|_| InputError::Value)
}

fn positive(s: &str) -> Decoded<u64> {
    let n = number(s)?;
    require(n > 0, InputError::Value)?;
    Ok(n)
}

fn offset(s: &str) -> Decoded<u64> {
    let n = number(s)?;
    require(n <= TIME_CAP, InputError::Value)?;
    Ok(n)
}

fn optional<'a, T>(s: &'a str, parse: impl FnOnce(&'a str) -> Decoded<T>) -> Decoded<Option<T>> {
    if s == "-" {
        Ok(None)
    } else {
        parse(s).map(Some)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Bounds {
    first: u64,
    last: u64,
}

impl Bounds {
    fn parse(first: &str, last: &str) -> Decoded<Self> {
        let bounds = Self {
            first: offset(first)?,
            last: offset(last)?,
        };
        require(bounds.first <= bounds.last, InputError::Value)?;
        Ok(bounds)
    }

    fn point(at: u64) -> Self {
        Self {
            first: at,
            last: at,
        }
    }

    fn span(self) -> u64 {
        self.last - self.first
    }

    fn contains(self, at: u64) -> bool {
        (self.first..=self.last).contains(&at)
    }
}

struct Row<'a> {
    name: &'a str,
    fields: &'a str,
}

impl<'a> Row<'a> {
    fn parse(line: &'a str) -> Decoded<Self> {
        require(
            line.len() <= LINE_CAP
                && line
                    .bytes()
                    .all(|c| c == b'\t' || (b'!'..=b'~').contains(&c)),
            InputError::Format,
        )?;
        let (name, fields) = line.split_once('\t').ok_or(InputError::Format)?;
        Ok(Self { name, fields })
    }

    fn exact<const N: usize>(self) -> Decoded<[&'a str; N]> {
        let mut fields = self.fields.split('\t');
        let parsed = std::array::from_fn(|_| fields.next().unwrap_or(""));
        require(
            !parsed.contains(&"") && fields.next().is_none(),
            InputError::Format,
        )?;
        Ok(parsed)
    }
}

struct Rows<'a> {
    lines: std::iter::Peekable<std::str::SplitTerminator<'a, char>>,
    count: usize,
}

impl<'a> Rows<'a> {
    fn new(input: &'a [u8]) -> Decoded<Self> {
        require(input.ends_with(b"\n"), InputError::Truncated)?;
        let text = std::str::from_utf8(input).map_err(|_| InputError::Format)?;
        Ok(Self {
            lines: text.split_terminator('\n').peekable(),
            count: 0,
        })
    }

    fn at(&mut self, kind: &str) -> bool {
        self.lines
            .peek()
            .is_some_and(|line| line.split_once('\t').is_some_and(|(name, _)| name == kind))
    }

    fn next(&mut self, kind: &str) -> Decoded<Row<'a>> {
        self.count += 1;
        require(self.count <= ROW_CAP, InputError::Format)?;
        let row = Row::parse(self.lines.next().ok_or(InputError::Truncated)?)?;
        require(row.name == kind, InputError::Format)?;
        Ok(row)
    }
}

struct Window<'a> {
    trial: &'a str,
    lanes: usize,
    plan: &'a str,
    provenance: &'a str,
    host: &'a str,
    clock: &'a str,
    resolution: u64,
    utc: u64,
    uncertainty: u64,
    anchor: u64,
    planned: Bounds,
    observed: Bounds,
    skew: u64,
    gap: u64,
    cpus: u64,
}

impl<'a> Window<'a> {
    fn parse(row: Row<'a>, kind: InputKind) -> Decoded<Self> {
        let [
            class,
            trial,
            shape,
            plan,
            provenance,
            host,
            clock,
            resolution,
            utc,
            uncertainty,
            anchor,
            planned_start,
            planned_end,
            observed_start,
            observed_end,
            skew,
            gap,
            cpus,
        ] = row.exact()?;
        require(class == kind.name(), InputError::Format)?;
        let lanes = match shape {
            "solo" => 1,
            "pair" => 2,
            _ => return Err(InputError::Format),
        };
        let window = Self {
            trial: token(trial)?,
            lanes,
            plan: hash(plan)?,
            provenance: hash(provenance)?,
            host: token(host)?,
            clock: token(clock)?,
            resolution: positive(resolution)?,
            utc: number(utc)?,
            uncertainty: number(uncertainty)?,
            anchor: offset(anchor)?,
            planned: Bounds::parse(planned_start, planned_end)?,
            observed: Bounds::parse(observed_start, observed_end)?,
            skew: offset(skew)?,
            gap: offset(gap)?,
            cpus: positive(cpus)?,
        };
        require(
            window.planned.span() > 0
                && window.observed.span() > 0
                && window.skew >= window.resolution
                && window.gap >= window.resolution
                && window.utc.checked_add(window.uncertainty).is_some()
                && window.utc.checked_sub(window.uncertainty).is_some(),
            InputError::Value,
        )?;
        Ok(window)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    A,
    B,
}

impl Slot {
    fn parse(s: &str) -> Decoded<Self> {
        match s {
            "A" => Ok(Self::A),
            "B" => Ok(Self::B),
            _ => Err(InputError::Format),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LaneKey<'a> {
    slot: Slot,
    run: &'a str,
    role: &'a str,
}

impl<'a> LaneKey<'a> {
    fn parse(slot: &str, run: &'a str, role: &'a str) -> Decoded<Self> {
        Ok(Self {
            slot: Slot::parse(slot)?,
            run: token(run)?,
            role: token(role)?,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Census<'a> {
    digest: &'a str,
    count: u64,
}

#[derive(Clone, Copy)]
struct LanePlan<'a> {
    key: LaneKey<'a>,
    binding: &'a str,
    census: Census<'a>,
}

impl<'a> LanePlan<'a> {
    fn parse(row: Row<'a>, expected: Slot) -> Decoded<Self> {
        let [slot, run, role, binding, digest, count] = row.exact()?;
        let key = LaneKey::parse(slot, run, role)?;
        require(key.slot == expected, InputError::Join)?;
        Ok(Self {
            key,
            binding: hash(binding)?,
            census: Census {
                digest: hash(digest)?,
                count: positive(count)?,
            },
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity<'a> {
    lane: LaneKey<'a>,
    root: Option<&'a str>,
    binding: Option<&'a str>,
}

impl<'a> Identity<'a> {
    fn parse(
        slot: &str,
        run: &'a str,
        role: &'a str,
        root: &'a str,
        binding: &'a str,
    ) -> Decoded<Self> {
        Ok(Self {
            lane: LaneKey::parse(slot, run, role)?,
            root: optional(root, token)?,
            binding: optional(binding, hash)?,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Outcome<'a> {
    claim: &'a str,
    exit: Option<u64>,
}

impl<'a> Outcome<'a> {
    fn parse(claim: &'a str, exit: &str) -> Decoded<Self> {
        let exit = optional(exit, number)?;
        match (claim, exit) {
            ("success", Some(0)) | ("pending" | "refused" | "missing" | "unreadable", None) => {}
            ("failed", Some(code)) if code != 0 && u32::try_from(code).is_ok() => {}
            _ => return Err(InputError::Value),
        }
        Ok(Self { claim, exit })
    }
}

#[derive(Clone, Copy)]
struct Receipt<'a> {
    id: Identity<'a>,
    start: Option<&'a str>,
    terminal: Option<&'a str>,
    outcome: Outcome<'a>,
    census: Option<Census<'a>>,
}

impl<'a> Receipt<'a> {
    fn parse(row: Row<'a>, plan: LanePlan<'a>) -> Decoded<Self> {
        let [
            slot,
            run,
            role,
            root,
            binding,
            start,
            terminal,
            claim,
            exit,
            digest,
            count,
        ] = row.exact()?;
        let id = Identity::parse(slot, run, role, root, binding)?;
        require(id.lane == plan.key, InputError::Join)?;
        require(
            id.binding.is_none_or(|value| value == plan.binding),
            InputError::Join,
        )?;
        let start = optional(start, hash)?;
        let terminal = optional(terminal, hash)?;
        let outcome = Outcome::parse(claim, exit)?;
        let census = match (optional(digest, hash)?, optional(count, number)?) {
            (None, None) => None,
            (Some(digest), Some(count)) => Some(Census { digest, count }),
            _ => return Err(InputError::Format),
        };
        if matches!(claim, "pending" | "refused") {
            require(
                id.root.is_none() && start.is_none() && terminal.is_none() && census.is_none(),
                InputError::Join,
            )?;
        }
        Ok(Self {
            id,
            start,
            terminal,
            outcome,
            census,
        })
    }

    fn start_bound(self) -> bool {
        self.id.root.is_some() && self.id.binding.is_some() && self.start.is_some()
    }

    fn terminal_bound(self) -> bool {
        self.start_bound() && self.terminal.is_some()
    }

    fn agreement(self, expected: Census<'_>) -> &'static str {
        if !self.terminal_bound() {
            return "unavailable";
        }
        match (self.outcome.claim, self.census) {
            ("failed", _) => "native_failed",
            ("success", Some(observed)) if observed == expected => "agree",
            ("success", Some(_)) => "census_mismatch",
            _ => "unavailable",
        }
    }
}

#[derive(Clone, Copy)]
struct Time<'a> {
    status: &'a str,
    foreign_clock: Option<&'a str>,
    bounds: Option<Bounds>,
}

impl<'a> Time<'a> {
    fn parse(fields: [&'a str; 4], window_clock: &str) -> Decoded<Self> {
        let [status, domain, first, last] = fields;
        let (clock, bounds) = match status {
            "missing" | "unreadable" => {
                require([domain, first, last] == ["-"; 3], InputError::Format)?;
                (None, None)
            }
            "present" | "foreign_domain" => {
                let clock = token(domain)?;
                require(
                    (status == "present") == (clock == window_clock),
                    InputError::Join,
                )?;
                (
                    (status == "foreign_domain").then_some(clock),
                    Some(Bounds::parse(first, last)?),
                )
            }
            _ => return Err(InputError::Format),
        };
        Ok(Self {
            status,
            foreign_clock: clock,
            bounds,
        })
    }

    fn eligible(self, bound: bool) -> Option<Bounds> {
        self.bounds.filter(|_| bound && self.status == "present")
    }

    fn summary(self, attributed: Option<Bounds>) -> Value {
        json!({
            "status": self.status, "foreign_clock": self.foreign_clock, "reported_ns": bounds_json(self.bounds),
            "attributed": attributed.is_some()
        })
    }
}

struct Endpoint<'a> {
    time: Time<'a>,
    bound: Option<Bounds>,
}

impl<'a> Endpoint<'a> {
    fn parse(row: Row<'a>, clock: &str, receipt: Receipt<'a>, begin: bool) -> Decoded<Self> {
        let [
            slot,
            run,
            role,
            root,
            binding,
            native,
            status,
            evidence,
            domain,
            first,
            last,
        ] = row.exact()?;
        let id = Identity::parse(slot, run, role, root, binding)?;
        let native = optional(native, hash)?;
        let expected = if begin {
            receipt.start
        } else {
            receipt.terminal
        };
        require(id == receipt.id && native == expected, InputError::Join)?;
        let evidence = optional(evidence, hash)?;
        let time = Time::parse([status, domain, first, last], clock)?;
        require(
            time.bounds.is_some() == evidence.is_some(),
            InputError::Format,
        )?;
        let receipt_bound = if begin {
            receipt.start_bound()
        } else {
            receipt.terminal_bound()
        };
        Ok(Self {
            bound: time.eligible(receipt_bound),
            time,
        })
    }
}

struct CollectorEnd<'a> {
    claim: &'a str,
    time: Time<'a>,
    drain: Option<Bounds>,
}

impl<'a> CollectorEnd<'a> {
    fn parse(row: Row<'a>, clock: &str, receipt: Receipt<'a>) -> Decoded<Self> {
        let [
            slot,
            run,
            role,
            root,
            binding,
            terminal,
            outcome,
            exit,
            claim,
            evidence,
            status,
            domain,
            first,
            last,
        ] = row.exact()?;
        require(
            Identity::parse(slot, run, role, root, binding)? == receipt.id
                && optional(terminal, hash)? == receipt.terminal
                && Outcome::parse(outcome, exit)? == receipt.outcome,
            InputError::Join,
        )?;
        require(
            matches!(
                claim,
                "drained"
                    | "root_exited"
                    | "survivor"
                    | "unreadable"
                    | "denied"
                    | "unknown"
                    | "pending"
                    | "refused"
            ),
            InputError::Format,
        )?;
        let time = Time::parse([status, domain, first, last], clock)?;
        let evidence = optional(evidence, hash)?;
        require(
            claim == "drained" || (evidence.is_none() && time.bounds.is_none()),
            InputError::Format,
        )?;
        if matches!(receipt.outcome.claim, "pending" | "refused") {
            require(claim == receipt.outcome.claim, InputError::Join)?;
        }
        let drain =
            time.eligible(claim == "drained" && receipt.terminal_bound() && evidence.is_some());
        Ok(Self { claim, time, drain })
    }

    fn state(&self) -> &str {
        match (self.claim, self.drain) {
            ("drained", Some(_)) => "confirmed",
            ("drained", None) => "unconfirmed",
            (claim, _) => claim,
        }
    }
}

struct NativeLane<'a> {
    plan: LanePlan<'a>,
    receipt: Receipt<'a>,
    begin: Endpoint<'a>,
    end: Endpoint<'a>,
    collector: Option<CollectorEnd<'a>>,
}

impl<'a> NativeLane<'a> {
    fn parse(rows: &mut Rows<'a>, plan: LanePlan<'a>, clock: &str) -> Decoded<Self> {
        let receipt = Receipt::parse(rows.next("receipt")?, plan)?;
        let begin = Endpoint::parse(rows.next("command_begin")?, clock, receipt, true)?;
        let end = Endpoint::parse(rows.next("command_end")?, clock, receipt, false)?;
        ordered(begin.bound, end.bound)?;
        Ok(Self {
            plan,
            receipt,
            begin,
            end,
            collector: None,
        })
    }

    fn finish(&mut self, row: Row<'a>, clock: &str) -> Decoded<()> {
        let collector = CollectorEnd::parse(row, clock, self.receipt)?;
        ordered(self.begin.bound, collector.drain)?;
        ordered(self.end.bound, collector.drain)?;
        self.collector = Some(collector);
        Ok(())
    }

    fn coverage_span(&self) -> Option<Bounds> {
        Some(Bounds {
            first: self.begin.bound?.first,
            last: self.collector.as_ref()?.drain?.last,
        })
    }

    fn summary(&self, collector: &CollectorEnd<'_>) -> Value {
        let receipt = self.receipt;
        let duration = self
            .begin
            .bound
            .zip(self.end.bound)
            .map(|(begin, end)| Bounds {
                first: end.first.saturating_sub(begin.last),
                last: end.last - begin.first,
            });
        json!({
            "slot": self.plan.key.slot.name(), "run": self.plan.key.run, "role": self.plan.key.role,
            "start_bound": receipt.start_bound(), "terminal_bound": receipt.terminal_bound(),
            "native_agreement": receipt.agreement(self.plan.census),
            "command_outcome_claim": receipt.outcome.claim, "command_exit_claim": receipt.outcome.exit,
            "expected_test_count": self.plan.census.count,
            "observed_test_count_claim": receipt.census.map(|c| c.count),
            "command_begin": self.begin.time.summary(self.begin.bound),
            "command_end": self.end.time.summary(self.end.bound),
            "command_duration_ns": bounds_json(duration),
            "collector_observation": collector.claim,
            "owned_drain": collector.state(),
            "drain": collector.time.summary(collector.drain),
        })
    }
}

fn ordered(first: Option<Bounds>, last: Option<Bounds>) -> Decoded<()> {
    if let Some((first, last)) = first.zip(last) {
        require(first.first <= last.last, InputError::Value)?;
    }
    Ok(())
}

fn bounds_json(bounds: Option<Bounds>) -> Value {
    bounds.map_or(Value::Null, |b| json!([b.first, b.last]))
}

fn overlap(lanes: &[NativeLane<'_>]) -> Option<Bounds> {
    let [a, b] = lanes else { return None };
    let (a_begin, a_end, b_begin, b_end) =
        (a.begin.bound?, a.end.bound?, b.begin.bound?, b.end.bound?);
    Some(Bounds {
        first: a_end
            .first
            .min(b_end.first)
            .saturating_sub(a_begin.last.max(b_begin.last)),
        last: a_end
            .last
            .min(b_end.last)
            .saturating_sub(a_begin.first.max(b_begin.first)),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Subject {
    Host,
    Joint,
    Lane(Slot),
}

impl Subject {
    fn parse(s: &str) -> Decoded<Self> {
        match s {
            "host" => Ok(Self::Host),
            "joint" => Ok(Self::Joint),
            _ => Slot::parse(s).map(Self::Lane),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Joint => "joint",
            Self::Lane(slot) => slot.name(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Metric {
    HostMemory,
    FreeCommit,
    PrivateCommit,
    Cpu,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Common,
    FieldReads,
    Independent,
    SharedCounter,
    Cumulative,
}

struct Scope<'a> {
    id: &'a str,
    class: Option<&'a str>,
}

struct Source<'a> {
    id: &'a str,
    metric: Metric,
    metric_name: &'a str,
    subject: Subject,
    mode: Mode,
    mode_name: &'a str,
    method: &'a str,
    unit: &'a str,
    scopes: Vec<Scope<'a>>,
    additive_parent: Option<&'a str>,
}

impl<'a> Source<'a> {
    fn parse(row: Row<'a>, window: &Window<'_>) -> Decoded<Self> {
        let [
            id,
            metric_name,
            subject,
            clock,
            mode_name,
            method,
            unit,
            scopes,
            parent,
            evidence,
        ] = row.exact()?;
        let subject = Subject::parse(subject)?;
        require(token(clock)? == window.clock, InputError::Join)?;
        let (metric, mode) = match (metric_name, subject, mode_name, unit) {
            ("host_memory", Subject::Host, "common", "bytes") => (Metric::HostMemory, Mode::Common),
            ("host_memory", Subject::Host, "field_reads", "bytes") => {
                (Metric::HostMemory, Mode::FieldReads)
            }
            ("free_commit", Subject::Host, "independent", "bytes") => {
                (Metric::FreeCommit, Mode::Independent)
            }
            ("private_commit", Subject::Lane(_), "independent", "bytes") => {
                (Metric::PrivateCommit, Mode::Independent)
            }
            ("private_commit", Subject::Joint, "shared_counter", "bytes") if window.lanes == 2 => {
                (Metric::PrivateCommit, Mode::SharedCounter)
            }
            ("cpu", Subject::Host | Subject::Lane(_), "cumulative", "cpu_ns") => {
                (Metric::Cpu, Mode::Cumulative)
            }
            _ => return Err(InputError::Format),
        };
        require(
            subject != Subject::Lane(Slot::B) || window.lanes == 2,
            InputError::Join,
        )?;
        let parent = optional(parent, token)?;
        let evidence = optional(evidence, hash)?;
        require(parent.is_some() == evidence.is_some(), InputError::Format)?;
        require(
            parent.is_none()
                || (metric == Metric::PrivateCommit && matches!(subject, Subject::Lane(_))),
            InputError::Join,
        )?;
        let scopes = if metric == Metric::Cpu {
            parse_cpu_scopes(scopes)?
        } else if metric == Metric::PrivateCommit && matches!(subject, Subject::Lane(_)) {
            let (id, class) = scopes.split_once(':').ok_or(InputError::Format)?;
            require(
                matches!(class, "owned_tree" | "witnessed_subset"),
                InputError::Format,
            )?;
            vec![Scope {
                id: token(id)?,
                class: Some(class),
            }]
        } else {
            vec![Scope {
                id: token(scopes)?,
                class: None,
            }]
        };
        Ok(Self {
            id: token(id)?,
            metric,
            metric_name,
            subject,
            mode,
            mode_name,
            method: token(method)?,
            unit,
            scopes,
            additive_parent: parent,
        })
    }

    fn lane<'b>(&self, lanes: &'b [NativeLane<'a>]) -> Option<&'b NativeLane<'a>> {
        match self.subject {
            Subject::Lane(slot) => lanes.iter().find(|lane| lane.plan.key.slot == slot),
            _ => None,
        }
    }

    fn summary(&self, coverage: Value, cpu: Value) -> Value {
        let scopes: Vec<_> = self
            .scopes
            .iter()
            .map(|scope| json!([scope.id, scope.class]))
            .collect();
        json!({
            "id": self.id, "metric": self.metric_name, "subject": self.subject.name(),
            "mode": self.mode_name, "method": self.method, "unit": self.unit, "scopes": scopes,
            "joint_additive_subset": self.additive_parent.is_some(), "coverage": coverage, "cpu": cpu,
        })
    }
}

fn parse_cpu_scopes(s: &str) -> Decoded<Vec<Scope<'_>>> {
    let mut scopes: Vec<Scope<'_>> = Vec::new();
    for field in s.split(',') {
        require(scopes.len() < 4, InputError::Format)?;
        let (id, class) = field.split_once(':').ok_or(InputError::Format)?;
        token(id)?;
        require(
            matches!(class, "witnessed_subset" | "continuous_scope"),
            InputError::Format,
        )?;
        require(!scopes.iter().any(|scope| scope.id == id), InputError::Join)?;
        scopes.push(Scope {
            id,
            class: Some(class),
        });
    }
    Ok(scopes)
}

fn read_sources<'a>(rows: &mut Rows<'a>, window: &Window<'_>) -> Decoded<Vec<Source<'a>>> {
    let mut sources: Vec<Source<'a>> = Vec::new();
    while rows.at("source") {
        require(sources.len() < 8, InputError::Format)?;
        let source = Source::parse(rows.next("source")?, window)?;
        require(
            !sources.iter().any(|other| {
                other.id == source.id
                    || (other.metric == source.metric && other.subject == source.subject)
            }),
            InputError::Join,
        )?;
        sources.push(source);
    }
    let joint = sources.iter().find(|s| s.subject == Subject::Joint);
    let mut additive_scopes = BTreeSet::new();
    for source in &sources {
        if let Some(parent) = source.additive_parent {
            let joint_scope = joint.map(|s| s.scopes[0].id);
            require(
                Some(parent) == joint_scope
                    && source.scopes[0].id != parent
                    && additive_scopes.insert(source.scopes[0].id),
                InputError::Join,
            )?;
        }
    }
    Ok(sources)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Reading {
    Present {
        at: u64,
        value: u64,
    },
    #[default]
    Missing,
    Denied,
    IdentityUnresolved,
}

impl Reading {
    fn parse(fields: [&str; 3], bracket: Bounds) -> Decoded<Self> {
        let absent = match fields {
            ["present", at, value] => {
                let at = offset(at)?;
                require(bracket.contains(at), InputError::Value)?;
                return Ok(Self::Present {
                    at,
                    value: number(value)?,
                });
            }
            [status, at, "-"] => {
                if let Some(at) = optional(at, offset)? {
                    require(bracket.contains(at), InputError::Value)?;
                }
                match status {
                    "missing" => Self::Missing,
                    "denied" => Self::Denied,
                    "identity_unresolved" => Self::IdentityUnresolved,
                    _ => return Err(InputError::Format),
                }
            }
            _ => return Err(InputError::Format),
        };
        Ok(absent)
    }

    fn measured(self) -> Option<(u64, u64)> {
        match self {
            Self::Present { at, value } => Some((at, value)),
            _ => None,
        }
    }

    fn at(self) -> Option<u64> {
        self.measured().map(|(at, _)| at)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CpuPoint<'a> {
    epoch: &'a str,
    scope: &'a str,
}

impl<'a> CpuPoint<'a> {
    fn parse(epoch: &'a str, scope: &'a str) -> Decoded<Option<Self>> {
        match (epoch, scope) {
            ("-", "-") => Ok(None),
            _ => Ok(Some(Self {
                epoch: token(epoch)?,
                scope: token(scope)?,
            })),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct StreamValue<'a> {
    reading: Reading,
    cpu: Option<CpuPoint<'a>>,
}

impl<'a> StreamValue<'a> {
    fn parse(
        row: Row<'a>,
        bracket: Bounds,
        source: &Source<'a>,
        lanes: &[NativeLane<'a>],
        events: &mut BTreeSet<&'a str>,
    ) -> Decoded<Self> {
        let [
            stream,
            slot,
            run,
            root,
            status,
            at,
            value,
            epoch,
            scope,
            event,
            a,
            b,
        ] = row.exact()?;
        require(stream == source.id, InputError::Join)?;
        let reading = Reading::parse([status, at, value], bracket)?;
        if let Some(lane) = source.lane(lanes) {
            let key = lane.plan.key;
            let root = optional(root, token)?;
            require(
                Slot::parse(slot)? == key.slot
                    && token(run)? == key.run
                    && root == lane.receipt.id.root,
                InputError::Join,
            )?;
            require(
                reading.at().is_none() || lane.receipt.start_bound(),
                InputError::Join,
            )?;
        } else {
            require([slot, run, root] == ["-"; 3], InputError::Format)?;
        }
        let cpu = CpuPoint::parse(epoch, scope)?;
        require(
            cpu.is_some() == (source.metric == Metric::Cpu && reading.at().is_some()),
            InputError::Format,
        )?;
        if let Some(cpu) = cpu {
            require(
                source.scopes.iter().any(|scope| scope.id == cpu.scope),
                InputError::Join,
            )?;
        }
        if source.mode == Mode::SharedCounter && reading.at().is_some() {
            let [lane_a, lane_b] = lanes else {
                return Err(InputError::Join);
            };
            require(
                token(a)? == lane_a.plan.key.run
                    && token(b)? == lane_b.plan.key.run
                    && lane_a.receipt.start_bound()
                    && lane_b.receipt.start_bound()
                    && events.insert(token(event)?),
                InputError::Join,
            )?;
        } else {
            require([event, a, b] == ["-"; 3], InputError::Format)?;
        }
        Ok(Self { reading, cpu })
    }
}

struct HostMemory {
    available: Reading,
    total: Reading,
    committed: Reading,
    limit: Reading,
}

impl HostMemory {
    fn parse(row: Row<'_>, bracket: Bounds, source: &Source<'_>) -> Decoded<Self> {
        let [id, sa, ta, va, st, tt, vt, sc, tc, vc, sl, tl, vl] = row.exact()?;
        require(id == source.id, InputError::Join)?;
        let host = Self {
            available: Reading::parse([sa, ta, va], bracket)?,
            total: Reading::parse([st, tt, vt], bracket)?,
            committed: Reading::parse([sc, tc, vc], bracket)?,
            limit: Reading::parse([sl, tl, vl], bracket)?,
        };
        let observed_times = host.times();
        if source.mode == Mode::Common {
            require(
                read_skew(&observed_times).is_none_or(|skew| skew == 0),
                InputError::Join,
            )?;
        }
        for (used, capacity) in [(host.available, host.total), (host.committed, host.limit)] {
            if let Some(((at, used), (capacity_at, capacity))) =
                used.measured().zip(capacity.measured())
            {
                // Equality of quantized times does not establish a common acquisition.
                if source.mode == Mode::Common && at == capacity_at {
                    require(used <= capacity, InputError::Value)?;
                }
            }
        }
        for reading in [host.total, host.limit] {
            require(
                reading.measured().is_none_or(|(_, n)| n > 0),
                InputError::Value,
            )?;
        }
        Ok(host)
    }

    fn times(&self) -> Vec<u64> {
        [self.available, self.total, self.committed, self.limit]
            .into_iter()
            .filter_map(Reading::at)
            .collect()
    }

    fn free_commit(&self, mode: Mode) -> Decoded<Reading> {
        match (mode, self.committed, self.limit) {
            (
                Mode::Common,
                Reading::Present { at, value: used },
                Reading::Present { value: limit, .. },
            ) => Ok(Reading::Present {
                at,
                value: limit.checked_sub(used).ok_or(InputError::Value)?,
            }),
            (Mode::Common, Reading::Denied, _) | (Mode::Common, _, Reading::Denied) => {
                Ok(Reading::Denied)
            }
            (Mode::Common, Reading::IdentityUnresolved, _)
            | (Mode::Common, _, Reading::IdentityUnresolved) => Ok(Reading::IdentityUnresolved),
            _ => Ok(Reading::Missing),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EdgeClaim {
    Continuous,
    Reset,
    ScopeChange,
    Unknown,
}

struct Edge<'a> {
    id: &'a str,
    from: Option<CpuPoint<'a>>,
    to: Option<CpuPoint<'a>>,
    claim: EdgeClaim,
}

impl<'a> Edge<'a> {
    fn parse(row: Row<'a>, seq: u64) -> Decoded<Self> {
        let [
            id,
            from_seq,
            to_seq,
            from_epoch,
            from_scope,
            to_epoch,
            to_scope,
            status,
            proof,
        ] = row.exact()?;
        require(
            seq > 1 && number(from_seq)? == seq - 1 && number(to_seq)? == seq,
            InputError::Join,
        )?;
        let claim = match status {
            "continuous" => EdgeClaim::Continuous,
            "reset" => EdgeClaim::Reset,
            "scope_change" => EdgeClaim::ScopeChange,
            "unknown" => EdgeClaim::Unknown,
            _ => return Err(InputError::Format),
        };
        require(
            optional(proof, hash)?.is_some() == (claim == EdgeClaim::Continuous),
            InputError::Format,
        )?;
        Ok(Self {
            id: token(id)?,
            from: CpuPoint::parse(from_epoch, from_scope)?,
            to: CpuPoint::parse(to_epoch, to_scope)?,
            claim,
        })
    }

    fn check(&self, previous: StreamValue<'_>, current: StreamValue<'_>) -> Decoded<()> {
        require(
            self.from == previous.cpu && self.to == current.cpu,
            InputError::Join,
        )?;
        if let Some((from, to)) = self.from.zip(self.to) {
            let matches_claim = match self.claim {
                EdgeClaim::Continuous => from == to,
                EdgeClaim::Reset => from.epoch != to.epoch,
                EdgeClaim::ScopeChange => from.scope != to.scope,
                EdgeClaim::Unknown => true,
            };
            require(matches_claim, InputError::Join)?;
        } else {
            require(self.claim != EdgeClaim::Continuous, InputError::Join)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct CpuTotal {
    intervals: u64,
    covered: u64,
    cpu: u64,
    zero: u64,
}

impl CpuTotal {
    fn add(&mut self, elapsed: u64, delta: u64) -> Decoded<()> {
        self.intervals += 1;
        self.covered = self.covered.checked_add(elapsed).ok_or(InputError::Value)?;
        self.cpu = self.cpu.checked_add(delta).ok_or(InputError::Value)?;
        self.zero += u64::from(delta == 0);
        Ok(())
    }

    fn summary(&self, scope_index: usize) -> Value {
        json!({
            "scope_index": scope_index, "valid_edges": self.intervals, "zero_edges": self.zero,
            "covered_ns": self.covered,
            "cpu_ns_lower_bound": (self.intervals != 0).then_some(self.cpu),
        })
    }
}

#[derive(Default)]
struct CpuStream<'a> {
    totals: [CpuTotal; 4],
    retired_epochs: BTreeSet<&'a str>,
    last_witnessed_epoch: Option<&'a str>,
    candidates: u64,
    unknown: u64,
}

impl<'a> CpuStream<'a> {
    fn record(
        &mut self,
        source: &Source<'a>,
        previous: StreamValue<'a>,
        current: StreamValue<'a>,
        edge: Option<&Edge<'a>>,
        gap: u64,
    ) -> Decoded<()> {
        self.candidates += 1;
        if let Some(from) = previous.cpu {
            self.last_witnessed_epoch = Some(from.epoch);
        }
        if let Some(edge) = edge {
            edge.check(previous, current)?;
            // A missing endpoint supplies no accounting value. An explicit reset still
            // retires the last epoch witnessed by this stream.
            if edge.claim == EdgeClaim::Reset
                && let Some(epoch) = self.last_witnessed_epoch.take()
            {
                self.retired_epochs.insert(epoch);
            }
        }
        if let Some(cpu) = current.cpu {
            require(!self.retired_epochs.contains(cpu.epoch), InputError::Join)?;
        }
        let contribution = cpu_contribution(previous, current, edge, gap)?;
        if let Some((scope, elapsed, delta)) = contribution {
            let index = source
                .scopes
                .iter()
                .position(|candidate| candidate.id == scope)
                .ok_or(InputError::Join)?;
            self.totals[index].add(elapsed, delta)?;
        } else {
            self.unknown += 1;
        }
        Ok(())
    }

    fn summary(&self, source: &Source<'_>) -> Value {
        let totals: Vec<_> = self
            .totals
            .iter()
            .take(source.scopes.len())
            .enumerate()
            .map(|(index, total)| total.summary(index))
            .collect();
        json!({
            "candidate_edges": self.candidates, "unknown_edges": self.unknown,
            "valid_edges": self.candidates - self.unknown, "scopes": totals,
        })
    }
}

fn cpu_contribution<'a>(
    previous: StreamValue<'a>,
    current: StreamValue<'a>,
    edge: Option<&Edge<'a>>,
    gap: u64,
) -> Decoded<Option<(&'a str, u64, u64)>> {
    if !edge.is_some_and(|edge| edge.claim == EdgeClaim::Continuous) {
        return Ok(None);
    }
    let Some((((first, before), (last, after)), cpu)) = previous
        .reading
        .measured()
        .zip(current.reading.measured())
        .zip(current.cpu)
    else {
        return Err(InputError::Join);
    };
    let delta = after.checked_sub(before).ok_or(InputError::Value)?;
    let elapsed = last.checked_sub(first).ok_or(InputError::Value)?;
    Ok((elapsed != 0 && elapsed <= gap).then_some((cpu.scope, elapsed, delta)))
}

fn read_skew(times: &[u64]) -> Option<u64> {
    Some(times.iter().max()? - times.iter().min()?)
}

enum Candidate {
    Read(Bounds),
    Fields(Vec<u64>),
    Absent(Reading),
    Excluded,
}

impl Candidate {
    fn read_times(&self) -> impl Iterator<Item = Bounds> + '_ {
        let (single, fields): (Option<Bounds>, &[u64]) = match self {
            Self::Read(time) => (Some(*time), &[]),
            Self::Fields(times) => (None, times),
            _ => (None, &[]),
        };
        single
            .into_iter()
            .chain(fields.iter().copied().map(Bounds::point))
    }
}

impl From<Reading> for Candidate {
    fn from(reading: Reading) -> Self {
        match reading.at() {
            Some(at) => Self::Read(Bounds::point(at)),
            None => Self::Absent(reading),
        }
    }
}

#[derive(Default)]
struct Gaps {
    first: Option<u64>,
    last: Option<u64>,
    max: Option<u64>,
    over_limit: u64,
}

impl Gaps {
    fn add(&mut self, time: Bounds, limit: u64) {
        if let Some(last) = self.last {
            let gap = time.first - last;
            increase(&mut self.max, gap);
            self.over_limit += u64::from(gap > limit);
        }
        self.first.get_or_insert(time.first);
        self.last = Some(time.last);
    }
}

#[derive(Default)]
struct Trace {
    candidates: Vec<(Bounds, Candidate)>,
}

struct Coverage<'a> {
    window: &'a Window<'a>,
    span: Option<Bounds>,
    end_attributed: bool,
}

impl Trace {
    fn add(&mut self, bracket: Bounds, reading: impl Into<Candidate>) {
        self.candidates.push((bracket, reading.into()));
    }

    fn summary(&self, coverage: Coverage<'_>) -> Value {
        let window = coverage.window;
        let mut valid = 0;
        let mut excluded = 0;
        let mut missing = 0;
        let mut denied = 0;
        let mut unresolved = 0;
        let mut observed = Gaps::default();
        let mut within = Gaps::default();
        let mut bad_skew = 0;
        let mut incomplete = 0;
        let mut max_span = None;
        let mut max_skew = None;
        for (bracket, fact) in &self.candidates {
            increase(&mut max_span, bracket.span());
            // Brackets are inclusive on the wire. The required span excludes its drain bound.
            let in_span = coverage.span.filter(|span| {
                span.first < span.last && bracket.first < span.last && span.first <= bracket.last
            });
            let mut reads = fact.read_times();
            if let Some(first) = reads.next() {
                let mut last = first.last;
                let mut fully_inside = true;
                for time in std::iter::once(first).chain(reads) {
                    observed.add(time, window.gap);
                    last = time.last;
                    if let Some(span) = in_span {
                        if span.first <= time.first && time.last < span.last {
                            within.add(time, window.gap);
                        } else {
                            fully_inside = false;
                        }
                    }
                }
                let skew = last - first.first;
                valid += 1;
                increase(&mut max_skew, skew);
                if in_span.is_some() {
                    incomplete += u64::from(!fully_inside);
                    bad_skew += u64::from(
                        fully_inside && (skew > window.skew || bracket.span() > window.skew),
                    );
                }
                continue;
            }

            match fact {
                Candidate::Excluded => excluded += 1,
                Candidate::Absent(Reading::Denied) => denied += 1,
                Candidate::Absent(Reading::IdentityUnresolved) => unresolved += 1,
                _ => missing += 1,
            }
            incomplete += u64::from(in_span.is_some());
        }
        let span = coverage.span;
        let leading = span
            .zip(within.first)
            .map(|(span, first)| first - span.first);
        let trailing = span.zip(within.last).map(|(span, last)| span.last - last);
        let uncovered = span.filter(|_| within.first.is_none()).map(Bounds::span);
        let outside_first = span.map(|span| {
            window
                .observed
                .first
                .min(span.last)
                .saturating_sub(span.first)
        });
        let outside_last = span.map(|span| {
            span.last
                .saturating_sub(window.observed.last.max(span.first))
        });
        let reasons = [
            span.is_none(),
            !coverage.end_attributed,
            uncovered.is_some(),
            outside_first.is_some_and(|ns| ns > 0) || outside_last.is_some_and(|ns| ns > 0),
            leading.is_some_and(|ns| ns > window.gap)
                || trailing.is_some_and(|ns| ns > window.gap)
                || within.over_limit > 0,
            incomplete > 0,
            bad_skew > 0,
        ];
        let reason_codes: Vec<_> = reasons
            .into_iter()
            .enumerate()
            .filter_map(|(code, applies)| applies.then_some(code))
            .collect();
        json!({
            "samples": [self.candidates.len() as u64, valid, excluded, missing + denied + unresolved, denied, unresolved],
            "observed": [observed.first, observed.last, observed.max, Some(observed.over_limit), max_span, max_skew],
            "span": [
                span.map(|span| span.first), span.map(|span| span.last),
                leading, within.max, trailing, uncovered, outside_first, outside_last,
            ],
            "span_counts": [within.over_limit, incomplete, bad_skew],
            "reason_codes": reason_codes,
        })
    }
}

fn increase(max: &mut Option<u64>, next: u64) {
    *max = Some(max.map_or(next, |max| max.max(next)));
}

fn decrease(min: &mut Option<u64>, next: u64) {
    *min = Some(min.map_or(next, |min| min.min(next)));
}

struct Extreme {
    extreme: Option<u64>,
    low: bool,
    trace: Trace,
}

impl Extreme {
    fn new(low: bool) -> Self {
        Self {
            extreme: None,
            low,
            trace: Trace::default(),
        }
    }

    fn add(&mut self, bracket: Bounds, sample: Reading) {
        self.trace.add(bracket, sample);
        if let Some((_, value)) = sample.measured() {
            if self.low {
                decrease(&mut self.extreme, value);
            } else {
                increase(&mut self.extreme, value);
            }
        }
    }

    fn summary(&self, coverage: Coverage<'_>) -> Value {
        json!([self.extreme, self.trace.summary(coverage)])
    }
}

#[derive(Default)]
struct StreamState<'a> {
    trace: Trace,
    cpu: CpuStream<'a>,
    previous: StreamValue<'a>,
    current: StreamValue<'a>,
    max: Option<u64>,
}

#[derive(Default)]
struct PairSum {
    max: Option<u64>,
    trace: Trace,
    outside_skew: u64,
    incompatible: u64,
}

impl PairSum {
    fn add(
        &mut self,
        bracket: Bounds,
        a: Reading,
        b: Reading,
        skew_limit: u64,
        compatible: bool,
    ) -> Decoded<()> {
        let fact = match (a, b) {
            (
                Reading::Present {
                    at: first,
                    value: left,
                },
                Reading::Present {
                    at: last,
                    value: right,
                },
            ) => {
                if !compatible {
                    self.incompatible += 1;
                    Candidate::Excluded
                } else if first.abs_diff(last) > skew_limit {
                    self.outside_skew += 1;
                    Candidate::Excluded
                } else {
                    increase(
                        &mut self.max,
                        left.checked_add(right).ok_or(InputError::Value)?,
                    );
                    Candidate::Read(Bounds {
                        first: first.min(last),
                        last: first.max(last),
                    })
                }
            }
            (Reading::Denied, _) | (_, Reading::Denied) => Reading::Denied.into(),
            (Reading::IdentityUnresolved, _) | (_, Reading::IdentityUnresolved) => {
                Reading::IdentityUnresolved.into()
            }
            _ => Reading::Missing.into(),
        };
        self.trace.add(bracket, fact);
        Ok(())
    }
}

struct Memory {
    available: Extreme,
    committed: Extreme,
    free_common: Extreme,
    free_independent: Option<u64>,
    pair: PairSum,
    shared_max: Option<u64>,
    isolated_lower_bound: Option<u64>,
}

impl Memory {
    fn new() -> Self {
        Self {
            available: Extreme::new(true),
            committed: Extreme::new(false),
            free_common: Extreme::new(true),
            free_independent: None,
            pair: PairSum::default(),
            shared_max: None,
            isolated_lower_bound: None,
        }
    }

    fn host(&mut self, host: &HostMemory, mode: Mode, bracket: Bounds) -> Decoded<()> {
        self.available.add(bracket, host.available);
        self.committed.add(bracket, host.committed);
        if mode == Mode::Common {
            self.free_common.add(bracket, host.free_commit(mode)?);
        }
        Ok(())
    }

    fn summary<'a>(&self, coverage: impl Fn() -> Coverage<'a>, sources: &[Source<'_>]) -> Value {
        let min_free = match (self.free_common.extreme, self.free_independent) {
            (Some(common), Some(independent)) => {
                let scope = |metric| {
                    sources
                        .iter()
                        .find(|source| source.metric == metric)
                        .map(|source| source.scopes[0].id)
                };
                (scope(Metric::HostMemory) == scope(Metric::FreeCommit))
                    .then_some(common.min(independent))
            }
            (common, independent) => common.or(independent),
        };
        let lower_bound = self
            .shared_max
            .into_iter()
            .chain(self.isolated_lower_bound)
            .max();
        json!({
            "min_available_physical_bytes": self.available.summary(coverage()),
            "max_host_committed_bytes": self.committed.summary(coverage()),
            "min_free_commit_bytes": min_free,
            "common_free_commit_bytes": self.free_common.summary(coverage()),
            "independent_free_commit_bytes": self.free_independent,
            "max_bracket_sum_private_commit_bytes": self.pair.max,
            "bracket_sum_coverage": self.pair.trace.summary(coverage()),
            "bracket_sum_outside_skew": self.pair.outside_skew,
            "bracket_sum_incompatible_scope": self.pair.incompatible,
            "max_shared_counter_private_commit_bytes": self.shared_max,
            "isolated_subset_private_commit_lower_bound_bytes": self.isolated_lower_bound,
            "joint_private_commit_lower_bound_bytes": lower_bound,
        })
    }
}

struct Measurements<'a> {
    streams: Vec<StreamState<'a>>,
    events: BTreeSet<&'a str>,
    brackets: u64,
    previous_bracket: Option<Bounds>,
    max_span: Option<u64>,
    max_skew: Option<u64>,
    max_bracket_gap: Option<u64>,
    memory: Memory,
    lane_memory: [Option<usize>; 2],
}

impl<'a> Measurements<'a> {
    fn new(sources: &[Source<'a>]) -> Self {
        let [a, b] = [Slot::A, Slot::B].map(|slot| {
            sources.iter().position(|source| {
                source.metric == Metric::PrivateCommit && source.subject == Subject::Lane(slot)
            })
        });
        Self {
            streams: sources.iter().map(|_| StreamState::default()).collect(),
            events: BTreeSet::new(),
            brackets: 0,
            previous_bracket: None,
            max_span: None,
            max_skew: None,
            max_bracket_gap: None,
            memory: Memory::new(),
            lane_memory: [a, b],
        }
    }

    fn read_bracket(
        &mut self,
        rows: &mut Rows<'a>,
        sources: &[Source<'a>],
        lanes: &[NativeLane<'a>],
        window: &Window<'_>,
    ) -> Decoded<()> {
        let [sequence, first, last] = rows.next("bracket")?.exact()?;
        let bracket = Bounds::parse(first, last)?;
        self.brackets += 1;
        require(
            number(sequence)? == self.brackets
                && window.observed.contains(bracket.first)
                && window.observed.contains(bracket.last),
            InputError::Value,
        )?;
        if let Some(previous) = self.previous_bracket {
            let gap = bracket
                .first
                .checked_sub(previous.last)
                .filter(|gap| *gap != 0)
                .ok_or(InputError::Value)?;
            increase(&mut self.max_bracket_gap, gap);
        }
        self.previous_bracket = Some(bracket);
        increase(&mut self.max_span, bracket.span());
        self.read_values(rows, sources, lanes, window, bracket)?;
        self.read_edges(rows, sources, window.gap)
    }

    fn read_values(
        &mut self,
        rows: &mut Rows<'a>,
        sources: &[Source<'a>],
        lanes: &[NativeLane<'a>],
        window: &Window<'_>,
        bracket: Bounds,
    ) -> Decoded<()> {
        let mut times = Vec::with_capacity(sources.len() + 3);
        for (state, source) in self.streams.iter_mut().zip(sources) {
            if source.metric == Metric::HostMemory {
                let host = HostMemory::parse(rows.next("host")?, bracket, source)?;
                let mut fields = host.times();
                times.extend(fields.iter().copied());
                let sample = match fields.first().copied() {
                    Some(_) if source.mode == Mode::FieldReads => {
                        fields.sort_unstable();
                        Candidate::Fields(fields)
                    }
                    Some(at) => Candidate::Read(Bounds::point(at)),
                    None => Candidate::from(host.available),
                };
                state.trace.add(bracket, sample);
                self.memory.host(&host, source.mode, bracket)?;
                continue;
            }
            state.current = StreamValue::parse(
                rows.next("value")?,
                bracket,
                source,
                lanes,
                &mut self.events,
            )?;
            let reading = state.current.reading;
            state.trace.add(bracket, reading);
            times.extend(reading.at());
            if source.metric == Metric::FreeCommit
                && let Some((_, value)) = reading.measured()
            {
                decrease(&mut self.memory.free_independent, value);
            }
            if source.metric == Metric::PrivateCommit
                && let Some((_, value)) = reading.measured()
            {
                increase(&mut state.max, value);
                if source.mode == Mode::SharedCounter {
                    increase(&mut self.memory.shared_max, value);
                }
                if source.additive_parent.is_some() {
                    increase(&mut self.memory.isolated_lower_bound, value);
                }
            }
        }
        if let Some(skew) = read_skew(&times) {
            increase(&mut self.max_skew, skew);
        }
        if window.lanes == 2 {
            let [a, b] = self
                .lane_memory
                .map(|slot| slot.map_or(Reading::Missing, |i| self.streams[i].current.reading));
            let compatible = match self.lane_memory {
                [Some(a), Some(b)] => sources[a].scopes[0].class == sources[b].scopes[0].class,
                _ => false,
            };
            self.memory
                .pair
                .add(bracket, a, b, window.skew, compatible)?;
        }
        Ok(())
    }

    fn read_edges(&mut self, rows: &mut Rows<'a>, sources: &[Source<'a>], gap: u64) -> Decoded<()> {
        let mut edges = std::array::from_fn::<_, 8, _>(|_| None);
        let mut last_index = None;
        while rows.at("cpu_edge") {
            let edge = Edge::parse(rows.next("cpu_edge")?, self.brackets)?;
            let index = sources
                .iter()
                .position(|source| source.id == edge.id && source.metric == Metric::Cpu)
                .ok_or(InputError::Join)?;
            require(last_index.is_none_or(|last| last < index), InputError::Join)?;
            last_index = Some(index);
            edges[index] = Some(edge);
        }
        for ((state, source), edge) in self.streams.iter_mut().zip(sources).zip(&edges) {
            if source.metric == Metric::Cpu {
                if self.brackets > 1 {
                    state
                        .cpu
                        .record(source, state.previous, state.current, edge.as_ref(), gap)?;
                }
                state.previous = state.current;
            }
        }
        Ok(())
    }
}

fn trial_coverage<'a>(window: &'a Window<'a>, lanes: &[NativeLane<'_>]) -> Coverage<'a> {
    let span = lanes
        .iter()
        .try_fold(None, |combined: Option<Bounds>, lane| {
            let next = lane.coverage_span()?;
            Some(Some(combined.map_or(next, |current| Bounds {
                first: current.first.min(next.first),
                last: current.last.max(next.last),
            })))
        })
        .flatten();
    Coverage {
        window,
        span,
        end_attributed: lanes.iter().all(|lane| lane.end.bound.is_some()),
    }
}

struct Footer<'a> {
    reason: &'a str,
    final_offset: u64,
}

impl<'a> Footer<'a> {
    fn parse(rows: &mut Rows<'a>, brackets: u64, observed_end: u64) -> Decoded<Self> {
        let [records, bracket_count, final_offset, reason] = rows.next("footer")?.exact()?;
        let final_offset = offset(final_offset)?;
        require(
            number(records)? == rows.count as u64
                && number(bracket_count)? == brackets
                && final_offset == observed_end,
            InputError::Value,
        )?;
        require(
            rows.lines.peek().is_none()
                && matches!(
                    reason,
                    "complete" | "window_cutoff" | "budget_cutoff" | "aborted"
                ),
            InputError::Format,
        )?;
        Ok(Self {
            reason,
            final_offset,
        })
    }
}

/// Parse and summarize one finite packet. JSON duration and overlap pairs carry inclusive
/// lower/upper bounds. Host metric pairs carry the observed extremum and its coverage.
/// Declared sources and observed/derived claims remain subject to external qualification.
///
/// Coverage arrays have fixed orders. "samples" gives candidate, valid, excluded, total
/// missing, denied and unresolved counts. "observed" gives first read, last read, maximum
/// read gap, count of gaps over the limit, maximum bracket span and maximum read skew.
/// "span" gives required start/exclusive end, leading/interior/trailing gaps, fully uncovered span,
/// and leading/trailing lengths outside the observed window. Timing values use ns.
/// "span_counts" counts over-limit gaps, missing or excluded brackets, and over-limit
/// skew in the required span. "reason_codes" indexes the report's coverage reason list.
/// An independent free-commit minimum uses the independent source's coverage. The combined
/// minimum uses readings from one declared scope. A source marked as a joint additive subset
/// refers to the packet's sole joint source.
///
/// # Errors
///
/// Returns the stable rejection reason for malformed, contradictory or unsealed input.
pub fn analyze(bytes: &[u8], kind: InputKind) -> Decoded<Value> {
    require(bytes.len() <= INPUT_CAP, InputError::TooLarge)?;
    let digest = blake3::hash(bytes);
    if let InputKind::Sealed(expected) = kind {
        require(expected == digest, InputError::Integrity)?;
    }
    let mut rows = Rows::new(bytes)?;
    let window = Window::parse(rows.next(WIRE_VERSION)?, kind)?;
    let mut plans = Vec::with_capacity(window.lanes);
    for slot in [Slot::A, Slot::B].into_iter().take(window.lanes) {
        plans.push(LanePlan::parse(rows.next("lane")?, slot)?);
    }
    let sources = read_sources(&mut rows, &window)?;
    let mut lanes = Vec::with_capacity(plans.len());
    for plan in plans {
        let lane = NativeLane::parse(&mut rows, plan, window.clock)?;
        require(
            !lanes.iter().any(|other: &NativeLane<'_>| {
                lane.plan.key.run == other.plan.key.run
                    || lane
                        .receipt
                        .id
                        .root
                        .is_some_and(|root| Some(root) == other.receipt.id.root)
            }),
            InputError::Join,
        )?;
        lanes.push(lane);
    }
    let mut measurements = Measurements::new(&sources);
    while rows.at("bracket") {
        measurements.read_bracket(&mut rows, &sources, &lanes, &window)?;
    }
    for lane in &mut lanes {
        lane.finish(rows.next("lane_end")?, window.clock)?;
    }
    let footer = Footer::parse(&mut rows, measurements.brackets, window.observed.last)?;
    if matches!(footer.reason, "window_cutoff" | "budget_cutoff") {
        for collector in lanes.iter_mut().filter_map(|lane| lane.collector.as_mut()) {
            // Receipt order was verified above. Keep the claim while withholding attribution
            // if the latest possible drain exceeds this packet's evidence horizon.
            collector.drain = collector
                .drain
                .filter(|drain| drain.last <= footer.final_offset);
        }
    }
    let lane_summary = lanes
        .iter()
        .map(|lane| {
            let collector = lane.collector.as_ref().ok_or(InputError::Truncated)?;
            Ok(lane.summary(collector))
        })
        .collect::<Decoded<Vec<_>>>()?;
    let stream_summary: Vec<_> = sources
        .iter()
        .zip(&measurements.streams)
        .map(|(source, state)| {
            let coverage = source.lane(&lanes).map_or_else(
                || trial_coverage(&window, &lanes),
                |lane| Coverage {
                    window: &window,
                    span: lane.coverage_span(),
                    end_attributed: lane.end.bound.is_some(),
                },
            );
            let cpu = if source.metric == Metric::Cpu {
                state.cpu.summary(source)
            } else {
                Value::Null
            };
            let mut summary = source.summary(state.trace.summary(coverage), cpu);
            if source.metric == Metric::PrivateCommit {
                summary["max_private_commit_bytes"] = json!(state.max);
            }
            summary
        })
        .collect();
    Ok(json!({
        "version": SUMMARY_VERSION, "input_kind": kind.name(), "input_blake3": digest.to_hex().as_str(),
        "trial": window.trial, "plan_digest": window.plan, "provenance_digest": window.provenance,
        "coverage_reason_codes": COVERAGE_REASONS,
        "clock": {
            "host_boot": window.host, "domain": window.clock, "effective_resolution_ns": window.resolution,
            "utc_anchor_unix_ns": window.utc, "utc_uncertainty_ns": window.uncertainty,
            "anchor_offset_ns": window.anchor, "logical_cpus": window.cpus,
        },
        "window": {
            "planned_ns": [window.planned.first, window.planned.last],
            "observed_ns": [window.observed.first, window.observed.last],
            "elapsed_ns": window.observed.span(), "end_reason": footer.reason, "final_ns": footer.final_offset,
            "brackets": measurements.brackets, "max_bracket_span_ns": measurements.max_span,
            "max_read_skew_ns": measurements.max_skew, "max_inter_bracket_gap_ns": measurements.max_bracket_gap,
            "admitted_max_skew_ns": window.skew, "admitted_max_gap_ns": window.gap,
        },
        "lanes": lane_summary, "command_overlap_ns": bounds_json(overlap(&lanes)),
        "sources": stream_summary, "memory": measurements.memory.summary(|| trial_coverage(&window, &lanes), &sources),
        "metric_interpretation": {
            "sampled_host_minima": "upper_bounds_on_window_minima",
            "bracket_sum": "staggered_diagnostic",
            "shared_max": "sampled_scope_lower_bound_pending_source_review",
            "cpu": "witnessed_scope_lower_bound",
        }
    }))
}

/// Run the offline command with portable file and output adapters.
pub fn cli(args: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    cli_with(args, out, err, regular_file)
}

fn regular_file(path: &Path) -> Result<File, CliError> {
    let staged = symlink_metadata(path).map_err(|_| CliError::Io("input_file_failed"))?;
    if !staged.is_file() {
        return Err(CliError::Invalid("input_not_regular"));
    }
    let file = File::open(path).map_err(|_| CliError::Io("input_file_failed"))?;
    let opened = file
        .metadata()
        .map_err(|_| CliError::Io("input_file_failed"))?;
    if !opened.is_file() {
        return Err(CliError::Invalid("input_not_regular"));
    }
    Ok(file)
}

enum CliError {
    Invalid(&'static str),
    Io(&'static str),
}

fn parse_args(args: &[OsString]) -> Result<(&Path, InputKind), CliError> {
    match args {
        [flag, path] if flag == "--fixture" && !path.is_empty() => {
            Ok((Path::new(path), InputKind::Fixture))
        }
        [flag, path, pin, digest]
            if flag == "--sealed" && pin == "--expect-blake3" && !path.is_empty() =>
        {
            let digest = digest
                .to_str()
                .and_then(|s| hash(s).ok())
                .and_then(|hex| blake3::Hash::from_hex(hex).ok())
                .ok_or(CliError::Invalid("usage"))?;
            Ok((Path::new(path), InputKind::Sealed(digest)))
        }
        _ => Err(CliError::Invalid("usage")),
    }
}

struct SummaryBytes(Vec<u8>);

impl Write for SummaryBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > OUTPUT_CAP - self.0.len() {
            return Err(io::Error::other("summary limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn cli_with<R: Read>(
    args: &[OsString],
    out: &mut dyn Write,
    err: &mut dyn Write,
    open: impl FnOnce(&Path) -> Result<R, CliError>,
) -> u8 {
    match emit(args, out, open) {
        Ok(()) => 0,
        Err(failure) => {
            let (code, tag) = match failure {
                CliError::Invalid(tag) => (2, tag),
                CliError::Io(tag) => (1, tag),
            };
            let _ = writeln!(err, "{tag}");
            code
        }
    }
}

fn emit<R: Read>(
    args: &[OsString],
    out: &mut dyn Write,
    open: impl FnOnce(&Path) -> Result<R, CliError>,
) -> Result<(), CliError> {
    let (path, kind) = parse_args(args)?;
    let mut bytes = Vec::new();
    open(path)?
        .take(INPUT_CAP as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| CliError::Io("input_read_failed"))?;
    if bytes.len() > INPUT_CAP {
        return Err(CliError::Invalid("input_too_large"));
    }
    let summary = analyze(&bytes, kind).map_err(|error| CliError::Invalid(error.tag()))?;
    let mut serialized = SummaryBytes(Vec::new());
    serde_json::to_writer(&mut serialized, &summary)
        .map_err(|_| CliError::Invalid("summary_too_large"))?;
    serialized
        .write_all(b"\n")
        .map_err(|_| CliError::Invalid("summary_too_large"))?;
    out.write_all(&serialized.0)
        .map_err(|_| CliError::Io("stdout_write_failed"))?;
    out.flush()
        .map_err(|_| CliError::Io("stdout_flush_failed"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const H: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const J: &str = "2222222222222222222222222222222222222222222222222222222222222222";
    const K: &str = "3333333333333333333333333333333333333333333333333333333333333333";
    const HOST: &str =
        "source\thostmem\thost_memory\thost\tmono\tcommon\thost-source\tbytes\tsystem\t-\t-";
    const CPU: &str = "source\tcpu\tcpu\thost\tmono\tcumulative\thost-cpu\tcpu_ns\ts1:witnessed_subset,s2:continuous_scope\t-\t-";

    struct Packet {
        class: &'static str,
        pair: bool,
        resolution: u64,
        skew: u64,
        gap: u64,
        observed_start: u64,
        observed_end: u64,
        sources: Vec<String>,
        body: Vec<String>,
        lane_a: LaneRows,
        lane_b: LaneRows,
        end: &'static str,
    }

    struct LaneRows {
        slot: &'static str,
        run: &'static str,
        role: &'static str,
        root: &'static str,
        observed: &'static str,
        start: &'static str,
        terminal: &'static str,
        claim: &'static str,
        exit: &'static str,
        census: &'static str,
        count: &'static str,
        begin: String,
        end: String,
        drain: String,
        drain_proof: &'static str,
        observation: &'static str,
    }

    impl LaneRows {
        fn new(a: bool) -> Self {
            let (slot, run, role, root, begin, end, drain) = if a {
                ("A", "run-a", "builder", "root-a", 20, 70, 90)
            } else {
                ("B", "run-b", "checker", "root-b", 50, 95, 110)
            };
            Self {
                slot,
                run,
                role,
                root,
                observed: H,
                start: J,
                terminal: K,
                claim: "success",
                exit: "0",
                census: H,
                count: "3",
                begin: point(begin),
                end: point(end),
                drain: point(drain),
                drain_proof: H,
                observation: "drained",
            }
        }

        fn key(&self) -> String {
            format!("{}\t{}\t{}", self.slot, self.run, self.role)
        }

        fn receipt(&self) -> [String; 3] {
            let id = format!("{}\t{}\t{}", self.key(), self.root, self.observed);
            let start_proof =
                if self.begin == no_time("missing") || self.begin == no_time("unreadable") {
                    "-"
                } else {
                    H
                };
            let terminal_proof =
                if self.end == no_time("missing") || self.end == no_time("unreadable") {
                    "-"
                } else {
                    H
                };
            [
                format!(
                    "receipt\t{id}\t{}\t{}\t{}\t{}\t{}\t{}",
                    self.start, self.terminal, self.claim, self.exit, self.census, self.count
                ),
                endpoint("command_begin", &id, self.start, start_proof, &self.begin),
                endpoint("command_end", &id, self.terminal, terminal_proof, &self.end),
            ]
        }

        fn collector(&self) -> String {
            format!(
                "lane_end\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                self.key(),
                self.root,
                self.observed,
                self.terminal,
                self.claim,
                self.exit,
                self.observation,
                self.drain_proof,
                self.drain
            )
        }
    }

    fn endpoint(kind: &str, id: &str, receipt: &str, proof: &str, time: &str) -> String {
        let (status, rest) = time.split_once('\t').unwrap();
        format!("{kind}\t{id}\t{receipt}\t{status}\t{proof}\t{rest}")
    }

    fn point(ns: u64) -> String {
        format!("present\tmono\t{ns}\t{ns}")
    }

    fn no_time(status: &str) -> String {
        format!("{status}\t-\t-\t-")
    }

    impl Packet {
        fn new(pair: bool) -> Self {
            Self {
                class: "fixture",
                pair,
                resolution: 1,
                skew: 10,
                gap: 40,
                observed_start: 0,
                observed_end: 120,
                sources: Vec::new(),
                body: Vec::new(),
                lane_a: LaneRows::new(true),
                lane_b: LaneRows::new(false),
                end: "complete",
            }
        }

        fn bytes(&self) -> Vec<u8> {
            let shape = if self.pair { "pair" } else { "solo" };
            let mut rows = vec![format!(
                "{WIRE_VERSION}\t{}\ttrial\t{shape}\t{H}\t{J}\tboot\tmono\t{}\t1000\t2\t0\t0\t120\t{}\t{}\t{}\t{}\t8",
                self.class,
                self.resolution,
                self.observed_start,
                self.observed_end,
                self.skew,
                self.gap
            )];
            let lanes = [&self.lane_a, &self.lane_b];
            let lanes = if self.pair { &lanes[..] } else { &lanes[..1] };
            rows.extend(
                lanes
                    .iter()
                    .map(|lane| format!("lane\t{}\t{H}\t{H}\t3", lane.key())),
            );
            rows.extend(self.sources.iter().cloned());
            rows.extend(lanes.iter().flat_map(|lane| lane.receipt()));
            rows.extend(self.body.iter().cloned());
            rows.extend(lanes.iter().map(|lane| lane.collector()));
            let brackets = self
                .body
                .iter()
                .filter(|row| row.starts_with("bracket\t"))
                .count();
            rows.push(format!(
                "footer\t{}\t{brackets}\t{}\t{}\n",
                rows.len() + 1,
                self.observed_end,
                self.end
            ));
            rows.join("\n").into_bytes()
        }

        fn summary(&self) -> Value {
            let bytes = self.bytes();
            let kind = if self.class == "sealed" {
                InputKind::Sealed(blake3::hash(&bytes))
            } else {
                InputKind::Fixture
            };
            analyze(&bytes, kind).unwrap()
        }
    }

    fn replace(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
        let text = std::str::from_utf8(bytes).unwrap();
        assert!(text.contains(from), "missing rewrite input");
        text.replacen(from, to, 1).into_bytes()
    }

    fn fixture() -> Vec<u8> {
        Packet::new(false).bytes()
    }

    fn fixture_args() -> Vec<OsString> {
        ["--fixture", "staged.packet"]
            .into_iter()
            .map(OsString::from)
            .collect()
    }

    fn sealed_args(bytes: &[u8]) -> Vec<OsString> {
        [
            OsString::from("--sealed"),
            OsString::from("staged.packet"),
            OsString::from("--expect-blake3"),
            OsString::from(blake3::hash(bytes).to_hex().as_str()),
        ]
        .into()
    }

    fn run<R: Read>(args: &[OsString], reader: R) -> (u8, Vec<u8>, Vec<u8>) {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let exit = cli_with(args, &mut out, &mut err, |path| {
            assert_eq!(path, Path::new("staged.packet"));
            Ok(reader)
        });
        (exit, out, err)
    }

    fn summarize_cli(args: &[OsString], bytes: &[u8]) -> Value {
        let (exit, out, err) = run(args, bytes);
        assert_eq!((exit, err.as_slice()), (0, b"".as_slice()));
        assert!(out.len() <= OUTPUT_CAP && out.ends_with(b"\n"));
        serde_json::from_slice(&out).unwrap()
    }

    fn private_source(id: &str, slot: &str, scope: &str, class: &str, additive: bool) -> String {
        let proof = if additive { H } else { "-" };
        let parent = if additive { "owned-pair" } else { "-" };
        format!(
            "source\t{id}\tprivate_commit\t{slot}\tmono\tindependent\tprivate\tbytes\t{scope}:{class}\t{parent}\t{proof}"
        )
    }

    fn private_packet(shared: bool) -> Packet {
        let mut packet = Packet::new(true);
        packet.sources = vec![
            private_source("pa", "A", "owned-a", "owned_tree", shared),
            private_source("pb", "B", "owned-b", "owned_tree", shared),
        ];
        if shared {
            packet.sources.push("source\tjoint\tprivate_commit\tjoint\tmono\tshared_counter\tjoint-reader\tbytes\towned-pair\t-\t-".into());
        }
        packet
    }

    fn pair_values() -> [String; 7] {
        [
            "bracket\t1\t20\t40".into(),
            "value\tpa\tA\trun-a\troot-a\tpresent\t22\t80\t-\t-\t-\t-\t-".into(),
            "value\tpb\tB\trun-b\troot-b\tpresent\t38\t90\t-\t-\t-\t-\t-".into(),
            "bracket\t2\t51\t65".into(),
            "value\tpa\tA\trun-a\troot-a\tpresent\t55\t40\t-\t-\t-\t-\t-".into(),
            "value\tpb\tB\trun-b\troot-b\tpresent\t60\t30\t-\t-\t-\t-\t-".into(),
            "value\tjoint\t-\t-\t-\tpresent\t58\t123\t-\t-\tjoint-event\trun-a\trun-b".into(),
        ]
    }

    fn memory_bracket(seq: u64, at: u64, physical: u64, committed: u64) -> [String; 2] {
        [
            format!("bracket\t{seq}\t{at}\t{at}"),
            format!(
                "host\thostmem\tpresent\t{at}\t{physical}\tpresent\t{at}\t1000\tpresent\t{at}\t{committed}\tpresent\t{at}\t900"
            ),
        ]
    }

    fn timing_packet() -> Packet {
        let mut packet = Packet::new(true);
        packet.sources.push(HOST.into());
        for (seq, at) in [(1, 30), (2, 60), (3, 100)] {
            packet.body.extend(memory_bracket(seq, at, 400, 250));
        }
        packet
    }

    #[test]
    fn receipt_slot_run_role_and_root_mismatch() {
        let mut packet = private_packet(false);
        packet.body.extend(pair_values().into_iter().take(6));
        let bytes = packet.bytes();
        for (from, to) in [
            ("receipt\tA\trun-a\tbuilder", "receipt\tB\trun-a\tbuilder"),
            ("receipt\tA\trun-a\tbuilder", "receipt\tA\tother\tbuilder"),
            ("receipt\tA\trun-a\tbuilder", "receipt\tA\trun-a\tother"),
            ("value\tpa\tA\trun-a\troot-a", "value\tpa\tA\trun-a\troot-b"),
            ("value\tpa\tA\trun-a\troot-a", "value\tpa\tA\trun-b\troot-a"),
            (
                "command_end\tA\trun-a\tbuilder\troot-a",
                "command_end\tA\trun-a\tbuilder\troot-b",
            ),
            (
                "lane_end\tA\trun-a\tbuilder\troot-a",
                "lane_end\tA\trun-a\tbuilder\troot-b",
            ),
        ] {
            let changed = replace(&bytes, from, to);
            let (exit, out, err) = run(&fixture_args(), changed.as_slice());
            assert_eq!(
                (exit, out.as_slice(), err.as_slice()),
                (2, b"".as_slice(), b"input_join\n".as_slice()),
                "{from}"
            );
        }
        packet.lane_b.root = packet.lane_a.root;
        assert_eq!(
            analyze(&packet.bytes(), InputKind::Fixture),
            Err(InputError::Join)
        );
        assert_eq!(
            summarize_cli(&fixture_args(), &bytes)["lanes"][0]["native_agreement"],
            "agree"
        );
    }

    #[test]
    fn byte_seal_is_integrity_only() {
        let mut packet = Packet::new(false);
        packet.class = "sealed";
        packet.lane_a.census = J;
        let bytes = packet.bytes();
        let args = sealed_args(&bytes);
        let summary = summarize_cli(&args, &bytes);
        assert_eq!(summary["input_kind"], "sealed");
        assert_eq!(summary["lanes"][0]["native_agreement"], "census_mismatch");
        assert_eq!(summary["lanes"][0]["owned_drain"], "confirmed");
        let changed = replace(&bytes, "\ttrial\t", "\tother\t");
        let (exit, out, err) = run(&args, changed.as_slice());
        assert_eq!(
            (exit, out.as_slice(), err.as_slice()),
            (2, b"".as_slice(), b"input_integrity\n".as_slice())
        );
        assert_eq!(analyze(&bytes, InputKind::Fixture), Err(InputError::Format));
    }

    #[test]
    fn denied_or_coarse_source_keeps_missing_values() {
        let mut packet = private_packet(false);
        packet.resolution = 10;
        packet.body.extend([
            "bracket\t1\t30\t40".into(),
            "value\tpa\tA\trun-a\troot-a\tpresent\t30\t10\t-\t-\t-\t-\t-".into(),
            "value\tpb\tB\trun-b\troot-b\tdenied\t-\t-\t-\t-\t-\t-\t-".into(),
            "bracket\t2\t50\t60".into(),
            "value\tpa\tA\trun-a\troot-a\tpresent\t50\t4\t-\t-\t-\t-\t-".into(),
            "value\tpb\tB\trun-b\troot-b\tidentity_unresolved\t-\t-\t-\t-\t-\t-\t-".into(),
        ]);
        let summary = packet.summary();
        assert_eq!(summary["clock"]["effective_resolution_ns"], 10);
        let lane_b = &summary["sources"][1];
        assert!(lane_b["max_private_commit_bytes"].is_null());
        assert_eq!(lane_b["coverage"]["samples"][3], 2);
        assert_eq!(lane_b["coverage"]["samples"][4], 1);
        assert_eq!(lane_b["coverage"]["samples"][5], 1);
        assert!(summary["memory"]["max_shared_counter_private_commit_bytes"].is_null());
        let bytes = replace(&packet.bytes(), "denied\t-\t-", "denied\t38\t90");
        assert_eq!(analyze(&bytes, InputKind::Fixture), Err(InputError::Format));
    }

    #[test]
    fn solo_and_pair_early_drain_require_terminal_evidence() {
        for pair in [false, true] {
            let mut packet = Packet::new(pair);
            let positive = packet.summary();
            assert_eq!(positive["window"]["elapsed_ns"], 120);
            assert_eq!(positive["lanes"][0]["owned_drain"], "confirmed");
            assert_eq!(positive["lanes"][0]["drain"]["attributed"], true);
            assert_eq!(
                positive["lanes"][0]["drain"]["reported_ns"],
                json!([90, 90])
            );
            packet.lane_a.drain_proof = "-";
            assert_eq!(packet.summary()["lanes"][0]["owned_drain"], "unconfirmed");
            packet.lane_a.drain_proof = H;
            packet.lane_a.drain = point(65);
            assert_eq!(
                analyze(&packet.bytes(), InputKind::Fixture),
                Err(InputError::Value)
            );
        }
    }

    #[test]
    fn root_exited_keeps_command_end_without_drain_or_span() {
        let mut packet = private_packet(false);
        packet.body.extend(pair_values().into_iter().take(6));
        let drained = analyze(&packet.bytes(), InputKind::Fixture)
            .expect("all-drained synthetic packet parses");
        assert_eq!(drained["lanes"][0]["owned_drain"], "confirmed");
        assert_eq!(drained["lanes"][0]["drain"]["attributed"], true);
        let drained_a = &drained["sources"][0];
        assert_eq!(drained_a["id"], "pa");
        assert_eq!(drained_a["coverage"]["span"][0], 20);
        assert_eq!(drained_a["coverage"]["span"][1], 90);

        packet.lane_a.observation = "root_exited";
        packet.lane_a.drain_proof = "-";
        packet.lane_a.drain = no_time("missing");
        let summary = analyze(&packet.bytes(), InputKind::Fixture)
            .expect("root-only synthetic packet parses");
        let lane_a = &summary["lanes"][0];
        assert_eq!(lane_a["terminal_bound"], true);
        assert_eq!(lane_a["native_agreement"], "agree");
        assert_eq!(lane_a["command_exit_claim"], 0);
        assert_eq!(
            lane_a["command_end"]["attributed"], true,
            "root-only endpoint remains attributed"
        );
        assert_eq!(lane_a["command_end"]["reported_ns"], json!([70, 70]));
        assert_eq!(lane_a["command_duration_ns"], json!([50, 50]));
        assert_eq!(summary["command_overlap_ns"], json!([20, 20]));
        assert_eq!(lane_a["collector_observation"], "root_exited");
        assert_eq!(lane_a["owned_drain"], "root_exited");
        assert_eq!(lane_a["drain"]["status"], "missing");
        assert_eq!(lane_a["drain"].get("reported_ns"), Some(&json!(null)));
        assert_eq!(lane_a["drain"]["attributed"], false);

        let source_a = &summary["sources"][0];
        assert_eq!(source_a["id"], "pa");
        let coverage_a = &source_a["coverage"];
        assert_eq!(coverage_a["samples"], json!([2, 2, 0, 0, 0, 0]));
        assert_eq!(
            coverage_a["span"],
            json!([null, null, null, null, null, null, null, null]),
            "root-only lane has no required span"
        );
        assert_eq!(coverage_a["reason_codes"], json!([0]));
        assert_eq!(
            summary["coverage_reason_codes"][0],
            "missing_begin_or_drain"
        );

        let lane_b = &summary["lanes"][1];
        assert_eq!(lane_b["owned_drain"], "confirmed");
        assert_eq!(lane_b["drain"]["attributed"], true);
        assert_eq!(lane_b["drain"]["reported_ns"], json!([110, 110]));
        assert_eq!(lane_b["command_duration_ns"], json!([45, 45]));
        assert_eq!(lane_b, &drained["lanes"][1]);
        let source_b = &summary["sources"][1];
        assert_eq!(source_b["id"], "pb");
        assert_eq!(source_b["coverage"]["span"][0], 50);
        assert_eq!(source_b["coverage"]["span"][1], 110);
        assert_eq!(source_b["coverage"], drained["sources"][1]["coverage"]);
    }

    #[test]
    fn cutoff_survivor_pending_and_unreadable_remain_open() {
        let mut packet = Packet::new(true);
        packet.end = "budget_cutoff";
        packet.lane_a.drain_proof = "-";
        packet.lane_a.drain = no_time("unreadable");
        packet.lane_a.observation = "survivor";
        let b = &mut packet.lane_b;
        b.root = "-";
        b.observed = "-";
        b.start = "-";
        b.terminal = "-";
        b.claim = "pending";
        b.exit = "-";
        b.census = "-";
        b.count = "-";
        b.begin = no_time("missing");
        b.end = no_time("missing");
        b.drain = no_time("missing");
        b.drain_proof = "-";
        b.observation = "pending";
        let result = packet.summary();
        assert_eq!(result["window"]["end_reason"], "budget_cutoff");
        assert_eq!(result["lanes"][0]["owned_drain"], "survivor");
        assert_eq!(result["lanes"][0]["drain"]["status"], "unreadable");
        assert_eq!(result["lanes"][1]["owned_drain"], "pending");
        assert_eq!(result["lanes"][1]["native_agreement"], "unavailable");
        assert!(result["command_overlap_ns"].is_null());
        packet.lane_b.claim = "refused";
        packet.lane_b.observation = "refused";
        assert_eq!(packet.summary()["lanes"][1]["owned_drain"], "refused");
        let mut cutoff = Packet::new(false);
        cutoff.sources = vec![HOST.into()];
        cutoff.body = memory_bracket(1, 80, 400, 100).into();
        for reason in ["budget_cutoff", "window_cutoff"] {
            cutoff.end = reason;
            for (first, last, confirmed) in [
                (90, 90, true),
                (120, 120, true),
                (115, 125, false),
                (130, 130, false),
            ] {
                cutoff.lane_a.drain = format!("present\tmono\t{first}\t{last}");
                let result = cutoff.summary();
                let lane = &result["lanes"][0];
                assert_eq!(lane["drain"]["reported_ns"], json!([first, last]));
                assert_eq!(lane["drain"]["attributed"], confirmed);
                assert_eq!(
                    lane["owned_drain"],
                    if confirmed {
                        "confirmed"
                    } else {
                        "unconfirmed"
                    }
                );
                assert_eq!(lane["native_agreement"], "agree");
                assert_eq!(lane["command_duration_ns"], json!([50, 50]));
                let coverage = &result["sources"][0]["coverage"];
                assert_eq!(coverage["observed"][0], 80);
                if confirmed {
                    assert_eq!(coverage["span"][1], last);
                } else {
                    assert!(coverage["span"][1].is_null());
                    assert_eq!(coverage["reason_codes"], json!([0]));
                }
            }
        }
    }

    fn full_width_packet() -> Vec<u8> {
        fn long(prefix: &str) -> String {
            format!("{prefix}{}", "x".repeat(128 - prefix.len()))
        }

        let mut packet = private_packet(true);
        packet.sources.push(HOST.into());
        packet.sources.push(
            "source\tfree\tfree_commit\thost\tmono\tindependent\tfree-source\tbytes\tsystem\t-\t-"
                .into(),
        );
        let scopes = ["s1", "s2", "s3", "s4"]
            .map(|id| format!("{}:continuous_scope", long(id)))
            .join(",");
        for subject in ["host", "A", "B"] {
            packet.sources.push(format!(
                "source\t{}\tcpu\t{subject}\tmono\tcumulative\t{}\tcpu_ns\t{scopes}\t-\t-",
                long(&format!("cpu-{subject}")),
                long("cpu-source"),
            ));
        }
        let bytes = String::from_utf8(packet.bytes()).unwrap();
        let wide_tokens = [
            "trial",
            "mono",
            "boot",
            "builder",
            "checker",
            "run-a",
            "run-b",
            "root-a",
            "root-b",
            "hostmem",
            "system",
            "host-source",
            "joint-reader",
            "free-source",
            "owned-pair",
            "owned-a",
            "owned-b",
            "pa",
            "pb",
            "free",
        ];
        let mut wide = String::new();
        for row in bytes.lines() {
            for (index, field) in row.split('\t').enumerate() {
                if index > 0 {
                    wide.push('\t');
                }
                let prefix = field.split_once(':').map_or(field, |(prefix, _)| prefix);
                if wide_tokens.contains(&prefix)
                    || (row.starts_with("source\t") && [1, 6].contains(&index) && field.len() < 128)
                {
                    wide.push_str(&long(prefix));
                    wide.push_str(&field[prefix.len()..]);
                } else {
                    wide.push_str(field);
                }
            }
            wide.push('\n');
        }
        wide.into_bytes()
    }

    #[test]
    fn wire_caps_duplicate_rows_overflow_and_truncated_footer() {
        let full = full_width_packet();
        let summary = summarize_cli(&fixture_args(), &full);
        assert_eq!(summary["lanes"].as_array().unwrap().len(), 2);
        let sources = summary["sources"].as_array().unwrap();
        assert_eq!(sources.len(), 8);
        for source in &sources[5..] {
            let declarations = source["scopes"].as_array().unwrap();
            let totals = source["cpu"]["scopes"].as_array().unwrap();
            assert_eq!(declarations.len(), 4);
            assert_eq!(totals.len(), 4);
            for (index, total) in totals.iter().enumerate() {
                assert_eq!(total["scope_index"], index);
                assert_eq!(declarations[index][0].as_str().unwrap().len(), 128);
            }
        }
        let mut bounded = SummaryBytes(Vec::new());
        bounded.write_all(&vec![b'x'; OUTPUT_CAP]).unwrap();
        assert!(bounded.write_all(b"x").is_err());
        assert_eq!(bounded.0.len(), OUTPUT_CAP);
        let bytes = fixture();
        let base = String::from_utf8(bytes.clone()).unwrap();
        let cut = &base.as_bytes()[..base.rfind("footer").unwrap()];
        assert_eq!(analyze(cut, InputKind::Fixture), Err(InputError::Truncated));
        assert_eq!(
            analyze(&vec![0; INPUT_CAP + 1], InputKind::Fixture),
            Err(InputError::TooLarge)
        );
        for (from, to, error) in [
            ("trial", "x".repeat(129), InputError::Format),
            ("trial", "x".repeat(LINE_CAP), InputError::Format),
            (
                "\t1000\t",
                "\t18446744073709551616\t".into(),
                InputError::Value,
            ),
            ("\t1000\t", "\t01000\t".into(), InputError::Format),
            (
                "\t120\t",
                format!("\t{}\t", TIME_CAP + 1),
                InputError::Value,
            ),
            ("\ttrial\t", "\tbad name\t".into(), InputError::Format),
            ("\ttrial\t", "\tt\u{e9}\t".into(), InputError::Format),
            ("\ttrial\t", "\ttrial\textra\t".into(), InputError::Format),
            ("\n", "\r\n".into(), InputError::Format),
        ] {
            assert_eq!(
                analyze(&replace(&bytes, from, &to), InputKind::Fixture),
                Err(error)
            );
        }
        let mut packet = timing_packet();
        packet.sources.push(HOST.into());
        assert_eq!(
            analyze(&packet.bytes(), InputKind::Fixture),
            Err(InputError::Join)
        );
        let mut packet = Packet::new(false);
        for sequence in 1..=16_384 {
            packet
                .body
                .push(format!("bracket\t{sequence}\t{sequence}\t{sequence}"));
        }
        packet.observed_end = 17_000;
        assert_eq!(
            analyze(&packet.bytes(), InputKind::Fixture),
            Err(InputError::Format)
        );
        let mut packet = private_packet(false);
        packet
            .body
            .extend(pair_values().into_iter().skip(3).take(3));
        packet.body[0] = "bracket\t1\t51\t65".into();
        packet.body[1] = packet.body[1].replace("\t40\t", "\t18446744073709551615\t");
        assert_eq!(
            analyze(&packet.bytes(), InputKind::Fixture),
            Err(InputError::Value)
        );
    }

    #[test]
    fn staggered_peaks_never_enter_shared_max() {
        let [first, a1, b1, second, a2, b2, joint] = pair_values();
        let mut packet = private_packet(true);
        packet.body = vec![
            first,
            a1,
            b1,
            "value\tjoint\t-\t-\t-\tmissing\t-\t-\t-\t-\t-\t-\t-".into(),
            second,
            a2,
            b2,
            joint,
        ];
        let result = summarize_cli(&fixture_args(), &packet.bytes());
        let memory = &result["memory"];
        assert_eq!(memory["max_bracket_sum_private_commit_bytes"], 70);
        assert_eq!(memory["max_shared_counter_private_commit_bytes"], 123);
        assert_eq!(
            memory["isolated_subset_private_commit_lower_bound_bytes"],
            90
        );
        assert_eq!(memory["joint_private_commit_lower_bound_bytes"], 123);
        assert_eq!(memory["bracket_sum_coverage"]["samples"][1], 1);
        assert_eq!(memory["bracket_sum_outside_skew"], 1);
        assert_eq!(result["sources"][0]["max_private_commit_bytes"], 80);
        assert_eq!(result["sources"][1]["max_private_commit_bytes"], 90);
        packet.skew = 20;
        let result = packet.summary();
        assert_eq!(
            result["memory"]["max_bracket_sum_private_commit_bytes"],
            170
        );
        assert_eq!(
            result["memory"]["max_shared_counter_private_commit_bytes"],
            123
        );
    }

    #[test]
    fn missing_lane_excludes_bracket_sum() {
        let mut packet = private_packet(false);
        let [_, _, _, _, a2, _, _] = pair_values();
        packet.body = vec![
            "bracket\t1\t51\t65".into(),
            a2,
            "value\tpb\tB\trun-b\troot-b\tmissing\t-\t-\t-\t-\t-\t-\t-".into(),
        ];
        let summary = packet.summary();
        assert_eq!(summary["memory"]["bracket_sum_coverage"]["samples"][3], 1);
        assert!(summary["memory"]["max_bracket_sum_private_commit_bytes"].is_null());
        assert_eq!(summary["sources"][0]["max_private_commit_bytes"], 40);
        let mut packet = private_packet(false);
        packet.sources[1] = private_source("pb", "B", "subset-b", "witnessed_subset", false);
        packet.body.extend(pair_values().into_iter().take(6));
        let summary = packet.summary();
        assert_eq!(summary["memory"]["bracket_sum_incompatible_scope"], 2);
        assert!(summary["memory"]["max_bracket_sum_private_commit_bytes"].is_null());
    }

    #[test]
    fn shared_counter_requires_exact_scope() {
        let mut packet = private_packet(true);
        let [_, _, _, _, a, b, joint] = pair_values();
        packet.body = vec!["bracket\t1\t51\t65".into(), a, b, joint.clone()];
        let bytes = packet.bytes();
        for (from, to) in [
            ("\tjoint-event\trun-a\trun-b", "\tjoint-event\trun-b\trun-a"),
            ("\tjoint-event\trun-a\trun-b", "\tjoint-event\trun-a\trun-a"),
            ("\towned-pair\t1111", "\tother-pair\t1111"),
        ] {
            assert_eq!(
                analyze(&replace(&bytes, from, to), InputKind::Fixture),
                Err(InputError::Join)
            );
        }
        packet.body[3] = "value\tjoint\t-\t-\t-\tmissing\t-\t-\t-\t-\t-\t-\t-".into();
        let summary = packet.summary();
        assert!(summary["memory"]["max_shared_counter_private_commit_bytes"].is_null());
        assert_eq!(
            summary["memory"]["joint_private_commit_lower_bound_bytes"],
            40
        );
        packet.body[3] = joint;
        let second_bracket: Vec<_> = packet
            .body
            .iter()
            .map(|row| {
                row.replace("bracket\t1\t51\t65", "bracket\t2\t66\t75")
                    .replace("\t55\t", "\t67\t")
                    .replace("\t60\t", "\t71\t")
                    .replace("\t58\t", "\t70\t")
            })
            .collect();
        packet.body.extend(second_bracket);
        assert_eq!(
            analyze(&packet.bytes(), InputKind::Fixture),
            Err(InputError::Join)
        );
    }

    #[test]
    fn host_minima_and_clock_gaps_are_reported_separately() {
        let mut packet = timing_packet();
        packet.gap = 20;
        packet.body[3] = memory_bracket(2, 60, 350, 800)[1].clone();
        let summary = packet.summary();
        assert_eq!(summary["memory"]["min_available_physical_bytes"][0], 350);
        assert_eq!(summary["memory"]["min_free_commit_bytes"], 100);
        assert_eq!(summary["memory"]["max_host_committed_bytes"][0], 800);
        assert_eq!(summary["sources"][0]["coverage"]["observed"][3], 2);
        assert_eq!(summary["sources"][0]["coverage"]["reason_codes"][0], 4);
        packet.sources[0] = HOST.replace("\tcommon\t", "\tfield_reads\t");
        let staggered = packet.summary();
        assert!(staggered["memory"]["min_free_commit_bytes"].is_null());
        assert_eq!(staggered["memory"]["min_available_physical_bytes"][0], 350);
        packet.sources.push(
            "source\tfree\tfree_commit\thost\tmono\tindependent\tfree-source\tbytes\tsystem\t-\t-"
                .into(),
        );
        for row in [2, 4, 6].into_iter().rev() {
            let at = [30, 60, 100][row / 2 - 1];
            packet.body.insert(
                row,
                format!("value\tfree\t-\t-\t-\tpresent\t{at}\t77\t-\t-\t-\t-\t-"),
            );
        }
        assert_eq!(packet.summary()["memory"]["min_free_commit_bytes"], 77);
        let mut separate = Packet::new(false);
        separate.gap = 5;
        separate.lane_a.end = point(40);
        separate.lane_a.drain = point(42);
        separate.sources = vec![HOST.replace("\tcommon\t", "\tfield_reads\t")];
        for (middle, last, expected, count, trailing) in [(30, 40, 8, 2, 2), (27, 37, 5, 0, 5)] {
            separate.body.clear();
            for (sequence, first, last) in [(1, 22, middle), (2, 32, last)] {
                separate.body.extend([
                    format!("bracket\t{sequence}\t{first}\t{last}"),
                    format!(
                        "host\thostmem\tpresent\t{last}\t400\tpresent\t{first}\t1000\tpresent\t{last}\t100\tpresent\t{last}\t650"
                    ),
                ]);
            }
            let coverage = &separate.summary()["sources"][0]["coverage"];
            assert_eq!(coverage["samples"], json!([2, 2, 0, 0, 0, 0]));
            assert_eq!(
                &coverage["observed"].as_array().unwrap()[2..4],
                &[expected, count]
            );
            assert_eq!(
                &coverage["span"].as_array().unwrap()[2..5],
                &[json!(2), json!(expected), json!(trailing)]
            );
            assert_eq!(coverage["span_counts"][0], count);
            assert_eq!(
                coverage["reason_codes"],
                if count == 0 { json!([]) } else { json!([4]) }
            );
        }

        let mut free = Packet::new(false);
        free.sources = vec![
            HOST.into(),
            "source\tfree\tfree_commit\thost\tmono\tindependent\tfree-source\tbytes\tsystem\t-\t-"
                .into(),
        ];
        free.body = [
            "bracket\t1\t27\t27",
            "host\thostmem\tpresent\t27\t400\tpresent\t27\t1000\tpresent\t27\t100\tpresent\t27\t650",
            "value\tfree\t-\t-\t-\tpresent\t27\t31\t-\t-\t-\t-\t-",
        ].map(str::to_owned).into();
        assert_eq!(free.summary()["memory"]["min_free_commit_bytes"], 31);
        free.sources[1] = free.sources[1].replace("\tsystem\t", "\tother\t");
        let memory = &free.summary()["memory"];
        assert_eq!(memory["common_free_commit_bytes"][0], 550);
        assert_eq!(memory["independent_free_commit_bytes"], 31);
        assert!(memory["min_free_commit_bytes"].is_null());
        free.sources[0] = HOST.replace("\tcommon\t", "\tfield_reads\t");
        assert_eq!(free.summary()["memory"]["min_free_commit_bytes"], 31);
    }

    fn cpu_point(seq: u64, at: u64, data: Option<(&str, &str, u64)>) -> [String; 2] {
        let reading = data.map_or_else(
            || "missing\t-\t-\t-\t-".into(),
            |(epoch, scope, value)| format!("present\t{at}\t{value}\t{epoch}\t{scope}"),
        );
        [
            format!("bracket\t{seq}\t{at}\t{at}"),
            format!("value\tcpu\t-\t-\t-\t{reading}\t-\t-\t-"),
        ]
    }

    fn cpu_edge(seq: u64, from: (&str, &str), to: (&str, &str), status: &str) -> String {
        let proof = if status == "continuous" { H } else { "-" };
        format!(
            "cpu_edge\tcpu\t{}\t{seq}\t{}\t{}\t{}\t{}\t{status}\t{proof}",
            seq - 1,
            from.0,
            from.1,
            to.0,
            to.1
        )
    }

    fn cpu_packet() -> Packet {
        let mut packet = Packet::new(false);
        packet.sources = vec![CPU.into()];
        packet.gap = 10;
        let points = [
            ("e1", "s1", 10),
            ("e1", "s1", 30),
            ("e2", "s1", 45),
            ("e2", "s1", 55),
            ("e2", "s2", 80),
            ("e2", "s2", 95),
            ("e2", "s2", 105),
            ("e2", "s2", 105),
        ];
        let continuity = [
            "",
            "continuous",
            "reset",
            "continuous",
            "scope_change",
            "continuous",
            "",
            "continuous",
        ];
        for (index, point) in points.into_iter().enumerate() {
            let seq = index as u64 + 1;
            packet.body.extend(cpu_point(seq, seq * 10, Some(point)));
            if !continuity[index].is_empty() {
                let from = points[index - 1];
                packet.body.push(cpu_edge(
                    seq,
                    (from.0, from.1),
                    (point.0, point.1),
                    continuity[index],
                ));
            }
        }
        packet
    }

    #[test]
    fn cpu_interval_gaps_resets_and_exited_children_do_not_impute() {
        let mut packet = Packet::new(false);
        packet.sources = vec![CPU.into()];
        packet.gap = 10;
        for (seq, at, data) in [
            (1, 21, Some(("e1", "s1", 12))),
            (2, 31, Some(("e1", "s1", 12))),
            (3, 41, None),
            (4, 51, Some(("e1", "s1", 300))),
            (5, 65, Some(("e1", "s1", 500))),
            (6, 70, Some(("e1", "s1", 1))),
        ] {
            packet.body.extend(cpu_point(seq, at, data));
            if [2, 5].contains(&seq) {
                packet
                    .body
                    .push(cpu_edge(seq, ("e1", "s1"), ("e1", "s1"), "continuous"));
            }
        }
        let summary = packet.summary();
        let cpu = &summary["sources"][0]["cpu"];
        assert_eq!(cpu["candidate_edges"], 5);
        assert_eq!(cpu["unknown_edges"], 4);
        assert_eq!(cpu["scopes"][0]["cpu_ns_lower_bound"], 0);
        assert_eq!(cpu["scopes"][0]["covered_ns"], 10);
        assert!(cpu["scopes"][1]["cpu_ns_lower_bound"].is_null());
        packet
            .body
            .push(cpu_edge(6, ("e1", "s1"), ("e1", "s1"), "continuous"));
        assert_eq!(
            analyze(&packet.bytes(), InputKind::Fixture),
            Err(InputError::Value)
        );
    }

    #[test]
    fn cpu_edges_require_epoch_scope_and_continuity() {
        let mut packet = cpu_packet();
        let bytes = packet.bytes();
        let summary = summarize_cli(&fixture_args(), &bytes);
        let cpu = &summary["sources"][0]["cpu"];
        assert_eq!(cpu["scopes"][0]["cpu_ns_lower_bound"], 30);
        assert_eq!(cpu["scopes"][0]["covered_ns"], 20);
        assert_eq!(cpu["scopes"][1]["cpu_ns_lower_bound"], 15);
        assert_eq!(cpu["scopes"][1]["covered_ns"], 20);
        assert_eq!(cpu["scopes"][1]["zero_edges"], 1);
        assert_eq!(cpu["unknown_edges"], 3);
        let reset = cpu_edge(3, ("e1", "s1"), ("e2", "s1"), "reset");
        let witnessed = cpu_edge(4, ("e2", "s1"), ("e2", "s1"), "continuous");
        for (from, to) in [
            (
                reset.clone(),
                cpu_edge(3, ("e1", "s1"), ("e2", "s1"), "continuous"),
            ),
            (witnessed.clone(), witnessed.replace("\te2\t", "\tother\t")),
            (witnessed.clone(), format!("{witnessed}\n{witnessed}")),
            (witnessed.clone(), witnessed.replace("\t3\t4\t", "\t2\t4\t")),
        ] {
            assert_eq!(
                analyze(&replace(&bytes, &from, &to), InputKind::Fixture),
                Err(InputError::Join)
            );
        }
        let recycled = replace(&bytes, "present\t40\t55\te2", "present\t40\t55\te1");
        assert_eq!(
            analyze(&recycled, InputKind::Fixture),
            Err(InputError::Join)
        );
        packet.body.retain(|row| !row.starts_with("cpu_edge\t"));
        let summary = packet.summary();
        assert_eq!(summary["sources"][0]["cpu"]["unknown_edges"], 7);
        assert!(summary["sources"][0]["cpu"]["scopes"][0]["cpu_ns_lower_bound"].is_null());
        let mut absent = Packet::new(false);
        absent.sources = vec![CPU.into()];
        absent.gap = 10;
        absent
            .body
            .extend(cpu_point(1, 23, Some(("e1", "s1", 100))));
        absent.body.extend(cpu_point(2, 33, None));
        absent.body.extend(cpu_point(3, 43, Some(("e2", "s1", 5))));
        absent
            .body
            .push(cpu_edge(3, ("-", "-"), ("e2", "s1"), "reset"));
        absent.body.extend(cpu_point(4, 53, Some(("e2", "s1", 12))));
        absent
            .body
            .push(cpu_edge(4, ("e2", "s1"), ("e2", "s1"), "continuous"));
        let cpu = &absent.summary()["sources"][0]["cpu"];
        assert_eq!(cpu["valid_edges"], 1);
        assert_eq!(cpu["unknown_edges"], 2);
        assert_eq!(cpu["scopes"][0]["cpu_ns_lower_bound"], 7);
        assert_eq!(cpu["scopes"][0]["covered_ns"], 10);
        for row in &mut absent.body {
            *row = row.replace("\te2\t", "\te1\t");
        }
        assert_eq!(
            analyze(&absent.bytes(), InputKind::Fixture),
            Err(InputError::Join)
        );
    }

    #[test]
    fn native_endpoints_drive_overlap_and_boundary_gaps() {
        let mut packet = timing_packet();
        let summary = summarize_cli(&fixture_args(), &packet.bytes());
        assert_eq!(summary["command_overlap_ns"], json!([20, 20]));
        assert_eq!(summary["lanes"][0]["command_duration_ns"], json!([50, 50]));
        assert_eq!(summary["lanes"][1]["command_duration_ns"], json!([45, 45]));
        let coverage = &summary["sources"][0]["coverage"];
        assert_eq!(coverage["span"][2], 10);
        assert_eq!(coverage["span"][3], 40);
        assert_eq!(coverage["span"][4], 10);
        assert_eq!(coverage["reason_codes"], json!([]));
        for unavailable in [no_time("missing"), "foreign_domain\toutside\t95\t95".into()] {
            packet.lane_b.end = unavailable;
            let summary = packet.summary();
            assert!(summary["command_overlap_ns"].is_null());
            assert!(summary["lanes"][1]["command_duration_ns"].is_null());
            assert_eq!(summary["lanes"][0]["command_duration_ns"], json!([50, 50]));
            let coverage = &summary["sources"][0]["coverage"];
            assert_eq!(coverage["span"][2], 10);
            assert_eq!(coverage["span"][4], 10);
            assert_eq!(coverage["reason_codes"], json!([1]));
        }
        packet.lane_b.drain = "foreign_domain\toutside\t110\t110".into();
        let coverage = &packet.summary()["sources"][0]["coverage"];
        assert!(coverage["span"][4].is_null());
        assert_eq!(coverage["observed"][0], 30);
        packet.lane_b.end = "present\toutside\t95\t95".into();
        assert_eq!(
            analyze(&packet.bytes(), InputKind::Fixture),
            Err(InputError::Join)
        );
        let mut packet = timing_packet();
        packet.lane_a.begin = "present\tmono\t10\t30".into();
        packet.lane_a.end = "present\tmono\t20\t40".into();
        packet.observed_start = 25;
        let summary = packet.summary();
        assert_eq!(summary["lanes"][0]["command_duration_ns"], json!([0, 30]));
        assert_eq!(summary["command_overlap_ns"], json!([0, 0]));
        assert_eq!(summary["sources"][0]["coverage"]["span"][6], 15);
        let mut solo = Packet::new(false);
        solo.sources = vec![HOST.into()];
        solo.gap = 100;
        solo.body = memory_bracket(1, 90, 400, 100).into();
        let coverage = &solo.summary()["sources"][0]["coverage"];
        assert_eq!(&coverage["observed"].as_array().unwrap()[..2], &[90, 90]);
        assert_eq!(
            &coverage["span"].as_array().unwrap()[..6],
            &[
                json!(20),
                json!(90),
                Value::Null,
                Value::Null,
                Value::Null,
                json!(70)
            ]
        );
        assert_eq!(coverage["reason_codes"], json!([2]));

        solo.body = memory_bracket(1, 89, 400, 100).into();
        let coverage = &solo.summary()["sources"][0]["coverage"];
        assert_eq!(coverage["span"][4], 1);
        assert!(coverage["observed"][2].is_null());

        solo.body.extend([
            "bracket\t2\t90\t90".into(),
            "host\thostmem\tmissing\t-\t-\tmissing\t-\t-\tmissing\t-\t-\tmissing\t-\t-".into(),
        ]);
        let coverage = &solo.summary()["sources"][0]["coverage"];
        assert_eq!(coverage["samples"][3], 1);
        assert_eq!(coverage["span_counts"][1], 0);
        assert_eq!(coverage["reason_codes"], json!([]));

        solo.lane_a.end = point(20);
        solo.lane_a.drain = point(20);
        solo.body = memory_bracket(1, 20, 400, 100).into();
        let coverage = &solo.summary()["sources"][0]["coverage"];
        assert_eq!(coverage["observed"][0], 20);
        assert!(coverage["span"][2].is_null());
        assert_eq!(coverage["span"][5], 0);
    }

    #[test]
    fn sealed_agreement_and_drain_require_observed_binding() {
        let mut packet = Packet::new(true);
        packet.class = "sealed";
        packet.lane_a.observed = "-";
        let bytes = packet.bytes();
        let summary = summarize_cli(&sealed_args(&bytes), &bytes);
        assert_eq!(summary["lanes"][0]["native_agreement"], "unavailable");
        assert_eq!(summary["lanes"][0]["owned_drain"], "unconfirmed");
        assert_eq!(summary["lanes"][0]["command_outcome_claim"], "success");
        assert_eq!(summary["lanes"][1]["native_agreement"], "agree");
        assert_eq!(summary["lanes"][1]["owned_drain"], "confirmed");
        packet.lane_a.observed = J;
        let bytes = packet.bytes();
        assert_eq!(
            analyze(&bytes, InputKind::Sealed(blake3::hash(&bytes))),
            Err(InputError::Join)
        );
        packet.lane_a.observed = H;
        packet.lane_a.terminal = "-";
        let summary = packet.summary();
        assert_eq!(summary["lanes"][0]["native_agreement"], "unavailable");
        assert_eq!(summary["lanes"][0]["owned_drain"], "unconfirmed");
        assert_eq!(
            summary["lanes"][0]["command_begin"]["reported_ns"],
            json!([20, 20])
        );
        packet.lane_a.terminal = K;
        packet.lane_a.claim = "failed";
        packet.lane_a.exit = "7";
        let bytes = packet.bytes();
        let summary = summarize_cli(&sealed_args(&bytes), &bytes);
        assert_eq!(summary["lanes"][0]["native_agreement"], "native_failed");
        assert_eq!(summary["lanes"][0]["owned_drain"], "confirmed");
    }

    #[test]
    fn cli_read_cap_plus_one_before_decode() {
        let backing = vec![b'x'; INPUT_CAP + 1];
        let mut reader = Cursor::new(backing);
        let (exit, out, err) = run(&fixture_args(), &mut reader);
        assert_eq!(
            (exit, out.as_slice(), err.as_slice()),
            (2, b"".as_slice(), b"input_too_large\n".as_slice())
        );
        assert_eq!(reader.position(), INPUT_CAP as u64 + 1);
    }

    struct SmallReads<'a> {
        bytes: &'a [u8],
        fail_at_eof: bool,
    }

    impl Read for SmallReads<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.bytes.is_empty() && self.fail_at_eof {
                return Err(io::Error::other("injected read"));
            }
            let cap = out.len().min(7);
            self.bytes.read(&mut out[..cap])
        }
    }

    #[test]
    fn cli_short_reads_complete_valid_input() {
        let bytes = fixture();
        let reader = SmallReads {
            bytes: &bytes,
            fail_at_eof: false,
        };
        let (exit, out, err) = run(&fixture_args(), reader);
        assert_eq!(exit, 0);
        assert!(err.is_empty());
        assert_eq!(
            serde_json::from_slice::<Value>(&out).unwrap()["input_blake3"],
            blake3::hash(&bytes).to_hex().as_str()
        );
    }

    fn without_footer(bytes: &[u8]) -> &[u8] {
        &bytes[..std::str::from_utf8(bytes).unwrap().rfind("footer").unwrap()]
    }

    #[test]
    fn cli_short_clean_eof_is_truncated() {
        let bytes = fixture();
        let reader = SmallReads {
            bytes: without_footer(&bytes),
            fail_at_eof: false,
        };
        let (exit, out, err) = run(&fixture_args(), reader);
        assert_eq!(
            (exit, out.as_slice(), err.as_slice()),
            (2, b"".as_slice(), b"input_truncated\n".as_slice())
        );
    }

    #[test]
    fn cli_read_error_is_io_failure() {
        let bytes = fixture();
        let reader = SmallReads {
            bytes: without_footer(&bytes),
            fail_at_eof: true,
        };
        let (exit, out, err) = run(&fixture_args(), reader);
        assert_eq!(
            (exit, out.as_slice(), err.as_slice()),
            (1, b"".as_slice(), b"input_read_failed\n".as_slice())
        );
    }

    #[derive(Default)]
    struct Sink {
        bytes: Vec<u8>,
        fail_write: bool,
        fail_flush: bool,
        flushed: bool,
    }

    impl Write for Sink {
        fn write(&mut self, in_bytes: &[u8]) -> io::Result<usize> {
            if self.fail_write && !self.bytes.is_empty() {
                return Err(io::Error::other("injected write"));
            }
            let sent = in_bytes.len().min(13);
            self.bytes.extend_from_slice(&in_bytes[..sent]);
            Ok(sent)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushed = true;
            if self.fail_flush {
                Err(io::Error::other("injected flush"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn cli_write_and_flush_errors_are_io_failures() {
        let bytes = fixture();
        let mut complete = Sink::default();
        let mut err = Vec::new();
        assert_eq!(
            cli_with(&fixture_args(), &mut complete, &mut err, |_| Ok(
                bytes.as_slice()
            )),
            0
        );
        assert!(complete.flushed);
        assert_eq!(
            serde_json::from_slice::<Value>(&complete.bytes).unwrap()["version"],
            SUMMARY_VERSION
        );
        assert!(err.is_empty());
        for fail_write in [true, false] {
            let mut out = Sink {
                fail_write,
                fail_flush: !fail_write,
                ..Sink::default()
            };
            let mut err = Vec::new();
            assert_eq!(
                cli_with(
                    &fixture_args(),
                    &mut out,
                    &mut err,
                    |_| Ok(bytes.as_slice())
                ),
                1
            );
            if fail_write {
                assert_eq!(out.bytes, complete.bytes[..13]);
                assert!(!out.flushed);
                assert_eq!(err, b"stdout_write_failed\n");
            } else {
                assert_eq!(out.bytes, complete.bytes);
                assert!(out.flushed);
                assert_eq!(err, b"stdout_flush_failed\n");
            }
        }
    }
}
