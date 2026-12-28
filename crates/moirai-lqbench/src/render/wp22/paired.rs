use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::carrier::{NUMBER_LIMIT, ReferenceSuccess};
use super::source::{self, Case};
use super::{Format, FormatError, request};

const EXPECTATION_PATH: &str = "fixtures/lq/cases/envelope.cases";

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[derive(Default)]
struct Expected {
    text: Option<Vec<u8>>,
    json: Option<Vec<u8>>,
}

enum Stream {
    Text,
    Json,
}

fn expected(root: &Path, case: Case) -> Result<Expected, String> {
    let source = fs::read(root.join(EXPECTATION_PATH))
        .map_err(|error| format!("{EXPECTATION_PATH}: {}", error.kind()))?;
    let mut matched = false;
    let mut inside = false;
    let mut target = None;
    let mut expected = Expected::default();
    for line in source.split_inclusive(|&byte| byte == b'\n') {
        let marker = line.strip_suffix(b"\n").unwrap_or(line);
        if let Some(directive) = marker.strip_prefix(b"%% ") {
            target = None;
            if let Some(id) = directive.strip_prefix(b"case ") {
                if inside {
                    return Err("matched expected case has no end".into());
                }
                inside = id == case.id().as_bytes();
                if inside && std::mem::replace(&mut matched, true) {
                    return Err("duplicate matched expected case".into());
                }
            } else if directive == b"end" {
                inside = false;
            } else if inside {
                let (buffer, stream) = match directive {
                    b"text" => (&mut expected.text, Stream::Text),
                    b"json" => (&mut expected.json, Stream::Json),
                    _ => continue,
                };
                if buffer.replace(Vec::new()).is_some() {
                    return Err("duplicate expected output block".into());
                }
                target = Some(stream);
            }
        } else if let Some(stream) = &target {
            match stream {
                Stream::Text => expected.text.as_mut(),
                Stream::Json => expected.json.as_mut(),
            }
            .expect("active expected block")
            .extend_from_slice(line);
        }
    }
    if !matched || inside || expected.text.is_none() || expected.json.is_none() {
        return Err("matched expected case must have one complete text and JSON block".into());
    }
    Ok(expected)
}

fn paired(root: &Path, case: Case) -> Result<(), String> {
    let facts = source::load(root, case)
        .map_err(|error| format!("case {}: success.source: {error}", case.id()))?;
    let success = ReferenceSuccess::new(facts)
        .map_err(|error| format!("case {}: success.source: {error}", case.id()))?;
    let text = request(&success, Format::Text);
    let json = request(&success, Format::JsonV1);

    let expected = expected(root, case)
        .map_err(|error| format!("case {}: success.expected: {error}", case.id()))?;
    let text = text.map_err(|error| request_error(case, "text", error))?;
    if let Some(offset) = first_difference(
        text.as_bytes(),
        expected.text.as_deref().expect("checked text block"),
    ) {
        return Err(format!(
            "case {}: success.text: differs at byte {offset}",
            case.id()
        ));
    }
    let json = json.map_err(|error| request_error(case, "json", error))?;
    compare_budget(
        json.as_bytes(),
        expected.json.as_deref().expect("checked JSON block"),
    )
    .map_err(|error| format!("case {}: success.json: {error}", case.id()))
}

fn request_error(case: Case, label: &str, error: FormatError) -> String {
    match error {
        FormatError::UnsupportedFormat(format) => {
            let format = match format {
                Format::Text => "text",
                Format::JsonV1 => "json",
            };
            format!(
                "case {}: success.{label}.request: unsupported format: {format}",
                case.id()
            )
        }
    }
}

fn first_difference(left: &[u8], right: &[u8]) -> Option<usize> {
    left.iter()
        .zip(right)
        .position(|(a, b)| a != b)
        .or_else(|| (left.len() != right.len()).then_some(left.len().min(right.len())))
}

