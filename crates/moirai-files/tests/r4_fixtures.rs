//! WP-61, WP-62 and WP-64: conformance with the golden fixtures of R4's pure functions, `fixtures/r4/` (format:
//! `fixtures/r4/INDEX.md` §2), and with the derived uids in use in `fixtures/canonical/` (`anchors.cases`,
//! `checkpoint.cases`; format: `fixtures/canonical/INDEX.md` §3).
//!
//! What runs here, against this crate's functions:
//!
//! | Fixture | Function | Spec |
//! |---|---|---|
//! | `fold.cases` (all 37) | [`fold_v1`], [`ceq`] | [F20 §3.1], §3.4 |
//! | `derivations.cases` (all 21) | [`uid_file`], [`uid_root`], [`captured`], [`uid_anchor`], with their hashed bytes | [F08 §11.1]–§11.4 |
//! | `predecessor.cases` (all 15) | [`derive_file_uid`] (registration, steps 2–5), [`captured`] and [`identify`] (capture, steps 1–4: de-duplication by current selectors, then [`derive_anchor_uid`](moirai_files::uid::derive_anchor_uid)) | [F08 §11.2], §11.4 |
//! | `paths.cases` P5 | [`portable_issues`], [`representable`] | [OS/path §8.1], §8.2 |
//! | `paths.cases` P8 | [`blob_oid`] over the target text | [F20 §2.3], [OS/path §3] P8 |
//! | `paths.cases` P11 (b) | [`is_device_name`]: the RN-4 decision of every case that reaches RN-4 | [F12 §2.4], [OS/path §3] P11 (b) |
//! | R4C-24 ordinary anchor capture (all 16) | `Anchors::capture` with explicit lifted scanners in both modes | F18 §2.9, F20 §6.1, F21 §6 |
//! | `canonical/` | the file, root and anchor uids and the `captured` digests of the states | [F08 §11.2]–§11.5 |
//!
//! The parts of a registration that read a view — step 1 (the node that already holds the path), the candidate set of
//! step 2 and the lookups of the loop — are the caller's ([`moirai_files::uid`]); the harness runs them over the
//! fixture's stated view exactly as [F08 §11.2] words them, and the product supplies every derivation, the predecessor
//! order and the loop. A capture's view is the anchors on (s, f) with their current selectors, which the harness hands
//! to [`identify`] (WP-64), the product's steps 1–4 of [F08 §11.4].
//!
//! The `paths.cases` functions whose home is another crate ([OS/path §1]) are listed in [`ELSEWHERE`] with that home;
//! a function the fixtures add later fails [`every_paths_case_is_run_or_placed`] until it is placed.
//!
//! The files are compiled in (`include_str!`): a product crate's tests open no file ([OS/README §2.5], PLAN §6.2 R18).
//! Every failing check of a file is collected and reported together, each with its case id and line.

use std::collections::BTreeSet;
use std::num::NonZeroU16;
use std::str::CharIndices;

use moirai_files::anchor::{Anchor, Identity, Mode, Texts, Watch, Window, identify};
use moirai_files::fold::{ceq, fold_eq, fold_matches, fold_v1};
use moirai_files::oid::{ObjectFormat, Oid, blob_oid};
use moirai_files::path::{Os, is_device_name, portable_issues, representable};
use moirai_files::uid::{
    AnchorKind, Capture, Uid, UidError, captured, derive_file_uid, uid_anchor, uid_file, uid_root,
};

const FOLD: &str = include_str!("../../../fixtures/r4/cases/fold.cases");
const DERIVATIONS: &str = include_str!("../../../fixtures/r4/cases/derivations.cases");
const PREDECESSOR: &str = include_str!("../../../fixtures/r4/cases/predecessor.cases");
const PATHS: &str = include_str!("../../../fixtures/r4/cases/paths.cases");
const CANONICAL_ANCHORS: &str = include_str!("../../../fixtures/canonical/cases/anchors.cases");
const CANONICAL_CHECKPOINT: &str =
    include_str!("../../../fixtures/canonical/cases/checkpoint.cases");

// --- the case format (fixtures/r4/INDEX.md §2.1, fixtures/lq/INDEX.md §2.1) ----------------------------------

/// One case: its line directives (`%% <name> <value>`) and block directives (`%% <name>` and the lines below it).
struct Case {
    file: &'static str,
    id: &'static str,
    line: usize,
    lines: Vec<(&'static str, &'static str)>,
    blocks: Vec<(&'static str, Vec<&'static str>)>,
}

impl Case {
    /// `file:line id`, for messages.
    fn at(&self) -> String {
        format!("{}:{} {}", self.file, self.line, self.id)
    }

    fn all(&self, name: &str) -> Vec<&'static str> {
        self.lines
            .iter()
            .filter(|(n, _)| *n == name)
            .map(|(_, v)| *v)
            .collect()
    }

    fn opt(&self, name: &str) -> Option<&'static str> {
        let v = self.all(name);
        assert!(
            v.len() <= 1,
            "{}: `{name}` given {} times",
            self.at(),
            v.len()
        );
        v.first().copied()
    }

    fn one(&self, name: &str) -> &'static str {
        self.opt(name)
            .unwrap_or_else(|| panic!("{}: no `{name}` directive", self.at()))
    }

    fn block(&self, name: &str) -> Option<&[&'static str]> {
        self.blocks
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_slice())
    }

    fn function(&self) -> &'static str {
        self.one("function")
    }

    /// The values of the repeatable `arg <name> <value>` lines named `name`.
    fn args(&self, name: &str) -> Vec<&'static str> {
        self.all("arg")
            .into_iter()
            .filter_map(|a| {
                let (n, v) = a.split_once(' ').unwrap_or((a, ""));
                (n == name).then_some(v)
            })
            .collect()
    }

    fn arg(&self, name: &str) -> &'static str {
        let v = self.args(name);
        assert_eq!(
            v.len(),
            1,
            "{}: `arg {name}` given {} times",
            self.at(),
            v.len()
        );
        v[0]
    }

    /// An argument written `-` when absent ([INDEX §2.3]).
    fn opt_arg(&self, name: &str) -> Option<&'static str> {
        Some(self.arg(name)).filter(|v| *v != "-")
    }
}

/// The cases of a `.cases` file. Lines outside a case are comments; inside a block, lines starting with `;` are
/// comments ([INDEX §2.3]: `input-hex`; the views' `; (empty view)`). Block lines keep their indentation.
fn parse(file: &'static str, text: &'static str) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut cur: Option<Case> = None;
    let mut in_block = false;
    for (n, line) in text.lines().enumerate() {
        let n = n + 1;
        match (&mut cur, line.strip_prefix("%% ")) {
            (None, Some(rest)) => {
                let id = rest
                    .strip_prefix("case ")
                    .unwrap_or_else(|| panic!("{file}:{n}: a directive outside a case"));
                cur = Some(Case {
                    file,
                    id,
                    line: n,
                    lines: Vec::new(),
                    blocks: Vec::new(),
                });
                in_block = false;
            }
            (None, None) => {}
            (Some(_), Some("end")) => {
                cases.extend(cur.take());
            }
            (Some(c), Some(rest)) => {
                assert!(
                    !rest.starts_with("case "),
                    "{file}:{n}: a case inside a case"
                );
                match rest.split_once(' ') {
                    Some((name, value)) => {
                        c.lines.push((name, value));
                        in_block = false;
                    }
                    None => {
                        c.blocks.push((rest, Vec::new()));
                        in_block = true;
                    }
                }
            }
            (Some(c), None) => {
                if line.starts_with(';') || line.trim().is_empty() {
                    continue;
                }
                assert!(in_block, "{file}:{n}: a line outside any block: {line:?}");
                if let Some((_, v)) = c.blocks.last_mut() {
                    v.push(line);
                }
            }
        }
    }
    assert!(cur.is_none(), "{file}: the last case has no `%% end`");
    cases
}

