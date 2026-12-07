//! The golden harness of WP-71a rung 1: one test per case id, the index check, and the header part limits of
//! F19 §4.2 checked on both the renderer and the goldens.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use moirai_lqbench::header::{self, PartCounts};
use moirai_lqbench::input::{self, Input};
use moirai_lqbench::render::render;
use serde_json::{Map, Value};

fn render_dir() -> PathBuf {
    let root = env!("CARGO_MANIFEST_DIR");
    PathBuf::from(format!("{root}/../../fixtures/lqbench/render"))
}

fn cases() -> Map<String, Value> {
    let path = render_dir().join("cases.json");
    let text = fs::read_to_string(&path).expect("cases.json is readable");
    let value: Value = serde_json::from_str(&text).expect("cases.json is JSON");
    match value {
        Value::Object(map) => map,
        _ => panic!("cases.json holds an object of case id to input"),
    }
}

fn load_case(id: &str) -> Input {
    let all = cases();
    let value = match all.get(id) {
        Some(value) => value,
        None => panic!("case `{id}` is in cases.json"),
    };
    match input::load_value(value) {
        Ok(input) => input,
        Err(error) => panic!("case `{id}` loads: {error}"),
    }
}

fn golden_text(id: &str) -> String {
    let path = render_dir().join(format!("{id}.txt"));
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path:?} is readable: {error}"))
}

fn line_at(text: &str, offset: usize) -> &str {
    let mut at = offset.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let head = text[..at].rfind('\n');
    let start = match head {
        Some(position) => position + 1,
        None => 0,
    };
    let tail = text[at..].find('\n');
    let end = match tail {
        Some(position) => at + position,
        None => text.len(),
    };
    &text[start..end]
}

fn check_case(id: &str) {
    let input = load_case(id);
    let got = render(&input);
    let want = golden_text(id);
    if got == want {
        return;
    }
    let got_bytes = got.as_bytes();
    let want_bytes = want.as_bytes();
    let mut offset = 0;
    while offset < got_bytes.len() && offset < want_bytes.len() {
        if got_bytes[offset] != want_bytes[offset] {
            break;
        }
        offset += 1;
    }
    let want_line = line_at(&want, offset);
    let got_line = line_at(&got, offset);
    let message = format!("case `{id}` differs at byte {offset}");
    panic!("{message}\n  golden: {want_line}\n  render: {got_line}");
}

#[derive(Clone, Copy)]
enum Derived {
    Base,
    Files,
    Extras,
    Continuation,
}

fn is_composite_rev(field: &str) -> bool {
    if !field.contains("rev ") {
        return false;
    }
    for operator in [" UNION ALL ", " UNION ", " EXCEPT ", " INTERSECT "] {
        if field.contains(operator) {
            return true;
        }
    }
    let position = field.find("rev ");
    match position {
        Some(position) => field[..position].ends_with("= "),
        None => false,
    }
}

fn is_rows_field(field: &str) -> bool {
    match field.split_once(' ') {
        Some((count, rest)) => {
            let digits = !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit());
            digits && (rest == "row" || rest == "rows")
        }
        None => false,
    }
}

fn classify(index: usize, field: &str) -> Derived {
    if index == 0 {
        return Derived::Base;
    }
    if field.starts_with("rev ") && !is_composite_rev(field) {
        return Derived::Base;
    }
    if field.starts_with("as-of (USE ") || field == "staged (read-only)" || field == "live" {
        return Derived::Base;
    }
    if is_rows_field(field) {
        return Derived::Base;
    }
    if is_composite_rev(field) {
        return Derived::Extras;
    }
    if field.starts_with("across ") || field.starts_with("diff ") {
        return Derived::Extras;
    }
    if field.starts_with("derived recomputed ") || field.starts_with("schema v") {
        return Derived::Extras;
    }
    if field.starts_with("behind main ") {
        return Derived::Extras;
    }
    if field.starts_with("files @") || field == "files: no tree bound" {
        return Derived::Files;
    }
    if field.starts_with("dropped ") || field.starts_with("more: cursor ") {
        return Derived::Continuation;
    }
    panic!("header field `{field}` is not classified by F19 §4.2");
}