const BUDGET_KEYS: [&str; 7] = [
    "work",
    "work_limit",
    "rows",
    "bytes",
    "mem",
    "fs",
    "fs_limit",
];

#[derive(Debug)]
struct BudgetSpan {
    key: &'static str,
    bytes: Range<usize>,
}

fn compare_budget(actual: &[u8], expected: &[u8]) -> Result<(), String> {
    let actual_spans = Scanner::scan(actual, "actual")?;
    let expected_spans = Scanner::scan(expected, "expected")?;
    if actual_spans
        .iter()
        .map(|span| span.key)
        .ne(expected_spans.iter().map(|span| span.key))
    {
        return Err("$.budget: different key presence".into());
    }
    let (mut actual_at, mut expected_at) = (0, 0);
    for (a, e) in actual_spans.into_iter().zip(expected_spans) {
        if let Some(offset) = first_difference(
            &actual[actual_at..a.bytes.start],
            &expected[expected_at..e.bytes.start],
        ) {
            return Err(format!(
                "outside budget values differs at byte {}",
                actual_at + offset
            ));
        }
        (actual_at, expected_at) = (a.bytes.end, e.bytes.end);
    }
    if let Some(offset) = first_difference(&actual[actual_at..], &expected[expected_at..]) {
        return Err(format!(
            "outside budget values differs at byte {}",
            actual_at + offset
        ));
    }
    Ok(())
}

struct Scanner<'a> {
    bytes: &'a [u8],
    at: usize,
    side: &'static str,
}

impl<'a> Scanner<'a> {
    fn scan(bytes: &'a [u8], side: &'static str) -> Result<Vec<BudgetSpan>, String> {
        let mut scan = Self { bytes, at: 0, side };
        scan.take(b'{', "expected opening object brace")?;
        let mut budget = None;
        if scan.peek() != Some(b'}') {
            loop {
                let key = scan.key()?;
                if key == "budget" {
                    if budget.is_some() {
                        return Err(format!("{side} $.budget: duplicate root budget"));
                    }
                    budget = Some(scan.budget()?);
                } else {
                    scan.value()?;
                }
                if scan.peek() != Some(b',') {
                    break;
                }
                scan.at += 1;
            }
        }
        scan.take(b'}', "expected closing root object brace")?;
        let end = scan.at;
        scan.take(b'\n', "expected final LF")?;
        if scan.at != bytes.len() {
            return Err(scan.error("bytes after final LF"));
        }
        // The span scan retains physical positions; this only backstops JSON syntax.
        serde_json::from_slice::<serde_json::Value>(&bytes[..end])
            .map_err(|_| format!("{side} JSON syntax invalid"))?;
        budget.ok_or_else(|| format!("{side} $.budget: missing root budget"))
    }

    fn budget(&mut self) -> Result<Vec<BudgetSpan>, String> {
        self.take(b'{', "expected budget object")?;
        let mut spans = Vec::new();
        if self.peek() != Some(b'}') {
            loop {
                let found = self.key()?;
                let ordinal = spans.len();
                let Some(&key) = BUDGET_KEYS.get(ordinal) else {
                    return Err(format!(
                        "{} $.budget: unexpected key after the admitted keys",
                        self.side
                    ));
                };
                if key != found {
                    let found = BUDGET_KEYS
                        .iter()
                        .copied()
                        .find(|admitted| *admitted == found)
                        .unwrap_or("unknown budget key");
                    return Err(format!(
                        "{} $.budget.{key}: expected {key} at ordinal {ordinal}, found {found}",
                        self.side
                    ));
                }
                let start = self.at;
                self.value()?;
                let bytes = start..self.at;
                if !maskable_integer(&self.bytes[bytes.clone()]) {
                    return Err(format!(
                        "{} $.budget.{key}: expected canonical nonnegative v1 integer",
                        self.side
                    ));
                }
                spans.push(BudgetSpan { key, bytes });
                if self.peek() != Some(b',') {
                    break;
                }
                self.at += 1;
            }
        }
        self.take(b'}', "expected closing budget object brace")?;
        if !matches!(spans.len(), 5 | 7) {
            return Err(format!(
                "{} $.budget: missing required or paired budget key",
                self.side
            ));
        }
        Ok(spans)
    }