/// Splits a line at spaces outside JSON strings: `key="a b"` and `"x","y"` stay one token each.
fn tokens(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut start, mut in_str) = (0, None, false);
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'"' {
                in_str = false;
            }
        } else if c == b' ' {
            if let Some(st) = start.take() {
                out.push(&s[st..i]);
            }
        } else {
            start.get_or_insert(i);
            in_str = c == b'"';
        }
        i += 1;
    }
    assert!(!in_str, "an unterminated string in {s:?}");
    out.extend(start.map(|st| &s[st..]));
    out
}

/// `key=value` tokens as pairs (the value undecoded); other tokens are refused.
fn attrs<'a>(toks: &[&'a str]) -> Vec<(&'a str, &'a str)> {
    toks.iter()
        .map(|t| {
            t.split_once('=')
                .unwrap_or_else(|| panic!("not an attribute: {t:?}"))
        })
        .collect()
}

fn attr<'a>(a: &[(&'a str, &'a str)], key: &str) -> Option<&'a str> {
    a.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

fn hex4(chars: &mut CharIndices<'_>) -> u32 {
    (0..4).fold(0, |acc, _| {
        let d = chars.next().and_then(|(_, c)| c.to_digit(16));
        acc * 16 + d.expect("four hexadecimal digits after \\u")
    })
}

/// The JSON string (RFC 8259) at the start of `s`, decoded, and the rest of `s`.
fn json_prefix(s: &str) -> (String, &str) {
    let mut chars = s.char_indices();
    assert_eq!(chars.next().map(|c| c.1), Some('"'), "a JSON string: {s:?}");
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return (out, &s[i + 1..]),
            '\\' => {
                let e = chars.next().expect("an escape").1;
                let ch = match e {
                    '"' | '\\' | '/' => e,
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'u' => {
                        let hi = hex4(&mut chars);
                        let cp = if (0xD800..0xDC00).contains(&hi) {
                            let esc: String = chars.by_ref().take(2).map(|c| c.1).collect();
                            assert_eq!(
                                esc, "\\u",
                                "a high surrogate without its low half in {s:?}"
                            );
                            let lo = hex4(&mut chars);
                            assert!(
                                (0xDC00..0xE000).contains(&lo),
                                "not a low surrogate in {s:?}"
                            );
                            0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                        } else {
                            hi
                        };
                        char::from_u32(cp).unwrap_or_else(|| panic!("a lone surrogate in {s:?}"))
                    }
                    _ => panic!("a bad escape in {s:?}"),
                };
                out.push(ch);
            }
            c if u32::from(c) < 0x20 => panic!("a control character in the JSON string {s:?}"),
            c => out.push(c),
        }
    }
    panic!("an unterminated JSON string: {s:?}")
}

/// A token that is exactly one JSON string.
fn json(s: &str) -> String {
    let (v, rest) = json_prefix(s);
    assert!(rest.is_empty(), "text after the JSON string {s:?}");
    v
}

/// `"a","b",…`: one or more JSON strings separated by commas.
fn json_list(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        let (v, r) = json_prefix(rest);
        out.push(v);
        match r.strip_prefix(',') {
            Some(r) => rest = r,
            None => {
                assert!(r.is_empty(), "text after the JSON list {s:?}");
                return out;
            }
        }
    }
}

