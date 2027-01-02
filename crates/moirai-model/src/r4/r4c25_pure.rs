//! Reduced R4C-25 fixture observations through the whole-buffer Model.

use super::{anchor, cascade, link, path::Os, strings::State, text, tree, uid};
use crate::api::{Cmd, Ctx, Data, Outcome};
use crate::confcmd::FileScope;
use crate::links::anchor_consts;
use crate::lq::eval::{QueryReq, V};
use crate::suite::{S, orch, task, tx};
use crate::tx::Target;
use crate::value::Algo;
use anchor::{AResult, AState, Anchor, Content, Form, Kind, Mode, Watch};
use cascade::{Detail, FileNode, FileObs, FileResult, Params, Runtime, View, read_content};
use std::fs::File;
use std::io::{ErrorKind, Read};
use tree::{Fs, IdLookup, Stat, StatOut, Tree, TreeOp, VolumeCaps};

const SHARD: &str = "r4c25-pure-v1.cases";
const MANIFEST: &str = env!("CARGO_MANIFEST_DIR");
const FILE_MAX: usize = 4096;
const LINE_MAX: usize = 128;
const BYTE_CAP: u32 = 131_072;
const BODY_MAX: u32 = BYTE_CAP + 1;
const LINE_CAP: u32 = 1024;
const RECIPE_LINES: u32 = 87;
const DELIVERY_MAX: u32 = 5684;
const TREE: &str = "/r4c25/reduced";
const PROJECT_PATH: &str = "project:r4c25-window-choice.txt";
const WINDOW_FILE: &str = "r4c25-window-choice.txt";
const STABLE: &str = "stable-split-crlf-bom-final-sub";

type Words<'a> = std::str::Split<'a, char>;

struct Reader<'a> {
    lines: std::str::SplitTerminator<'a, char>,
}

impl<'a> Reader<'a> {
    fn line(&mut self) -> &'a str {
        self.lines.next().expect("R4C25 grammar: missing line")
    }

    fn exact(&mut self, expected: &str) {
        assert_eq!(self.line(), expected, "R4C25 grammar: expected directive");
    }

    fn begin(&mut self, id: &str) {
        self.exact("");
        self.exact(&format!("%% case {id}"));
    }

    fn end(&mut self) {
        self.exact("%% end");
    }

    fn fields(&mut self, key: &str) -> Words<'a> {
        let line = self.line();
        let body = line
            .strip_prefix("%% ")
            .expect("R4C25 grammar: directive prefix");
        let (actual, operands) = body.split_once(' ').expect("R4C25 grammar: field operands");
        assert_eq!(actual, key, "R4C25 grammar: field order");
        operands.split(' ')
    }

    fn words<const N: usize>(&mut self, key: &str) -> [&'a str; N] {
        let words: Vec<_> = self.fields(key).collect();
        words
            .try_into()
            .unwrap_or_else(|_| panic!("R4C25 grammar: {key} needs {N} operands"))
    }

    fn literal<const N: usize>(&mut self, key: &str, values: [&str; N]) {
        assert_eq!(self.words(key), values, "R4C25 grammar: {key}");
    }

    fn numbers<const N: usize>(&mut self, key: &str, max: u32) -> [u32; N] {
        self.words(key).map(|word| number(word, max))
    }

    fn size(&mut self, key: &str) -> u32 {
        self.numbers::<1>(key, BODY_MAX)[0]
    }

    fn limits(&mut self) -> Limits {
        let [bytes, lines] = self.numbers("limits", BODY_MAX);
        assert_eq!(
            (bytes, lines),
            (BYTE_CAP, LINE_CAP),
            "R4C25 grammar: limits"
        );
        Limits { bytes, lines }
    }

    fn trace(&mut self, key: &str) -> [u32; 4] {
        let [attempts, passes, whole, segmented] = self.words(key);
        [
            number(attempts, 2),
            number(passes, 2),
            number(whole, 1),
            number(segmented, DELIVERY_MAX),
        ]
    }

    fn metadata(&mut self, key: &str, size: u32) -> [u32; 2] {
        let [before_size, before_time, after_size, after_time] = self.words(key);
        assert_eq!(
            [number(before_size, BODY_MAX), number(after_size, BODY_MAX)],
            [size, size],
            "R4C25 grammar: {key} size"
        );
        [number(before_time, 255), number(after_time, 255)]
    }

    fn split_plan(&mut self, size: u32) -> u32 {
        let [whole, split, a, b, c, d, e, f, g, h] = self.words("plans");
        assert_eq!(
            [whole, split],
            ["whole", "split"],
            "R4C25 grammar: plan kinds"
        );
        let lengths = [a, b, c, d, e, f, g, h].map(|word| positive(word, 2));
        assert_eq!(
            lengths.iter().sum::<u32>(),
            size,
            "R4C25 grammar: split size"
        );
        lengths.len() as u32
    }

    fn span(&mut self, key: &str) -> (u32, u32) {
        let [first, last] = self.words(key);
        span(first, last)
    }
}

