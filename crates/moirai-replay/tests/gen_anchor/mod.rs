//! The generated originals, forms, watch cases, algorithms and mutations of the P11 differential (WP-77).
//!
//! One case is one original content, one current content, one authoring form, one watch and the two object
//! formats. The shapes below are the deliberate ones the corpus must contain ([F20 §6.6]; the unit's cut §5.1);
//! `Shape::Random` fills the rest of the corpus with mixed lines, forms and mutations.

use moirai_files::oid::ObjectFormat;
use moirai_replay::anchordiff::{Case, Intent, WatchIntent};
use proptest::prelude::*;
use proptest::strategy::BoxedStrategy;

/// The trivial lines of a generated original ([F20 §2.5]): a span of them becomes a `lines` anchor.
const TRIVIAL: [&str; 5] = ["{", "}", ";", ",", ""];

/// The path of every generated file; its last component decides the scanner's language, and no scanner step runs
/// while [F20 §6.1]'s interim rule holds.
const PATH: &[u8] = b"src/generated.rs";

/// A generated original: its lines (without line ends) and how they are written. No line has leading or trailing
/// whitespace, no line holds U+FFFD, and the content ends with exactly one line end.
#[derive(Clone, Debug)]
pub struct Original {
    /// The lines, without their line ends.
    pub lines: Vec<String>,
    /// CR LF line ends instead of LF.
    pub crlf: bool,
    /// A leading BOM.
    pub bom: bool,
}

impl Original {
    /// The content bytes.
    #[must_use]
    pub fn text(&self) -> Vec<u8> {
        text_of(&self.lines, self.crlf, self.bom)
    }
}

/// The bytes of `lines` joined by their line end, with one final line end and an optional BOM.
fn text_of(lines: &[String], crlf: bool, bom: bool) -> Vec<u8> {
    let eol: &[u8] = if crlf { b"\r\n" } else { b"\n" };
    let mut b = Vec::new();
    if bom {
        b.extend_from_slice(b"\xef\xbb\xbf");
    }
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            b.extend_from_slice(eol);
        }
        b.extend_from_slice(l.as_bytes());
    }
    b.extend_from_slice(eol);
    b
}

/// A unique token line.
fn unique(i: usize, salt: u32) -> String {
    format!("tok{:04x}{:02} {}", salt & 0xffff, i, "y".repeat(18))
}

/// A line that repeats wherever it is generated, so a `range`'s end quote can recur.
fn repeated() -> String {
    format!("repeat {}", "r".repeat(18))
}

/// A line over `QUOTE_MAX` = 128 bytes, so a span of them becomes a `range` anchor.
fn long(i: usize, salt: u32) -> String {
    format!("long{:04x}{:02} {}", salt & 0xffff, i, "z".repeat(140))
}

/// A short line.
fn short(i: usize, salt: u32) -> String {
    format!("s{:04x}{:02}", salt & 0xffff, i)
}

/// `n` unique lines.
fn unique_lines(n: usize, salt: u32) -> Vec<String> {
    (0..n).map(|i| unique(i, salt)).collect()
}

/// The mixed lines of a random original.
#[derive(Clone, Debug)]
struct Spec {
    kinds: Vec<u8>,
    salt: u32,
    crlf: bool,
    bom: bool,
}

impl Spec {
    fn render(&self) -> Vec<String> {
        self.kinds
            .iter()
            .enumerate()
            .map(|(i, &k)| match k {
                0 | 1 => unique(i, self.salt),
                2 => TRIVIAL[(i + self.salt as usize) % TRIVIAL.len()].to_string(),
                3 => long(i, self.salt),
                4 => repeated(),
                _ => short(i, self.salt),
            })
            .collect()
    }
}

fn spec(min: usize, max: usize) -> impl Strategy<Value = Spec> {
    (
        prop::collection::vec(0u8..6, min..=max),
        any::<u32>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(kinds, salt, crlf, bom)| Spec {
            kinds,
            salt,
            crlf,
            bom,
        })
}