fn unhex(s: &str) -> Vec<u8> {
    assert!(
        s.len().is_multiple_of(2) && s.bytes().all(|b| b.is_ascii_hexdigit()),
        "not hexadecimal bytes: {s:?}"
    );
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn b16(s: &str) -> [u8; 16] {
    unhex(s)
        .try_into()
        .unwrap_or_else(|_| panic!("not 16 bytes: {s:?}"))
}

fn uid(s: &str) -> Uid {
    Uid(b16(s))
}

fn opt_uid(u: Option<&Uid>) -> String {
    u.map_or_else(|| "-".to_owned(), Uid::to_string)
}

/// BLAKE3-128 ([F01 §7.1]): the first 16 bytes of BLAKE3.
fn b3_128(bytes: &[u8]) -> [u8; 16] {
    let mut out = [0u8; 16];
    out.copy_from_slice(&blake3::hash(bytes).as_bytes()[..16]);
    out
}

/// `U+0050 U+006C …` as a string.
fn cps(s: &str) -> String {
    s.split_whitespace()
        .map(|t| {
            let h = t
                .strip_prefix("U+")
                .unwrap_or_else(|| panic!("not a code point: {t:?}"));
            char::from_u32(u32::from_str_radix(h, 16).expect("hex")).expect("a scalar value")
        })
        .collect()
}

const KINDS: [AnchorKind; 6] = [
    AnchorKind::File,
    AnchorKind::Heading,
    AnchorKind::Symbol,
    AnchorKind::Quote,
    AnchorKind::Range,
    AnchorKind::Lines,
];

fn kind(name: &str) -> AnchorKind {
    KINDS
        .into_iter()
        .find(|k| k.name() == name)
        .unwrap_or_else(|| panic!("not an anchor kind: {name:?}"))
}

/// The failing checks of one file, reported together.
struct Report(Vec<String>);

impl Report {
    fn new() -> Report {
        Report(Vec::new())
    }

    fn check(&mut self, c: &Case, ok: bool, what: impl FnOnce() -> String) {
        if !ok {
            self.0.push(format!("{}: {}", c.at(), what()));
        }
    }

    fn finish(self) {
        assert!(
            self.0.is_empty(),
            "{} failing checks:\n{}",
            self.0.len(),
            self.0.join("\n")
        );
    }
}

/// The number of cases per function, sorted by function name.
fn tally<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<(&'a str, usize)> {
    let mut v: Vec<(&str, usize)> = Vec::new();
    for n in names {
        match v.iter_mut().find(|(m, _)| *m == n) {
            Some((_, k)) => *k += 1,
            None => v.push((n, 1)),
        }
    }
    v.sort_unstable();
    v
}

// --- fold.cases: fold_v1 and ceq ([F20 §3.1], §3.4) -----------------------------------------------------------

#[test]
fn fold_cases() {
    let cases = parse("fold.cases", FOLD);
    assert_eq!(
        tally(cases.iter().map(Case::function)),
        [("ceq", 5), ("fold_v1", 32)],
        "INDEX.md §1: 37 cases"
    );
    let mut r = Report::new();
    for c in &cases {
        let x = json(c.one("input-text"));
        match c.function() {
            "fold_v1" => {
                // The fixture's three spellings of the input and its two of the output agree.
                r.check(c, cps(c.one("input-cps")) == x, || {
                    "input-cps differs from input-text".into()
                });
                r.check(c, unhex(c.one("input-utf8")) == x.as_bytes(), || {
                    "input-utf8 differs from input-text".into()
                });
                let want = String::from_utf8(unhex(c.one("output-utf8"))).expect("UTF-8");
                r.check(c, cps(c.one("output-cps")) == want, || {
                    "output-cps differs from output-utf8".into()
                });
                let got = fold_v1(&x);
                r.check(c, got == want, || {
                    format!(
                        "fold_v1 gave {}, expected {}",
                        hex(got.as_bytes()),
                        hex(want.as_bytes())
                    )
                });
                r.check(c, fold_eq(&x, &want) && fold_matches(&got, &x), || {
                    "the fold predicates disagree with fold_v1".into()
                });
            }
            "ceq" => {
                let y = json(c.one("input2-text"));
                let want = match c.one("output") {
                    "true" => true,
                    "false" => false,
                    o => panic!("{}: output {o:?}", c.at()),
                };
                r.check(c, ceq(&x, &y) == want && ceq(&y, &x) == want, || {
                    format!("ceq is not {want}")
                });
            }
            f => panic!("{}: unknown function {f:?}", c.at()),
        }
    }
    r.finish();
}

// --- derivations.cases: uid_file, uid_root, captured, uid_anchor ([F08 §11]) ---------------------------------

/// The text argument `name`, absent (`-`) as empty.
fn text_arg(c: &Case, name: &str) -> Vec<u8> {
    c.opt_arg(name)
        .map(|v| json(v).into_bytes())
        .unwrap_or_default()
}

#[test]
fn derivation_cases() {
    let cases = parse("derivations.cases", DERIVATIONS);
    assert_eq!(
        tally(cases.iter().map(Case::function)),
        [
            ("captured", 8),
            ("uid_anchor", 3),
            ("uid_file", 7),
            ("uid_root", 3)
        ],
        "INDEX.md §1: 21 cases"
    );
    let mut r = Report::new();
    for c in &cases {
        let want = b16(c.one("output"));
        // The fixture's hashed bytes: their stated length and their digest.
        let input: Vec<u8> = c
            .block("input-hex")
            .unwrap_or_else(|| panic!("{}: no input-hex", c.at()))
            .iter()
            .flat_map(|l| unhex(l.trim()))
            .collect();
        let len: usize = c.one("input-length").parse().expect("a length");
        r.check(c, input.len() == len, || {
            format!(
                "input-hex has {} bytes, input-length says {len}",
                input.len()
            )
        });
        r.check(c, b3_128(&input) == want, || {
            "BLAKE3-128 of input-hex is not the output".into()
        });
        let got: Result<[u8; 16], UidError> = match c.function() {
            "uid_file" => uid_file(
                &json(c.arg("root")),
                &json(c.arg("path")),
                c.opt_arg("pred").map(uid).as_ref(),
            )
            .map(|u| u.0),
            "uid_root" => uid_root(&json(c.arg("root"))).map(|u| u.0),
            "captured" => {
                let file = uid(c.arg("file_uid"));
                let scope = c.opt_arg("scope").map(unhex).unwrap_or_default();
                let window = c.opt_arg("window").map(unhex).unwrap_or_default();
                let (quote, prefix, suffix, end) = (
                    text_arg(c, "quote"),
                    text_arg(c, "prefix"),
                    text_arg(c, "suffix"),
                    text_arg(c, "end"),
                );
                captured(&Capture {
                    file_uid: &file,
                    kind: kind(c.arg("kind")),
                    scope: &scope,
                    quote: &quote,
                    prefix: &prefix,
                    suffix: &suffix,
                    end: &end,
                    occurrence: c
                        .opt_arg("occurrence")
                        .map(|o| NonZeroU16::new(o.parse().expect("a u16")).expect("≥ 1")),
                    window: &window,
                })
            }
            "uid_anchor" => uid_anchor(
                &uid(c.arg("src")),
                &b16(c.arg("captured")),
                c.opt_arg("pred").map(uid).as_ref(),
            )
            .map(|u| u.0),
            f => panic!("{}: unknown function {f:?}", c.at()),
        };
        r.check(c, got == Ok(want), || {
            format!(
                "{} gave {:?}, expected {}",
                c.function(),
                got.map(|g| hex(&g)),
                hex(&want)
            )
        });
    }
    r.finish();
}

// --- predecessor.cases: registration and capture over a stated view ([F08 §11.2], §11.4) ---------------------

/// A node of a `register` view ([INDEX §2.4]).
struct ViewNode {
    uid: Uid,
    /// For a live artifact (`file`): root, path, status and aliases. Tombstones and other nodes only have a uid
    /// that the dead-uid loop can name.
    file: Option<(String, String, String, Vec<String>)>,
}

fn register_view(c: &Case) -> Vec<ViewNode> {
    c.block("view")
        .unwrap_or_else(|| panic!("{}: no view", c.at()))
        .iter()
        .map(|l| {
            let t = tokens(l);
            let a = attrs(&t[2..]);
            let file = match t[0] {
                "file" => Some((
                    attr(&a, "root").expect("root").to_owned(),
                    json(attr(&a, "path").expect("path")),
                    attr(&a, "status").expect("status").to_owned(),
                    attr(&a, "aliases").map(json_list).unwrap_or_default(),
                )),
                "tombstone" | "node" => None,
                k => panic!("{}: a view row {k:?}", c.at()),
            };
            ViewNode {
                uid: uid(t[1]),
                file,
            }
        })
        .collect()
}

/// A registration of (r, p) on view V ([F08 §11.2]): step 1 and step 2's candidate set read V as the section words
/// them; the product supplies the predecessor order, the derivation and the dead-uid loop (steps 2–4) and the
/// node's `origin_pred` (step 5).
fn register(view: &[ViewNode], r: &str, p: &str) -> Result<String, UidError> {
    let holder = view.iter().find(|n| {
        n.file.as_ref().is_some_and(|(root, path, status, _)| {
            root == r && path == p && (status == "present" || status == "planned")
        })
    });
    if let Some(n) = holder {
        return Ok(format!("existing {}", n.uid));
    }
    let candidates: Vec<Uid> = view
        .iter()
        .filter(|n| {
            n.file
                .as_ref()
                .is_some_and(|(root, path, status, aliases)| {
                    root == r
                        && ((status == "removed" && path == p) || aliases.iter().any(|a| a == p))
                })
        })
        .map(|n| n.uid)
        .collect();
    // Every node of V can be named by the loop, tombstones included (step 4's bound).
    let k = derive_file_uid(
        r,
        p,
        &candidates,
        |u| view.iter().any(|n| n.uid == *u),
        view.len() as u64,
    )?;
    Ok(format!(
        "new {} pred {}",
        k.uid,
        opt_uid(k.origin_pred.as_ref())
    ))
}

/// The current selectors of an anchor ([F08 §11.4] step 1): `kind`, `scope`, `quote`, `prefix`, `suffix`, `end`,
/// `occurrence` and, for `lines`, `window`.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Selectors {
    kind: AnchorKind,
    scope: Vec<u8>,
    quote: Option<String>,
    prefix: Option<String>,
    suffix: Option<String>,
    end: Option<String>,
    occurrence: Option<NonZeroU16>,
    window: Option<Vec<u8>>,
}

impl Selectors {
    fn from_attrs(a: &[(&str, &str)]) -> Selectors {
        let k = kind(attr(a, "kind").expect("kind"));
        let text = |key: &str| attr(a, key).map(json);
        Selectors {
            kind: k,
            scope: attr(a, "scope").map(unhex).unwrap_or_default(),
            quote: text("quote"),
            prefix: text("prefix"),
            suffix: text("suffix"),
            end: text("end"),
            occurrence: attr(a, "occurrence")
                .map(|o| NonZeroU16::new(o.parse().expect("a u16")).expect("≥ 1")),
            window: attr(a, "window")
                .filter(|_| k == AnchorKind::Lines)
                .map(unhex),
        }
    }

    /// Whether the record holds its texts (not `text_unavailable`): `captured` needs them.
    fn has_texts(&self) -> bool {
        match self.kind {
            AnchorKind::File | AnchorKind::Lines => true,
            _ => self.quote.is_some(),
        }
    }

    /// `captured` of these selectors on file node `file` ([F08 §11.4]).
    fn captured(&self, file: &Uid) -> Result<[u8; 16], UidError> {
        fn b(t: &Option<String>) -> &[u8] {
            t.as_deref().unwrap_or("").as_bytes()
        }
        captured(&Capture {
            file_uid: file,
            kind: self.kind,
            scope: &self.scope,
            quote: b(&self.quote),
            prefix: b(&self.prefix),
            suffix: b(&self.suffix),
            end: b(&self.end),
            occurrence: self.occurrence,
            window: self.window.as_deref().unwrap_or(&[]),
        })
    }
}