fn number(word: &str, max: u32) -> u32 {
    assert!(
        (1..=6).contains(&word.len())
            && word.bytes().all(|byte| byte.is_ascii_digit())
            && (word == "0" || !word.starts_with('0')),
        "R4C25 grammar: noncanonical decimal {word:?}"
    );
    let n: u32 = word.parse().expect("six ASCII digits fit in u32");
    assert!(n <= max, "R4C25 grammar: decimal {n} exceeds {max}");
    n
}

fn positive(word: &str, max: u32) -> u32 {
    let n = number(word, max);
    assert!(n > 0, "R4C25 grammar: expected positive decimal");
    n
}

fn span(first: &str, last: &str) -> (u32, u32) {
    let first = positive(first, RECIPE_LINES);
    let last = positive(last, RECIPE_LINES);
    assert!(first <= last, "R4C25 grammar: reversed span");
    (first, last)
}

fn check_hex_byte(word: &str) {
    assert!(
        word.len() == 2
            && word
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte)),
        "R4C25 grammar: expected one two-digit uppercase hex byte"
    );
}

fn hex_fields<'a>(reader: &mut Reader<'a>, key: &str) -> Vec<&'a str> {
    let mut fields = reader.fields(key);
    assert_eq!(fields.next(), Some("hex"), "R4C25 grammar: {key} encoding");
    let bytes: Vec<_> = fields.collect();
    assert!(
        (1..=10).contains(&bytes.len()),
        "R4C25 grammar: {key} byte count"
    );
    for word in &bytes {
        check_hex_byte(word);
    }
    bytes
}

fn decode_hex_byte(word: &str) -> u8 {
    u8::from_str_radix(word, 16).expect("validated two-digit hex byte")
}

#[derive(Clone, Copy)]
struct Limits {
    bytes: u32,
    lines: u32,
}

struct Stable {
    body: Vec<u8>,
    size: u32,
    limits: Limits,
    stats: text::Stats,
    normalized: Vec<u8>,
    anchor_text: Vec<u8>,
    line_counts: [u32; 2],
}

fn stable(reader: &mut Reader<'_>) -> Stable {
    reader.begin(STABLE);
    reader.literal("kind", ["content-read"]);
    let body = hex_fields(reader, "body");
    let size = reader.size("stat-size");
    assert_eq!(body.len() as u32, size, "R4C25 grammar: stable stat size");
    let limits = reader.limits();
    let [before, after] = reader.metadata("attempt1-meta", size);
    assert_eq!(before, after, "R4C25 grammar: stable metadata");
    let split = reader.split_plan(size);
    assert_eq!(
        reader.trace("trace"),
        [1, 2, 1, split],
        "R4C25 grammar: stable trace"
    );
    reader.literal("expect", ["available", "text"]);
    let [crlf, lonecr, nul, printable, nonprintable] =
        reader.numbers("stats", 10).map(|n| n as usize);
    let normalized = hex_fields(reader, "norm");
    let anchor_text = hex_fields(reader, "atext");
    let line_counts = reader.numbers("lines", 10);
    assert!(
        line_counts[1] <= line_counts[0],
        "R4C25 grammar: line counts"
    );
    reader.end();
    Stable {
        body: body.into_iter().map(decode_hex_byte).collect(),
        size,
        limits,
        stats: text::Stats {
            crlf,
            lonecr,
            nul,
            printable,
            nonprintable,
        },
        normalized: normalized.into_iter().map(decode_hex_byte).collect(),
        anchor_text: anchor_text.into_iter().map(decode_hex_byte).collect(),
        line_counts,
    }
}

fn unstable(reader: &mut Reader<'_>, stable_size: u32) {
    reader.begin("two-unstable-attempts");
    reader.literal("kind", ["content-read"]);
    reader.literal("body-ref", [STABLE]);
    let size = reader.size("stat-size");
    assert_eq!(size, stable_size, "R4C25 grammar: referenced stat size");
    reader.limits();
    let first = reader.metadata("attempt1-meta", size);
    let second = reader.metadata("attempt2-meta", size);
    assert_eq!(first, [100, 101], "R4C25 grammar: first unstable sample");
    assert_eq!(second, [200, 201], "R4C25 grammar: second unstable sample");
    let split = reader.split_plan(size);
    assert_eq!(
        reader.trace("trace"),
        [2, 2, 1, split],
        "R4C25 grammar: unstable trace"
    );
    reader.literal("expect", ["unavailable", "unstable"]);
    reader.end();
}