    fn error(&self, message: &str) -> String {
        format!("{} JSON at byte {}: {message}", self.side, self.at)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn take(&mut self, byte: u8, message: &str) -> Result<(), String> {
        if self.peek() != Some(byte) {
            return Err(self.error(message));
        }
        self.at += 1;
        Ok(())
    }

    fn string(&mut self) -> Result<Range<usize>, String> {
        let start = self.at;
        self.take(b'"', "expected string opening quote")?;
        while let Some(byte) = self.peek() {
            self.at += 1;
            match byte {
                b'"' => return Ok(start..self.at),
                b'\\' if self.peek().is_some() => self.at += 1,
                _ => {}
            }
        }
        Err(self.error("unterminated string"))
    }

    fn key(&mut self) -> Result<String, String> {
        let bytes = self.string()?;
        let key = serde_json::from_slice(&self.bytes[bytes])
            .map_err(|_| self.error("invalid object member key"))?;
        self.take(b':', "expected member colon")?;
        Ok(key)
    }

    fn value(&mut self) -> Result<(), String> {
        match self.peek() {
            Some(b'"') => {
                self.string()?;
            }
            Some(open @ (b'{' | b'[')) => {
                self.at += 1;
                let close = if open == b'{' { b'}' } else { b']' };
                if self.peek() != Some(close) {
                    loop {
                        if open == b'{' {
                            self.key()?;
                        }
                        self.value()?;
                        if self.peek() != Some(b',') {
                            break;
                        }
                        self.at += 1;
                    }
                }
                self.take(close, "expected closing value delimiter")?;
            }
            Some(b'-' | b'0'..=b'9' | b't' | b'f' | b'n') => {
                while self.peek().is_some_and(|byte| {
                    !byte.is_ascii_whitespace() && !matches!(byte, b',' | b'}' | b']')
                }) {
                    self.at += 1;
                }
            }
            _ => return Err(self.error("expected a compact JSON value")),
        }
        Ok(())
    }
}

fn maskable_integer(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && (bytes.len() == 1 || bytes[0] != b'0')
        && bytes.iter().all(u8::is_ascii_digit)
        && std::str::from_utf8(bytes)
            .ok()
            .and_then(|digits| digits.parse::<u64>().ok())
            .is_some_and(|number| number < NUMBER_LIMIT)
}

#[test]
fn wp22_result_node_as_of_omits_derived_pair() -> Result<(), String> {
    paired(&repository_root(), Case::Historical)
}

#[test]
fn wp22_result_links_standalone_pair() -> Result<(), String> {
    paired(&repository_root(), Case::Standalone)
}

#[test]
fn wp22_result_links_broken_named_pair() -> Result<(), String> {
    paired(&repository_root(), Case::Named)
}

#[test]
fn wp22_budget_mask_only_values() {
    fn body(budget: &str) -> String {
        format!(
            "{{\"t\":\"literal \\\"budget\\\" and a slash \\\\\",\"data\":[{{\"next\":\"budget\",\"budget\":7}}],\"budget\":{{{budget}}}}}\n"
        )
    }
    const GOOD: &str = "\"work\":31,\"work_limit\":120,\"rows\":1,\"bytes\":6,\"mem\":256";
    let good = body(GOOD);
    let wider = body("\"work\":2,\"work_limit\":3456,\"rows\":2,\"bytes\":7,\"mem\":5");
    assert_ne!(good, wider);
    assert_eq!(compare_budget(good.as_bytes(), wider.as_bytes()), Ok(()));
    assert_eq!(
        compare_budget(b"", good.as_bytes()).unwrap_err(),
        "actual JSON at byte 0: expected opening object brace"
    );
    let zero = body(&GOOD.replace("\"work\":31", "\"work\":0"));
    let max = body(&GOOD.replace("\"work\":31", "\"work\":9007199254740991"));
    for (actual, expected) in [(&zero, &max), (&max, &zero)] {
        assert_eq!(
            compare_budget(actual.as_bytes(), expected.as_bytes()),
            Ok(())
        );
    }

    let recognized = body("\"work_limit\":120,\"work\":31,\"rows\":1,\"bytes\":6,\"mem\":256");
    assert_eq!(
        compare_budget(recognized.as_bytes(), good.as_bytes()).unwrap_err(),
        "actual $.budget.work: expected work at ordinal 0, found work_limit"
    );

    let unknown = body(&GOOD.replace("\"work\"", "\"synthetic-unlisted-budget-member\""));
    for (side, actual, expected) in [("expected", &good, &unknown), ("actual", &unknown, &good)] {
        let diagnostic = compare_budget(actual.as_bytes(), expected.as_bytes()).unwrap_err();
        assert_eq!(
            diagnostic,
            format!("{side} $.budget.work: expected work at ordinal 0, found unknown budget key")
        );
    }

    for (name, charge) in [
        ("out of range", "9007199254740992"),
        ("signed negative", "-1"),
    ] {
        let invalid = body(&GOOD.replace("\"work\":31", &format!("\"work\":{charge}")));
        for (side, actual, expected) in [("actual", &invalid, &good), ("expected", &good, &invalid)]
        {
            assert_eq!(
                compare_budget(actual.as_bytes(), expected.as_bytes()),
                Err(format!(
                    "{side} $.budget.work: expected canonical nonnegative v1 integer"
                )),
                "{name} on the {side} stream"
            );
        }
    }

    let wrong = [
        (
            "wrong order",
            "\"work_limit\":120,\"work\":31,\"rows\":1,\"bytes\":6,\"mem\":256",
        ),
        (
            "wrong presence",
            "\"work\":31,\"work_limit\":120,\"rows\":1,\"bytes\":6,\"mem\":256,\"fs\":1,\"fs_limit\":2",
        ),
        (
            "missing mate",
            "\"work\":31,\"work_limit\":120,\"rows\":1,\"bytes\":6,\"mem\":256,\"fs\":1",
        ),
        (
            "duplicate",
            "\"work\":31,\"work\":120,\"rows\":1,\"bytes\":6,\"mem\":256",
        ),
        (
            "unknown",
            "\"work\":31,\"work_limit\":120,\"rows\":1,\"bytes\":6,\"other\":256",
        ),
        (
            "string value",
            "\"work\":\"31\",\"work_limit\":120,\"rows\":1,\"bytes\":6,\"mem\":256",
        ),
        (
            "fraction",
            "\"work\":31.0,\"work_limit\":120,\"rows\":1,\"bytes\":6,\"mem\":256",
        ),
        (
            "leading zero",
            "\"work\":031,\"work_limit\":120,\"rows\":1,\"bytes\":6,\"mem\":256",
        ),
    ];
    let mut unexpectedly_equal = Vec::new();
    for (name, budget) in wrong {
        let invalid = body(budget);
        if compare_budget(good.as_bytes(), invalid.as_bytes()).is_ok()
            || compare_budget(invalid.as_bytes(), good.as_bytes()).is_ok()
        {
            unexpectedly_equal.push(name);
        }
    }
    let changed_nested = good.replace("\"budget\":7", "\"budget\":8");
    assert!(compare_budget(good.as_bytes(), changed_nested.as_bytes()).is_err());
    let duplicate_root = format!("{},\"budget\":{{{GOOD}}}}}\n", good.trim_end_matches("}\n"));
    assert!(
        compare_budget(duplicate_root.as_bytes(), good.as_bytes())
            .unwrap_err()
            .contains("duplicate root budget")
    );
    assert!(unexpectedly_equal.is_empty(), "{unexpectedly_equal:?}");
}