/// An anchor of a `capture` view.
struct ViewAnchor {
    uid: Uid,
    src: Uid,
    dst: Uid,
    captured: [u8; 16],
    selectors: Selectors,
}

/// The selectors as the product's anchor record, with a stated `captured`; the fields capture de-duplication does not
/// compare take placeholder values.
fn anchor_of(sel: &Selectors, captured: [u8; 16]) -> Anchor {
    let t = |x: &Option<String>| x.as_deref().unwrap_or("").as_bytes().to_vec();
    Anchor {
        kind: sel.kind,
        mode: Mode::Live,
        watch: Watch::default_for(sel.kind),
        resolver: 1,
        captured,
        pred: None,
        hint: None,
        scope: (!sel.scope.is_empty()).then(|| sel.scope.clone()),
        texts: sel.quote.as_ref().map(|_| Texts::Held {
            quote: t(&sel.quote),
            prefix: t(&sel.prefix),
            suffix: t(&sel.suffix),
            end: sel.end.as_ref().map(|_| t(&sel.end)),
        }),
        occurrence: sel.occurrence,
        window: sel
            .window
            .as_deref()
            .map(|w| Window::from_bytes(w).expect("a window value")),
        span_hash: None,
        blob: Oid::NONE,
        git: None,
        marker: None,
    }
}

/// A capture of an anchor with selectors `sel` on the edge (s, `at`, f) of view V ([F08 §11.4]): the product's
/// [`identify`] runs steps 1–4 over the anchors on (s, f).
fn capture(view: &[ViewAnchor], s: Uid, f: Uid, sel: &Selectors) -> Result<String, UidError> {
    let on_edge: Vec<(Uid, Anchor)> = view
        .iter()
        .filter(|a| a.src == s && a.dst == f)
        .map(|a| (a.uid, anchor_of(&a.selectors, a.captured)))
        .collect();
    let cap = anchor_of(sel, sel.captured(&f)?);
    Ok(
        match identify(&s, &cap, on_edge.iter().map(|(u, a)| (u, a)))? {
            Identity::Reuse(u) => format!("reuse {u}"),
            Identity::New { uid, pred } => format!(
                "new {} captured {} pred {}",
                uid,
                hex(&cap.captured),
                opt_uid(pred.as_ref())
            ),
        },
    )
}

#[test]
fn predecessor_cases() {
    let cases = parse("predecessor.cases", PREDECESSOR);
    assert_eq!(
        tally(cases.iter().map(|c| c.one("operation"))),
        [("capture", 5), ("register", 10)],
        "INDEX.md §1: 15 cases"
    );
    let mut r = Report::new();
    for c in &cases {
        let got = match c.one("operation") {
            "register" => register(
                &register_view(c),
                &json(c.arg("root")),
                &json(c.arg("path")),
            ),
            "capture" => {
                let view: Vec<ViewAnchor> = c
                    .block("view")
                    .unwrap_or(&[])
                    .iter()
                    .map(|l| {
                        let t = tokens(l);
                        assert_eq!(t[0], "anchor", "{}: a view row {l:?}", c.at());
                        let a = attrs(&t[2..]);
                        let captured = b16(attr(&a, "captured").expect("captured"));
                        let pred = attr(&a, "pred").filter(|p| *p != "-").map(uid);
                        let u = uid(t[1]);
                        let src = uid(attr(&a, "src").expect("src"));
                        // The view's own anchors follow [F08 §11.4]: uid = uid_anchor(src, captured, pred).
                        assert_eq!(
                            uid_anchor(&src, &captured, pred.as_ref()),
                            Ok(u),
                            "{}: the view's anchor {u}",
                            c.at()
                        );
                        ViewAnchor {
                            uid: u,
                            src,
                            dst: uid(attr(&a, "dst").expect("dst")),
                            captured,
                            selectors: Selectors::from_attrs(&a),
                        }
                    })
                    .collect();
                let sel = Selectors::from_attrs(&attrs(&tokens(c.arg("selectors"))));
                capture(&view, uid(c.arg("src")), uid(c.arg("dst")), &sel)
            }
            o => panic!("{}: operation {o:?}", c.at()),
        };
        let want = c
            .one("result")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        r.check(c, got.as_deref() == Ok(want.as_str()), || {
            format!("gave {got:?}, expected {want:?}")
        });
    }
    r.finish();
}

// --- paths.cases --------------------------------------------------------------------------------------------

/// The `paths.cases` functions this file runs, with their case counts.
const RUN_HERE: [(&str, usize); 4] = [
    ("portable_issues", 22),
    ("ref_name_check", 27),
    ("representable", 3),
    ("symlink_oid", 3),
];

/// The `paths.cases` functions whose home is not this crate ([OS/path §1], §3), with their case counts and homes.
const ELSEWHERE: [(&str, usize, &str); 9] = [
    ("abspath", 19, "moirai-vfs `AbsPath` ([OS/path §2.2], P12)"),
    (
        "canonical_abs_lexical",
        7,
        "moirai-os `path::canonical_abs` ([OS/path §5])",
    ),
    (
        "cli_path",
        17,
        "moirai-os `path`, the CLI boundary ([OS/path §7])",
    ),
    (
        "lookup_tree",
        5,
        "moirai-os `path::canonical_root` lookups ([OS/path §4.4], P9)",
    ),
    ("origin_path", 3, "the link layer, M6 ([OS/path §3] P7)"),
    (
        "query_file_name",
        3,
        "the image layer ([F14 §7.2], P11 (a))",
    ),
    (
        "relpath",
        19,
        "moirai-vfs `RelPath` ([OS/path §2.1], P1, P4)",
    ),
    (
        "stored_untracked_name",
        6,
        "moirai-files in the port phase ([OS/path §3] P3: macOS; needs NFC, which no M0 table holds)",
    ),
    ("trees_key", 3, "moirai-os `path` keys ([OS/path §4.5], P9)"),
];

#[test]
fn every_paths_case_is_run_or_placed() {
    let cases = parse("paths.cases", PATHS);
    assert_eq!(cases.len(), 137, "INDEX.md §1: 137 cases");
    let mut want: Vec<(&str, usize)> = RUN_HERE.to_vec();
    want.extend(ELSEWHERE.iter().map(|e| (e.0, e.1)));
    want.sort_unstable();
    for (f, _, home) in ELSEWHERE {
        assert!(!home.is_empty(), "{f}: no home");
    }
    assert_eq!(tally(cases.iter().map(Case::function)), want);
    for c in &cases {
        assert!(
            c.one("rule").starts_with('P') || c.one("rule") == "CLI",
            "{}: rule {:?}",
            c.at(),
            c.one("rule")
        );
    }
}

/// `portable_issues`' result in the fixture's spelling ([INDEX §2.5]): the issues in [OS/path §8.2]'s order, each
/// with its detail (`reserved-char` its first such character, `fold-sibling` the smallest such sibling).
fn issues_of(segment: &str, siblings: &[String]) -> Vec<(String, Option<String>)> {
    let i = portable_issues(segment, siblings.iter().map(String::as_str));
    i.iter()
        .map(|issue| {
            let detail = match issue.name() {
                "reserved-char" => i.reserved_char.map(String::from),
                "fold-sibling" => i.fold_sibling.map(str::to_owned),
                _ => None,
            };
            (issue.name().to_owned(), detail)
        })
        .collect()
}

