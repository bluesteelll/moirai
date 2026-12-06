//! The P11 differential (WP-77): FL-1's anchor resolver against WP-92's brute force, measured by the order of
//! moirai_model::r4::anchor::at_least_as_conservative ([F20 §6.6]; [40 §8.3.2] P11).
//!
//! docs/m0/PLAN.md:399: "the same state or a more conservative one, never a different target". FL-1's answer is
//! r1, the brute force's is r2 (p11). The two results are different types, so this module owns the mapping from
//! moirai_files::anchor::Resolution to the model's AResult (map_resolution): it maps **state and span**, the only
//! two fields the predicate reads, and reports every other field by name.
//!
//! # What a case is
//!
//! A Case is one original content, one current content, one authoring form, one watch and the two object formats
//! (capture and resolve). capture_both captures on both sides, resolve_both resolves both captured anchors on the
//! current content, and judge classifies the case:
//!
//! - refused — a capture produced no anchor on one side or on both; outside P11 by construction, never a bucket;
//! - unmapped — FL-1 answered unverified with an Unavailable reason, which carries no numeric code, so there is no
//!   comparable result; outside P11 by construction, never a bucket;
//! - a bucket A1–A4 — the four pending WP-92 spec findings; a case in a bucket is not asserted, and a disagreement
//!   inside it is counted per bucket and reported as a finding for R-FL1A, R-MODEL and R-SPEC-R;
//! - otherwise asserted: P11 must hold, and a violation fails the test. A violation outside the buckets is a red
//!   gate that goes to triage and is never widened away.
//!
//! # The buckets
//!
//! Each predicate is CLASS ∧ MODEL-HALF ∧ FL1-HALF. The CLASS is computed on the input the deciding code reads (the
//! **current** content's normalised text, R-206 item 1), with public API only. A predicate covers the whole domain
//! of its deciding code: A3's located_span runs for every kind with a quote, range included, and A2's changed is
//! computed for any located span, whether or not it is the hint. A1's pair_end and A3's located_span are reached
//! only when the cascade's hint step ([F20 §6.2] step 1, which runs first on both sides) does not answer on the
//! current content, so both classes also require the hint step to be silent for both anchors: a case the cascade
//! answers at the hint is never excused. With the hint silent the predicate is the deciding code's domain on every
//! case of this corpus, not on an arbitrary anchor: the cascade has a second early exit between the hint step and
//! exact_hits, `a.kind == Kind::Lines || a.text_unavailable` (crates/moirai-model/src/r4/anchor.rs:1009), which the
//! classes do not read. For a quote or range anchor only `text_unavailable` can fire it, and this corpus never
//! produces one: a case's contents are bounded by CASE_BOUND with `within_bound` asserted for every case, which is
//! inside MAX_READ_BYTES, and n_of answers None for a content that is not text.
//!
//! A case that satisfies several predicates is counted in the first of A1, A2, A3, A4; the per-half reach
//! (Judgement::reach) is measured for every predicate independently.

use moirai_files::anchor::{
    Anchor as FlAnchor, AnchorKind, AnchorState, Anchors, CaptureError, CaptureInput,
    Form as FlForm, LineSpan, Mode as FlMode, ReadParams, Resolution, ResolveInput, ScannerRule,
    SliceSource, Texts, Unlimited, UnverifiedReason, Watch as FlWatch,
};
use moirai_files::oid::ObjectFormat;
use moirai_files::uid::Uid as FlUid;
use moirai_model::r4::anchor::{
    AResult, AState, Anchor as MAnchor, Consts, Content, Form as MForm, Kind as MKind,
    Mode as MMode, Watch as MWatch, at_least_as_conservative, capture as model_capture,
    resolve as model_resolve,
};
use moirai_model::r4::text::{NText, Ratio, atext as model_atext, oid as model_oid, xxh3};
use moirai_model::r4::uid::EdgeAnchor;
use moirai_model::value::{Algo, Uid as MUid};

/// files.max-read-bytes at the draft value ([F20 §7]; Consts::DRAFT).
pub const MAX_READ_BYTES: u64 = 16 << 20;

/// files.max-line-hashes at the draft value ([F20 §7]; Consts::DRAFT).
pub const MAX_LINE_HASHES: u32 = 65_536;

/// The per-case bound of the corpus: neither content of a case exceeds it.
pub const CASE_BOUND: usize = 1 << 20;

/// The names of the compared capture fields, in the order of capture_divergences.
pub const FIELD_NAMES: [&str; 12] = [
    "kind",
    "mode",
    "watch",
    "hint",
    "scope",
    "texts",
    "text_unavailable",
    "occurrence",
    "window",
    "span_hash",
    "blob",
    "marker",
];

/// The seven anchor states of [F18 §4.3], in order.
pub const STATE_NAMES: [&str; 7] = [
    "fresh",
    "moved",
    "edited",
    "ambiguous",
    "orphaned",
    "unverified",
    "unresolved",
];

/// The names of the per-half reach counters, in the order of Judgement::reach.
pub const REACH_NAMES: [&str; 8] = [
    "a1-model", "a1-fl1", "a2-model", "a2-fl1", "a3-model", "a3-fl1", "a4-model", "a4-fl1",
];

/// The names of the four buckets, in the order of the counters.
pub const BUCKET_NAMES: [&str; 4] = ["A1", "A2", "A3", "A4"];

/// An authoring form, as both sides take it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    /// path: a file anchor.
    File,
    /// path:L-M.
    Lines {
        /// The first line, 1-based.
        first: u32,
        /// The last line, inclusive.
        last: u32,
    },
    /// Quote text from --quote-file, stdin or the quote parameter. FL-1's within is None, the reading that makes
    /// the two forms comparable: the model's Form::QuoteText has no counterpart for it.
    Quote {
        /// The raw input bytes; both sides apply [F20 §6.1] step 3 to them.
        text: Vec<u8>,
    },
    /// path@<commit>:L-M: a pinned anchor, never re-resolved.
    Pinned {
        /// The first line, 1-based.
        first: u32,
        /// The last line, inclusive.
        last: u32,
    },
}

/// The --watch of a case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchIntent {
    /// The kind's default ([F08 §10.3]).
    Default,
    /// header.
    Header,
    /// span.
    Span,
}

/// One case of the differential.
#[derive(Clone, Debug)]
pub struct Case {
    /// The file's root-relative path; its last component decides the scanner's language.
    pub path: Vec<u8>,
    /// The content the anchor is captured on.
    pub original: Vec<u8>,
    /// The content the anchor is resolved against.
    pub current: Vec<u8>,
    /// The authoring form.
    pub intent: Intent,
    /// The watch.
    pub watch: WatchIntent,
    /// The object format of the capture.
    pub capture_format: ObjectFormat,
    /// The object format of the resolution.
    pub resolve_format: ObjectFormat,
}

/// What the two captures produced.
#[derive(Clone, Debug)]
pub struct Capture2 {
    /// FL-1's captured anchor, or why there is none.
    pub fl1: Result<FlAnchor, String>,
    /// The model's captured anchor, or why there is none.
    pub model: Result<MAnchor, String>,
}

/// What the two resolvers answered; None where that side captured no anchor.
#[derive(Clone, Debug)]
pub struct Results2 {
    /// FL-1's resolution.
    pub fl1: Option<Resolution>,
    /// The brute force's result.
    pub model: Option<AResult>,
}

/// Which side refused a capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalSide {
    /// Both sides captured an anchor.
    None,
    /// Both sides refused.
    Both,
    /// Only FL-1 refused.
    Fl1Only,
    /// Only the model refused.
    ModelOnly,
}