/// A byte of `line` changed, away from its ends, so the line keeps no leading or trailing whitespace.
fn flip(line: &str, salt: u32) -> String {
    let b = line.as_bytes();
    if b.len() < 3 {
        return format!("q{:04x}", salt & 0xffff);
    }
    let i = 1 + (salt as usize) % (b.len() - 2);
    let mut v = b.to_vec();
    v[i] = if v[i] == b'q' { b'p' } else { b'q' };
    String::from_utf8(v).unwrap_or_else(|_| line.to_string())
}

/// Content that is not text on either side ([F20 §2.1]: a NUL byte).
fn binary() -> Vec<u8> {
    let mut v = vec![0u8; 24];
    v.extend_from_slice(b"binary");
    v
}

/// The first non-trivial line of `lines`.
fn pick_nontrivial(lines: &[String], salt: u32) -> usize {
    let cands: Vec<usize> = (0..lines.len())
        .filter(|&i| !TRIVIAL.contains(&lines[i].as_str()))
        .collect();
    if cands.is_empty() {
        0
    } else {
        cands[(salt as usize) % cands.len()]
    }
}

/// A form of `lines` and the 0-based inclusive span it names.
fn form_of(lines: &[String], sel: u8, salt: u32) -> (Intent, (usize, usize)) {
    let n = lines.len();
    let first = (salt as usize) % n;
    let last = (first + ((salt >> 8) as usize) % 5).min(n - 1);
    match sel % 4 {
        0 => (Intent::File, (0, 0)),
        1 => (
            Intent::Lines {
                first: first as u32 + 1,
                last: last as u32 + 1,
            },
            (first, last),
        ),
        2 => {
            let i = pick_nontrivial(lines, salt);
            (
                Intent::Quote {
                    text: lines[i].as_bytes().to_vec(),
                },
                (i, i),
            )
        }
        _ => (
            Intent::Pinned {
                first: first as u32 + 1,
                last: last as u32 + 1,
            },
            (first, last),
        ),
    }
}

/// The current content of an original under one mutation, `span` being the 0-based inclusive span the form names.
fn mutate(m: u8, o: &Original, span: (usize, usize), salt: u32) -> Vec<u8> {
    let (s, e) = span;
    let n = o.lines.len();
    match m % 8 {
        // identity: the hint step answers fresh at the hint
        0 => o.text(),
        // lines inserted above the span: the exact step elsewhere, moved
        1 => {
            let k = 1 + (salt as usize) % 3;
            let mut v: Vec<String> = (0..k).map(|i| unique(1000 + i, salt ^ 0x5a5a)).collect();
            v.extend(o.lines.iter().cloned());
            text_of(&v, o.crlf, o.bom)
        }
        // lines deleted above the span: moved
        2 => {
            let k = s.min(1 + (salt as usize) % 3);
            text_of(&o.lines[k..], o.crlf, o.bom)
        }
        // a line in the middle of the span changed: the span-watch rule, edited
        3 => {
            let mut v = o.lines.clone();
            let j = if e > s { s + 1 } else { s };
            v[j] = flip(&v[j], salt);
            text_of(&v, o.crlf, o.bom)
        }
        // the whole content appended again: the quote occurs twice, ambiguous
        4 => {
            let mut b = o.text();
            let again = o.text();
            b.extend_from_slice(&again);
            b
        }
        // binary content: every span anchor orphaned
        5 => binary(),
        // a small edit inside the quote: the fuzzy step, edited with a score
        6 => {
            let mut v = o.lines.clone();
            v[s] = flip(&v[s], salt);
            text_of(&v, o.crlf, o.bom)
        }
        // the quote's lines deleted: the fuzzy step, else orphaned
        _ => {
            let mut v = o.lines.clone();
            let hi = e.min(n - 1);
            v.drain(s..=hi);
            if v.is_empty() {
                v.push(unique(2000, salt));
            }
            text_of(&v, o.crlf, o.bom)
        }
    }
}

/// One case of the corpus.
fn case_of(
    o: &Original,
    intent: Intent,
    watch: WatchIntent,
    cf: ObjectFormat,
    rf: ObjectFormat,
    current: Vec<u8>,
) -> Case {
    Case {
        path: PATH.to_vec(),
        original: o.text(),
        current,
        intent,
        watch,
        capture_format: cf,
        resolve_format: rf,
    }
}