/// The `expect` of a `portable_issues` case: `none`, or `issue [<json>] , issue [<json>] …`.
fn expected_issues(c: &Case) -> Vec<(String, Option<String>)> {
    let e = c.one("expect");
    if e == "none" {
        return Vec::new();
    }
    let mut out = Vec::new();
    let t = tokens(e);
    let mut k = 0;
    while k < t.len() {
        let name = t[k].to_owned();
        k += 1;
        let detail = t.get(k).filter(|d| d.starts_with('"')).map(|d| json(d));
        k += usize::from(detail.is_some());
        out.push((name, detail));
        if k < t.len() {
            assert_eq!(t[k], ",", "{}: expect {e:?}", c.at());
            k += 1;
        }
    }
    out
}

#[test]
fn paths_p5_portable_issues() {
    let cases = parse("paths.cases", PATHS);
    let mut r = Report::new();
    let mut n = 0;
    for c in cases.iter().filter(|c| c.function() == "portable_issues") {
        n += 1;
        let segment = json(c.arg("segment"));
        let siblings: Vec<String> = c.args("sibling").into_iter().map(json).collect();
        let got = issues_of(&segment, &siblings);
        let want = expected_issues(c);
        r.check(c, got == want, || {
            format!("gave {got:?}, expected {want:?}")
        });
    }
    assert_eq!(n, 22);
    r.finish();
}

#[test]
fn paths_p5_representable() {
    let cases = parse("paths.cases", PATHS);
    let mut r = Report::new();
    let mut rows = [0usize; 3];
    for c in cases.iter().filter(|c| c.function() == "representable") {
        let os = match c.arg("os") {
            "windows" => Os::Windows,
            "linux" => Os::Linux,
            "macos" => Os::MacOs,
            o => panic!("{}: os {o:?}", c.at()),
        };
        for row in c.block("rows").unwrap_or(&[]) {
            let (segment, rest) = json_prefix(row);
            let want = match rest.trim() {
                "true" => true,
                "false" => false,
                w => panic!("{}: row {row:?} expects {w:?}", c.at()),
            };
            rows[usize::from(os.tag() - 1)] += 1;
            let got = representable(os, &segment);
            r.check(c, got == want, || {
                format!(
                    "representable({os:?}, {:?}…, {} bytes) is {got}",
                    segment.chars().take(12).collect::<String>(),
                    segment.len()
                )
            });
        }
    }
    // Windows: 32 device names × 6 spellings, 2 trailing, 7 reserved, 4 lengths, 2 ordinary names.
    assert_eq!(rows, [32 * 6 + 2 + 7 + 4 + 2, 7, 5]);
    r.finish();
}

#[test]
fn paths_p8_symlink_oid() {
    let cases = parse("paths.cases", PATHS);
    let mut r = Report::new();
    let mut n = 0;
    for c in cases.iter().filter(|c| c.function() == "symlink_oid") {
        n += 1;
        let format = match c.arg("algo") {
            "sha1" => ObjectFormat::Sha1,
            "sha256" => ObjectFormat::Sha256,
            a => panic!("{}: algo {a:?}", c.at()),
        };
        let target = json(c.arg("target"));
        let got = blob_oid(format, target.as_bytes());
        let want = c.one("expect");
        r.check(
            c,
            got.algo() == format.algo() && got.to_string() == want,
            || format!("gave {got:?}, expected {want}"),
        );
    }
    assert_eq!(n, 3);
    r.finish();
}

/// P11 (b)'s device list ([OS/path §3]; [F12 §2.4] RN-4) is [`is_device_name`]. RN-1 to RN-8 are checked in order
/// and the first failing rule is refused, so every case refused by RN-4 has a segment that is a device name, and
/// every case accepted or refused by RN-5 to RN-8 has none; a case refused by RN-1 to RN-3 never reaches RN-4. The
/// other rules are [F12]'s, built with the ref store. RN-4 applies to the user part; the fixed words of [F12 §2.3]
/// are no device names, so every segment is tested.
#[test]
fn paths_p11b_device_names() {
    let cases = parse("paths.cases", PATHS);
    let mut r = Report::new();
    let mut decided = 0;
    for c in cases.iter().filter(|c| c.function() == "ref_name_check") {
        let name = json(c.arg("name"));
        let device = name.split('/').any(is_device_name);
        let want = match c.one("expect") {
            "ok" | "refused RN-5" | "refused RN-6" | "refused RN-7" | "refused RN-8" => false,
            "refused RN-4" => true,
            "refused RN-1" | "refused RN-2" | "refused RN-3" => continue,
            e => panic!("{}: expect {e:?}", c.at()),
        };
        decided += 1;
        r.check(c, device == want, || {
            format!("a device-name segment in {name:?}: {device}, expected {want}")
        });
    }
    // 27 cases, of which 10 are refused by RN-1 to RN-3.
    assert_eq!(decided, 17);
    r.finish();
}

// --- fixtures/canonical: the derived uids in use ([F08 §11.2]–§11.5) -----------------------------------------