fn frontier(reader: &mut Reader<'_>) -> u8 {
    reader.begin("frontier-budget-propagation");
    reader.literal("kind", ["file-fallback"]);
    reader.literal("own-path", ["absent"]);
    reader.literal("lookup", ["linux", "e3", "eligible"]);
    reader.literal(
        "frontier",
        ["exhausted", "work-pending", "no-found", "no-exclusion"],
    );
    reader.literal("source", ["e3", "unavailable", "budget"]);
    reader.literal("other-sources", ["none"]);
    assert_eq!(
        reader.trace("trace"),
        [0; 4],
        "R4C25 grammar: frontier trace"
    );
    let [state, detail, code] = reader.words("expect");
    assert_eq!(
        [state, detail],
        ["unverified", "budget"],
        "R4C25 grammar: fallback result"
    );
    let code = number(code, 53) as u8;
    assert_eq!(code, 53, "R4C25 grammar: fallback detail");
    reader.end();
    code
}

struct ByteLimit {
    count: u32,
    value: u8,
    size: u32,
    limits: Limits,
}

fn byte_limit(reader: &mut Reader<'_>) -> ByteLimit {
    reader.begin("content-byte-limit-exceeded");
    reader.literal("kind", ["content-admission"]);
    let [kind, count, value] = reader.words("body");
    assert_eq!(kind, "repeat", "R4C25 grammar: byte-cap body");
    let count = positive(count, BODY_MAX);
    check_hex_byte(value);
    let size = reader.size("stat-size");
    assert_eq!(count, size, "R4C25 grammar: byte-cap stat size");
    let limits = reader.limits();
    assert_eq!(
        count,
        limits.bytes + 1,
        "R4C25 grammar: one byte above the cap"
    );
    assert_eq!(
        reader.trace("trace"),
        [0; 4],
        "R4C25 grammar: byte-cap trace"
    );
    reader.literal("expect", ["unavailable", "size"]);
    reader.end();
    let value = decode_hex_byte(value);
    ByteLimit {
        count,
        value,
        size,
        limits,
    }
}

const FILLER: &[u8] = &[b'w'; 64];
const NEEDLE: &[u8] = b"needle";

struct LineRecipe {
    pieces: Vec<(u32, &'static [u8])>,
    lines: u32,
    size: u32,
}

impl LineRecipe {
    fn parse(reader: &mut Reader<'_>, key: &str) -> Self {
        let mut fields = reader.fields(key);
        assert_eq!(fields.next(), Some("lines"), "R4C25 grammar: {key} mode");
        let mut pieces = Vec::new();
        let mut lines = 0;
        let mut size = 0;
        for piece in fields {
            assert!(pieces.len() < 7, "R4C25 grammar: too many line components");
            let (count, token) = piece.split_once('*').expect("R4C25 grammar: count*token");
            let count = positive(count, RECIPE_LINES);
            let line = match token {
                "w" => FILLER,
                "needle" => NEEDLE,
                _ => panic!("R4C25 grammar: unrecognized line token {token:?}"),
            };
            lines += count;
            size += count * (line.len() as u32 + 2);
            assert!(
                lines <= RECIPE_LINES && size <= BODY_MAX,
                "R4C25 grammar: expanded body limit"
            );
            pieces.push((count, line));
        }
        assert!(!pieces.is_empty(), "R4C25 grammar: empty line recipe");
        Self {
            pieces,
            lines,
            size,
        }
    }

    fn materialize(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.size as usize);
        for &(count, line) in &self.pieces {
            for _ in 0..count {
                bytes.extend_from_slice(line);
                bytes.extend_from_slice(b"\r\n");
            }
        }
        bytes
    }
}

fn window_phase(reader: &mut Reader<'_>, phase: &str) -> LineRecipe {
    let recipe = LineRecipe::parse(reader, &format!("{phase}-body"));
    assert_eq!(
        reader.size(&format!("{phase}-stat-size")),
        recipe.size,
        "R4C25 grammar: {phase} stat size"
    );
    let [before, after] = reader.metadata(&format!("{phase}-meta"), recipe.size);
    assert_eq!(before, after, "R4C25 grammar: {phase} metadata stability");
    reader.literal(&format!("{phase}-plans"), ["whole", "byte"]);
    assert_eq!(
        reader.trace(&format!("{phase}-trace")),
        [1, 2, 1, recipe.size],
        "R4C25 grammar: {phase} delivery plan"
    );
    recipe
}

struct Window {
    limits: Limits,
    capture: LineRecipe,
    capture_span: (u32, u32),
    current: LineRecipe,
    hits: [u32; 3],
    selected: u32,
    anchor: AResult,
    link: State,
}