/// One bucket predicate: its class and its two halves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Predicate {
    /// The class, computed on the input the deciding code reads.
    pub class: bool,
    /// The model's half.
    pub model_half: bool,
    /// FL-1's half.
    pub fl1_half: bool,
}

impl Predicate {
    /// Whether the case is in the bucket.
    #[must_use]
    pub fn holds(&self) -> bool {
        self.class && self.model_half && self.fl1_half
    }
}

/// The two captured anchors and the two results, as the predicates read them.
#[derive(Clone, Copy, Debug)]
pub struct Sides<'a> {
    /// FL-1's captured anchor.
    pub fl1: &'a FlAnchor,
    /// The model's captured anchor.
    pub model: &'a MAnchor,
    /// FL-1's resolution.
    pub fl1_res: Option<&'a Resolution>,
    /// The brute force's result.
    pub model_res: &'a AResult,
}

/// The classification of one case.
#[derive(Clone, Debug)]
pub struct Judgement {
    /// Which side refused the capture.
    pub refused: RefusalSide,
    /// FL-1's result has no comparable model state.
    pub unmapped: bool,
    /// The bucket the case is counted in, if any.
    pub bucket: Option<usize>,
    /// Whether P11 is asserted on the case.
    pub asserted: bool,
    /// Whether P11 failed on an asserted case.
    pub violation: bool,
    /// Whether P11 failed inside the case's bucket.
    pub in_bucket_violation: bool,
    /// The compared capture fields that diverge.
    pub divergences: [bool; 12],
    /// FL-1's state as the model names it, when it maps.
    pub fl1_state: Option<AState>,
    /// The brute force's state.
    pub model_state: Option<AState>,
    /// The per-half reach, in the order of REACH_NAMES.
    pub reach: [bool; 8],
    /// Whether both captured anchors carry an empty marker.
    pub markers_empty: bool,
    /// The sizes of the original and the current content.
    pub bytes: (usize, usize),
    /// A one-line account of a violation, for the failure message.
    pub note: String,
}

/// The FL-1 model state a resolution maps to, or None when it does not map.
#[must_use]
pub fn map_state(state: AnchorState, reason: Option<UnverifiedReason>) -> Option<AState> {
    Some(match state {
        AnchorState::Fresh => AState::Fresh,
        AnchorState::Moved => AState::Moved,
        AnchorState::Edited => AState::Edited,
        AnchorState::Ambiguous => AState::Ambiguous,
        AnchorState::Orphaned => AState::Orphaned,
        AnchorState::Unresolved => AState::Unresolved,
        // The model's own code for the algorithm mismatch is 61; Unavailable exposes no numeric code, so such a
        // result is not mapped and the case goes to the unmapped counter.
        AnchorState::Unverified => match reason {
            Some(UnverifiedReason::OidAlgorithm) => AState::Unverified(61),
            _ => return None,
        },
    })
}

/// FL-1's line span as the model writes it: both are 1-based and inclusive.
#[must_use]
pub fn map_span(span: Option<LineSpan>) -> Option<(u32, u32)> {
    span.map(|s| (s.first, s.last))
}

/// FL-1's resolution as the model's result: state and span, the only fields the predicate reads. None when the
/// result does not map (an unverified whose reason carries no numeric code).
#[must_use]
pub fn map_resolution(r: &Resolution) -> Option<AResult> {
    Some(AResult {
        state: map_state(r.state, r.reason)?,
        span: map_span(r.span),
        score: None,
        details: Vec::new(),
    })
}

/// "FL-1's answer is at least as conservative as the brute force's" — the direction of [F20 §6.6]: FL-1's result
/// is r1, the reference's is r2.
#[must_use]
pub fn p11(fl1: &AResult, model: &AResult) -> bool {
    at_least_as_conservative(fl1, model)
}

/// The model's algorithm of an FL-1 object format: a two-arm bridge.
#[must_use]
pub fn algo_of(format: ObjectFormat) -> Algo {
    match format {
        ObjectFormat::Sha1 => Algo::Sha1,
        ObjectFormat::Sha256 => Algo::Sha256,
    }
}

/// FL-1's mode by name.
#[must_use]
pub fn fl_mode_name(mode: FlMode) -> &'static str {
    match mode {
        FlMode::Live => "live",
        FlMode::Pinned => "pinned",
    }
}

/// The model's mode by name.
#[must_use]
pub fn model_mode_name(mode: MMode) -> &'static str {
    match mode {
        MMode::Live => "live",
        MMode::Pinned => "pinned",
    }
}

/// FL-1's watch by name.
#[must_use]
pub fn fl_watch_name(watch: FlWatch) -> &'static str {
    match watch {
        FlWatch::Header => "header",
        FlWatch::Span => "span",
    }
}

/// The model's watch by name.
#[must_use]
pub fn model_watch_name(watch: MWatch) -> &'static str {
    match watch {
        MWatch::Header => "header",
        MWatch::Span => "span",
    }
}

/// The index of an FL-1 state in STATE_NAMES.
#[must_use]
pub fn fl_state_index(state: AnchorState) -> usize {
    match state {
        AnchorState::Fresh => 0,
        AnchorState::Moved => 1,
        AnchorState::Edited => 2,
        AnchorState::Ambiguous => 3,
        AnchorState::Orphaned => 4,
        AnchorState::Unverified => 5,
        AnchorState::Unresolved => 6,
    }
}

/// The index of a model state in STATE_NAMES.
#[must_use]
pub fn model_state_index(state: AState) -> usize {
    match state {
        AState::Fresh => 0,
        AState::Moved => 1,
        AState::Edited => 2,
        AState::Ambiguous => 3,
        AState::Orphaned => 4,
        AState::Unverified(_) => 5,
        AState::Unresolved => 6,
    }
}