fn derive_parts(line: &str) -> PartCounts {
    let mut counts = PartCounts::default();
    for (index, field) in line.split(" | ").enumerate() {
        let separator = if index == 0 { 0 } else { header::SEP.len() };
        match classify(index, field) {
            Derived::Base => counts.base += field.len() + separator,
            Derived::Files => counts.files += field.len() + separator,
            Derived::Extras => counts.extras += field.len() + separator,
            Derived::Continuation => {
                let text = if field.starts_with("more: cursor ") {
                    "more: cursor ".len()
                } else {
                    field.len()
                };
                counts.continuation += text + separator;
            }
        }
    }
    counts
}

#[test]
fn every_case_has_a_golden_and_every_golden_a_case() {
    let all = cases();
    let mut case_ids: BTreeSet<String> = BTreeSet::new();
    for id in all.keys() {
        case_ids.insert(id.clone());
    }
    let mut golden_ids: BTreeSet<String> = BTreeSet::new();
    let entries = fs::read_dir(render_dir()).expect("the render directory is readable");
    for entry in entries {
        let path = entry.expect("a directory entry").path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("txt") {
            continue;
        }
        let stem = path.file_stem().and_then(|stem| stem.to_str());
        let name = stem.expect("a golden file name");
        golden_ids.insert(name.to_string());
    }
    assert_eq!(case_ids, golden_ids, "the ids match");
}

#[test]
fn header_parts_stay_within_the_limits_of_f19_4_2() {
    let all = cases();
    for id in all.keys() {
        let value = all.get(id).expect("the case is in cases.json");
        let input = input::load_value(value).expect("the case loads");
        let golden = golden_text(id);
        let first = golden.split('\n').next();
        let line = first.expect("the golden has a first line");
        let derived = derive_parts(line);
        let counted = header::part_counts(&input.header);
        assert_eq!(counted, derived, "{id}: the parts agree");
        let parts = [
            ("base", derived.base, header::base_limit(&input.header)),
            ("files", derived.files, header::FILES_LIMIT),
            ("extras", derived.extras, header::EXTRAS_LIMIT),
            (
                "continuation",
                derived.continuation,
                header::CONTINUATION_LIMIT,
            ),
        ];
        for (name, bytes, limit) in parts {
            assert!(bytes <= limit, "{id}: the {name} part");
        }
    }
}

#[test]
fn header_base() {
    check_case("header-base");
}

#[test]
fn header_composite() {
    check_case("header-composite");
}

#[test]
fn header_across() {
    check_case("header-across");
}

#[test]
fn header_diff() {
    check_case("header-diff");
}

#[test]
fn header_view_asof() {
    check_case("header-view-asof");
}

#[test]
fn header_extras() {
    check_case("header-extras");
}

#[test]
fn values_quoting() {
    check_case("values-quoting");
}

#[test]
fn shape_node() {
    check_case("shape-node");
}

#[test]
fn shape_node_extras() {
    check_case("shape-node-extras");
}

#[test]
fn echo_placement() {
    check_case("echo-placement");
}

#[test]
fn footer_diagnostics() {
    check_case("footer-diagnostics");
}

#[test]
fn shape_detail() {
    check_case("shape-detail");
}

#[test]
fn shape_detail_body() {
    check_case("shape-detail-body");
}

#[test]
fn shape_detail_dropped() {
    check_case("shape-detail-dropped");
}

#[test]
fn footer_dropped_bodies() {
    check_case("footer-dropped-bodies");
}

#[test]
fn detail_missing_ids() {
    check_case("detail-missing-ids");
}

#[test]
fn shape_tree() {
    check_case("shape-tree");
}