fn window(reader: &mut Reader<'_>) -> Window {
    reader.begin("available-window-wins-no-occurrence");
    reader.literal("kind", ["anchor-resolution"]);
    reader.literal("path", [PROJECT_PATH]);
    let limits = reader.limits();
    let capture = window_phase(reader, "capture");
    let capture_span = reader.span("capture-span");
    assert!(
        capture_span.1 <= capture.lines,
        "R4C25 grammar: capture span bounds"
    );
    reader.literal("stored-occurrence", ["-"]);
    let current = window_phase(reader, "current");
    let hits = reader
        .words("exact-hits")
        .map(|word| positive(word, current.lines));
    assert!(
        hits[0] < hits[1] && hits[1] < hits[2],
        "R4C25 grammar: hit ordering"
    );
    reader.literal("context-scores", ["1", "1", "1"]);
    let [outcome, selected] = reader.words("window-outcome");
    assert_eq!(outcome, "decisive", "R4C25 grammar: window outcome");
    let selected = positive(selected, current.lines);
    assert!(
        hits.contains(&selected),
        "R4C25 grammar: selected hit absent"
    );
    let [anchor, link, token, code, first, last] = reader.words("expect");
    assert_eq!(
        [anchor, link, token, code],
        ["moved", "ok", "-", "-"],
        "R4C25 grammar: window expectation"
    );
    let resolved = span(first, last);
    assert_eq!(
        resolved,
        (selected, selected),
        "R4C25 grammar: window selection and span"
    );
    reader.end();
    Window {
        limits,
        capture,
        capture_span,
        current,
        hits,
        selected,
        anchor: AResult {
            state: AState::Moved,
            span: Some(resolved),
            score: None,
            details: Vec::new(),
        },
        link: State::Ok,
    }
}

struct Cases {
    stable: Stable,
    frontier_code: u8,
    byte_limit: ByteLimit,
    window: Window,
}

fn read_cases(case: &str) -> Cases {
    let path = std::path::absolute(super::tests::dir().join(SHARD)).expect("R4C25 fixture path");
    println!(
        "R4C25_PURE_OPEN case={case} manifest={MANIFEST} file={}",
        path.display()
    );
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!(
                "R4C25_PURE_FIXTURE_ABSENT File::open NotFound on {}: {error}",
                path.display()
            );
        }
        panic!(
            "R4C25 fixture File::open {:?} on {}: {error}",
            error.kind(),
            path.display()
        );
    });
    let mut bytes = Vec::new();
    file.take((FILE_MAX + 1) as u64)
        .read_to_end(&mut bytes)
        .expect("R4C25 fixture read");
    assert!(
        bytes.len() <= FILE_MAX,
        "R4C25 grammar: file exceeds 4096 bytes"
    );
    let content = std::str::from_utf8(&bytes).expect("R4C25 grammar: ASCII text");
    assert!(content.ends_with('\n'), "R4C25 grammar: missing final LF");
    for line in content.split_terminator('\n') {
        assert!(
            line.len() <= LINE_MAX
                && line.bytes().all(|byte| (b' '..=b'~').contains(&byte))
                && !line.starts_with(' ')
                && !line.ends_with(' ')
                && !line.contains("  "),
            "R4C25 grammar: invalid physical line"
        );
    }
    let mut reader = Reader {
        lines: content.split_terminator('\n'),
    };
    reader.exact("r4c25-pure-v1");
    let stable = stable(&mut reader);
    unstable(&mut reader, stable.size);
    let frontier_code = frontier(&mut reader);
    let byte_limit = byte_limit(&mut reader);
    let window = window(&mut reader);
    assert!(
        reader.lines.next().is_none(),
        "R4C25 grammar: trailing data"
    );
    Cases {
        stable,
        frontier_code,
        byte_limit,
        window,
    }
}

fn write(path: &str, bytes: Vec<u8>) -> TreeOp {
    TreeOp::Write {
        path: path.into(),
        bytes,
        btime_ns: None,
    }
}

fn one_file(path: &str, body: &[u8]) -> Fs {
    let mut fs = Fs::default();
    fs.ensure_tree(TREE, "r4c25-synthetic-volume", VolumeCaps::EXT4, Os::Linux);
    fs.apply(TREE, &write(path, body.to_vec()), 1_000)
        .expect("setup synthetic file");
    fs
}

fn stat(tree: &Tree, path: &str) -> Box<Stat> {
    let StatOut::Present(stat) = tree.stat(path) else {
        panic!("R4C25 expected regular file at {path}");
    };
    assert!(tree.files.contains_key(path), "R4C25 expected regular file");
    assert_eq!(stat.disk_path, path, "R4C25 exact disk spelling");
    stat
}