fn fmt(bit: u32) -> ObjectFormat {
    if bit.is_multiple_of(2) {
        ObjectFormat::Sha1
    } else {
        ObjectFormat::Sha256
    }
}

/// The shapes of the corpus: the deliberate ones first, then the mixed rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// The hint step: `fresh` at the hint.
    Identity,
    /// Lines inserted or deleted above the span: `moved`.
    Moved,
    /// A line in the middle of a `range` changed: `edited` under the span-watch rule (A2's model half).
    EditedRange,
    /// A `quote` whose line changed outside the quote: `edited` under the span-watch rule (A2's model half).
    EditedQuoteOutside,
    /// The content appended to itself: `ambiguous`.
    Ambiguous,
    /// Binary current content: every span anchor `orphaned`.
    OrphanedBinary,
    /// A small edit inside the quote: the fuzzy step, `edited` with a score.
    FuzzyEdit,
    /// The quote's lines deleted: the fuzzy step, else `orphaned`.
    DeleteQuote,
    /// A `range` whose end quote recurs inside the span (A1's recurrence class).
    Recurrence,
    /// A `range` of five short lines whose two quotes overlap (A1's overlap class).
    Overlap,
    /// A span of trivial lines: a `lines` anchor and the window rule.
    TrivialSpan,
    /// A `file` anchor under `span` watch, captured and resolved under different algorithms: `unverified`.
    Unverified,
    /// A `file` anchor under `header` watch, captured and resolved under different algorithms: `fresh`.
    HeaderFile,
    /// An explicit `header` watch on a span form: FL-1 refuses, the model accepts.
    HeaderRefusal,
    /// A pinned form: `unresolved` on both sides.
    Pinned,
    /// Mixed lines, a mixed form and one mutation of the table.
    Random,
}

/// Every shape, in the order the corpus draws them.
pub const SHAPES: [Shape; 16] = [
    Shape::Identity,
    Shape::Moved,
    Shape::EditedRange,
    Shape::EditedQuoteOutside,
    Shape::Ambiguous,
    Shape::OrphanedBinary,
    Shape::FuzzyEdit,
    Shape::DeleteQuote,
    Shape::Recurrence,
    Shape::Overlap,
    Shape::TrivialSpan,
    Shape::Unverified,
    Shape::HeaderFile,
    Shape::HeaderRefusal,
    Shape::Pinned,
    Shape::Random,
];