/// The compared capture fields that diverge, in the order of FIELD_NAMES.
///
/// Every field carries a stated normalisation; a divergence is a measurement, never an excuse: the case stays in
/// P11's asserted set.
#[must_use]
pub fn capture_divergences(fl1: &FlAnchor, model: &MAnchor) -> [bool; 12] {
    let texts = match &fl1.texts {
        None => (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
        Some(Texts::Held {
            quote,
            prefix,
            suffix,
            end,
        }) => (
            quote.clone(),
            prefix.clone(),
            suffix.clone(),
            end.clone().unwrap_or_default(),
        ),
        Some(Texts::Digests { .. }) => (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
    };
    let blob = if fl1.blob.is_none() {
        None
    } else {
        Some((
            fl1.blob.algo().name().to_string(),
            fl1.blob.digest().to_vec(),
        ))
    };
    let model_blob = model
        .blob
        .as_ref()
        .map(|o| (o.algo.name().to_string(), o.digest.clone()));
    [
        fl1.kind.name() != model.kind.name(),
        fl_mode_name(fl1.mode) != model_mode_name(model.mode),
        fl_watch_name(fl1.watch) != model_watch_name(model.watch),
        map_span(fl1.hint) != model.hint,
        fl1.scope.clone().unwrap_or_default() != model.scope,
        texts.0 != model.quote
            || texts.1 != model.prefix
            || texts.2 != model.suffix
            || texts.3 != model.end,
        fl1.text_unavailable() != model.text_unavailable,
        fl1.occurrence.map(|n| n.get()) != model.occurrence,
        fl1.window.map(|w| w.to_bytes()).unwrap_or_default() != model.window,
        fl1.span_hash != model.span_hash,
        blob != model_blob,
        fl1.marker.clone().unwrap_or_default() != model.marker,
    ]
}

/// The normalised anchor text N of a content, or None when it is not text.
#[must_use]
pub fn n_of(bytes: &[u8]) -> Option<NText> {
    model_atext(bytes).map(|t| NText::of(&t))
}

/// Every offset of N at which quote occurs.
#[must_use]
pub fn start_hits(nt: &NText, quote: &[u8]) -> Vec<usize> {
    let n = &nt.n;
    if quote.is_empty() || quote.len() > n.len() {
        return Vec::new();
    }
    (0..=n.len() - quote.len())
        .filter(|&h| &n[h..h + quote.len()] == quote)
        .collect()
}

/// The offset of N after which a range anchor's end quote may not end, for a start at h
/// (moirai_model::r4::anchor::end_bound; FL-1's spread limit is the same rule).
#[must_use]
pub fn end_bound(nt: &NText, hint: Option<(u32, u32)>, h: usize) -> usize {
    let hint_len = hint.map_or(1, |(f, l)| (l - f + 1) as usize);
    let lim = nt.line_of(h) + Consts::DRAFT.range_spread * hint_len - 1;
    if lim >= nt.len() {
        nt.n.len()
    } else {
        nt.end(lim) + 1
    }
}

/// The admissible end hits x of end for a start at h whose start quote ends at qz: x >= max(h, qz - len(end)),
/// x + len(end) <= end_bound, N[x .. x + len(end)] == end (moirai_model::r4::anchor::pair_end; FL-1's threshold
/// and spread limit are the same rule).
#[must_use]
pub fn admissible_ends(
    nt: &NText,
    end: &[u8],
    hint: Option<(u32, u32)>,
    h: usize,
    qz: usize,
) -> Vec<usize> {
    let n = &nt.n;
    if end.is_empty() || end.len() > n.len() {
        return Vec::new();
    }
    let upto = end_bound(nt, hint, h);
    let mut out = Vec::new();
    let mut x = qz.saturating_sub(end.len()).max(h);
    while x + end.len() <= upto {
        if &n[x..x + end.len()] == end {
            out.push(x);
        }
        x += 1;
    }
    out
}

/// The offset after the end hit a range start at h pairs with, as pair_end chooses it: the last whose last line
/// is the captured span's last line, else the first. None when none pairs.
#[must_use]
pub fn pair_end(
    nt: &NText,
    end: &[u8],
    hint: Option<(u32, u32)>,
    h: usize,
    qz: usize,
) -> Option<usize> {
    let want = nt.line_of(h) + hint.map_or(0, |(f, l)| (l - f) as usize);
    let mut first = None;
    let mut preferred = None;
    for x in admissible_ends(nt, end, hint, h, qz) {
        first.get_or_insert(x);
        if nt.line_of(x + end.len() - 1) == want {
            preferred = Some(x);
        }
    }
    preferred.or(first).map(|x| x + end.len())
}

/// A1's class on one anchor: at least two admissible end hits for some start hit, or one that overlaps the start
/// quote. The helper exits at its second candidate.
#[must_use]
pub fn a1_class_of(nt: &NText, quote: &[u8], end: &[u8], hint: Option<(u32, u32)>) -> bool {
    start_hits(nt, quote).into_iter().any(|h| {
        let qz = h + quote.len();
        let mut count = 0usize;
        for x in admissible_ends(nt, end, hint, h, qz) {
            count += 1;
            if count >= 2 || x < qz {
                return true;
            }
        }
        false
    })
}

/// Whether the cascade's hint step answers `fresh` at the hint on `nt`, for an anchor under `span` watch: the hint
/// must be valid inside N and the anchor's span hash must equal the hash of the hint's span text there. FL-1's own
/// span hash over the hint's lines has no public API, so FL-1's side is computed with the model's `xxh3` over the
/// model's N. The two stored span hashes agree on every anchor this corpus captures (the `span_hash` field diverges
/// in 0 cases). The exactness counters do not measure the N streams: they compare the two sides' normalised anchor
/// texts (`moirai_files::text::atext` against `moirai_model::r4::text::atext`), and FL-1's N stream itself has no
/// public API. What makes the two N streams coincide in this corpus is the generator's invariant that no line has
/// leading or trailing whitespace (`tests/gen_anchor/mod.rs`, kept by `flip`), which no shape breaks.
#[must_use]
pub fn hint_span_answers(nt: &NText, hint: Option<(u32, u32)>, span_hash: Option<u64>) -> bool {
    let Some((h1, h2)) = hint else {
        return false;
    };
    let (h1u, h2u) = (h1 as usize, h2 as usize);
    if h1u == 0 || h2u > nt.len() || h1u > h2u {
        return false;
    }
    Some(xxh3(nt.st(h1u, h2u))) == span_hash
}

/// Whether the model's hint step answers for `a` on `nt`. A `header`-watched anchor's hint hash has no public
/// API, so the step is taken to answer: a case whose deciding code cannot be shown to have run is not excused.
#[must_use]
pub fn model_hint_answers(nt: &NText, a: &MAnchor) -> bool {
    match a.watch {
        MWatch::Span => hint_span_answers(nt, a.hint, a.span_hash),
        MWatch::Header => true,
    }
}

/// Whether FL-1's hint step answers for `a` on `nt`; `header` watch as in model_hint_answers.
#[must_use]
pub fn fl1_hint_answers(nt: &NText, a: &FlAnchor) -> bool {
    match a.watch {
        FlWatch::Span => hint_span_answers(nt, map_span(a.hint), a.span_hash),
        FlWatch::Header => true,
    }
}

/// The four bucket predicates of a case, in the order of BUCKET_NAMES.
#[must_use]
pub fn buckets(case: &Case, s: &Sides<'_>) -> [Predicate; 4] {
    [a1(case, s), a2(case, s), a3(case, s), a4(s)]
}

/// A1 — the pairing of a range's end quote. The deciding code is the model's pair_end, reached from exact_hits
/// on nt, the normalised text of the **current** content.
fn a1(case: &Case, s: &Sides<'_>) -> Predicate {
    let Some(nt) = n_of(&case.current) else {
        return Predicate::default();
    };
    let m = s.model;
    let f = s.fl1;
    let class = m.kind == MKind::Range
        && f.kind == AnchorKind::Range
        && !model_hint_answers(&nt, m)
        && !fl1_hint_answers(&nt, f)
        && a1_class_of(&nt, &m.quote, &m.end, m.hint)
        && match &f.texts {
            Some(Texts::Held { quote, end, .. }) => a1_class_of(
                &nt,
                quote,
                end.as_deref().unwrap_or_default(),
                map_span(f.hint),
            ),
            _ => false,
        };
    Predicate {
        class,
        model_half: s.model_res.span.is_some(),
        fl1_half: s.fl1_res.is_some_and(|r| r.span.is_some()),
    }
}

/// A2 — the span-watch rule at a located span. The deciding condition is
/// a.watch == Span && a.span_hash != Some(xxh3(nt.st(span))), with nt from the current content; it is computed
/// for any located span, whether or not that span is the hint.
fn a2(case: &Case, s: &Sides<'_>) -> Predicate {
    let Some(nt) = n_of(&case.current) else {
        return Predicate::default();
    };
    let m = s.model;
    let f = s.fl1;
    let model_half = m.watch == MWatch::Span
        && s.model_res.state == AState::Edited
        && s.model_res.score.is_none()
        && s.model_res.span.is_some_and(|sp| {
            span_in(&nt, sp) && m.span_hash != Some(xxh3(nt.st(sp.0 as usize, sp.1 as usize)))
        });
    let fl1_half = f.watch == FlWatch::Span
        && s.fl1_res.is_some_and(|r| {
            matches!(r.state, AnchorState::Fresh | AnchorState::Moved)
                && r.span.is_some_and(|sp| {
                    map_span(Some(sp)) == s.model_res.span
                        && span_in(&nt, (sp.first, sp.last))
                        && f.span_hash != Some(xxh3(nt.st(sp.first as usize, sp.last as usize)))
                })
        });
    Predicate {
        class: model_half,
        model_half,
        fl1_half,
    }
}

/// Whether a 1-based inclusive span lies inside the normalised text.
fn span_in(nt: &NText, sp: (u32, u32)) -> bool {
    sp.0 >= 1 && sp.0 <= sp.1 && (sp.1 as usize) <= nt.len()
}

/// A3 — the span a located hit names. The deciding code is the model's located_span, which resolve_live calls
/// for every kind with a quote, on the exact and on the fuzzy path; its span is (line_of(h), line_of(z - 1)).
fn a3(case: &Case, s: &Sides<'_>) -> Predicate {
    let Some(nt) = n_of(&case.current) else {
        return Predicate::default();
    };
    let m = s.model;
    let f = s.fl1;
    let hit = located_hit(&nt, m);
    let class = matches!(m.kind, MKind::Quote | MKind::Range)
        && matches!(f.kind, AnchorKind::Quote | AnchorKind::Range)
        && !model_hint_answers(&nt, m)
        && !fl1_hint_answers(&nt, f)
        && hit.is_some_and(|(h, z)| h == nt.start(nt.line_of(h)) || (z > h && nt.n[z - 1] == 0x0A));
    let model_half = hit.is_some_and(|(h, z)| {
        let want = (
            nt.line_of(h) as u32,
            nt.line_of(z.saturating_sub(1).max(h)) as u32,
        );
        s.model_res.span == Some(want)
    });
    Predicate {
        class,
        model_half,
        fl1_half: s.fl1_res.is_some_and(|r| r.span.is_some()),
    }
}

/// The located hit (h, z) of the model's anchor when the test can compute it: the start quote occurs exactly
/// once, and for a range the start pairs with an end hit.
#[must_use]
pub fn located_hit(nt: &NText, m: &MAnchor) -> Option<(usize, usize)> {
    let starts = start_hits(nt, &m.quote);
    let [h] = starts.as_slice() else {
        return None;
    };
    let h = *h;
    let qz = h + m.quote.len();
    let z = if m.kind == MKind::Range {
        pair_end(nt, &m.end, m.hint, h, qz)?
    } else {
        qz
    };
    Some((h, z))
}

/// A4 — the marker step, which does not run. The class is a non-empty marker on either side.
fn a4(s: &Sides<'_>) -> Predicate {
    let class = !s.model.marker.is_empty() || s.fl1.marker.is_some();
    Predicate {
        class,
        model_half: true,
        fl1_half: s.fl1_res.is_some(),
    }
}

/// A model score as text, for the report.
#[must_use]
pub fn score_text(score: Option<Ratio>) -> String {
    match score {
        Some(r) => format!("{}/{}", r.num, r.den),
        None => "-".to_string(),
    }
}

/// FL-1's capture error as a short text.
fn describe_capture_error(e: CaptureError) -> String {
    match e {
        CaptureError::Refused(r) => format!("refused:{}", r.case()),
        CaptureError::Unavailable(u) => format!("unavailable:{u:?}"),
        CaptureError::Internal => "internal".to_string(),
    }
}

/// Captures the case's anchor on both sides, from one form.
#[must_use]
pub fn capture_both(anchors: &mut Anchors, case: &Case) -> Capture2 {
    let mut src = SliceSource::new(&case.original);
    let mut budget = Unlimited;
    let read = ReadParams {
        format: case.capture_format,
        max_read_bytes: MAX_READ_BYTES,
        max_line_hashes: MAX_LINE_HASHES,
    };
    let (form, mode) = match &case.intent {
        Intent::File => (FlForm::File, FlMode::Live),
        Intent::Lines { first, last } => (
            FlForm::Lines(LineSpan {
                first: *first,
                last: *last,
            }),
            FlMode::Live,
        ),
        Intent::Quote { text } => (
            FlForm::Quote {
                text: text.as_slice(),
                within: None,
            },
            FlMode::Live,
        ),
        Intent::Pinned { first, last } => (
            FlForm::Lines(LineSpan {
                first: *first,
                last: *last,
            }),
            FlMode::Pinned,
        ),
    };
    let watch = match case.watch {
        WatchIntent::Default => None,
        WatchIntent::Header => Some(FlWatch::Header),
        WatchIntent::Span => Some(FlWatch::Span),
    };
    let uid = FlUid::ZERO;
    let input = CaptureInput {
        path: &case.path,
        form,
        mode,
        watch,
        file_uid: &uid,
        git: None,
        read,
        scanners: ScannerRule::CURRENT,
    };
    let fl1 = anchors
        .capture(&mut src, &input, &mut budget)
        .map(|c| c.anchor)
        .map_err(describe_capture_error);

    let m_form = match &case.intent {
        Intent::File => MForm::File,
        Intent::Lines { first, last } => MForm::Lines(*first, *last),
        Intent::Quote { text } => MForm::QuoteText(text.clone()),
        Intent::Pinned { first, last } => {
            MForm::Pinned(model_oid(Algo::Sha1, b"commit"), *first, *last)
        }
    };
    let m_watch = match case.watch {
        WatchIntent::Default => None,
        WatchIntent::Header => Some(MWatch::Header),
        WatchIntent::Span => Some(MWatch::Span),
    };
    let model = model_capture(
        MUid::ZERO,
        MUid::ZERO,
        &m_form,
        Some(&case.original),
        m_watch,
        None,
        algo_of(case.capture_format),
        &[] as &[EdgeAnchor],
        &Consts::DRAFT,
    )
    .map(|(a, _)| a)
    .map_err(|r| format!("refused:{}", r.code));
    Capture2 { fl1, model }
}

/// Resolves both captured anchors on the case's current content.
#[must_use]
pub fn resolve_both(anchors: &mut Anchors, case: &Case, cap: &Capture2) -> Results2 {
    let read = ReadParams {
        format: case.resolve_format,
        max_read_bytes: MAX_READ_BYTES,
        max_line_hashes: MAX_LINE_HASHES,
    };
    let fl1 = cap.fl1.as_ref().ok().map(|a| {
        let mut src = SliceSource::new(&case.current);
        let mut budget = Unlimited;
        let input = ResolveInput {
            path: &case.path,
            read,
            scanners: ScannerRule::CURRENT,
        };
        anchors.resolve(&mut src, a, &input, &mut budget)
    });
    let model = cap.model.as_ref().ok().map(|a| {
        model_resolve(
            a,
            Content::Bytes(&case.current),
            algo_of(case.resolve_format),
            &Consts::DRAFT,
        )
    });
    Results2 { fl1, model }
}

/// Classifies one case: the counters, the bucket, and whether P11 is asserted on it.
#[must_use]
pub fn judge(case: &Case, cap: &Capture2, res: &Results2) -> Judgement {
    let bytes = (case.original.len(), case.current.len());
    let mut j = Judgement {
        refused: RefusalSide::None,
        unmapped: false,
        bucket: None,
        asserted: false,
        violation: false,
        in_bucket_violation: false,
        divergences: [false; 12],
        fl1_state: None,
        model_state: None,
        reach: [false; 8],
        markers_empty: true,
        bytes,
        note: String::new(),
    };
    j.refused = match (&cap.fl1, &cap.model) {
        (Err(_), Err(_)) => RefusalSide::Both,
        (Err(_), Ok(_)) => RefusalSide::Fl1Only,
        (Ok(_), Err(_)) => RefusalSide::ModelOnly,
        (Ok(_), Ok(_)) => RefusalSide::None,
    };
    if j.refused != RefusalSide::None {
        j.note = format!(
            "capture refused (fl1 {:?}, model {:?})",
            cap.fl1.as_ref().err(),
            cap.model.as_ref().err()
        );
        return j;
    }
    let (Ok(fl1), Ok(model)) = (&cap.fl1, &cap.model) else {
        return j;
    };
    j.divergences = capture_divergences(fl1, model);
    j.markers_empty = fl1.marker.is_none() && model.marker.is_empty();
    let Some(model_res) = res.model.as_ref() else {
        return j;
    };
    j.model_state = Some(model_res.state);
    let Some(fl1_res) = res.fl1.as_ref() else {
        return j;
    };
    let Some(fl1_as_model) = map_resolution(fl1_res) else {
        j.unmapped = true;
        j.note = format!("FL-1 answered {:?} ({:?})", fl1_res.state, fl1_res.reason);
        return j;
    };
    j.fl1_state = Some(fl1_as_model.state);
    let sides = Sides {
        fl1,
        model,
        fl1_res: Some(fl1_res),
        model_res,
    };
    let predicates = buckets(case, &sides);
    for (i, p) in predicates.iter().enumerate() {
        j.reach[2 * i] = p.class && p.model_half;
        j.reach[2 * i + 1] = p.class && p.fl1_half;
    }
    j.bucket = predicates.iter().position(Predicate::holds);
    let holds = p11(&fl1_as_model, model_res);
    if j.bucket.is_some() {
        j.in_bucket_violation = !holds;
    } else {
        j.asserted = true;
        j.violation = !holds;
    }
    if !holds {
        j.note = format!(
            "FL-1 {:?} {:?} against the brute force {:?} {:?} (bucket {:?}, FL-1 score {})",
            fl1_as_model.state,
            fl1_as_model.span,
            model_res.state,
            model_res.span,
            j.bucket.map(|b| BUCKET_NAMES[b]),
            match fl1_res.score {
                Some(s) => format!("{}/{}", s.num, s.den),
                None => "-".to_string(),
            },
        );
    }
    j
}

/// Captures, resolves and classifies one case.
#[must_use]
pub fn run(anchors: &mut Anchors, case: &Case) -> Judgement {
    let cap = capture_both(anchors, case);
    let res = resolve_both(anchors, case, &cap);
    judge(case, &cap, &res)
}

/// The counters of a whole run.
#[derive(Clone, Debug, Default)]
pub struct Tally {
    /// The cases.
    pub cases: u64,
    /// The cases P11 is asserted on.
    pub asserted: u64,
    /// The violations outside the buckets.
    pub violations: u64,
    /// The refused cases.
    pub refused: u64,
    /// The cases both sides refused.
    pub refused_both: u64,
    /// The cases only FL-1 refused.
    pub refused_fl1: u64,
    /// The cases only the model refused.
    pub refused_model: u64,
    /// The cases whose FL-1 result does not map.
    pub unmapped: u64,
    /// The cases of each bucket.
    pub buckets: [u64; 4],
    /// The violations inside each bucket.
    pub in_bucket_violations: [u64; 4],
    /// The cases whose each compared capture field diverges.
    pub field_divergences: [u64; 12],
    /// FL-1's states, in the order of STATE_NAMES.
    pub states_fl1: [u64; 7],
    /// The brute force's states, in the order of STATE_NAMES.
    pub states_model: [u64; 7],
    /// The per-half reach, in the order of REACH_NAMES.
    pub reach: [u64; 8],
    /// The cases whose two captured anchors carry an empty marker.
    pub markers_empty: u64,
    /// The cases inside the per-case bound.
    pub within_bound: u64,
    /// The largest content of the run, in bytes.
    pub max_bytes: usize,
    /// The first violation outside the buckets, for the failure message.
    pub first_violation: String,
}

impl Tally {
    /// Adds one case.
    pub fn add(&mut self, case: &Case, j: &Judgement) {
        let _ = case;
        self.cases += 1;
        self.max_bytes = self.max_bytes.max(j.bytes.0).max(j.bytes.1);
        if j.bytes.0 <= CASE_BOUND && j.bytes.1 <= CASE_BOUND {
            self.within_bound += 1;
        }
        match j.refused {
            RefusalSide::None => {}
            RefusalSide::Both => {
                self.refused += 1;
                self.refused_both += 1;
            }
            RefusalSide::Fl1Only => {
                self.refused += 1;
                self.refused_fl1 += 1;
            }
            RefusalSide::ModelOnly => {
                self.refused += 1;
                self.refused_model += 1;
            }
        }
        if j.unmapped {
            self.unmapped += 1;
        }
        if j.markers_empty {
            self.markers_empty += 1;
        }
        for (i, d) in j.divergences.iter().enumerate() {
            if *d {
                self.field_divergences[i] += 1;
            }
        }
        for (i, r) in j.reach.iter().enumerate() {
            if *r {
                self.reach[i] += 1;
            }
        }
        if let Some(s) = j.model_state {
            self.states_model[model_state_index(s)] += 1;
        }
        if let Some(s) = j.fl1_state {
            self.states_fl1[model_state_index(s)] += 1;
        }
        match j.bucket {
            Some(b) => {
                self.buckets[b] += 1;
                if j.in_bucket_violation {
                    self.in_bucket_violations[b] += 1;
                }
            }
            None => {
                if j.asserted {
                    self.asserted += 1;
                    if j.violation {
                        self.violations += 1;
                        if self.first_violation.is_empty() {
                            self.first_violation = j.note.clone();
                        }
                    }
                }
            }
        }
    }

    /// The outcome line of a run, written past libtest's capture by the caller.
    #[must_use]
    pub fn outcome_line(&self) -> String {
        let buckets = (0..4)
            .map(|i| {
                format!(
                    "{} {} (in-bucket violations {})",
                    BUCKET_NAMES[i], self.buckets[i], self.in_bucket_violations[i]
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let fields = FIELD_NAMES
            .iter()
            .zip(self.field_divergences)
            .map(|(n, c)| format!("{n} {c}"))
            .collect::<Vec<_>>()
            .join(", ");
        let states = STATE_NAMES
            .iter()
            .enumerate()
            .map(|(i, n)| format!("{n} {} | {}", self.states_fl1[i], self.states_model[i]))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "p11: {} cases, {} asserted, {} violations outside the buckets; refused {} (both {}, fl1 {}, model {}), unmapped {}; {}; capture divergences by field {{{}}} = {{{}}}; states (FL-1 | model) {{{}}} = {{{}}}",
            self.cases,
            self.asserted,
            self.violations,
            self.refused,
            self.refused_both,
            self.refused_fl1,
            self.refused_model,
            self.unmapped,
            buckets,
            FIELD_NAMES.join(", "),
            fields,
            STATE_NAMES.join(", "),
            states,
        )
    }

    /// The reach line of a run, which the outcome line does not carry.
    #[must_use]
    pub fn reach_line(&self) -> String {
        let reach = REACH_NAMES
            .iter()
            .zip(self.reach)
            .map(|(n, c)| format!("{n} {c}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "p11 reach: {reach}; markers empty {}/{}; inside the {CASE_BOUND}-byte bound {}/{}; largest content {} bytes",
            self.markers_empty, self.cases, self.within_bound, self.cases, self.max_bytes
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use moirai_files::oid::Oid as FlOid;
    use moirai_files::r14;
    use moirai_files::text::Unavailable;
    use moirai_model::r4::text::{cutp, cuts};

    fn case(original: &str, current: &str, intent: Intent) -> Case {
        Case {
            path: b"src/a.rs".to_vec(),
            original: original.as_bytes().to_vec(),
            current: current.as_bytes().to_vec(),
            intent,
            watch: WatchIntent::Default,
            capture_format: ObjectFormat::Sha1,
            resolve_format: ObjectFormat::Sha1,
        }
    }

    fn fl_anchor(
        kind: AnchorKind,
        quote: &[u8],
        end: Option<&[u8]>,
        hint: (u32, u32),
        watch: FlWatch,
        span_hash: Option<u64>,
    ) -> FlAnchor {
        FlAnchor {
            kind,
            mode: FlMode::Live,
            watch,
            resolver: 1,
            captured: [0; 16],
            pred: None,
            hint: Some(LineSpan {
                first: hint.0,
                last: hint.1,
            }),
            scope: None,
            texts: Some(Texts::Held {
                quote: quote.to_vec(),
                prefix: Vec::new(),
                suffix: Vec::new(),
                end: end.map(<[u8]>::to_vec),
            }),
            occurrence: None,
            window: None,
            span_hash,
            blob: FlOid::NONE,
            git: None,
            marker: None,
        }
    }

    fn m_anchor(
        kind: MKind,
        quote: &[u8],
        end: &[u8],
        hint: (u32, u32),
        watch: MWatch,
        span_hash: Option<u64>,
    ) -> MAnchor {
        MAnchor {
            uid: MUid::ZERO,
            kind,
            mode: MMode::Live,
            watch,
            resolver: 1,
            captured: [0; 16],
            pred: None,
            hint: Some(hint),
            scope: Vec::new(),
            text_unavailable: false,
            quote: quote.to_vec(),
            prefix: Vec::new(),
            suffix: Vec::new(),
            end: end.to_vec(),
            stored_digests: [None; 4],
            occurrence: None,
            window: Vec::new(),
            span_hash,
            blob: None,
            git: None,
            marker: String::new(),
        }
    }

    fn m_result(state: AState, span: Option<(u32, u32)>) -> AResult {
        AResult {
            state,
            span,
            score: None,
            details: Vec::new(),
        }
    }

    fn fl_result(state: AnchorState, span: Option<LineSpan>) -> Resolution {
        Resolution {
            state,
            span,
            score: None,
            scope_only: false,
            reason: None,
        }
    }

    fn span(first: u32, last: u32) -> Option<LineSpan> {
        Some(LineSpan { first, last })
    }

    fn ratio(p: (u128, u128), r: r14::Ratio) -> bool {
        p.0 == u128::from(r.num()) && p.1 == u128::from(r.den())
    }

    fn only(d: [bool; 12]) -> usize {
        let v: Vec<usize> = (0..12).filter(|&i| d[i]).collect();
        match v.as_slice() {
            [i] => *i,
            _ => usize::MAX,
        }
    }

    #[test]
    fn every_state_maps_to_the_model_state() {
        let states = [
            (AnchorState::Fresh, AState::Fresh),
            (AnchorState::Moved, AState::Moved),
            (AnchorState::Edited, AState::Edited),
            (AnchorState::Ambiguous, AState::Ambiguous),
            (AnchorState::Orphaned, AState::Orphaned),
            (AnchorState::Unresolved, AState::Unresolved),
        ];
        assert_eq!(states.len() + 1, STATE_NAMES.len(), "seven states");
        for (f, m) in states.iter() {
            assert_eq!(f.as_str(), m.name());
            assert_eq!(map_state(*f, None), Some(*m), "{}", f.as_str());
        }
        // The seven names pair one to one, in the order of [F18 §4.3].
        let all = [
            AnchorState::Fresh,
            AnchorState::Moved,
            AnchorState::Edited,
            AnchorState::Ambiguous,
            AnchorState::Orphaned,
            AnchorState::Unverified,
            AnchorState::Unresolved,
        ];
        for (i, f) in all.iter().enumerate() {
            assert_eq!(f.as_str(), STATE_NAMES[i]);
            assert_eq!(fl_state_index(*f), i);
            assert_eq!(
                map_state(*f, Some(UnverifiedReason::OidAlgorithm)).map(|s| s.name()),
                Some(STATE_NAMES[i])
            );
        }
        assert_eq!(
            map_state(
                AnchorState::Unverified,
                Some(UnverifiedReason::OidAlgorithm)
            ),
            Some(AState::Unverified(61))
        );
        assert_eq!(
            map_state(
                AnchorState::Unverified,
                Some(UnverifiedReason::Unavailable(Unavailable::Budget))
            ),
            None
        );
    }

    #[test]
    fn a_span_maps_to_the_same_lines() {
        assert_eq!(map_span(span(3, 7)), Some((3, 7)));
        assert_eq!(map_span(span(1, 1)), Some((1, 1)));
        assert_eq!(map_span(span(60, 60)), Some((60, 60)));
        assert_eq!(map_span(None), None);
    }

    #[test]
    fn an_unverified_oid_algorithm_maps_to_code_61() {
        assert_eq!(
            map_state(
                AnchorState::Unverified,
                Some(UnverifiedReason::OidAlgorithm)
            ),
            Some(AState::Unverified(61))
        );
        assert_eq!(map_state(AnchorState::Unverified, None), None);
        assert_eq!(
            map_state(
                AnchorState::Unverified,
                Some(UnverifiedReason::Unavailable(Unavailable::Size))
            ),
            None
        );
        let r = Resolution {
            state: AnchorState::Unverified,
            span: None,
            score: None,
            scope_only: false,
            reason: Some(UnverifiedReason::OidAlgorithm),
        };
        assert_eq!(
            map_resolution(&r).map(|x| x.state),
            Some(AState::Unverified(61))
        );
    }

    #[test]
    fn the_predicate_reads_fl1_as_r1() {
        let unverified = m_result(AState::Unverified(61), None);
        let moved = m_result(AState::Moved, Some((3, 4)));
        assert!(
            p11(&unverified, &moved),
            "unverified is conservative over everything"
        );
        assert!(!p11(&moved, &unverified), "and only in that direction");
        let edited = m_result(AState::Edited, Some((3, 4)));
        let fresh = m_result(AState::Fresh, Some((3, 4)));
        assert!(p11(&edited, &fresh));
        assert!(!p11(&fresh, &edited));
        let other = m_result(AState::Fresh, Some((5, 6)));
        assert!(!p11(&fresh, &other), "never a different target");
        assert!(!p11(&other, &fresh));
        let ambiguous = m_result(AState::Ambiguous, None);
        assert!(p11(&ambiguous, &moved));
        assert!(!p11(&moved, &ambiguous));
    }

    #[test]
    fn the_draft_constants_equal_fl1s_r14() {
        let c = Consts::DRAFT;
        assert_eq!(c.win, 16);
        assert_eq!(c.quote_lines, 4);
        assert_eq!(c.quote_max, 128);
        assert_eq!(c.quote_default, 64);
        assert_eq!(c.context, 32);
        assert_eq!(c.context_max, 64);
        assert!(ratio((1, 10), r14::CONTEXT_MARGIN));
        assert!(ratio((15, 100), r14::WINDOW_MARGIN));
        assert_eq!(c.range_spread, 2);
        assert!(ratio((1, 4), r14::FUZZY_BUDGET));
        assert_eq!(c.span, 16_384);
        assert!(ratio((3, 4), r14::FUZZY_ACCEPT));
        assert!(ratio((2, 100), r14::FUZZY_MARGIN));
        assert!(ratio((1, 10), r14::HEADER_MARGIN));
        assert!(ratio((1, 2), r14::LINES_MIN));
        assert_eq!(c.max_line_hashes, Some(MAX_LINE_HASHES as usize));
        assert_eq!(c.max_read_bytes, Some(MAX_READ_BYTES));
        assert_eq!(c.win, r14::WINDOW_LINES as usize);
        assert_eq!(c.quote_lines, r14::QUOTE_LINES as usize);
        assert_eq!(c.quote_max, r14::QUOTE_MAX);
        assert_eq!(c.quote_default, r14::QUOTE_DEFAULT);
        assert_eq!(c.context, r14::CONTEXT);
        assert_eq!(c.context_max, r14::CONTEXT_MAX);
        assert_eq!(c.range_spread, r14::RANGE_SPREAD as usize);
        assert_eq!(c.span, r14::SPAN);
        assert_eq!(
            c.weights,
            (
                u128::from(r14::FUZZY_WEIGHTS[0]),
                u128::from(r14::FUZZY_WEIGHTS[1]),
                u128::from(r14::FUZZY_WEIGHTS[2]),
                u128::from(r14::FUZZY_WEIGHTS[3])
            )
        );
        assert_eq!(c.context_margin, (1, 10));
        assert_eq!(c.window_margin, (15, 100));
        assert_eq!(c.fuzzy_budget, (1, 4));
        assert_eq!(c.fuzzy_accept, (3, 4));
        assert_eq!(c.fuzzy_margin, (2, 100));
        assert_eq!(c.header_margin, (1, 10));
        assert_eq!(c.lines_min, (1, 2));
    }

    /// The seven lines of A1's hand-built case.
    fn a1_lines() -> Vec<String> {
        (1..=7)
            .map(|i| format!("line{i:02} {}", "x".repeat(30)))
            .collect()
    }

    /// A1's current content: the span's last two lines repeated after the span, so the end quote recurs, and with
    /// `changed` one byte of the span's middle line altered, so the hint's span text no longer hashes to the
    /// captured span hash and the cascade's hint step is silent.
    fn a1_current(ls: &[String], changed: bool) -> String {
        let mut cur = ls.to_vec();
        if changed {
            let mut b = cur[3].as_bytes().to_vec();
            b[4] = b'q';
            cur[3] = String::from_utf8(b).expect("ascii");
        }
        format!("{}\n{}\n{}\n", cur.join("\n"), ls[4], ls[5])
    }

    fn a1_case() -> (Case, FlAnchor, MAnchor, AResult, Resolution) {
        let ls = a1_lines();
        let original = ls.join("\n") + "\n";
        let current = a1_current(&ls, true);
        let nt = n_of(original.as_bytes()).expect("text");
        let span_text = nt.st(2, 6);
        let quote = cutp(span_text, Consts::DRAFT.quote_default).to_vec();
        let end = cuts(span_text, Consts::DRAFT.quote_default).to_vec();
        let h = Some(xxh3(span_text));
        let case = case(&original, &current, Intent::Lines { first: 2, last: 6 });
        let fl1 = fl_anchor(
            AnchorKind::Range,
            &quote,
            Some(&end),
            (2, 6),
            FlWatch::Span,
            h,
        );
        let model = m_anchor(MKind::Range, &quote, &end, (2, 6), MWatch::Span, h);
        let m_res = m_result(AState::Moved, Some((2, 6)));
        let f_res = fl_result(AnchorState::Moved, span(2, 6));
        (case, fl1, model, m_res, f_res)
    }

    #[test]
    fn a1s_predicate_reads_the_current_content() {
        let (case, fl1, model, m_res, f_res) = a1_case();
        let sides = Sides {
            fl1: &fl1,
            model: &model,
            fl1_res: Some(&f_res),
            model_res: &m_res,
        };
        let p = buckets(&case, &sides)[0];
        assert!(
            p.class,
            "the end quote recurs in the current content and the hint step is silent there"
        );
        assert!(p.model_half && p.fl1_half);
        assert!(p.holds(), "the case is in A1");
        let same = Case {
            current: case.original.clone(),
            ..case.clone()
        };
        assert!(!buckets(&same, &sides)[0].class);
        // The recurrence alone does not make the class: with the hint's span text unchanged the cascade answers
        // at the hint step and pair_end never runs, so the case is not excused.
        let hint_answers = Case {
            current: a1_current(&a1_lines(), false).into_bytes(),
            ..case.clone()
        };
        assert!(
            !buckets(&hint_answers, &sides)[0].class,
            "the hint step answers, so pair_end never runs"
        );
    }

    #[test]
    fn a2s_predicate_reads_the_current_content() {
        let original = "aaa\nbbb\nccc\n";
        let current = "aaa\nbXb\nccc\n";
        let h = Some(xxh3(b"bbb"));
        let case = case(original, current, Intent::Lines { first: 2, last: 2 });
        let fl1 = fl_anchor(AnchorKind::Quote, b"bbb", None, (2, 2), FlWatch::Span, h);
        let model = m_anchor(MKind::Quote, b"bbb", b"", (2, 2), MWatch::Span, h);
        let m_res = m_result(AState::Edited, Some((2, 2)));
        let f_res = fl_result(AnchorState::Edited, span(2, 2));
        let sides = Sides {
            fl1: &fl1,
            model: &model,
            fl1_res: Some(&f_res),
            model_res: &m_res,
        };
        let p = buckets(&case, &sides)[1];
        assert!(
            p.class && p.model_half,
            "the span text of the current content changed"
        );
        let same = Case {
            current: case.original.clone(),
            ..case.clone()
        };
        assert!(!buckets(&same, &sides)[1].model_half);
    }

    #[test]
    fn a3s_predicate_reads_the_current_content() {
        let original = "aaa\nbbb\nccc\nbbb\nddd\n";
        let current = "aaa\nbbb\nccc\nddd\n";
        let case = case(original, current, Intent::Lines { first: 2, last: 2 });
        let fl1 = fl_anchor(
            AnchorKind::Quote,
            b"bbb",
            None,
            (2, 2),
            FlWatch::Span,
            Some(1),
        );
        let model = m_anchor(MKind::Quote, b"bbb", b"", (2, 2), MWatch::Span, Some(1));
        let m_res = m_result(AState::Fresh, Some((2, 2)));
        let f_res = fl_result(AnchorState::Fresh, span(2, 2));
        let sides = Sides {
            fl1: &fl1,
            model: &model,
            fl1_res: Some(&f_res),
            model_res: &m_res,
        };
        let p = buckets(&case, &sides)[2];
        assert!(p.class, "the quote occurs once in the current content");
        assert!(p.model_half && p.fl1_half);
        let same = Case {
            current: case.original.clone(),
            ..case.clone()
        };
        assert!(!buckets(&same, &sides)[2].class);
        // The same class with a span hash that matches the hint's span text in the current content: the hint step
        // answers fresh at the hint and located_span never runs, so the case is not excused.
        let answering = Some(xxh3(n_of(current.as_bytes()).expect("text").st(2, 2)));
        let fl1_a = fl_anchor(
            AnchorKind::Quote,
            b"bbb",
            None,
            (2, 2),
            FlWatch::Span,
            answering,
        );
        let model_a = m_anchor(MKind::Quote, b"bbb", b"", (2, 2), MWatch::Span, answering);
        let answering_sides = Sides {
            fl1: &fl1_a,
            model: &model_a,
            fl1_res: Some(&f_res),
            model_res: &m_res,
        };
        assert!(
            !buckets(&case, &answering_sides)[2].class,
            "the hint step answers, so located_span never runs"
        );
    }

    #[test]
    fn a_marker_bearing_anchor_is_a4() {
        let case = case(
            "aaa\nbbb\nccc\n",
            "aaa\nbbb\nccc\n",
            Intent::Lines { first: 2, last: 2 },
        );
        let fl1 = fl_anchor(
            AnchorKind::Quote,
            b"bbb",
            None,
            (2, 2),
            FlWatch::Span,
            Some(1),
        );
        let mut marked = m_anchor(MKind::Quote, b"bbb", b"", (2, 2), MWatch::Span, Some(1));
        marked.marker = "m1".to_string();
        let plain = m_anchor(MKind::Quote, b"bbb", b"", (2, 2), MWatch::Span, Some(1));
        let m_res = m_result(AState::Fresh, Some((2, 2)));
        let f_res = fl_result(AnchorState::Fresh, span(2, 2));
        let with = Sides {
            fl1: &fl1,
            model: &marked,
            fl1_res: Some(&f_res),
            model_res: &m_res,
        };
        let without = Sides {
            fl1: &fl1,
            model: &plain,
            fl1_res: Some(&f_res),
            model_res: &m_res,
        };
        assert!(
            buckets(&case, &with)[3].holds(),
            "a marker on either side is A4"
        );
        assert!(
            !buckets(&case, &without)[3].class,
            "no marker on either side is not A4"
        );
        let mut fl1_marked = fl1.clone();
        fl1_marked.marker = Some("m1".to_string());
        let with_fl1 = Sides {
            fl1: &fl1_marked,
            model: &plain,
            fl1_res: Some(&f_res),
            model_res: &m_res,
        };
        assert!(buckets(&case, &with_fl1)[3].holds());
    }

    #[test]
    fn each_compared_capture_field_has_its_normalisation() {
        let fl1 = fl_anchor(
            AnchorKind::Quote,
            b"bbb",
            None,
            (2, 2),
            FlWatch::Span,
            Some(7),
        );
        let model = m_anchor(MKind::Quote, b"bbb", b"", (2, 2), MWatch::Span, Some(7));
        assert_eq!(
            capture_divergences(&fl1, &model),
            [false; 12],
            "None and empty, and a missing text, agree under the stated normalisations"
        );
        let mut m = model.clone();
        m.kind = MKind::Range;
        assert_eq!(only(capture_divergences(&fl1, &m)), 0);
        let mut m = model.clone();
        m.mode = MMode::Pinned;
        assert_eq!(only(capture_divergences(&fl1, &m)), 1);
        let mut m = model.clone();
        m.watch = MWatch::Header;
        assert_eq!(only(capture_divergences(&fl1, &m)), 2);
        let mut m = model.clone();
        m.hint = Some((2, 3));
        assert_eq!(only(capture_divergences(&fl1, &m)), 3);
        let mut m = model.clone();
        m.scope = b"s".to_vec();
        assert_eq!(only(capture_divergences(&fl1, &m)), 4);
        let mut m = model.clone();
        m.quote = b"ccc".to_vec();
        assert_eq!(only(capture_divergences(&fl1, &m)), 5);
        let mut m = model.clone();
        m.text_unavailable = true;
        assert_eq!(only(capture_divergences(&fl1, &m)), 6);
        let mut m = model.clone();
        m.occurrence = Some(2);
        assert_eq!(only(capture_divergences(&fl1, &m)), 7);
        let mut m = model.clone();
        m.window = vec![0, 0, 0, 0];
        assert_eq!(only(capture_divergences(&fl1, &m)), 8);
        let mut m = model.clone();
        m.span_hash = Some(8);
        assert_eq!(only(capture_divergences(&fl1, &m)), 9);
        let mut m = model.clone();
        m.blob = Some(model_oid(Algo::Sha1, b"x"));
        assert_eq!(only(capture_divergences(&fl1, &m)), 10);
        let mut m = model.clone();
        m.marker = "m".to_string();
        assert_eq!(only(capture_divergences(&fl1, &m)), 11);
    }

    #[test]
    fn a_capture_divergence_never_removes_a_case_from_p11() {
        let case = case(
            "aaa\nbbb\nccc\n",
            "aaa\nbbb\nccc\n",
            Intent::Lines { first: 2, last: 2 },
        );
        let fl1 = fl_anchor(
            AnchorKind::Quote,
            b"bbb",
            None,
            (2, 2),
            FlWatch::Span,
            Some(7),
        );
        let mut model = m_anchor(MKind::Quote, b"bbb", b"", (2, 2), MWatch::Span, Some(7));
        model.kind = MKind::Range;
        let cap = Capture2 {
            fl1: Ok(fl1),
            model: Ok(model),
        };
        let res = Results2 {
            fl1: Some(fl_result(AnchorState::Fresh, span(2, 2))),
            model: Some(m_result(AState::Fresh, Some((2, 2)))),
        };
        let j = judge(&case, &cap, &res);
        assert!(j.divergences[0], "the kind diverges");
        assert!(j.asserted, "and the case stays in P11's asserted set");
        assert!(!j.violation);
        assert_eq!(j.bucket, None);
    }

    #[test]
    fn a_refused_capture_and_an_unmapped_result_lie_outside_p11() {
        let case = case(
            "aaa\nbbb\nccc\n",
            "aaa\nbbb\nccc\n",
            Intent::Lines { first: 2, last: 2 },
        );
        let fl1 = fl_anchor(
            AnchorKind::Quote,
            b"bbb",
            None,
            (2, 2),
            FlWatch::Span,
            Some(7),
        );
        let model = m_anchor(MKind::Quote, b"bbb", b"", (2, 2), MWatch::Span, Some(7));
        let refused = Capture2 {
            fl1: Err("refused:watch".to_string()),
            model: Ok(model.clone()),
        };
        let res = Results2 {
            fl1: None,
            model: Some(m_result(AState::Fresh, Some((2, 2)))),
        };
        let j = judge(&case, &refused, &res);
        assert_eq!(j.refused, RefusalSide::Fl1Only);
        assert!(!j.asserted, "a refused capture yields no anchor to compare");
        assert!(!j.violation);

        let both = Capture2 {
            fl1: Ok(fl1),
            model: Ok(model),
        };
        let unmapped = Results2 {
            fl1: Some(Resolution {
                state: AnchorState::Unverified,
                span: None,
                score: None,
                scope_only: false,
                reason: Some(UnverifiedReason::Unavailable(Unavailable::Budget)),
            }),
            model: Some(m_result(AState::Fresh, Some((2, 2)))),
        };
        let j = judge(&case, &both, &unmapped);
        assert!(j.unmapped);
        assert!(!j.asserted, "an unmapped result has no numeric code");
        assert!(!j.violation);
    }

    #[test]
    fn the_algorithm_bridge_names_agree() {
        assert_eq!(ObjectFormat::Sha1.algo().name(), Algo::Sha1.name());
        assert_eq!(ObjectFormat::Sha256.algo().name(), Algo::Sha256.name());
        assert_eq!(algo_of(ObjectFormat::Sha1), Algo::Sha1);
        assert_eq!(algo_of(ObjectFormat::Sha256), Algo::Sha256);
        assert_eq!(algo_of(ObjectFormat::Sha1).name(), "sha1");
        assert_eq!(algo_of(ObjectFormat::Sha256).name(), "sha256");
    }
}