/// The derivations checked across the canonical files, each once: `(what, uid)`.
type Seen = BTreeSet<(&'static str, String)>;

/// One node of a canonical state block, as far as the derivations need it.
#[derive(Default)]
struct StateNode {
    uid: Option<Uid>,
    kind: String,
    tombstone: bool,
    root: Option<String>,
    origin: Option<(String, String)>,
    origin_pred: Option<Uid>,
}

/// Checks a finished node: an artifact's uid is `uid_file(root, origin_path, origin_pred)`, a root node's (an `area`
/// with a `root` field) is `uid_root(root)` ([F08 §11.5]).
fn check_node(c: &Case, n: &StateNode, r: &mut Report, seen: &mut Seen) {
    let Some(u) = n.uid else { return };
    if n.tombstone {
        return;
    }
    match (n.kind.as_str(), &n.root, &n.origin) {
        ("artifact", Some(root), Some((origin_root, path))) => {
            r.check(c, origin_root == root, || {
                format!("{u}: origin_path's root {origin_root:?} is not root {root:?}")
            });
            let got = uid_file(root, path, n.origin_pred.as_ref());
            r.check(c, got == Ok(u), || {
                format!(
                    "file node {u}: uid_file({root:?}, {path:?}, {:?}) gave {got:?}",
                    n.origin_pred
                )
            });
            seen.insert(("uid_file", u.to_string()));
        }
        ("area", Some(root), _) => {
            let got = uid_root(root);
            r.check(c, got == Ok(u), || {
                format!("root node {u}: uid_root({root:?}) gave {got:?}")
            });
            seen.insert(("uid_root", u.to_string()));
        }
        _ => {}
    }
}

/// An `at` line of node `src`: the anchor uid is `uid_anchor(src, captured, pred)` ([F08 §11.5]). With `derived` (the
/// case's `captured` follows [F08 §11.4] from the stated texts, `anchors.cases`), an anchor without a predecessor term
/// whose texts are held is also checked as `captured` of those selectors on its target. Otherwise `captured` is
/// stated and trusted as stored ([F08 §11.5]): a repin keeps it while the selectors change ([F08 §11.4]), and an
/// imported anchor keeps it as written, so it is not recomputed from the current selectors. The selectors themselves
/// are stated values, not the output of a [F20 §6.1] capture over any content (`fixtures/canonical/INDEX.md` §3.4), so
/// no capture or resolve check applies to them.
fn check_anchor(c: &Case, src: Uid, toks: &[&str], derived: bool, r: &mut Report, seen: &mut Seen) {
    let dst = uid(toks[1]);
    let u = uid(toks[2]);
    let a = attrs(&toks[3..]);
    let cap = b16(attr(&a, "captured").expect("captured"));
    let pred = attr(&a, "pred").map(uid);
    let got = uid_anchor(&src, &cap, pred.as_ref());
    r.check(c, got == Ok(u), || {
        format!(
            "anchor {u}: uid_anchor({src}, {}, {pred:?}) gave {got:?}",
            hex(&cap)
        )
    });
    seen.insert(("uid_anchor", u.to_string()));
    let sel = Selectors::from_attrs(&a);
    if derived && pred.is_none() && sel.has_texts() {
        let got = sel.captured(&dst);
        r.check(c, got == Ok(cap), || {
            format!(
                "anchor {u}: captured of its selectors on {dst} gave {:?}, the record says {}",
                got.map(|g| hex(&g)),
                hex(&cap)
            )
        });
        seen.insert(("captured", u.to_string()));
    }
}

fn canonical_derivations(
    file: &'static str,
    text: &'static str,
    derived: bool,
    r: &mut Report,
    seen: &mut Seen,
) {
    for c in &parse(file, text) {
        for (name, lines) in &c.blocks {
            if !name.ends_with("-state") {
                continue;
            }
            let mut node = StateNode::default();
            for l in lines {
                let t = tokens(l);
                if !l.starts_with(' ') {
                    check_node(c, &node, r, seen);
                    node = StateNode::default();
                    if t[0] == "node" {
                        node.uid = Some(uid(t[1]));
                        node.kind = t[2].to_owned();
                        node.tombstone = t.get(3) == Some(&"deleted");
                    }
                    continue;
                }
                if l.starts_with("    ") {
                    // A conflict side's lines.
                    continue;
                }
                match t.as_slice() {
                    ["field", "root", "text", v] => node.root = Some(json(v)),
                    ["field", "origin_path", "path", root, p] => {
                        node.origin = Some(((*root).to_owned(), json(p)));
                    }
                    ["field", "origin_pred", "ref", u] => node.origin_pred = Some(uid(u)),
                    ["at", ..] => {
                        let src = node.uid.expect("an at line belongs to a node");
                        check_anchor(c, src, &t, derived, r, seen);
                    }
                    _ => {}
                }
            }
            check_node(c, &node, r, seen);
        }
    }
}

#[test]
fn canonical_derived_uids() {
    let mut r = Report::new();
    let mut seen = Seen::new();
    // `anchors.cases` adds two anchor records with stated selectors ("captured and the anchor uids follow
    // [F08 §11.4]" from the stated texts, `fixtures/canonical/INDEX.md` §3.4). `checkpoint.cases` imports its anchors
    // with a stated `captured`: the first one's selectors differ from the inputs of its `captured` (a repin), which is
    // the digest of the quote "## 3. Storage" with the second anchor's prefix and suffix and no occurrence; the second
    // anchor, whose predecessor term is the first, adds `occurrence`.
    canonical_derivations(
        "canonical/anchors.cases",
        CANONICAL_ANCHORS,
        true,
        &mut r,
        &mut seen,
    );
    canonical_derivations(
        "canonical/checkpoint.cases",
        CANONICAL_CHECKPOINT,
        false,
        &mut r,
        &mut seen,
    );
    let count = |what: &str| seen.iter().filter(|(w, _)| *w == what).count();
    // Two file nodes (docs/storage/lock.md, docs/plans/storage.md), one root node (project), four anchors, and the
    // derived `captured` of the two anchors of `anchors.cases`.
    assert_eq!(
        [
            count("uid_file"),
            count("uid_root"),
            count("uid_anchor"),
            count("captured")
        ],
        [2, 1, 4, 2],
        "{seen:?}"
    );
    r.finish();
}

mod ordinary_capture {
    use std::fmt::{Debug, Write};

    use moirai_files::anchor::{
        Anchors, CaptureError, CaptureInput, Form, LineSpan, ReadParams, Refusal, ScannerRule,
        SliceSource, Unlimited,
    };
    use moirai_files::oid::Algo;
    use moirai_files::scan::Scope;

    use super::{Anchor, AnchorKind, Case, Mode, ObjectFormat, Oid, Report, Texts, Uid, Window};
    use super::{b3_128, b16, json, kind, parse};

    const INDEX_PATH: &str = "fixtures/r4/INDEX.md";
    const CASE_BODY_LOCATION: &str =
        "fixtures/r4/INDEX.md (R4C-24 fenced payload after the two header lines)";
    const INDEX: &str = include_str!("../../../fixtures/r4/INDEX.md");
    const BEGIN: &str = "<!-- r4c24-ordinary-anchor-capture-v1:begin -->";
    const END: &str = "<!-- r4c24-ordinary-anchor-capture-v1:end -->";
    const HEADER: &str = "r4c24-ordinary-anchor-capture-v1\n%% capture-profile lifted\n";
    const SUFFIXES: [&str; 8] = [
        "quote",
        "range",
        "symbol",
        "heading",
        "lines",
        "lines-before-only",
        "lines-after-only",
        "no-window",
    ];

    fn corpus() -> &'static str {
        match (INDEX.matches(BEGIN).count(), INDEX.matches(END).count()) {
            (0, 0) => panic!("{INDEX_PATH}: missing R4C-24 ordinary anchor capture corpus"),
            (1, 1) => {}
            _ => panic!("{INDEX_PATH}: malformed R4C-24 corpus sentinel count"),
        }
        let (before, tail) = INDEX.split_once(BEGIN).unwrap();
        let (enclosed, after) = tail
            .split_once(END)
            .unwrap_or_else(|| panic!("{INDEX_PATH}: malformed R4C-24 corpus sentinel order"));
        assert!(
            (before.is_empty() || before.ends_with('\n')) && after.starts_with('\n'),
            "{INDEX_PATH}: malformed R4C-24 corpus sentinel line boundary"
        );
        let payload = enclosed
            .strip_prefix("\n\n```text\n")
            .unwrap_or_else(|| panic!("{INDEX_PATH}: malformed R4C-24 corpus opening fence"));
        let payload = payload
            .strip_suffix("```\n\n")
            .unwrap_or_else(|| panic!("{INDEX_PATH}: malformed R4C-24 corpus closing fence"));
        assert!(
            payload.ends_with('\n')
                && !payload.lines().any(|line| line.starts_with("```"))
                && payload.bytes().all(|b| matches!(b, b'\n' | b' '..=b'~')),
            "{INDEX_PATH}: malformed R4C-24 corpus payload framing"
        );
        payload
    }

    fn load_cases() -> Vec<CaptureCase> {
        let body = corpus()
            .strip_prefix(HEADER)
            .unwrap_or_else(|| panic!("{INDEX_PATH}: malformed R4C-24 corpus version or profile"));
        let cases = parse(CASE_BODY_LOCATION, body);
        let roster = ["live", "pinned"]
            .into_iter()
            .flat_map(|mode| SUFFIXES.map(|suffix| format!("{mode}-{suffix}")))
            .collect::<Vec<_>>();
        let ids = cases.iter().map(|case| case.id).collect::<Vec<_>>();
        assert_eq!(
            ids, roster,
            "{INDEX_PATH}: R4C-24 ordinary anchor capture case roster"
        );

        // The general R4 parser permits comments, blocks and extra blank lines.
        let mut reconstructed = String::new();
        for case in &cases {
            assert!(
                case.blocks.is_empty(),
                "{}: unexpected directive block",
                case.at()
            );
            writeln!(reconstructed, "\n%% case {}", case.id).unwrap();
            for (name, value) in &case.lines {
                assert!(
                    !value.is_empty() && *value == value.trim(),
                    "{}: malformed {name} spacing",
                    case.at()
                );
                writeln!(reconstructed, "%% {name} {value}").unwrap();
            }
            writeln!(reconstructed, "%% end").unwrap();
        }
        assert_eq!(
            reconstructed, body,
            "{INDEX_PATH}: malformed R4C-24 corpus case framing"
        );

        cases.into_iter().map(CaptureCase::parse).collect()
    }

    fn mode(case: &Case, field: &str, value: &str) -> Mode {
        match value {
            "live" => Mode::Live,
            "pinned" => Mode::Pinned,
            _ => panic!("{}: invalid {field} mode {value:?}", case.at()),
        }
    }

    fn decimal(case: &Case, field: &str, value: &str) -> u32 {
        assert!(
            !value.is_empty()
                && value.bytes().all(|byte| byte.is_ascii_digit())
                && (value.len() == 1 || !value.starts_with('0')),
            "{}: invalid {field} decimal {value:?}",
            case.at()
        );
        value
            .parse()
            .unwrap_or_else(|_| panic!("{}: out-of-range {field} decimal {value:?}", case.at()))
    }

    fn span(case: &Case, field: &str, first: &str, last: &str) -> LineSpan {
        let span = LineSpan {
            first: decimal(case, field, first),
            last: decimal(case, field, last),
        };
        assert!(
            span.is_valid(),
            "{}: invalid {field} span {span:?}",
            case.at()
        );
        span
    }

    fn ascii_json(case: &Case, field: &str, value: &str) -> Vec<u8> {
        let mut bytes = value
            .strip_prefix('"')
            .and_then(|inner| inner.strip_suffix('"'))
            .unwrap_or_else(|| panic!("{}: {field} must be a JSON string", case.at()))
            .bytes();
        while let Some(byte) = bytes.next() {
            let valid = match byte {
                b'\\' => matches!(bytes.next(), Some(b'\\' | b'"' | b't' | b'r' | b'n')),
                b'"' => false,
                b' '..=b'~' => true,
                _ => false,
            };
            assert!(valid, "{}: invalid {field} JSON byte or escape", case.at());
        }
        json(value).into_bytes()
    }

    fn digest(case: &Case, field: &str) -> Option<[u8; 16]> {
        let value = case.one(field);
        if value == "-" {
            return None;
        }
        assert!(
            value.len() == 32
                && value
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
            "{}: invalid {field} digest {value:?}",
            case.at()
        );
        Some(b16(value))
    }

    struct HeldFields {
        quote: Option<Vec<u8>>,
        end: Option<Vec<u8>>,
        quote_h: Option<[u8; 16]>,
        end_h: Option<[u8; 16]>,
    }

    enum TextExpectation {
        Literal(HeldFields),
        Range,
    }

    struct Success {
        mode: Mode,
        kind: AnchorKind,
        hint: LineSpan,
        before: usize,
        after: usize,
        scope: Option<&'static str>,
        texts: TextExpectation,
    }

    enum Expected {
        Success(Success),
        Refused(&'static str),
    }

    struct CaptureCase {
        case: Case,
        path: &'static str,
        bytes: Vec<u8>,
        request_mode: Mode,
        form: Form<'static>,
        expected: Expected,
    }

    impl CaptureCase {
        fn parse(case: Case) -> Self {
            let at = case.at();
            let directives = case.lines.iter().map(|(name, _)| *name).collect::<Vec<_>>();
            let expected = match directives.as_slice() {
                ["path", "bytes", "request", "refused"] => {
                    let refused = case.one("refused").strip_prefix("anchor_spec 2 ");
                    assert_eq!(refused, Some("no-window"), "{at}: invalid refusal row");
                    Expected::Refused(refused.unwrap())
                }
                ["path", "bytes", "request", "success", rest @ ..] => {
                    let success = case.one("success").split(' ').collect::<Vec<_>>();
                    let [output_mode, kind_name, first, last, before, after] = success.as_slice()
                    else {
                        panic!("{at}: malformed success row");
                    };
                    let texts = match (*kind_name, rest) {
                        ("range", ["endpoints", "digests", "scope"]) => {
                            assert_eq!(
                                case.one("endpoints"),
                                "ordered-disjoint-ascii-prefix-suffix",
                                "{at}: invalid endpoints relation"
                            );
                            assert_eq!(
                                case.one("digests"),
                                "blake3-128-of-held-endpoints",
                                "{at}: invalid digests relation"
                            );
                            TextExpectation::Range
                        }
                        (
                            "quote" | "symbol" | "heading" | "lines",
                            ["quote", "quote_h", "end_quote", "end_h", "scope"],
                        ) => {
                            let text = |field| {
                                let value = case.one(field);
                                (value != "-").then(|| ascii_json(&case, field, value))
                            };
                            TextExpectation::Literal(HeldFields {
                                quote: text("quote"),
                                end: text("end_quote"),
                                quote_h: digest(&case, "quote_h"),
                                end_h: digest(&case, "end_h"),
                            })
                        }
                        _ => panic!("{at}: unexpected directives for {kind_name}: {rest:?}"),
                    };
                    Expected::Success(Success {
                        mode: mode(&case, "success", output_mode),
                        kind: kind(kind_name),
                        hint: span(&case, "hint", first, last),
                        before: decimal(&case, "n-before", before) as usize,
                        after: decimal(&case, "n-after", after) as usize,
                        scope: case.opt("scope").filter(|value| *value != "-"),
                        texts,
                    })
                }
                _ => panic!("{at}: unexpected directives: {directives:?}"),
            };

            let path = case.one("path");
            assert!(
                path.rsplit_once('.')
                    .is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
                    && path
                        .bytes()
                        .all(|b| b.is_ascii_graphic() && !matches!(b, b'/' | b'\\' | b':')),
                "{at}: expected one ASCII filename with an extension"
            );
            let bytes = ascii_json(&case, "bytes", case.one("bytes"));
            let request = case.one("request").split(' ').collect::<Vec<_>>();
            let (request_mode, form) = match request.as_slice() {
                [request_mode, "span", first, last] => (
                    *request_mode,
                    Form::Lines(span(&case, "request", first, last)),
                ),
                [request_mode, "symbol", name] if !name.is_empty() => {
                    (*request_mode, Form::Symbol(name))
                }
                [request_mode, "heading", name] if !name.is_empty() => {
                    (*request_mode, Form::Heading(name))
                }
                _ => panic!("{at}: malformed request row"),
            };
            let request_mode = mode(&case, "request", request_mode);
            assert_eq!(
                request_mode,
                mode(&case, "case group", case.id.split_once('-').unwrap().0),
                "{at}: request mode differs from case group"
            );
            Self {
                case,
                path,
                bytes,
                request_mode,
                form,
                expected,
            }
        }

        fn capture(&self) -> Result<Anchor, CaptureError> {
            let input = CaptureInput {
                path: self.path.as_bytes(),
                form: self.form,
                mode: self.request_mode,
                watch: None,
                file_uid: &Uid([7; 16]),
                git: (self.request_mode == Mode::Pinned)
                    .then(|| Oid::new(Algo::Sha1, &[1; 20]).expect("synthetic commit oid")),
                read: ReadParams {
                    format: ObjectFormat::Sha1,
                    max_read_bytes: 1 << 24,
                    max_line_hashes: 1 << 16,
                },
                scanners: ScannerRule::Lifted,
            };
            Anchors::new()
                .capture(&mut SliceSource::new(&self.bytes), &input, &mut Unlimited)
                .map(|captured| captured.anchor)
        }

        fn compare<T: Debug + PartialEq>(
            &self,
            report: &mut Report,
            field: &str,
            actual: T,
            expected: T,
        ) {
            report.check(&self.case, actual == expected, || {
                format!("{field} mismatch: got {actual:?}, expected {expected:?}")
            });
        }

        fn validate(&self, report: &mut Report) -> Option<RangeObservation> {
            match (&self.expected, self.capture()) {
                (Expected::Success(expected), Ok(anchor)) => {
                    self.validate_success(report, expected, anchor)
                }
                (
                    Expected::Refused(expected),
                    Err(CaptureError::Refused(refusal @ Refusal::NoWindow)),
                ) => {
                    self.compare(report, "refusal case", refusal.case(), *expected);
                    None
                }
                (Expected::Success(_), Err(error)) => {
                    report.check(&self.case, false, || {
                        format!("expected capture success, got {error:?}")
                    });
                    None
                }
                (Expected::Refused(expected), Err(error)) => {
                    report.check(&self.case, false, || {
                        format!("expected {expected} refusal, got {error:?}")
                    });
                    None
                }
                (Expected::Refused(expected), Ok(anchor)) => {
                    report.check(&self.case, false, || {
                        let counts = anchor.window.as_ref().map(|w| (w.before().len(), w.after().len()));
                        format!("expected {expected} refusal, got unexpected {:?} success with window {counts:?}", anchor.kind)
                    });
                    None
                }
            }
        }

        fn validate_success(
            &self,
            report: &mut Report,
            expected: &Success,
            anchor: Anchor,
        ) -> Option<RangeObservation> {
            self.compare(report, "mode", anchor.mode, expected.mode);
            self.compare(report, "kind", anchor.kind, expected.kind);
            self.compare(report, "hint", anchor.hint, Some(expected.hint));

            let scope = anchor.scope.as_deref().map(|bytes| {
                Scope::from_bytes(bytes)
                    .unwrap_or_else(|error| {
                        panic!("{}: invalid captured scope: {error:?}", self.case.at())
                    })
                    .to_string()
            });
            self.compare(report, "scope", scope.as_deref(), expected.scope);

            let window = anchor.window.as_ref().map(|window| {
                Window::from_bytes(&window.to_bytes()).unwrap_or_else(|error| {
                    panic!("{}: invalid captured window: {error:?}", self.case.at())
                })
            });
            report.check(&self.case, window.is_some(), || {
                "expected a window".to_owned()
            });
            if let Some(window) = &window {
                self.compare(
                    report,
                    "window before count",
                    window.before().len(),
                    expected.before,
                );
                self.compare(
                    report,
                    "window after count",
                    window.after().len(),
                    expected.after,
                );
                if expected.kind == AnchorKind::Lines {
                    report.check(&self.case, !window.is_empty(), || {
                        "expected a positive Lines window".to_owned()
                    });
                }
            }

            // Read the digest fields from this capture's held texts (F08 §10.3, F07 §8.2).
            let actual = match anchor.texts {
                None if expected.kind == AnchorKind::Lines => HeldFields {
                    quote: None,
                    end: None,
                    quote_h: None,
                    end_h: None,
                },
                Some(texts @ Texts::Held { .. }) if expected.kind != AnchorKind::Lines => {
                    let (quote_h, _, _, end_h) = texts.digests();
                    let Texts::Held { quote, end, .. } = texts else {
                        unreachable!()
                    };
                    report.check(&self.case, !quote.is_empty(), || {
                        "expected a nonempty held quote".to_owned()
                    });
                    HeldFields {
                        quote: Some(quote),
                        end,
                        quote_h: Some(quote_h),
                        end_h,
                    }
                }
                texts => {
                    let wanted = if expected.kind == AnchorKind::Lines {
                        "absent texts"
                    } else {
                        "held texts"
                    };
                    report.check(&self.case, false, || {
                        format!("expected {wanted}, got {texts:?}")
                    });
                    return None;
                }
            };

            match &expected.texts {
                TextExpectation::Literal(fields) => {
                    self.compare(
                        report,
                        "quote",
                        actual.quote.as_deref(),
                        fields.quote.as_deref(),
                    );
                    self.compare(
                        report,
                        "end quote",
                        actual.end.as_deref(),
                        fields.end.as_deref(),
                    );
                    self.compare(report, "quote digest", actual.quote_h, fields.quote_h);
                    self.compare(report, "end digest", actual.end_h, fields.end_h);
                    None
                }
                TextExpectation::Range => self.validate_range(report, actual),
            }
        }

        fn validate_range(
            &self,
            report: &mut Report,
            fields: HeldFields,
        ) -> Option<RangeObservation> {
            let (Some(start), Some(end)) = (fields.quote, fields.end) else {
                report.check(&self.case, false, || {
                    "expected two held range endpoints".to_owned()
                });
                return None;
            };
            let Form::Lines(request) = self.form else {
                panic!("{}: range case must request a span", self.case.at());
            };
            assert_eq!(
                request.first,
                request.last,
                "{}: range case must request one line",
                self.case.at()
            );
            let source = str::from_utf8(&self.bytes).expect("decoded ASCII range source");
            assert!(
                source.is_ascii() && !source.contains('\r'),
                "{}: expected ASCII/LF range source",
                self.case.at()
            );
            let lines = source
                .strip_suffix('\n')
                .unwrap_or_else(|| panic!("{}: range source must end in LF", self.case.at()))
                .split('\n')
                .map(|line| line.trim_matches([' ', '\t']))
                .collect::<Vec<_>>();
            let selected = lines
                .get((request.first - 1) as usize)
                .unwrap_or_else(|| {
                    panic!("{}: requested range line outside source", self.case.at())
                })
                .as_bytes();
            let normalized = lines.join("\n");

            report.check(&self.case, !start.is_empty() && !end.is_empty(), || {
                "expected nonempty range endpoints".to_owned()
            });
            self.compare(report, "range endpoint width", start.len(), end.len());
            report.check(&self.case, start != end, || {
                "expected distinct range endpoints".to_owned()
            });
            report.check(
                &self.case,
                start.len() + end.len() <= selected.len(),
                || "range endpoints overlap in the selected span".to_owned(),
            );
            report.check(&self.case, selected.starts_with(&start), || {
                "range start does not match the selected span prefix".to_owned()
            });
            report.check(&self.case, selected.ends_with(&end), || {
                "range end does not match the selected span suffix".to_owned()
            });

            for (field, endpoint) in [("range start count", &start), ("range end count", &end)] {
                if !endpoint.is_empty() {
                    let occurrences = normalized
                        .as_bytes()
                        .windows(endpoint.len())
                        .filter(|window| *window == endpoint)
                        .count();
                    self.compare(report, field, occurrences, 1);
                }
            }
            self.compare(
                report,
                "range start digest",
                fields.quote_h,
                Some(b3_128(&start)),
            );
            self.compare(report, "range end digest", fields.end_h, Some(b3_128(&end)));

            Some(RangeObservation {
                start,
                end,
                start_h: fields.quote_h,
                end_h: fields.end_h,
            })
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    struct RangeObservation {
        start: Vec<u8>,
        end: Vec<u8>,
        start_h: Option<[u8; 16]>,
        end_h: Option<[u8; 16]>,
    }

    fn check_mode(mode: Mode) {
        let cases = load_cases();
        let mut report = Report::new();
        for case in cases.iter().filter(|case| case.request_mode == mode) {
            case.validate(&mut report);
        }
        report.finish();
    }

    #[test]
    fn ordinary_capture_live() {
        check_mode(Mode::Live);
    }

    #[test]
    fn ordinary_capture_pinned() {
        check_mode(Mode::Pinned);
    }

    #[test]
    fn ordinary_capture_range_modes_agree() {
        let cases = load_cases();
        let [live, pinned] = ["live-range", "pinned-range"]
            .map(|id| cases.iter().find(|case| case.case.id == id).unwrap());
        assert_eq!(live.path, pinned.path, "range case input paths");
        assert_eq!(live.bytes, pinned.bytes, "range case input bytes");
        assert_eq!(live.form, pinned.form, "range case span requests");

        let mut report = Report::new();
        let live_observation = live.validate(&mut report);
        let pinned_observation = pinned.validate(&mut report);
        report.finish();
        assert_eq!(
            live_observation.expect("live-range observation"),
            pinned_observation.expect("pinned-range observation"),
            "range start, end and their digests agree across modes"
        );
    }
}