#[test]
fn stable_whole_content_projection() {
    let Stable {
        body,
        size,
        limits,
        stats,
        normalized,
        anchor_text,
        line_counts,
    } = read_cases("stable_whole_content_projection").stable;
    let path = "stable-content.txt";
    let fs = one_file(path, &body);
    let tree = &fs.trees[TREE];
    assert_eq!(stat(tree, path).size, u64::from(size));
    let admitted = read_content(tree, path, Some(u64::from(limits.bytes))).expect("stable content");
    assert_eq!(admitted, body, "R4C25 admitted stable whole bytes");
    assert_eq!(
        text::stats(admitted),
        stats,
        "R4C25 whole-buffer text statistics"
    );
    assert!(
        text::is_text(admitted),
        "R4C25 whole-buffer text classification"
    );
    assert_eq!(
        text::norm(admitted),
        normalized,
        "R4C25 normalized whole bytes"
    );
    let actual_atext = text::atext(admitted).expect("classified anchor text");
    assert_eq!(actual_atext, anchor_text, "R4C25 whole anchor text");
    let lines = text::lines(&actual_atext);
    assert_eq!(
        [
            lines.len() as u32,
            lines.iter().filter(|line| !text::trivial(line)).count() as u32
        ],
        line_counts,
        "R4C25 total and nontrivial line counts"
    );
}

#[test]
fn unstable_attempts_recipe_only() {
    read_cases("unstable_attempts_recipe_only");
}

fn file_result(state: State, codes: &[u8], at: Option<&str>) -> FileResult {
    let details = codes
        .iter()
        .map(|&code| Detail {
            code,
            paths: Vec::new(),
            scores: Vec::new(),
            git: Vec::new(),
            n: None,
            quote: Vec::new(),
        })
        .collect();
    FileResult {
        state,
        details,
        at: at.map(str::to_owned),
        evidence: None,
        proposals: Vec::new(),
        candidates: Vec::new(),
        fresh: true,
        committed: false,
        committed_moves: Vec::new(),
        guess: None,
        sibling_exact: Vec::new(),
    }
}

#[test]
fn frontier_budget_propagation() {
    let detail = read_cases("frontier_budget_propagation").frontier_code;
    let path = "frontier.txt";
    let bytes = b"frontier witness\n";
    let mut fs = one_file(path, bytes);
    let original = stat(&fs.trees[TREE], path);
    let id = original.id.clone();
    assert_eq!(id.kind, VolumeCaps::EXT4.id_kind);
    assert_eq!(
        fs.locate_id(&id),
        Some(tree::Location::Tree(TREE.into(), path.into()))
    );
    let oid = text::oid(Algo::Sha1, bytes);
    let file = FileNode {
        n: 1,
        root: "project".into(),
        path: path.into(),
        oid: Some(oid.clone()),
        bytes: Some(original.size),
        observed_git: None,
        observed_blob: None,
        relink: None,
        aliases: Vec::new(),
        status: uid::FileStatus::Present,
        artifact_kind: None,
        tombstone: false,
        obs_hlc: 0,
        conflict: None,
        path_claim: false,
    };
    let view = View {
        files: vec![file.clone()],
        ..View::default()
    };
    let mut runtime = Runtime::default();
    runtime.fileobs.insert(
        (file.n, TREE.into()),
        FileObs {
            file_id: Some(id.clone()),
            parent_dir: Some(original.parent),
            size: original.size,
            mtime_ns: original.mtime_ns,
            creation_ns: Some(original.btime_ns),
            last_oid: Some(oid),
            verified_at: 1 << 16,
            path_seen: Some(path.into()),
            ..FileObs::default()
        },
    );
    fs.apply(TREE, &TreeOp::Rm { path: path.into() }, 2_000)
        .expect("remove original");
    assert_eq!(fs.trees[TREE].stat(path), StatOut::Absent);
    assert!(fs.trees[TREE].files.is_empty());
    assert_eq!(fs.locate_id(&id), None, "R4C25 no alternative ID location");

    let git = super::git::Git::default();
    let params = Params::default();
    assert!(params.eligible);
    let resolve = |fs: &Fs| cascade::resolve_file(&file, &view, fs, &git, &runtime, TREE, &params);
    fs.trees
        .get_mut(TREE)
        .unwrap()
        .set_linux_id_frontier_exhausted(&id, true);
    assert!(
        matches!(
            fs.lookup_file_id(&fs.trees[TREE], &id),
            IdLookup::FrontierExhausted
        ),
        "R4C25 injected typed lookup"
    );
    assert_eq!(
        resolve(&fs),
        file_result(State::Unverified, &[detail], None),
        "R4C25 E3 frontier budget propagation"
    );

    fs.trees
        .get_mut(TREE)
        .unwrap()
        .set_linux_id_frontier_exhausted(&id, false);
    assert!(
        matches!(
            fs.lookup_file_id(&fs.trees[TREE], &id),
            IdLookup::Complete(None)
        ),
        "R4C25 complete ID lookup contrast"
    );
    assert_eq!(
        resolve(&fs),
        file_result(State::Missing, &[37, 46], None),
        "R4C25 complete lookup permits missing"
    );
}