impl Shape {
    /// The case strategy of the shape.
    fn strategy(self) -> BoxedStrategy<Case> {
        match self {
            Shape::Identity => (spec(1, 12), 0u8..4)
                .prop_map(|(s, f)| {
                    let o = Original {
                        lines: s.render(),
                        crlf: s.crlf,
                        bom: s.bom,
                    };
                    let (intent, _) = form_of(&o.lines, f, s.salt);
                    let current = o.text();
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Default,
                        fmt(s.salt),
                        fmt(s.salt),
                        current,
                    )
                })
                .boxed(),
            Shape::Moved => (
                3usize..=10,
                1u8..3,
                any::<u32>(),
                any::<bool>(),
                any::<bool>(),
            )
                .prop_map(|(n, m, salt, crlf, bom)| {
                    let o = Original {
                        lines: unique_lines(n, salt),
                        crlf,
                        bom,
                    };
                    let mid = n / 2;
                    let intent = Intent::Lines {
                        first: mid as u32 + 1,
                        last: mid as u32 + 1,
                    };
                    let current = mutate(m, &o, (mid, mid), salt);
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Default,
                        fmt(salt),
                        fmt(salt),
                        current,
                    )
                })
                .boxed(),
            Shape::EditedRange => (any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(salt, crlf, bom)| {
                    let o = Original {
                        lines: (0..9).map(|i| long(i, salt)).collect(),
                        crlf,
                        bom,
                    };
                    let intent = Intent::Lines { first: 2, last: 6 };
                    let current = mutate(3, &o, (1, 5), salt);
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Default,
                        fmt(salt),
                        fmt(salt),
                        current,
                    )
                })
                .boxed(),
            Shape::EditedQuoteOutside => (3usize..=10, any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(n, salt, crlf, bom)| {
                    let o = Original {
                        lines: unique_lines(n, salt),
                        crlf,
                        bom,
                    };
                    let i = pick_nontrivial(&o.lines, salt);
                    let l = &o.lines[i];
                    let lo = 4.min(l.len().saturating_sub(6));
                    let hi = l.len().saturating_sub(4).max(lo + 1);
                    let text = l.as_bytes()[lo..hi].to_vec();
                    let mut v = o.lines.clone();
                    let mut b = v[i].as_bytes().to_vec();
                    b[1] = if b[1] == b'q' { b'p' } else { b'q' };
                    v[i] = String::from_utf8(b).unwrap_or_else(|_| l.clone());
                    let current = text_of(&v, crlf, bom);
                    case_of(
                        &o,
                        Intent::Quote { text },
                        WatchIntent::Default,
                        fmt(salt),
                        fmt(salt),
                        current,
                    )
                })
                .boxed(),
            Shape::Ambiguous => (3usize..=8, any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(n, salt, crlf, bom)| {
                    let o = Original {
                        lines: unique_lines(n, salt),
                        crlf,
                        bom,
                    };
                    let mid = n / 2;
                    let intent = Intent::Lines {
                        first: mid as u32 + 1,
                        last: mid as u32 + 1,
                    };
                    let current = mutate(4, &o, (mid, mid), salt);
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Default,
                        fmt(salt),
                        fmt(salt),
                        current,
                    )
                })
                .boxed(),
            Shape::OrphanedBinary => (3usize..=10, any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(n, salt, crlf, bom)| {
                    let o = Original {
                        lines: unique_lines(n, salt),
                        crlf,
                        bom,
                    };
                    let mid = n / 2;
                    let intent = Intent::Lines {
                        first: mid as u32 + 1,
                        last: mid as u32 + 1,
                    };
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Default,
                        fmt(salt),
                        fmt(salt),
                        binary(),
                    )
                })
                .boxed(),
            Shape::FuzzyEdit => (3usize..=10, any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(n, salt, crlf, bom)| {
                    let o = Original {
                        lines: unique_lines(n, salt),
                        crlf,
                        bom,
                    };
                    let mid = n / 2;
                    let intent = Intent::Lines {
                        first: mid as u32 + 1,
                        last: mid as u32 + 1,
                    };
                    let current = mutate(6, &o, (mid, mid), salt);
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Default,
                        fmt(salt),
                        fmt(salt),
                        current,
                    )
                })
                .boxed(),
            Shape::DeleteQuote => (3usize..=10, any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(n, salt, crlf, bom)| {
                    let o = Original {
                        lines: unique_lines(n, salt),
                        crlf,
                        bom,
                    };
                    let mid = n / 2;
                    let intent = Intent::Lines {
                        first: mid as u32 + 1,
                        last: mid as u32 + 1,
                    };
                    let current = mutate(7, &o, (mid, mid), salt);
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Default,
                        fmt(salt),
                        fmt(salt),
                        current,
                    )
                })
                .boxed(),
            Shape::Recurrence => (any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(salt, crlf, bom)| {
                    let o = Original {
                        lines: (0..9).map(|i| long(i, salt)).collect(),
                        crlf,
                        bom,
                    };
                    let intent = Intent::Lines { first: 2, last: 6 };
                    let mut v = o.lines.clone();
                    // One byte of the span's middle line changed: the hint's span text no longer hashes to the
                    // captured span hash, so the cascade's hint step is silent and the exact step pairs the end
                    // quote (pair_end).
                    v[3] = flip(&v[3], salt);
                    // The span's last two lines, repeated right after the span: the end quote recurs.
                    let (a, b) = (v[4].clone(), v[5].clone());
                    v.insert(6, b);
                    v.insert(6, a);
                    let current = text_of(&v, crlf, bom);
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Default,
                        fmt(salt),
                        fmt(salt),
                        current,
                    )
                })
                .boxed(),
            Shape::Overlap => (any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(salt, crlf, bom)| {
                    let o = Original {
                        lines: (0..7).map(|i| short(i, salt)).collect(),
                        crlf,
                        bom,
                    };
                    let intent = Intent::Lines { first: 2, last: 6 };
                    // One line inserted above the span: the hint's lines no longer hold the captured span text,
                    // so the hint step is silent and the exact step pairs the two overlapping quotes.
                    let mut v = o.lines.clone();
                    v.insert(0, unique(1000, salt ^ 0x5a5a));
                    let current = text_of(&v, crlf, bom);
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Default,
                        fmt(salt),
                        fmt(salt),
                        current,
                    )
                })
                .boxed(),
            Shape::TrivialSpan => (any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(salt, crlf, bom)| {
                    let mut lines = unique_lines(2, salt);
                    lines.push(TRIVIAL[0].to_string());
                    lines.push(TRIVIAL[1].to_string());
                    lines.push(TRIVIAL[2].to_string());
                    lines.push(unique(2, salt));
                    lines.push(unique(3, salt));
                    let o = Original { lines, crlf, bom };
                    let intent = Intent::Lines { first: 3, last: 5 };
                    let current = o.text();
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Default,
                        fmt(salt),
                        fmt(salt),
                        current,
                    )
                })
                .boxed(),
            Shape::Unverified => (1usize..=10, any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(n, salt, crlf, bom)| {
                    let o = Original {
                        lines: unique_lines(n, salt),
                        crlf,
                        bom,
                    };
                    let current = o.text();
                    case_of(
                        &o,
                        Intent::File,
                        WatchIntent::Span,
                        fmt(salt),
                        fmt(salt + 1),
                        current,
                    )
                })
                .boxed(),
            Shape::HeaderFile => (1usize..=10, any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(n, salt, crlf, bom)| {
                    let o = Original {
                        lines: unique_lines(n, salt),
                        crlf,
                        bom,
                    };
                    let current = o.text();
                    case_of(
                        &o,
                        Intent::File,
                        WatchIntent::Header,
                        fmt(salt),
                        fmt(salt + 1),
                        current,
                    )
                })
                .boxed(),
            Shape::HeaderRefusal => (3usize..=10, any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(n, salt, crlf, bom)| {
                    let o = Original {
                        lines: unique_lines(n, salt),
                        crlf,
                        bom,
                    };
                    let mid = n / 2;
                    let intent = Intent::Lines {
                        first: mid as u32 + 1,
                        last: mid as u32 + 1,
                    };
                    let current = o.text();
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Header,
                        fmt(salt),
                        fmt(salt),
                        current,
                    )
                })
                .boxed(),
            Shape::Pinned => (3usize..=10, any::<u32>(), any::<bool>(), any::<bool>())
                .prop_map(|(n, salt, crlf, bom)| {
                    let o = Original {
                        lines: unique_lines(n, salt),
                        crlf,
                        bom,
                    };
                    let mid = n / 2;
                    let intent = Intent::Pinned {
                        first: mid as u32 + 1,
                        last: mid as u32 + 1,
                    };
                    let current = o.text();
                    case_of(
                        &o,
                        intent,
                        WatchIntent::Default,
                        fmt(salt),
                        fmt(salt),
                        current,
                    )
                })
                .boxed(),
            Shape::Random => (spec(1, 60), 0u8..4, 0u8..8, 0u8..8)
                .prop_map(|(s, f, m, w)| {
                    let o = Original {
                        lines: s.render(),
                        crlf: s.crlf,
                        bom: s.bom,
                    };
                    let (intent, span) = form_of(&o.lines, f, s.salt);
                    let current = mutate(m, &o, span, s.salt);
                    let watch = match w % 8 {
                        0 => WatchIntent::Span,
                        _ => WatchIntent::Default,
                    };
                    case_of(&o, intent, watch, fmt(s.salt), fmt(s.salt), current)
                })
                .boxed(),
        }
    }
}

/// The cases of the corpus: one of the [`SHAPES`], drawn uniformly.
pub fn case() -> impl Strategy<Value = Case> {
    prop::sample::select(SHAPES.to_vec()).prop_flat_map(Shape::strategy)
}