#[test]
fn byte_limit_model_admission() {
    let case = read_cases("byte_limit_model_admission").byte_limit;
    let body = vec![case.value; case.count as usize];
    let path = "byte-limit.txt";
    let fs = one_file(path, &body);
    let tree = &fs.trees[TREE];
    assert_eq!(
        stat(tree, path).size,
        u64::from(case.size),
        "R4C25 resident stat size"
    );
    assert_eq!(
        read_content(tree, path, Some(u64::from(case.limits.bytes))),
        Err(58),
        "R4C25 Model byte admission guard"
    );
    assert_eq!(
        read_content(tree, path, Some(u64::from(case.size))),
        Ok(body.as_slice()),
        "R4C25 cap-relaxed control admits identical bytes"
    );
}

const WINDOW_TREE: &str = "C:/r4c25/reduced";
const MAIN: &str = "main";
const TITLE: &str = "R4C-25 reduced window capture";

fn window_tree(s: &mut S, bytes: &[u8]) {
    s.ok(
        Cmd::EnvTree {
            tree: WINDOW_TREE.into(),
            volume: Some("window-volume".into()),
            caps: Some(VolumeCaps::NTFS),
            ops: vec![write(WINDOW_FILE, bytes.to_vec())],
        },
        Ctx::default(),
    );
}

fn hits(content: &text::NText) -> Vec<(u32, usize)> {
    content
        .n
        .windows(NEEDLE.len())
        .enumerate()
        .filter(|(_, bytes)| *bytes == NEEDLE)
        .map(|(offset, _)| {
            let line = content
                .starts
                .binary_search(&offset)
                .expect("needle starts a line");
            (line as u32 + 1, offset)
        })
        .collect()
}

fn context(content: &[u8], offset: usize, width: usize) -> (&[u8], &[u8]) {
    let end = offset + NEEDLE.len();
    (
        &content[offset.saturating_sub(width)..offset],
        &content[end..content.len().min(end + width)],
    )
}

// The fixture admits only unpadded, nontrivial ASCII lines with CRLF framing.
fn captured_window(raw: &[u8], span: (u32, u32), width: usize) -> Vec<u8> {
    let lines: Vec<_> = raw
        .split_inclusive(|&byte| byte == b'\n')
        .map(|line| line.strip_suffix(b"\r\n").expect("R4C25 raw CRLF line"))
        .collect();
    assert!(lines.iter().all(|&line| line == FILLER || line == NEEDLE));
    let first = span.0 as usize - 1;
    let last = span.1 as usize;
    let before = &lines[first.saturating_sub(width)..first];
    let after = &lines[last..lines.len().min(last + width)];

    let mut encoded = Vec::new();
    for side in [before, after] {
        let count = u16::try_from(side.len()).expect("R4C25 bounded window side");
        encoded.extend_from_slice(&count.to_le_bytes());
    }
    for line in before.iter().chain(after) {
        let hash = xxhash_rust::xxh3::xxh3_64(line) as u16;
        encoded.extend_from_slice(&hash.to_le_bytes());
    }
    encoded
}

fn check_selectors(
    case: &Window,
    captured: &[u8],
    current: &[u8],
    stored: &Anchor,
    consts: &anchor::Consts,
) {
    assert_eq!(
        (stored.kind, stored.mode, stored.watch),
        (Kind::Quote, Mode::Live, Watch::Span)
    );
    assert_eq!(stored.resolver, 1);
    assert_eq!(stored.hint, Some(case.capture_span));
    assert!(!stored.text_unavailable);
    assert_eq!(stored.quote, NEEDLE);
    assert_eq!(stored.occurrence, None);
    assert_eq!(stored.git, None);
    assert_eq!(stored.pred, None);
    assert!(stored.end.is_empty() && stored.scope.is_empty() && stored.marker.is_empty());

    let capture = text::NText::of(&text::atext(captured).expect("capture anchor text"));
    let current = text::NText::of(&text::atext(current).expect("current anchor text"));
    assert_eq!(capture.len(), case.capture.lines as usize);
    assert_eq!(current.len(), case.current.lines as usize);
    let capture_hits = hits(&capture);
    let [(line, offset)] = capture_hits.as_slice() else {
        panic!("R4C25 expected single capture quote hit");
    };
    assert_eq!((*line, *line), case.capture_span);
    let (prefix, suffix) = context(&capture.n, *offset, consts.context);
    assert_eq!(consts.context, 32);
    assert_eq!(
        (stored.prefix.as_slice(), stored.suffix.as_slice()),
        (prefix, suffix)
    );
    assert!(prefix.ends_with(b"\n") && suffix.starts_with(b"\n"));
    assert_eq!(stored.span_hash, Some(xxhash_rust::xxh3::xxh3_64(NEEDLE)));

    assert_eq!(
        stored.window,
        captured_window(captured, case.capture_span, consts.win),
        "R4C25 independently derived captured window sides"
    );
    let current_hits = hits(&current);
    assert_eq!(
        current_hits
            .iter()
            .map(|(line, _)| *line)
            .collect::<Vec<_>>(),
        case.hits,
        "R4C25 exact current hits in offset order"
    );
    assert!(
        case.capture_span.0 as usize > current.len(),
        "R4C25 hint beyond current EOF"
    );
    for &(line, offset) in &current_hits {
        assert_eq!(
            context(&current.n, offset, consts.context),
            (prefix, suffix),
            "R4C25 exact context tie at current hit {line}"
        );
        let line = line as usize;
        let lengths = (
            current.before(line, consts.win).len(),
            current.after(line, consts.win).len(),
        );
        match line as u32 {
            winner if winner == case.selected => assert_eq!(lengths, (consts.win, consts.win)),
            first if first == case.hits[0] => assert_eq!(lengths, (1, consts.win)),
            _ => assert_eq!(lengths, (consts.win, 1)),
        }
    }
}

#[test]
fn available_window_whole_anchor_join() {
    let case = read_cases("available_window_whole_anchor_join").window;
    let captured = case.capture.materialize();
    let current = case.current.materialize();
    let mut s = S::base();
    let ctx = Ctx {
        tree: Some(WINDOW_TREE.into()),
        ..orch()
    };
    window_tree(&mut s, &captured);
    let bind = s.ok(
        Cmd::WorktreeBind {
            dir: WINDOW_TREE.into(),
            ref_: MAIN.into(),
            replace: false,
        },
        orch(),
    );
    let Data::Bind(binding) = bind.data else {
        panic!("ordinary typed binding");
    };
    assert_eq!(
        (binding.dir.as_str(), binding.ref_.as_deref()),
        (WINDOW_TREE, Some(MAIN))
    );
    assert!(binding.designated && binding.expected_ref.is_none() && binding.base.is_none());
    let designations = s.st.designation();
    let caller = s.st.resolve(&ctx, false).expect("capture caller");
    let tc = s.st.tree_ctx(&caller, &ctx).expect("capture tree");
    assert_eq!(
        (caller.branch.as_str(), tc.root.as_str()),
        (MAIN, WINDOW_TREE)
    );
    assert!(tc.eligible && tc.writer);
    assert_eq!(tc.writer_tree.as_deref(), Some(WINDOW_TREE));

    for (key, value) in [
        (
            "files.max-read-bytes",
            format!("{}KiB", case.limits.bytes / 1024),
        ),
        ("files.max-line-hashes", case.limits.lines.to_string()),
    ] {
        s.ok(
            Cmd::ConfigSet {
                key: key.into(),
                value,
                scope: FileScope::Store,
            },
            Ctx::default(),
        );
    }
    let consts = anchor_consts(&s.st.conf);
    assert_eq!(consts.max_read_bytes, Some(u64::from(case.limits.bytes)));
    assert_eq!(consts.max_line_hashes, Some(case.limits.lines as usize));
    assert!(case.current.lines < case.limits.lines && case.capture.size < case.limits.bytes);
    let tree = &s.st.files.fs.trees[WINDOW_TREE];
    let before = stat(tree, WINDOW_FILE);
    assert_eq!(before.size, u64::from(case.capture.size));
    assert_eq!(
        read_content(tree, WINDOW_FILE, consts.max_read_bytes),
        Ok(captured.as_slice())
    );

    s.ok(tx(vec![task("window_task", TITLE)]), ctx.clone());
    let main = s.st.dag.live(MAIN).expect("live main");
    let task_state = s.st.dag.state_at(main.tip, &s.st.alloc);
    let tasks: Vec<_> = task_state
        .nodes
        .iter()
        .filter_map(|(&id, node)| {
            (node.live() && node.kind == "task" && node.text("title") == Some(TITLE)).then_some(id)
        })
        .collect();
    let [task] = tasks.as_slice() else {
        panic!("R4C25 expected one task");
    };
    let task = *task;
    let (first, last) = case.capture_span;
    let reply = s.ok(
        Cmd::LinkFile {
            node: Target::Id(task),
            specs: vec![format!("{WINDOW_FILE}:{first}-{last}")],
            watch: Some("span".into()),
            planned: false,
            quote: None,
            end: None,
        },
        ctx.clone(),
    );
    let tip = s.st.dag.live(MAIN).expect("live main").tip;
    assert!(tip.is_some() && reply.rev_new == tip);
    assert_eq!((reply.outcome, reply.exit), (Outcome::Ok, 0));
    let state = s.st.dag.state_at(tip, &s.st.alloc);
    let source = state.live(task).expect("live source task");
    let edges: Vec<_> = source
        .out
        .iter()
        .filter(|(key, _)| key.kind == "at")
        .collect();
    let [(key, props)] = edges.as_slice() else {
        panic!("R4C25 expected one AT edge");
    };
    let file = key.dst;
    let file_node = state.live(file).expect("live linked file");
    let discriminator = key.disc.expect("AT edge discriminator");
    let canonical = props.anchor.as_deref().expect("persisted anchor");
    let stored = Anchor::from_canon(discriminator, canonical);
    let algo = s.st.root_algo("project", WINDOW_TREE);
    let (pure, capture_id) = anchor::capture(
        source.uid,
        file_node.uid,
        &Form::Lines(first, last),
        Some(&captured),
        Some(Watch::Span),
        None,
        algo,
        &[],
        &consts,
    )
    .expect("pure capture at the landed endpoints");
    assert_eq!(
        capture_id,
        uid::CaptureId::New {
            uid: discriminator,
            captured: stored.captured,
            pred: None
        }
    );
    assert_eq!(pure.uid, discriminator);
    assert_eq!(
        pure.to_canon(),
        *canonical,
        "R4C25 full persisted anchor selectors"
    );
    let capture_oid = text::oid(algo, &captured);
    assert_eq!(stored.blob.as_ref(), Some(&capture_oid));
    let view = s.st.view_of(&state, tip);
    let file_obs = view
        .files
        .iter()
        .find(|row| row.n == file.0)
        .expect("versioned FileNode observation");
    assert_eq!(
        (file_obs.root.as_str(), file_obs.path.as_str()),
        ("project", WINDOW_FILE)
    );
    assert_eq!(file_obs.oid.as_ref(), Some(&capture_oid));
    assert_eq!(file_obs.bytes, Some(u64::from(case.capture.size)));
    assert!(file_obs.observed_git.is_none() && file_obs.observed_blob.is_none());
    let runtime_obs = &s.st.files.rt.fileobs[&(file.0, WINDOW_TREE.into())];
    assert_eq!(runtime_obs.file_id.as_ref(), Some(&before.id));
    assert_eq!(runtime_obs.size, before.size);
    assert_eq!(runtime_obs.last_oid.as_ref(), Some(&capture_oid));

    // Isolate the ordinary read from the capture's runtime evidence while retaining its commit.
    s.st.files.rt = Runtime::default();
    assert!(s.st.files.intents.is_empty());
    window_tree(&mut s, &current);
    let caller = s.st.resolve(&ctx, false).expect("read caller");
    let read_tc = s.st.tree_ctx(&caller, &ctx).expect("read tree");
    assert_eq!(read_tc, tc);
    assert_eq!(s.st.designation(), designations);
    assert_eq!(s.st.dag.live(MAIN).expect("live main").tip, tip);
    assert_eq!(
        s.st.view_of(&state, tip),
        view,
        "retained versioned file observation"
    );
    let tree = &s.st.files.fs.trees[WINDOW_TREE];
    let after = stat(tree, WINDOW_FILE);
    assert!(before.id.same(&after.id));
    assert_eq!(after.size, u64::from(case.current.size));
    let resolved =
        s.st.resolve_node(&state, tip, &read_tc, &caller.branch, file);
    assert_eq!(
        resolved,
        file_result(State::Ok, &[1], Some(WINDOW_FILE)),
        "R4C25 complete typed file read"
    );
    let disk = resolved.at.as_deref().expect("resolved on-disk path");
    let bytes =
        read_content(tree, disk, consts.max_read_bytes).expect("current admitted whole content");
    assert_eq!(bytes, current);
    assert_ne!(text::oid(algo, bytes), capture_oid);
    check_selectors(&case, &captured, bytes, &stored, &consts);

    assert!(link::anchor_runs(&resolved, &stored));
    let observed = anchor::resolve(&stored, Content::Bytes(bytes), algo, &consts);
    assert_eq!(observed, case.anchor, "R4C25 typed selected window span");
    assert_eq!(
        link::link_state(&resolved, &stored, &observed),
        (case.link, vec![Detail::code(1)]),
        "R4C25 typed link result"
    );
    let query = QueryReq::lq("MATCH (n)-[a:AT]->(f) RETURN n, f, link_state(a), a.state, f.state");
    let outward =
        s.st.query(&query, &ctx)
            .expect("ordinary query of landed anchor");
    assert_eq!(
        outward.rows,
        vec![vec![
            V::Node(task),
            V::Node(file),
            V::text(case.link.name()),
            V::text(case.anchor.state.name()),
            V::text("ok"),
        ]],
        "R4C25 ordinary link state row"
    );
}
