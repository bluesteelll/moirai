//! The golden harness of WP-71a rung 1: one test per case id, the index check, and the header part limits of
//! F19 §4.2 checked on both the renderer and the goldens.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use moirai_lqbench::header::{self, PartCounts};
use moirai_lqbench::input::{
    self, AcrossGroup, AcrossValue, BlockerReason, BlockerRow, Body, BoundTree, CanonicalPath,
    CanonicalRoot, ChangeRow, Designation, DiffAspect, DiffChange, DiffContent, DiffDropped,
    DiffMode, DiffOrigin, DiffRow, DiffSide, Dirty, Files, Flag, Footer, GitCommit, Header, Input,
    LinksAction, LinksHandle, LinksPart, LinksRow, LinksSource, LinksState, NodeRow, Recompute,
    ResolvedHead, Row, Shape, ShortRef, Tombstone, TreeAccess, Value as LqValue, View,
};
use moirai_lqbench::render::{render, render_for_read};
use moirai_lqbench::shape::{render_body, render_table};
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
    assert_rendered_text(id, &got, &want);
}

fn assert_rendered_text(id: &str, got: &str, want: &str) {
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
    let want_line = line_at(want, offset);
    let got_line = line_at(got, offset);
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
fn shape_across_named() {
    check_case("shape-across-named");
}

#[test]
fn across_rejects_malformed_display_input() {
    use serde_json::json;

    let seed = &cases()["shape-across-named"];
    let mut witnesses: Vec<(&str, Value, Result<&str, &str>)> = Vec::new();
    let mut reject = |label, fixture, diagnostic| witnesses.push((label, fixture, Err(diagnostic)));

    let mut fixture = seed.clone();
    fixture["body"]["columns"] = json!(["unexpected"]);
    reject(
        "nonempty columns",
        fixture,
        "input.body.columns: Across has no generic table columns",
    );

    let mut fixture = seed.clone();
    fixture["body"]["rows"][1] = fixture["body"]["rows"][0].clone();
    reject(
        "duplicate group",
        fixture,
        "input.body.rows[1].across: duplicate Across group",
    );

    let mut fixture = seed.clone();
    fixture["body"]["rows"][0]["across"]["values"]
        .as_array_mut()
        .expect("values")
        .truncate(1);
    reject(
        "single ref",
        fixture,
        "input.body.rows[0].across.values: Across group requires at least two refs",
    );

    let mut fixture = seed.clone();
    let group = &mut fixture["body"]["rows"][0]["across"];
    group["values"][1]["ref"] = group["values"][0]["ref"].clone();
    reject(
        "duplicate ref",
        fixture,
        "input.body.rows[0].across.values[1].ref: duplicate Across ref",
    );

    let mut fixture = seed.clone();
    fixture["body"]["rows"][0]["across"]["name"] = json!("bad name");
    reject(
        "bad name",
        fixture,
        "input.body.rows[0].across.name: expected an Across bare token",
    );

    let mut fixture = seed.clone();
    fixture["body"]["rows"][0]["across"]["values"][0]["ref"] = json!("bad=ref");
    reject(
        "bad ref",
        fixture,
        "input.body.rows[0].across.values[0].ref: expected an Across bare token",
    );

    let mut fixture = seed.clone();
    fixture["body"]["rows"][0]["across"]["unexpected"] = json!(true);
    reject(
        "unknown group key",
        fixture,
        "input.body.rows[0].across: unknown key `unexpected`",
    );

    let mut fixture = seed.clone();
    fixture["body"]["rows"][0]["across"]["values"][0]["unexpected"] = json!(true);
    reject(
        "unknown ref key",
        fixture,
        "input.body.rows[0].across.values[0]: unknown key `unexpected`",
    );

    let nested_f64 = |number: &str| {
        json!({
            "type": "list", "list": [{"type": "map", "map": [
                {"key": "sample", "value": {"type": "f64", "f64": number}}
            ]}]
        })
    };
    for (label, leaf, diagnostic) in [
        (
            "missing bool",
            json!({"type": "bool"}),
            "input.body.rows[0].across.values[0].value: required field `bool` must be a boolean",
        ),
        (
            "mistyped bool",
            json!({"type": "bool", "bool": "true"}),
            "input.body.rows[0].across.values[0].value: required field `bool` must be a boolean",
        ),
        (
            "missing free",
            json!({"type": "text", "text": "draft"}),
            "input.body.rows[0].across.values[0].value: required field `free` must be a boolean",
        ),
        (
            "raw CR",
            json!({"type": "enum", "enum": "line\rbreak"}),
            "input.body.rows[0].across.values[0].value: Across value must render on one line",
        ),
        (
            "raw LF",
            json!({"type": "enum", "enum": "line\nbreak"}),
            "input.body.rows[0].across.values[0].value: Across value must render on one line",
        ),
        (
            "scalar non-finite value",
            json!({"type": "f64", "f64": "NaN"}),
            "input.body.rows[0].across.values[0].value: the non-finite f64 `NaN` is refused",
        ),
        (
            "nested non-finite value",
            nested_f64("NaN"),
            "input.body.rows[0].across.values[0].value.list[0].map[0]: the non-finite f64 `NaN` is refused",
        ),
    ] {
        let mut fixture = seed.clone();
        fixture["body"]["rows"][0]["across"]["values"][0]["value"] = leaf;
        reject(label, fixture, diagnostic);
    }

    let mut finite = seed.clone();
    finite["header"]["rows"] = json!(2);
    finite["body"]["rows"] = json!([{"across": {"id": 3, "name": "sample", "values": [
        {"ref": "lane/a", "value": nested_f64("1.5")},
        {"ref": "main", "value": nested_f64("2.5")}
    ]}}]);
    witnesses.push((
        "finite list/map values",
        finite,
        Ok("#3.sample lane/a=[{sample:1.5}] main=[{sample:2.5}] !=\n"),
    ));

    let mut escaped = seed.clone();
    escaped["header"]["rows"] = json!(2);
    escaped["body"]["rows"] = json!([{"across": {"id": 3, "name": "label", "values": [
        {"ref": "lane/a", "value": {"type": "text", "text": "line\nbreak", "free": false}},
        {"ref": "main", "value": {"type": "text", "text": "fresh", "free": false}}
    ]}}]);
    witnesses.push((
        "escaped text LF",
        escaped,
        Ok("#3.label lane/a=\"line\\nbreak\" main=fresh !=\n"),
    ));

    let mut failures = Vec::new();
    for (label, fixture, expected) in witnesses {
        for (entry, loaded) in [
            ("load_value", input::load_value(&fixture)),
            ("load", input::load(&fixture.to_string())),
        ] {
            let actual = loaded.map(|input| {
                let output = render(&input);
                output.split_once('\n').expect("header line").1.to_owned()
            });
            if actual.as_deref().map_err(String::as_str) != expected {
                failures.push(format!(
                    "{label}, {entry}: expected {expected:?}, got {actual:?}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn across_free_form_table_bytes() {
    use serde_json::json;

    let columns = ["node", "name", "ref", "value"];
    let text = |value: &str| LqValue::Text {
        text: value.into(),
        free: false,
    };
    let mut typed = load_case("header-across");
    typed.header.rows = 1;
    typed.body = Body {
        shape: Shape::Table,
        columns: columns.map(String::from).to_vec(),
        rows: vec![Row::Cells(vec![
            LqValue::Node {
                id: 3,
                deleted: false,
            },
            text("status"),
            text("lane/a"),
            text("in_progress"),
        ])],
    };

    let mut fixture = cases()
        .remove("header-across")
        .expect("Across header fixture");
    fixture["header"]["rows"] = json!(1);
    fixture["body"]["columns"] = json!(columns);
    fixture["body"]["rows"] = json!([{"cells": [
        {"type": "node", "node": 3, "deleted": false},
        {"type": "text", "text": "status", "free": false},
        {"type": "text", "text": "lane/a", "free": false},
        {"type": "text", "text": "in_progress", "free": false}
    ]}]);
    let serialized = input::load_value(&fixture).expect("ordinary Table under the Across header");
    let expected = concat!(
        "branch: lane/u06-across | rev 1203 | across lane/u06-a c1a2b3c4, lane/u06-b d5e6f708 | 1 row\n",
        "node  name    ref     value\n",
        "#3    status  lane/a  in_progress\n",
    );
    assert_rendered_text("Across projection, typed", &render(&typed), expected);
    assert_rendered_text(
        "Across projection, serialized",
        &render(&serialized),
        expected,
    );
}

fn supplied_across_group<const N: usize>(
    id: u64,
    name: &str,
    values: [(&str, LqValue); N],
) -> AcrossGroup {
    AcrossGroup {
        id,
        name: name.into(),
        values: values
            .into_iter()
            .map(|(ref_name, value)| AcrossValue {
                ref_name: ref_name.into(),
                value,
            })
            .collect(),
    }
}

#[test]
fn across_typed_and_serialized_share_golden() {
    let text = |text: &str, free| LqValue::Text {
        text: text.into(),
        free,
    };
    let exists = supplied_across_group(
        3,
        "exists",
        [
            ("lane/a", LqValue::Absent),
            ("lane/b", LqValue::Bool(true)),
            ("main", LqValue::Bool(true)),
        ],
    );
    let label = supplied_across_group(
        3,
        "label",
        [
            ("lane/a", text("draft", false)),
            ("lane/b", text("fresh", false)),
            ("main", text("fresh", false)),
        ],
    );
    let title = supplied_across_group(
        12,
        "title",
        [
            ("lane/a", text("draft", true)),
            ("lane/b", text("fresh", true)),
            ("main", text("fresh", true)),
        ],
    );
    let mut typed = Input {
        header: Header {
            descriptor: Some(input::Descriptor::Across {
                pairs: [
                    ("main", "c12345678"),
                    ("lane/a", "ca1a2b3c4"),
                    ("lane/b", "cd5e6f708"),
                ]
                .into_iter()
                .map(|(name, c8)| (name.into(), c8.into()))
                .collect(),
            }),
            ..Header::base("main", 1203, None, 9)
        },
        reads: Vec::new(),
        body: Body::across_result(vec![exists.clone(), label, title]).expect("typed Across"),
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: false,
            diagnostics: Vec::new(),
        },
    };
    let fixture = &cases()["shape-across-named"];
    let from_value = input::load_value(fixture).expect("Across via load_value");
    let from_text = input::load(&fixture.to_string()).expect("Across via load");
    let golden = golden_text("shape-across-named");
    assert_eq!(typed, from_value);
    assert_eq!(typed, from_text);
    for (label, input) in [
        ("typed", &typed),
        ("load_value", &from_value),
        ("load", &from_text),
    ] {
        assert_rendered_text(label, &render(input), &golden);
    }
    assert_eq!(
        header::part_counts(&typed.header),
        PartCounts {
            base: 32,
            files: 0,
            extras: 60,
            continuation: 0
        }
    );
    assert!(typed.body.columns.is_empty());
    assert!(typed.body.rows.is_empty());
    assert_eq!(render_table(&typed.body), "");
    typed.body.columns.push("unused".into());
    typed.body.rows.push(Row::Cells(vec![LqValue::Int(1)]));
    assert_eq!(render_table(&typed.body), "");
    assert_rendered_text(
        "typed with generic columns and rows",
        &render(&typed),
        &golden,
    );

    let empty = Body::across_result(Vec::new()).expect("empty Across");
    assert_eq!(render_body(&empty), "");
    assert_eq!(
        Body::across_result(vec![exists.clone(), exists]).expect_err("duplicate Across group"),
        "input.body.rows[1].across: duplicate Across group",
    );
    let nested_f64 = |number| {
        LqValue::List(vec![LqValue::Map(vec![(
            "sample".into(),
            LqValue::F64(number),
        )])])
    };
    let sample =
        |first| supplied_across_group(3, "sample", [("lane/a", first), ("main", nested_f64(2.5))]);
    let finite =
        Body::across_result(vec![sample(nested_f64(1.5))]).expect("finite list/map values");
    assert_eq!(
        render_body(&finite),
        "#3.sample lane/a=[{sample:1.5}] main=[{sample:2.5}] !=\n"
    );
    for bad in [LqValue::F64(f64::NAN), nested_f64(f64::INFINITY)] {
        assert_eq!(
            Body::across_result(vec![sample(bad)]).expect_err("typed non-finite value"),
            "input.body.rows[0].across.values[0].value: Across value contains a non-finite f64",
        );
    }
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

fn asof_task_input() -> Input {
    Input {
        header: Header::base(
            "main",
            101,
            Some(View::AsOf {
                revspec: "s101".to_owned(),
            }),
            1,
        ),
        reads: Vec::new(),
        body: Body {
            shape: Shape::Node,
            columns: vec!["t".to_owned()],
            rows: vec![Row::Node(Box::new(NodeRow {
                id: 51,
                kind: "task".to_owned(),
                status: "open".to_owned(),
                priority: Some(1),
                severity: None,
                f_kind: None,
                round: None,
                local_id: None,
                criticality: None,
                authority: None,
                title: "Check the sample".to_owned(),
                keys: vec![
                    ("parent".to_owned(), "#9".to_owned()),
                    ("children".to_owned(), "0/1".to_owned()),
                ],
                extras: Vec::new(),
                flags: Vec::new(),
                tombstone: None,
                depth: 0,
            }))],
        },
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: false,
            diagnostics: Vec::new(),
        },
    }
}

#[test]
fn shape_node_asof_omits_populated_children() {
    let mut tip = asof_task_input();
    tip.header.view = None;
    assert_rendered_text(
        "tip keeps populated children",
        &render_for_read(&tip, false),
        concat!(
            "branch: main | rev 101 | 1 row\n",
            "#51 task open P1 \"Check the sample\" parent:#9 children:0/1\n",
        ),
    );

    let past = asof_task_input();
    assert_rendered_text(
        "plain as-of omits populated children",
        &render_for_read(&past, false),
        concat!(
            "branch: main | rev 101 | as-of (USE s101) | 1 row\n",
            "#51 task open P1 \"Check the sample\" parent:#9\n",
        ),
    );
}

#[test]
fn shape_node_asof_omits_populated_children_with_recompute_report() {
    let mut past = asof_task_input();
    past.header.recompute = Some(Recompute::Replayed { nodes: 2, ops: 3 });
    assert_rendered_text(
        "plain as-of with report omits populated children",
        &render_for_read(&past, false),
        concat!(
            "branch: main | rev 101 | as-of (USE s101) | 1 row",
            " | derived recomputed for 2 nodes (3 ops replayed)\n",
            "#51 task open P1 \"Check the sample\" parent:#9\n",
        ),
    );
}

#[test]
fn shape_node_asof_keeps_requested_children() {
    let past = asof_task_input();
    let expected = concat!(
        "branch: main | rev 101 | as-of (USE s101) | 1 row\n",
        "#51 task open P1 \"Check the sample\" parent:#9 children:0/1\n",
    );
    assert_rendered_text(
        "explicit recompute keeps populated children",
        &render_for_read(&past, true),
        expected,
    );
    assert_rendered_text(
        "legacy as-of keeps populated children",
        &render(&past),
        expected,
    );
}

#[test]
fn shape_node_asof_keeps_projected_children() {
    let mut past = asof_task_input();
    past.body.shape = Shape::NodeWithExtras;
    past.body.columns = vec![
        "t".to_owned(),
        "children_done".to_owned(),
        "children_total".to_owned(),
    ];
    let [Row::Node(node)] = past.body.rows.as_mut_slice() else {
        panic!("one task node");
    };
    node.keys = vec![("parent".to_owned(), "#9".to_owned())];
    node.extras = vec![
        ("children_done".to_owned(), LqValue::Int(0)),
        ("children_total".to_owned(), LqValue::Int(1)),
    ];
    assert_rendered_text(
        "plain as-of keeps projected child counts",
        &render_for_read(&past, false),
        concat!(
            "branch: main | rev 101 | as-of (USE s101) | 1 row\n",
            "#51 task open P1 \"Check the sample\" parent:#9 children_done=0 children_total=1\n",
        ),
    );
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
fn shape_loop_positive() {
    check_case("shape-loop-positive");
}

#[test]
fn shape_loop_zero() {
    check_case("shape-loop-zero");
}

const LOOP_COLUMNS: [&str; 5] = ["round", "raised", "confirmed", "refuted", "blocking"];
const LOOP_POSITIVE_ROWS: [[i64; 5]; 2] = [[2, 9, 5, 1, 3], [7, 6, 4, 2, 1]];
const LOOP_ZERO_ROWS: [[i64; 5]; 2] = [[3, 9, 6, 2, 4], [12, 8, 3, 2, 0]];
const LOOP_POSITIVE_SUFFIX: &str = "confirmed blockers in round 7: 1 -> continue\n";

fn loop_columns() -> Vec<String> {
    LOOP_COLUMNS.map(String::from).to_vec()
}

fn loop_rows(rounds: [[i64; 5]; 2]) -> Vec<Row> {
    rounds
        .into_iter()
        .map(|cells| Row::Cells(cells.map(LqValue::Int).to_vec()))
        .collect()
}

fn typed_loop(seq: u64, rounds: [[i64; 5]; 2]) -> Input {
    Input {
        header: Header::base("lane/loop", seq, None, 2),
        reads: Vec::new(),
        body: Body::loop_result(loop_columns(), loop_rows(rounds)).expect("resolved Loop facts"),
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: false,
            diagnostics: Vec::new(),
        },
    }
}

#[test]
fn loop_typed_input_matches_goldens() {
    let fixtures = cases();
    for (id, seq, rounds) in [
        ("shape-loop-positive", 1304, LOOP_POSITIVE_ROWS),
        ("shape-loop-zero", 1305, LOOP_ZERO_ROWS),
    ] {
        let typed = typed_loop(seq, rounds);
        assert_rendered_text(id, &render(&typed), &golden_text(id));

        let fixture = &fixtures[id];
        let from_text = input::load(&fixture.to_string()).expect("serialized Loop loads");
        let from_value = input::load_value(fixture).expect("decoded Loop loads");
        assert_eq!(from_text, from_value);
        assert_eq!(from_value, typed);
    }
}

#[test]
fn loop_typed_table_and_outcome_stay_together() {
    let mut typed = typed_loop(1304, LOOP_POSITIVE_ROWS);
    let golden = golden_text("shape-loop-positive");
    let table = golden
        .strip_suffix(LOOP_POSITIVE_SUFFIX)
        .expect("Loop summary");
    let table_body = table.split_once('\n').expect("header and table").1;
    assert_rendered_text("typed Loop", &render(&typed), &golden);

    typed.body.columns = loop_columns();
    typed.body.rows = loop_rows(LOOP_ZERO_ROWS);
    assert_rendered_text("typed Loop with outer rows", &render(&typed), &golden);
    assert_rendered_text(
        "standalone typed Loop table",
        &moirai_lqbench::shape::render_table(&typed.body),
        table_body,
    );

    typed.body.rows.clear();
    assert_rendered_text(
        "typed Loop with cleared outer rows",
        &render(&typed),
        &golden,
    );
    assert_rendered_text(
        "standalone typed Loop table with cleared outer rows",
        &moirai_lqbench::shape::render_table(&typed.body),
        table_body,
    );
}

fn positive_loop_fixture() -> Value {
    cases()
        .remove("shape-loop-positive")
        .expect("positive Loop fixture")
}

fn assert_loop_error_path(fixture: &Value, path: &str) {
    let error = input::load_value(fixture).expect_err("malformed Loop is refused");
    assert_eq!(
        error.split_once(": ").map(|(actual, _)| actual),
        Some(path),
        "{error}"
    );
}

#[test]
fn loop_rejects_wrong_columns() {
    let mut fixture = positive_loop_fixture();
    fixture["body"]["columns"]
        .as_array_mut()
        .expect("columns")
        .swap(1, 2);
    assert_loop_error_path(&fixture, "input.body.columns");
}

#[test]
fn loop_rejects_empty_rows() {
    let mut fixture = positive_loop_fixture();
    fixture["body"]["rows"] = serde_json::json!([]);
    assert_loop_error_path(&fixture, "input.body.rows");
}

#[test]
fn loop_rejects_non_cell_row() {
    let mut fixture = positive_loop_fixture();
    fixture["body"]["rows"][0] = cases()["shape-tree"]["body"]["rows"][0].clone();
    assert_loop_error_path(&fixture, "input.body.rows[0]");
}

#[test]
fn loop_rejects_wrong_cell_count() {
    let mut fixture = positive_loop_fixture();
    fixture["body"]["rows"][1]["cells"]
        .as_array_mut()
        .expect("cells")
        .pop();
    assert_loop_error_path(&fixture, "input.body.rows[1].cells");
}

#[test]
fn loop_rejects_absent_round() {
    let mut fixture = positive_loop_fixture();
    fixture["body"]["rows"][1]["cells"][0] = serde_json::json!({"type": "absent"});
    assert_loop_error_path(&fixture, "input.body.rows[1].cells[0]");
}

#[test]
fn loop_rejects_negative_blocking() {
    let mut fixture = positive_loop_fixture();
    fixture["body"]["rows"][1]["cells"][4]["int"] = serde_json::json!(-1);
    assert_loop_error_path(&fixture, "input.body.rows[1].cells[4]");
}

#[test]
fn loop_rejects_noninteger_blocking() {
    let mut fixture = positive_loop_fixture();
    fixture["body"]["rows"][1]["cells"][4] = serde_json::json!({"type": "bool", "bool": true});
    assert_loop_error_path(&fixture, "input.body.rows[1].cells[4]");
}

#[test]
fn loop_keeps_generic_decode_and_table_routes() {
    let fixture = positive_loop_fixture();
    let mut table = fixture.clone();
    table["body"]["shape"] = serde_json::json!("table");
    let mut table = input::load_value(&table).expect("generic Table with Loop headings");
    assert_eq!(table.body.shape, Shape::Table);
    let golden = golden_text("shape-loop-positive");
    let table_text = golden
        .strip_suffix(LOOP_POSITIVE_SUFFIX)
        .expect("Loop summary");
    assert_rendered_text(
        "generic Table with Loop headings",
        &render(&table),
        table_text,
    );
    table.body.rows.clear();
    let header_and_columns = table_text.split_inclusive('\n').take(2).collect::<String>();
    assert_rendered_text(
        "generic Table with cleared rows",
        &render(&table),
        &header_and_columns,
    );

    let mut missing = fixture.clone();
    missing["body"]
        .as_object_mut()
        .expect("body")
        .remove("rows");
    let error = input::load_value(&missing).expect_err("required rows are refused");
    assert_eq!(error, "input.body: required field `rows` must be an array");

    let mut unknown = fixture.clone();
    unknown["body"]["unexpected"] = Value::Null;
    let error = input::load_value(&unknown).expect_err("unknown body key is refused");
    assert_eq!(error, "input.body: unknown key `unexpected`");

    let mut mistyped = fixture;
    mistyped["body"]["rows"][1]["cells"][4]["int"] = serde_json::json!("1");
    assert_loop_error_path(&mistyped, "input.body.rows[1].cells[4]");
}

#[test]
fn shape_links_unverified() {
    check_case("shape-links-unverified");
}

#[test]
fn shape_links_actions() {
    check_case("shape-links-actions");
}

#[test]
fn shape_links_named() {
    check_case("shape-links-named");
}

fn supplied_link(
    handle: LinksHandle,
    state: LinksState,
    path: &str,
    resolved_path: Option<&str>,
    parts: &[(u64, &str)],
    action: Option<LinksAction>,
) -> LinksRow {
    LinksRow {
        handle,
        state,
        path: path.into(),
        resolved_path: resolved_path.map(String::from),
        parts: parts
            .iter()
            .map(|(code, text)| LinksPart {
                code: *code,
                text: (*text).into(),
            })
            .collect(),
        action,
    }
}

fn typed_links(seq: u64, source: LinksSource, rows: Vec<LinksRow>) -> Input {
    Input {
        header: Header::base("lane/links", seq, None, rows.len() as u64),
        reads: Vec::new(),
        body: Body::links_result(source, rows).expect("resolved Links facts"),
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: false,
            diagnostics: Vec::new(),
        },
    }
}

fn typed_links_unverified() -> Vec<LinksRow> {
    [
        (453, "notes/focus.md", 53, "budget"),
        (454, "notes/cloud.md", 54, "cloud-only"),
        (455, "notes/history.md", 55, "commit not in this repository"),
        (
            457,
            "notes/owner.md",
            57,
            "git: moirai links sync | moirai check",
        ),
        (458, "notes/size.md", 58, "size"),
        (459, "notes/closed.md", 59, "unreadable"),
        (460, "notes/root.md", 60, "unmapped root"),
        (461, "notes/digest.md", 61, "oid algorithm differs"),
    ]
    .into_iter()
    .map(|(id, path, code, detail)| {
        supplied_link(
            LinksHandle::File(id),
            LinksState::Unverified,
            path,
            None,
            &[(code, detail)],
            None,
        )
    })
    .collect()
}

fn typed_links_actions() -> Vec<LinksRow> {
    let repeated = "x".repeat(117);
    vec![
        supplied_link(
            LinksHandle::File(481),
            LinksState::Replaced,
            "notes/a.md",
            Some("notes/a.md"),
            &[(
                34,
                "re-created with unrelated content (containment 0.03/0.08)",
            )],
            Some(LinksAction::Evidence),
        ),
        supplied_link(
            LinksHandle::File(482),
            LinksState::Ok,
            "notes/base.md",
            None,
            &[
                (68, "accepted guess c0123abcd"),
                (69, "confirm: moirai links fix 482 --confirm"),
            ],
            Some(LinksAction::ConfirmFile { id: 482 }),
        ),
        supplied_link(
            LinksHandle::Anchor(483),
            LinksState::StaleAnchor,
            &format!("{repeated}aaaa"),
            Some(&format!("{repeated}bbbb")),
            &[(62, "edited 0.84"), (66, "was: \"ready\"")],
            Some(LinksAction::Evidence),
        ),
    ]
}

fn typed_links_named() -> Vec<LinksRow> {
    vec![
        supplied_link(
            LinksHandle::Anchor(491),
            LinksState::Unverified,
            "notes/old.md",
            Some("notes/new draft.md"),
            &[(58, "size"), (67, "text-unavailable")],
            None,
        ),
        supplied_link(
            LinksHandle::Anchor(492),
            LinksState::StaleAnchor,
            "notes/outline.md::heading",
            None,
            &[(62, "edited 0.81")],
            Some(LinksAction::Evidence),
        ),
    ]
}

#[test]
fn links_empty_and_settle_only_bytes() {
    let mut fixtures = cases();
    let mut plain = fixtures["shape-links-actions"].clone();
    plain["body"]["rows"] = serde_json::json!([
        {"link": {"handle": {"kind":"file","id":484}, "state":"ok", "path":"notes/plain.md", "parts":[]}}
    ]);
    let mut sync = plain.clone();
    sync["body"]["rows"][0]["link"]["action"] = serde_json::json!({"kind":"sync"});
    let mut settle = fixtures
        .remove("shape-links-actions")
        .expect("Links actions fixture");
    settle["body"]["rows"]
        .as_array_mut()
        .expect("rows")
        .retain(|row| row["link"]["handle"]["id"] == 482);
    let mut empty = plain.clone();
    empty["body"]["rows"] = serde_json::json!([]);
    let body_text = |fixture| {
        let input = input::load_value(fixture).expect("resolved Links body loads");
        moirai_lqbench::shape::render_body(&input.body)
    };
    assert_eq!(
        [
            body_text(&plain),
            body_text(&sync),
            body_text(&settle),
            body_text(&empty)
        ],
        [
            "#484  ok                    notes/plain.md  \n",
            "#484  ok                    notes/plain.md   | moirai links sync\n",
            "#482  ok                    notes/base.md  accepted guess c0123abcd | confirm: moirai links fix 482 --confirm | moirai links fix 482 --confirm\n",
            "",
        ]
    );
}

#[test]
fn links_typed_no_tree_check_text() {
    let row = supplied_link(
        LinksHandle::Anchor(456),
        LinksState::Unverified,
        "notes/binding.md",
        None,
        &[(56, "no tree")],
        None,
    );
    let mut witness = typed_links(1414, LinksSource::NoTreeVerb, vec![row]);
    witness.header = Header::base("main", 1414, Some(View::Live), 1);
    witness.header.files = Files::Unbound;
    let want = concat!(
        "branch: main | rev 1414 | live | 1 row | files: no tree bound\n",
        "a456  unverified            notes/binding.md  no tree\n",
    );
    assert_rendered_text("typed no-tree Links witness", &render(&witness), want);
}

#[test]
fn links_typed_loader_parity_and_seal() {
    let fixtures = cases();
    for (id, seq, source, rows) in [
        (
            "shape-links-unverified",
            1411,
            LinksSource::Standalone,
            typed_links_unverified(),
        ),
        (
            "shape-links-actions",
            1412,
            LinksSource::Standalone,
            typed_links_actions(),
        ),
        (
            "shape-links-named",
            1413,
            LinksSource::NamedBroken,
            typed_links_named(),
        ),
    ] {
        let want = golden_text(id);
        let mut typed = typed_links(seq, source, rows);
        assert_rendered_text(id, &render(&typed), &want);
        let from_text = input::load(&fixtures[id].to_string()).expect("serialized Links loads");
        let from_value = input::load_value(&fixtures[id]).expect("decoded Links loads");
        assert_rendered_text(id, &render(&from_text), &want);
        assert_rendered_text(id, &render(&from_value), &want);
        assert_eq!(typed, from_text);
        assert_eq!(typed, from_value);

        let table = Body {
            shape: Shape::Table,
            columns: vec!["projection".into()],
            rows: vec![Row::Cells(vec![LqValue::Int(99)])],
        };
        typed.body.columns = table.columns.clone();
        typed.body.rows = table.rows.clone();
        assert_rendered_text(id, &render(&typed), &want);
        assert_eq!(moirai_lqbench::shape::render_table(&typed.body), "");
        assert_eq!(
            moirai_lqbench::shape::render_table(&table),
            "projection\n99\n"
        );
        typed.body.columns.clear();
        typed.body.rows.clear();
        assert_rendered_text(id, &render(&typed), &want);
        assert_eq!(moirai_lqbench::shape::render_table(&typed.body), "");
    }
}

fn links_document(source: &str, row: Value) -> Value {
    serde_json::json!({
        "header": {"branch":"lane/links", "rev":{"kind":"seq", "seq":1411}, "rows":1},
        "reads": [],
        "body": {"shape":"links", "source":source, "columns":[], "rows":[{"link":row}]},
        "footer": {"live_page":false, "duplicate_rows":0, "diagnostics":[]}
    })
}

fn links_row_fixture(fixture: &str, index: usize) -> Value {
    cases()[fixture]["body"]["rows"][index]["link"].clone()
}

fn record_links_refusal(
    failures: &mut Vec<String>,
    label: &str,
    expected_path: &str,
    error_fragment: &str,
    outcome: input::LoadResult<Body>,
) {
    match outcome {
        Err(error)
            if error.split_once(": ").map(|(path, _)| path) == Some(expected_path)
                && error.contains(error_fragment) => {}
        Err(error) => failures.push(format!(
            "{label}: expected {expected_path} {error_fragment}, got {error}"
        )),
        Ok(body) => {
            let admitted = match body.shape {
                Shape::Links(_) => "Links",
                Shape::Table if body.columns.is_empty() && body.rows.is_empty() => "empty Table",
                _ => "another shape",
            };
            failures.push(format!(
                "{label}: expected {expected_path}, got Ok({admitted})"
            ));
        }
    }
}

#[test]
fn links_keeps_literal_unicode_in_quoted_details() {
    const PART_TEXT_PATH: &str = "input.body.rows[0].link.parts[1].text";
    let mut failures = Vec::new();
    for (name, scalar) in [
        ("U+0081", '\u{0081}'),
        ("U+2028", '\u{2028}'),
        ("U+2029", '\u{2029}'),
        ("ASCII LF", '\n'),
    ] {
        let detail = format!("was: \"x{scalar}y\"");
        let row = supplied_link(
            LinksHandle::Anchor(493),
            LinksState::StaleAnchor,
            "notes/quote.md",
            None,
            &[(62, "edited 0.84"), (66, &detail)],
            None,
        );
        let typed = Body::links_result(LinksSource::NamedBroken, vec![row]).map(|body| Input {
            header: Header::base("lane/links", 1411, None, 1),
            reads: Vec::new(),
            body,
            footer: Footer {
                live_page: false,
                duplicate_rows: 0,
                bodies_dropped: false,
                diagnostics: Vec::new(),
            },
        });

        let document = links_document(
            "named-links-broken",
            serde_json::json!({
                "handle": {"kind":"anchor", "id":493},
                "state": "stale-anchor",
                "path": "notes/quote.md",
                "parts": [{"code":62, "text":"edited 0.84"}, {"code":66, "text":detail}],
            }),
        );
        let serialized = document.to_string();
        let routes = [
            ("typed", typed),
            ("load_value", input::load_value(&document)),
            ("load", input::load(&serialized)),
        ];

        if scalar == '\n' {
            for (route, outcome) in routes {
                record_links_refusal(
                    &mut failures,
                    &format!("{name} via {route}"),
                    PART_TEXT_PATH,
                    "expected nonempty single-line detail",
                    outcome.map(|input| input.body),
                );
            }
            continue;
        }

        assert!(
            serialized.contains(scalar),
            "{name} stays literal in JSON text"
        );
        let expected = format!(
            "branch: lane/links | rev 1411 | 1 row\na493  stale-anchor          notes/quote.md  edited 0.84 | was: \"x{scalar}y\"\n"
        );
        for (route, outcome) in routes {
            match outcome {
                Ok(input) => {
                    let actual = render(&input);
                    if actual != expected {
                        failures.push(format!(
                            "{name} via {route}: expected {expected:?}, got {actual:?}"
                        ));
                    }
                }
                Err(error) => failures.push(format!("{name} via {route}: {error}")),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn links_rejects_malformed_display_input() {
    const ROW_PATH: &str = "input.body.rows[0].link";
    let mut failures = Vec::new();
    let standalone = "standalone-links";
    let named = "named-links-broken";
    let replaced = links_row_fixture("shape-links-actions", 0);
    let plain = links_row_fixture("shape-links-actions", 1);
    let unverified = links_row_fixture("shape-links-named", 0);
    let mut headings = links_document(standalone, replaced.clone());
    headings["body"]["columns"] = serde_json::json!(["unexpected"]);
    record_links_refusal(
        &mut failures,
        "nonempty columns",
        "input.body.columns",
        "",
        input::load_value(&headings).map(|value| value.body),
    );
    headings["body"]["columns"] = serde_json::json!([42]);
    record_links_refusal(
        &mut failures,
        "mistyped column",
        "input.body.columns[0]",
        "",
        input::load_value(&headings).map(|value| value.body),
    );

    let mut named_ok = plain.clone();
    named_ok["handle"]["kind"] = serde_json::json!("anchor");
    let mut typed_ok = typed_links_actions().remove(1);
    typed_ok.handle = LinksHandle::Anchor(482);

    let mut invalid_code = replaced.clone();
    invalid_code["parts"]
        .as_array_mut()
        .expect("parts")
        .push(serde_json::json!({"code":70,"text":"pattern"}));
    let mut typed_invalid_code = typed_links_actions().remove(0);
    typed_invalid_code.parts.push(LinksPart {
        code: 70,
        text: "pattern".into(),
    });

    let mut wrong_order = unverified.clone();
    wrong_order["parts"]
        .as_array_mut()
        .expect("parts")
        .swap(0, 1);
    let mut typed_wrong_order = typed_links_named().remove(0);
    typed_wrong_order.parts.swap(0, 1);

    let mut wrong_text = unverified.clone();
    wrong_text["parts"][0]["text"] = serde_json::json!("too large");
    let mut typed_wrong_text = typed_links_named().remove(0);
    typed_wrong_text.parts[0].text = "too large".into();

    let mut no_tree = unverified;
    no_tree["parts"][0] = serde_json::json!({"code":56,"text":"no tree"});
    let mut typed_no_tree = typed_links_named().remove(0);
    typed_no_tree.parts[0] = LinksPart {
        code: 56,
        text: "no tree".into(),
    };

    let mut split_git = links_row_fixture("shape-links-unverified", 3);
    split_git["parts"] = serde_json::json!([
        {"code":57,"text":"git: moirai links sync"},
        {"code":57,"text":"moirai check"}
    ]);
    let mut typed_split_git = typed_links_unverified().remove(3);
    typed_split_git.parts = vec![
        LinksPart {
            code: 57,
            text: "git: moirai links sync".into(),
        },
        LinksPart {
            code: 57,
            text: "moirai check".into(),
        },
    ];

    for (label, route, source, serialized, typed, suffix) in [
        (
            "named file",
            named,
            LinksSource::NamedBroken,
            replaced,
            typed_links_actions().remove(0),
            "handle.kind",
        ),
        (
            "named ok",
            named,
            LinksSource::NamedBroken,
            named_ok,
            typed_ok,
            "state",
        ),
        (
            "invalid code",
            standalone,
            LinksSource::Standalone,
            invalid_code,
            typed_invalid_code,
            "parts[1].code",
        ),
        (
            "wrong order",
            named,
            LinksSource::NamedBroken,
            wrong_order,
            typed_wrong_order,
            "parts[0].code",
        ),
        (
            "wrong fixed reason",
            named,
            LinksSource::NamedBroken,
            wrong_text,
            typed_wrong_text,
            "parts[0].text",
        ),
        (
            "standalone no tree",
            standalone,
            LinksSource::Standalone,
            no_tree.clone(),
            typed_no_tree.clone(),
            "parts[0].code",
        ),
        (
            "named no tree",
            named,
            LinksSource::NamedBroken,
            no_tree,
            typed_no_tree,
            "parts[0].code",
        ),
        (
            "split git detail",
            standalone,
            LinksSource::Standalone,
            split_git,
            typed_split_git,
            "parts[0].text",
        ),
    ] {
        let path = format!("{ROW_PATH}.{suffix}");
        record_links_refusal(
            &mut failures,
            &format!("serialized {label}"),
            &path,
            "",
            input::load_value(&links_document(route, serialized)).map(|value| value.body),
        );
        record_links_refusal(
            &mut failures,
            &format!("typed {label}"),
            &path,
            "",
            Body::links_result(source, vec![typed]),
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn links_rejects_unadmitted_action_encoding() {
    use serde_json::json;

    const ACTION_PATH: &str = "input.body.rows[0].link.action";
    let standalone = links_row_fixture("shape-links-unverified", 0);
    let named = links_row_fixture("shape-links-named", 0);
    let mut failures = Vec::new();
    let cases = [
        (
            "legacy settle",
            json!({"kind":"settle","command":"moirai links fix 482 --accept --expect c0123abcd"}),
            ".kind",
            "",
        ),
        ("unknown kind", json!({"kind":"other"}), ".kind", ""),
        (
            "extra evidence key",
            json!({"kind":"evidence","id":481}),
            "",
            "unknown key",
        ),
        (
            "extra sync key",
            json!({"kind":"sync","id":481}),
            "",
            "unknown key",
        ),
        (
            "missing confirm ID",
            json!({"kind":"confirm-file"}),
            ".id",
            "",
        ),
        (
            "negative confirm ID",
            json!({"kind":"confirm-file","id":-1}),
            ".id",
            "",
        ),
        (
            "quoted confirm ID",
            json!({"kind":"confirm-file","id":"481"}),
            ".id",
            "",
        ),
        (
            "path confirm ID",
            json!({"kind":"confirm-file","id":"notes/a.md"}),
            ".id",
            "",
        ),
        (
            "extra confirm option",
            json!({"kind":"confirm-file","id":481,"options":[]}),
            "",
            "unknown key",
        ),
    ];
    for (source, row) in [
        ("standalone-links", standalone.clone()),
        ("named-links-broken", named),
    ] {
        for (label, action, suffix, reason) in &cases {
            let mut row = row.clone();
            row["action"] = action.clone();
            record_links_refusal(
                &mut failures,
                &format!("{source} {label}"),
                &format!("{ACTION_PATH}{suffix}"),
                reason,
                input::load_value(&links_document(source, row)).map(|value| value.body),
            );
        }
    }
    let valid = links_document("standalone-links", standalone);
    let mut missing_source = valid.clone();
    missing_source["body"]
        .as_object_mut()
        .expect("body")
        .remove("source");
    let mut extra_body = valid.clone();
    extra_body["body"]["extra"] = Value::Null;
    let mut missing_parts = valid.clone();
    missing_parts["body"]["rows"][0]["link"]
        .as_object_mut()
        .expect("link")
        .remove("parts");
    let mut extra_link = valid.clone();
    extra_link["body"]["rows"][0]["link"]["extra"] = Value::Null;
    let mut wrong_tag = valid;
    wrong_tag["body"]["rows"][0] = json!({"cells":[]});
    for (label, fixture, path, reason) in [
        (
            "missing source",
            missing_source,
            "input.body",
            "required field",
        ),
        ("extra body key", extra_body, "input.body", "unknown key"),
        (
            "missing parts",
            missing_parts,
            "input.body.rows[0].link",
            "required field",
        ),
        (
            "extra link key",
            extra_link,
            "input.body.rows[0].link",
            "unknown key",
        ),
        (
            "wrong row tag",
            wrong_tag,
            "input.body.rows[0]",
            "unknown key",
        ),
    ] {
        record_links_refusal(
            &mut failures,
            label,
            path,
            reason,
            input::load_value(&fixture).map(|value| value.body),
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn shape_changes() {
    check_case("shape-changes");
}

#[test]
fn shape_delta() {
    check_case("shape-delta");
}

fn supplied_change(
    seq: i64,
    reference: &str,
    id: u64,
    op: &str,
    aspect: &str,
    name: Option<&str>,
    actor: &str,
) -> ChangeRow {
    ChangeRow {
        seq,
        reference: reference.into(),
        id,
        op: op.into(),
        aspect: aspect.into(),
        name: name.map(String::from),
        actor: actor.into(),
    }
}

fn typed_changes(seq: u64, rows: Vec<ChangeRow>) -> Input {
    Input {
        header: Header::base("lane/report", seq, None, rows.len() as u64),
        reads: Vec::new(),
        body: Body::changes_result(rows),
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: false,
            diagnostics: Vec::new(),
        },
    }
}

fn record_changes_text(failures: &mut Vec<String>, label: &str, actual: &str, expected: &str) {
    if actual != expected {
        failures.push(format!("{label}: expected {expected:?}, got {actual:?}"));
    }
}

fn record_changes_render(
    failures: &mut Vec<String>,
    label: &str,
    input: input::LoadResult<Input>,
    expected: &str,
) {
    match input {
        Ok(input) => record_changes_text(failures, label, &render(&input), expected),
        Err(error) => failures.push(format!("{label}: {error}")),
    }
}

#[test]
fn changes_typed_and_serialized_share_goldens() {
    let changes = typed_changes(
        1508,
        vec![
            supplied_change(1501, "main", 71, "synthetic-op", "status", None, "dev#2"),
            supplied_change(
                1502,
                "lane/notes",
                72,
                "+",
                "field",
                Some("estimate"),
                "dev#4",
            ),
        ],
    );
    let delta = typed_changes(
        1509,
        vec![
            supplied_change(
                1503,
                "lane/notes",
                73,
                "~",
                "status",
                Some("status"),
                "dev#6",
            ),
            supplied_change(
                1504,
                "lane/notes",
                74,
                "-",
                "field",
                Some("draft note"),
                "dev#6",
            ),
            supplied_change(1505, "lane/notes", 75, "~", "field", Some(""), "dev#2"),
        ],
    );
    let table = Body {
        shape: Shape::Table,
        columns: vec!["projection".into()],
        rows: vec![Row::Cells(vec![LqValue::Int(99)])],
    };
    let fixtures = cases();
    let mut failures = Vec::new();
    for (id, mut typed) in [("shape-changes", changes), ("shape-delta", delta)] {
        let expected = golden_text(id);
        record_changes_text(
            &mut failures,
            &format!("{id} typed"),
            &render(&typed),
            &expected,
        );
        record_changes_text(
            &mut failures,
            &format!("{id} typed reader"),
            &render_for_read(&typed, false),
            &expected,
        );
        record_changes_render(
            &mut failures,
            &format!("{id} load_value"),
            input::load_value(&fixtures[id]),
            &expected,
        );
        record_changes_render(
            &mut failures,
            &format!("{id} load"),
            input::load(&fixtures[id].to_string()),
            &expected,
        );

        typed.body.columns = table.columns.clone();
        typed.body.rows = table.rows.clone();
        record_changes_text(
            &mut failures,
            &format!("{id} mutated outer fields"),
            &render(&typed),
            &expected,
        );
        record_changes_text(
            &mut failures,
            &format!("{id} table projection with outer fields"),
            &moirai_lqbench::shape::render_table(&typed.body),
            "",
        );
        typed.body.columns.clear();
        typed.body.rows.clear();
        record_changes_text(
            &mut failures,
            &format!("{id} cleared outer fields"),
            &render(&typed),
            &expected,
        );
        record_changes_text(
            &mut failures,
            &format!("{id} table projection without outer fields"),
            &moirai_lqbench::shape::render_table(&typed.body),
            "",
        );
    }

    let mut omitted = fixtures["shape-changes"].clone();
    assert_eq!(
        omitted["body"]["rows"][0]["change"]
            .as_object_mut()
            .expect("change")
            .remove("name"),
        Some(Value::Null)
    );
    let expected = golden_text("shape-changes");
    record_changes_render(
        &mut failures,
        "omitted name via load_value",
        input::load_value(&omitted),
        &expected,
    );
    record_changes_render(
        &mut failures,
        "omitted name via load",
        input::load(&omitted.to_string()),
        &expected,
    );

    let empty = typed_changes(1510, Vec::new());
    record_changes_text(
        &mut failures,
        "empty Changes",
        &render(&empty),
        "branch: lane/report | rev 1510 | 0 rows\n",
    );
    let mut ordinary = typed_changes(1511, Vec::new());
    ordinary.header.rows = 1;
    ordinary.body = table;
    record_changes_text(
        &mut failures,
        "ordinary Table",
        &render(&ordinary),
        "branch: lane/report | rev 1511 | 1 row\nprojection\n99\n",
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn changes_rejects_malformed_display_input() {
    let mut valid = cases().remove("shape-changes").expect("Changes fixture");
    let rows = valid["body"]["rows"].as_array_mut().expect("Changes rows");
    rows.remove(0);
    valid["header"]["rows"] = serde_json::json!(1);
    assert!(
        input::load_value(&valid).is_ok(),
        "the negative seed row loads"
    );

    let mut columns = valid.clone();
    columns["body"]["columns"] = serde_json::json!(["unexpected"]);
    let mut wrapper = valid.clone();
    wrapper["body"]["rows"][0] = serde_json::json!({"cells":[]});
    let mut op = valid.clone();
    op["body"]["rows"][0]["change"]
        .as_object_mut()
        .expect("change")
        .remove("op");
    let mut name = valid;
    name["body"]["rows"][0]["change"]["name"] = Value::Bool(true);

    let mut actual = Vec::new();
    let mut expected = Vec::new();
    for (label, fixture, diagnostic) in [
        (
            "nonempty columns",
            columns,
            "input.body.columns: must be empty for changes",
        ),
        (
            "wrong wrapper",
            wrapper,
            "input.body.rows[0]: unknown key `cells`",
        ),
        (
            "missing op",
            op,
            "input.body.rows[0].change: required field `op` must be a string",
        ),
        (
            "mistyped name",
            name,
            "input.body.rows[0].change: field `name` must be a string or null",
        ),
    ] {
        actual.push((label, input::load_value(&fixture).map(|_| ())));
        expected.push((label, Err(diagnostic.to_string())));
    }
    assert_eq!(actual, expected);
}

#[test]
fn shape_blockers_resolved_extras() {
    check_case("shape-blockers-resolved-extras");
}

#[test]
fn shape_blockers_flagged() {
    check_case("shape-blockers-flagged");
}

fn blocker_node(id: u64, status: &str, priority: u64, title: &str, flags: Vec<Flag>) -> NodeRow {
    NodeRow {
        id,
        kind: "task".into(),
        status: status.into(),
        priority: Some(priority),
        severity: None,
        f_kind: None,
        round: None,
        local_id: None,
        criticality: None,
        authority: None,
        title: title.into(),
        keys: Vec::new(),
        extras: Vec::new(),
        flags,
        tombstone: None,
        depth: 0,
    }
}

fn resolved_blockers() -> [BlockerRow; 2] {
    [
        BlockerRow {
            node: blocker_node(301, "open", 2, "Check the cache", vec![Flag::Suspect]),
            depth: 1,
            via: None,
            reason: BlockerReason::Direct,
            flagged: false,
            elsewhere_ref: None,
        },
        BlockerRow {
            node: blocker_node(
                302,
                "in_progress",
                3,
                "Wait for review",
                vec![Flag::SettledElsewhere, Flag::Conflicted],
            ),
            depth: 2,
            via: Some(LqValue::Node {
                id: 221,
                deleted: false,
            }),
            reason: BlockerReason::Inherited,
            flagged: false,
            elsewhere_ref: Some("lane/Release+Fix".into()),
        },
    ]
}

fn flagged_blocker() -> BlockerRow {
    let mut node = blocker_node(
        303,
        "open",
        2,
        "Retired blocker",
        vec![Flag::SettledElsewhere, Flag::Conflicted, Flag::Blocked],
    );
    node.tombstone = Some(Tombstone {
        seq: 1450,
        c8: "c06a1d003".into(),
        actor: "dev#2".into(),
        reason: "removed blocker".into(),
        replacement: None,
    });
    BlockerRow {
        node,
        depth: 2,
        via: Some(LqValue::Node {
            id: 222,
            deleted: false,
        }),
        reason: BlockerReason::Direct,
        flagged: true,
        elsewhere_ref: None,
    }
}

fn typed_blockers(seq: u64, rows: Vec<BlockerRow>) -> Input {
    Input {
        header: Header::base("lane/blockers", seq, None, rows.len() as u64),
        reads: Vec::new(),
        body: Body::blockers_result(rows).expect("resolved Blockers facts"),
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: false,
            diagnostics: Vec::new(),
        },
    }
}

fn record_blockers_text(failures: &mut Vec<String>, label: &str, actual: &str, expected: &str) {
    if actual != expected {
        failures.push(format!("{label}: expected {expected:?}, got {actual:?}"));
    }
}

fn record_blockers_render(
    failures: &mut Vec<String>,
    label: &str,
    value: input::LoadResult<Input>,
    expected: &str,
) {
    match value {
        Ok(input) => record_blockers_text(failures, label, &render(&input), expected),
        Err(error) => failures.push(format!("{label}: {error}")),
    }
}

#[test]
fn blockers_typed_and_serialized_share_goldens() {
    fn require_eq<T: Eq>() {}
    require_eq::<Shape>();

    let fixtures = cases();
    let mut failures = Vec::new();
    for (id, mut typed) in [
        (
            "shape-blockers-resolved-extras",
            typed_blockers(1511, resolved_blockers().to_vec()),
        ),
        (
            "shape-blockers-flagged",
            typed_blockers(1512, vec![flagged_blocker()]),
        ),
    ] {
        let expected = golden_text(id);
        assert_eq!(typed, typed.clone());
        record_blockers_text(
            &mut failures,
            &format!("{id} typed"),
            &render(&typed),
            &expected,
        );
        record_blockers_render(
            &mut failures,
            &format!("{id} load_value"),
            input::load_value(&fixtures[id]),
            &expected,
        );
        record_blockers_render(
            &mut failures,
            &format!("{id} load"),
            input::load(&fixtures[id].to_string()),
            &expected,
        );
        typed.body.columns = vec!["conflicting".into()];
        typed.body.rows = vec![Row::Cells(vec![LqValue::Int(99)])];
        record_blockers_text(
            &mut failures,
            &format!("{id} filled outer fields"),
            &render(&typed),
            &expected,
        );
        assert_eq!(moirai_lqbench::shape::render_table(&typed.body), "");
        typed.body.columns.clear();
        typed.body.rows.clear();
        record_blockers_text(
            &mut failures,
            &format!("{id} cleared outer fields"),
            &render(&typed),
            &expected,
        );
        assert_eq!(moirai_lqbench::shape::render_table(&typed.body), "");
    }

    let no_via_expected = concat!(
        "branch: lane/blockers | rev 1512 | 1 row\n",
        "#303 task deleted P2 \"Retired blocker\" depth=2 reason=inherited BLOCKED CONFLICTED SETTLED-ELSEWHERE FLAGGED (rev 1450 c06a1d003 by dev#2 \"removed blocker\")\n",
    );
    assert_eq!(no_via_expected.len(), 198);
    let mut typed_no_via = flagged_blocker();
    typed_no_via.via = None;
    typed_no_via.reason = BlockerReason::Inherited;
    record_blockers_text(
        &mut failures,
        "inherited without via typed",
        &render(&typed_blockers(1512, vec![typed_no_via])),
        no_via_expected,
    );
    let mut no_via = fixtures["shape-blockers-flagged"].clone();
    no_via["body"]["rows"][0]["blocker"]["via"] = Value::Null;
    no_via["body"]["rows"][0]["blocker"]["reason"] = serde_json::json!("inherited");
    no_via["body"]["rows"][0]["blocker"]
        .as_object_mut()
        .expect("blocker")
        .remove("elsewhere_ref");
    record_blockers_render(
        &mut failures,
        "inherited without via load_value",
        input::load_value(&no_via),
        no_via_expected,
    );
    record_blockers_render(
        &mut failures,
        "inherited without via load",
        input::load(&no_via.to_string()),
        no_via_expected,
    );

    let expected = golden_text("shape-blockers-resolved-extras");
    let [first, second] = resolved_blockers();
    let mut generic_first = first.node.clone();
    generic_first.extras = vec![
        ("depth".into(), LqValue::Int(1)),
        (
            "reason".into(),
            LqValue::Text {
                text: "direct".into(),
                free: false,
            },
        ),
    ];
    let mut generic_second = second.node.clone();
    generic_second.extras = vec![
        ("depth".into(), LqValue::Int(2)),
        (
            "via".into(),
            LqValue::Node {
                id: 221,
                deleted: false,
            },
        ),
        (
            "reason".into(),
            LqValue::Text {
                text: "inherited".into(),
                free: false,
            },
        ),
        (
            "elsewhere".into(),
            LqValue::Text {
                text: "lane/Release+Fix".into(),
                free: false,
            },
        ),
    ];
    let mut generic = typed_blockers(1511, Vec::new());
    generic.header.rows = 2;
    generic.body = Body {
        shape: Shape::NodeWithExtras,
        columns: Vec::new(),
        rows: vec![
            Row::Node(Box::new(generic_first)),
            Row::Node(Box::new(generic_second)),
        ],
    };
    record_blockers_text(
        &mut failures,
        "ordinary NodeWithExtras",
        &render(&generic),
        &expected,
    );

    let mut lines = expected.split_inclusive('\n');
    let header = lines.next().expect("header");
    let first_line = lines.next().expect("first row");
    let second_line = lines.next().expect("second row");
    assert_eq!(lines.next(), None);
    record_blockers_text(
        &mut failures,
        "reversed Blockers rows",
        &render(&typed_blockers(1511, vec![second, first])),
        &format!("{header}{second_line}{first_line}"),
    );
    let empty = typed_blockers(1513, Vec::new());
    record_blockers_text(
        &mut failures,
        "empty Blockers",
        &render(&empty),
        "branch: lane/blockers | rev 1513 | 0 rows\n",
    );
    assert_eq!(moirai_lqbench::shape::render_body(&empty.body), "");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn record_blocker_refusal(
    failures: &mut Vec<String>,
    label: &str,
    expected: &str,
    outcome: input::LoadResult<Body>,
) {
    match outcome {
        Err(error) if error == expected => {}
        Err(error) => failures.push(format!("{label}: expected {expected:?}, got {error:?}")),
        Ok(body) => {
            let admitted = match body.shape {
                Shape::Blockers(_) => "Blockers",
                Shape::Table if body.columns.is_empty() && body.rows.is_empty() => "empty Table",
                _ => "another shape",
            };
            failures.push(format!(
                "{label}: expected {expected:?}, got Ok({admitted})"
            ));
        }
    }
}

#[test]
fn blockers_rejects_out_of_slice_input() {
    use serde_json::json;
    const NO_EXTRAS: &str =
        "input.body.rows[0].blocker.node.extras: Blockers requires empty node extras";
    const NODE_VIA: &str = "input.body.rows[0].blocker.via: Blockers via must be a node";

    let mut valid = cases()
        .remove("shape-blockers-resolved-extras")
        .expect("Blockers fixture");
    valid["body"]["rows"]
        .as_array_mut()
        .expect("rows")
        .truncate(1);
    valid["header"]["rows"] = json!(1);
    assert!(
        input::load_value(&valid).is_ok(),
        "the negative seed row loads"
    );

    let mut columns = valid.clone();
    columns["body"]["columns"] = json!(["unexpected"]);
    let mut wrapper = valid.clone();
    wrapper["body"]["rows"][0] = json!({"cells":[]});
    let mut depth = valid.clone();
    depth["body"]["rows"][0]["blocker"]["depth"] = json!("1");
    let mut reason = valid.clone();
    reason["body"]["rows"][0]["blocker"]["reason"] = json!("other");
    let mut flagged = valid.clone();
    flagged["body"]["rows"][0]["blocker"]["flagged"] = json!(1);
    let mut extras = valid.clone();
    extras["body"]["rows"][0]["blocker"]["node"]["extras"] = json!([
        {"name":"weight", "value":{"type":"int","int":1}}
    ]);
    let mut via = valid.clone();
    via["body"]["rows"][0]["blocker"]["via"] = json!({"type":"int","int":221});
    let mut elsewhere = valid;
    elsewhere["body"]["rows"][0]["blocker"]["elsewhere_ref"] = json!(true);

    let mut failures = Vec::new();
    for (label, fixture, diagnostic) in [
        (
            "nonempty columns",
            columns,
            "input.body.columns: Blockers has no generic table columns",
        ),
        (
            "wrong wrapper",
            wrapper,
            "input.body.rows[0]: unknown key `cells`",
        ),
        (
            "string depth",
            depth,
            "input.body.rows[0].blocker: required field `depth` must be an integer",
        ),
        (
            "unknown reason",
            reason,
            "input.body.rows[0].blocker.reason: expected direct or inherited",
        ),
        (
            "numeric flagged",
            flagged,
            "input.body.rows[0].blocker: required field `flagged` must be a boolean",
        ),
        ("nonempty extras", extras, NO_EXTRAS),
        ("integer via", via, NODE_VIA),
        (
            "boolean elsewhere ref",
            elsewhere,
            "input.body.rows[0].blocker: field `elsewhere_ref` must be a string or null",
        ),
    ] {
        record_blocker_refusal(
            &mut failures,
            &format!("{label} load_value"),
            diagnostic,
            input::load_value(&fixture).map(|input| input.body),
        );
        record_blocker_refusal(
            &mut failures,
            &format!("{label} load"),
            diagnostic,
            input::load(&fixture.to_string()).map(|input| input.body),
        );
    }

    let [seed, _] = resolved_blockers();
    let mut nan_extra = seed.clone();
    nan_extra
        .node
        .extras
        .push(("weight".into(), LqValue::F64(f64::NAN)));
    let mut nan_via = seed.clone();
    nan_via.via = Some(LqValue::F64(f64::NAN));
    let mut reflexive_via = seed;
    reflexive_via.via = Some(LqValue::Int(221));
    for (label, row, diagnostic) in [
        ("typed NaN extra", nan_extra, NO_EXTRAS),
        ("typed NaN via", nan_via, NODE_VIA),
        ("typed integer via", reflexive_via, NODE_VIA),
    ] {
        record_blocker_refusal(
            &mut failures,
            label,
            diagnostic,
            Body::blockers_result(vec![row]),
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn shape_tree() {
    check_case("shape-tree");
}

struct FixtureCase {
    id: &'static str,
    files: usize,
    note: Option<usize>,
    bytes: usize,
    lines: usize,
}

const READER_FIXTURES: [FixtureCase; 8] = [
    FixtureCase {
        id: "reader-header-expected-ref",
        files: 50,
        note: Some(79),
        bytes: 276,
        lines: 5,
    },
    FixtureCase {
        id: "reader-header-other-tree",
        files: 42,
        note: Some(74),
        bytes: 263,
        lines: 5,
    },
    FixtureCase {
        id: "reader-header-no-designated-tree",
        files: 33,
        note: Some(57),
        bytes: 237,
        lines: 5,
    },
    FixtureCase {
        id: "reader-header-no-expected-ref",
        files: 57,
        note: Some(68),
        bytes: 272,
        lines: 5,
    },
    FixtureCase {
        id: "reader-header-writer",
        files: 50,
        note: None,
        bytes: 196,
        lines: 4,
    },
    FixtureCase {
        id: "reader-header-non-branch-head",
        files: 42,
        note: Some(74),
        bytes: 263,
        lines: 5,
    },
    FixtureCase {
        id: "reader-header-ref-unprintable",
        files: 49,
        note: Some(74),
        bytes: 270,
        lines: 5,
    },
    FixtureCase {
        id: "reader-header-no-git-line",
        files: 33,
        note: Some(58),
        bytes: 238,
        lines: 5,
    },
];

const HEAD_ONE: GitCommit = GitCommit::Bytes20([
    0x7c, 0x1e, 0x0a, 0x41, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x11,
    0x11, 0x11, 0x11, 0x11,
]);
const HEAD_TWO: GitCommit = GitCommit::Bytes20([
    0xb7, 0x2d, 0x6a, 0x12, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22, 0x22,
    0x22, 0x22, 0x22, 0x22,
]);
const HEAD_THREE: GitCommit = GitCommit::Bytes20([
    0xc3, 0xb7, 0xea, 0x23, 0x33, 0x33, 0x33, 0x33, 0x33, 0x33, 0x33, 0x33, 0x33, 0x33, 0x33, 0x33,
    0x33, 0x33, 0x33, 0x33,
]);

const READ: &str = "b BLOCKS #51 (written #51 BLOCKED_BY b) | b must finish before #51 starts";
const ECHO_AND_TABLE: &str = concat!(
    "reads: b BLOCKS #51 (written #51 BLOCKED_BY b) | b must finish before #51 starts\n",
    "b.id  b.status\n",
    "#89   open\n",
);

fn canonical(root: CanonicalRoot, components: &[&[u8]]) -> CanonicalPath {
    CanonicalPath {
        root,
        components: components
            .iter()
            .map(|component| component.to_vec())
            .collect(),
    }
}

fn unix(components: &[&[u8]]) -> CanonicalPath {
    canonical(CanonicalRoot::Unix, components)
}

fn unc(share: &[u8]) -> CanonicalRoot {
    CanonicalRoot::Unc {
        server: b"host".to_vec(),
        share: share.to_vec(),
    }
}

fn main_tree() -> CanonicalPath {
    unix(&[b"fixture", b"repo", b"main"])
}

fn lane_tree() -> CanonicalPath {
    unix(&[b"fixture", b"repo", b"lanes", b"reader"])
}

fn short_ref(name: &str) -> ShortRef {
    ShortRef::new(name.to_owned()).expect("the synthetic short ref is nonempty")
}

fn designated(expected: Option<&str>) -> TreeAccess {
    TreeAccess::Reader(Designation::Selected {
        expected: expected.map(short_ref),
    })
}

fn branch(name: &str, commit: Option<GitCommit>) -> ResolvedHead {
    ResolvedHead::Branch {
        name: short_ref(name),
        commit,
    }
}

fn bound(selected: CanonicalPath, head: ResolvedHead, access: TreeAccess) -> BoundTree {
    BoundTree {
        selected,
        main: None,
        head,
        dirty: Dirty::Clean,
        access,
    }
}

fn reader(head: ResolvedHead) -> BoundTree {
    bound(
        unix(&[b"outside", b"watch"]),
        head,
        TreeAccess::Reader(Designation::None),
    )
}

fn table_input(rows: u64, files: Files) -> Input {
    let mut header = Header::base("main", 4201, Some(View::Live), rows);
    header.files = files;
    Input {
        header,
        reads: Vec::new(),
        body: Body {
            shape: Shape::Table,
            columns: Vec::new(),
            rows: Vec::new(),
        },
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: false,
            diagnostics: Vec::new(),
        },
    }
}

fn echo_input(files: Files) -> Input {
    let mut input = table_input(1, files);
    input.reads.push(READ.to_owned());
    input.body.columns = vec!["b.id".to_owned(), "b.status".to_owned()];
    input.body.rows = vec![Row::Cells(vec![
        LqValue::Node {
            id: 89,
            deleted: false,
        },
        LqValue::Enum("open".to_owned()),
    ])];
    input
}

fn assert_parts(id: &str, input: &Input, base: usize, files: usize, extras: usize) {
    let expected = PartCounts {
        base,
        files,
        extras,
        continuation: 0,
    };
    assert_eq!(
        header::part_counts(&input.header),
        expected,
        "{id}: header parts"
    );
}

fn envelope_source(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/lq")
        .join(name);
    let bytes = fs::read(&path).unwrap_or_else(|error| panic!("{path:?} is readable: {error}"));
    let source =
        String::from_utf8(bytes).unwrap_or_else(|error| panic!("{path:?} is UTF-8: {error}"));
    assert!(
        source.ends_with('\n') && !source.contains('\r'),
        "{path:?} uses LF"
    );
    source
}

fn envelope_cases(source: &str) -> BTreeMap<&str, Option<&str>> {
    let mut cases: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    let mut current = None;
    let mut in_block = false;
    let mut text_start = None;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let line = line.strip_suffix('\n').expect("envelope line has its LF");
        let Some(directive) = line.strip_prefix("%% ") else {
            assert!(
                current.is_none() || in_block,
                "unframed case line at byte {start}"
            );
            continue;
        };
        if let Some(text_start) = text_start.take() {
            let id = current.expect("text belongs to an envelope case");
            let previous = cases
                .get_mut(id)
                .expect("the open envelope case has a record");
            assert!(previous.is_none(), "duplicate text block for `{id}`");
            *previous = Some(&source[text_start..start]);
        }
        let (name, value) = match directive.split_once(' ') {
            Some((name, value)) => (name, Some(value)),
            None => (directive, None),
        };
        in_block = false;
        match name {
            "case" => {
                assert!(current.is_none(), "nested case at byte {start}");
                let id = value.expect("case directive has an ID");
                let mut bytes = id.bytes();
                assert!(
                    bytes
                        .next()
                        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                        && bytes.all(|byte| byte.is_ascii_lowercase()
                            || byte.is_ascii_digit()
                            || matches!(byte, b'.' | b'-')),
                    "malformed envelope case ID: {id:?}"
                );
                assert!(
                    cases.insert(id, None).is_none(),
                    "duplicate envelope case `{id}`"
                );
                current = Some(id);
            }
            "end" => {
                assert!(
                    current.take().is_some() && value.is_none(),
                    "unmatched end at byte {start}"
                );
            }
            _ => {
                assert!(current.is_some(), "unframed directive at byte {start}");
                assert!(
                    !name.is_empty()
                        && name
                            .bytes()
                            .all(|byte| byte.is_ascii_lowercase() || byte == b'-'),
                    "malformed directive at byte {start}"
                );
                in_block = matches!(
                    name,
                    "input"
                        | "input-json"
                        | "input-hex"
                        | "tokens"
                        | "sast"
                        | "cast"
                        | "encoding"
                        | "portable"
                        | "json-ir"
                        | "reads"
                        | "nodes"
                        | "text"
                        | "json"
                        | "hex"
                );
                assert!(
                    !in_block || value.is_none(),
                    "block directive has a value at byte {start}"
                );
                if name == "text" {
                    text_start = Some(offset);
                }
            }
        }
    }
    assert!(current.is_none(), "unclosed envelope case");
    cases
}

fn fixture_text<'a>(cases: &BTreeMap<&str, Option<&'a str>>, id: &str) -> &'a str {
    cases
        .get(id)
        .unwrap_or_else(|| panic!("missing envelope fixture case `{id}`"))
        .unwrap_or_else(|| panic!("missing text block for envelope fixture case `{id}`"))
}

fn check_reader_fixture(case: &FixtureCase, mut selected: BoundTree) {
    let source = envelope_source("cases/envelope.cases");
    let cases = envelope_cases(&source);
    let expected = fixture_text(&cases, case.id);
    selected.main = Some(main_tree());
    let input = echo_input(Files::Bound(Box::new(selected)));
    assert_rendered_text(case.id, &render(&input), expected);
    assert_parts(case.id, &input, 38, case.files, 0);
}

#[test]
fn reader_header_expected_ref() {
    check_reader_fixture(
        &READER_FIXTURES[0],
        bound(
            lane_tree(),
            branch("users/abcdefghijklmnopq", Some(HEAD_ONE)),
            designated(Some("release/rstuvwxyz01234567")),
        ),
    );
}

#[test]
fn reader_header_other_tree() {
    let other = unix(&[b"elsewhere", b"long-parent", "long-Ωabcdefghijk".as_bytes()]);
    check_reader_fixture(
        &READER_FIXTURES[1],
        bound(
            lane_tree(),
            ResolvedHead::Detached(HEAD_TWO),
            TreeAccess::Reader(Designation::Other(other)),
        ),
    );
}

#[test]
fn reader_header_no_designated_tree() {
    check_reader_fixture(
        &READER_FIXTURES[2],
        bound(
            unix(&[b"outside", b"scratch", b"watch"]),
            ResolvedHead::OutsideGit,
            TreeAccess::Reader(Designation::None),
        ),
    );
}

#[test]
fn reader_header_no_expected_ref() {
    check_reader_fixture(
        &READER_FIXTURES[3],
        bound(
            unix(&[
                b"fixture",
                b"repo",
                b"long-parent",
                "branch-Ωqrstuvwxyz012345".as_bytes(),
            ]),
            branch("topic/long-Ωabcdefghijklmnop", Some(HEAD_THREE)),
            designated(None),
        ),
    );
}

#[test]
fn reader_header_writer() {
    check_reader_fixture(
        &READER_FIXTURES[4],
        bound(
            lane_tree(),
            branch("users/abcdefghijklmnopq", Some(HEAD_ONE)),
            TreeAccess::Writer,
        ),
    );
}

#[test]
fn reader_header_non_branch_head() {
    check_reader_fixture(
        &READER_FIXTURES[5],
        bound(
            lane_tree(),
            ResolvedHead::NonBranch(Some(HEAD_ONE)),
            designated(Some("release/rstuvwxyz01234567")),
        ),
    );
}

#[test]
fn reader_header_ref_unprintable() {
    check_reader_fixture(
        &READER_FIXTURES[6],
        bound(
            lane_tree(),
            ResolvedHead::Unprintable(Some(HEAD_ONE)),
            designated(Some("release/rstuvwxyz01234567")),
        ),
    );
}

#[test]
fn reader_header_no_git_line() {
    check_reader_fixture(
        &READER_FIXTURES[7],
        bound(
            unix(&[b"outside", b"scratch", b"watch"]),
            ResolvedHead::OutsideGit,
            designated(None),
        ),
    );
}

#[test]
fn reader_header_fixture_cases_and_limits() {
    let source = envelope_source("cases/envelope.cases");
    let cases = envelope_cases(&source);
    let index = envelope_source("INDEX.md");
    let mut index_rows = index.lines().filter_map(|line| {
        let mut cells = line.strip_prefix('|')?.split('|');
        if cells.next()?.trim() == "`cases/envelope.cases`" {
            Some(cells.next().expect("envelope case count cell").trim())
        } else {
            None
        }
    });
    let count_text = index_rows.next().expect("envelope case count in the index");
    assert!(
        count_text.bytes().all(|byte| byte.is_ascii_digit()),
        "index count is decimal"
    );
    let count = count_text
        .parse::<usize>()
        .expect("valid envelope case count");
    assert!(index_rows.next().is_none(), "duplicate envelope index row");
    assert_eq!(cases.len(), count, "envelope index case count");
    for id in ["header-lines", "header-staged", "result-table-echo-cypher"] {
        assert!(cases.contains_key(id), "missing legacy envelope case {id}");
    }
    let missing: Vec<_> = READER_FIXTURES
        .iter()
        .filter_map(|case| (!cases.contains_key(case.id)).then_some(case.id))
        .collect();
    assert!(
        missing.is_empty(),
        "missing envelope fixture cases: {}",
        missing.join(", ")
    );
    for case in &READER_FIXTURES {
        let id = case.id;
        let text = fixture_text(&cases, id);
        assert!(
            text.bytes().all(|byte| matches!(byte, b'\n' | b' '..=b'~')),
            "{id}: printable ASCII and LF"
        );
        assert!(text.ends_with('\n'), "{id}: final LF");
        assert_eq!(text.len(), case.bytes, "{id}: bytes");
        assert_eq!(
            text.split_inclusive('\n').count(),
            case.lines,
            "{id}: LF-ended lines"
        );
        let mut lines = text.split_terminator('\n');
        let first = lines.next().expect("fixture header");
        let second = lines.next().expect("fixture second line");
        let parts = PartCounts {
            base: 38,
            files: case.files,
            extras: 0,
            continuation: 0,
        };
        assert_eq!(derive_parts(first), parts, "{id}: expected header parts");
        assert!(
            parts.base <= header::BASE_LIMIT && parts.files <= header::FILES_LIMIT,
            "{id}: header limits"
        );
        if let Some(note) = case.note {
            assert!(
                second.starts_with("reading only: tree on "),
                "{id}: note on line 2"
            );
            assert!(note <= 79, "{id}: note within its limit");
            assert_eq!(second.len(), note, "{id}: note width");
        } else {
            assert_eq!(
                second.strip_prefix("reads: "),
                Some(READ),
                "{id}: echo on line 2"
            );
        }
    }
}

fn check_witness(
    id: &str,
    tree: BoundTree,
    files: &str,
    here: &str,
    there: &str,
    widths: [usize; 3],
) {
    let [files_bytes, note_bytes, full_bytes] = widths;
    let input = table_input(0, Files::Bound(Box::new(tree)));
    let note = format!("reading only: tree on {here}, branch expects {there}");
    let expected = format!("branch: main | rev 4201 | live | 0 rows | {files}\n{note}\n");
    assert_eq!(note.len(), note_bytes, "{id}: expected note width");
    assert_eq!(expected.len(), full_bytes, "{id}: expected result width");
    let actual = render(&input);
    assert_rendered_text(id, &actual, &expected);
    assert_parts(id, &input, 39, files_bytes, 0);
}

#[test]
fn files_header_counts_and_orders_trailing_extras() {
    let mut tree = bound(
        lane_tree(),
        ResolvedHead::Detached(HEAD_TWO),
        TreeAccess::Writer,
    );
    tree.main = Some(main_tree());
    let mut input = echo_input(Files::Bound(Box::new(tree)));
    input.header.branch = "lane/w".to_owned();
    input.header.schema = Some(3);
    input.header.behind = Some(9);
    let expected = concat!(
        "branch: lane/w | rev 4201 | live | 1 row | files @ lanes/reader (detached b72d6a1)",
        " | schema v3 | behind main 9",
    );
    let line = header::render_header(&input.header);
    assert_rendered_text("schema and behind", &line, expected);
    assert_parts("schema and behind", &input, 40, 42, 28);

    input.header.schema = None;
    input.header.behind = None;
    input.header.recompute = Some(Recompute::Replayed { nodes: 2, ops: 2 });
    let expected = concat!(
        "branch: lane/w | rev 4201 | live | 1 row | files @ lanes/reader (detached b72d6a1)",
        " | derived recomputed for 2 nodes (2 ops replayed)",
    );
    let line = header::render_header(&input.header);
    assert_rendered_text("recompute only", &line, expected);
    assert_parts("recompute only", &input, 40, 42, 50);
}

#[test]
fn files_header_distinguishes_fileless_and_unbound() {
    let mut all = cases();
    let mut json = all
        .remove("header-base")
        .expect("header-base JSON corpus case");
    let loaded = input::load_value(&json).expect("header-base loads");
    assert_rendered_text(
        "header-base JSON",
        &render(&loaded),
        &golden_text("header-base"),
    );
    assert_eq!(
        header::part_counts(&loaded.header).files,
        0,
        "header-base JSON files charge"
    );

    json["header"]["files"] = Value::String("no tree bound".to_owned());
    assert_eq!(
        input::load_value(&json).expect_err("the closed JSON header rejects files"),
        "input.header: unknown key `files`"
    );

    let examples = [
        (
            "fileless",
            Files::Fileless,
            "branch: main | rev 4201 | live | 1 row",
            0,
        ),
        (
            "unbound",
            Files::Unbound,
            "branch: main | rev 4201 | live | 1 row | files: no tree bound",
            23,
        ),
    ];
    for (id, files, line, bytes) in examples {
        let input = echo_input(files);
        let expected = format!("{line}\n{ECHO_AND_TABLE}");
        assert_rendered_text(id, &render(&input), &expected);
        assert_parts(id, &input, 38, bytes, 0);
    }
}

#[test]
fn files_header_uses_canonical_component_labels() {
    let drive = CanonicalRoot::Drive(b'X');
    let drive_main = canonical(drive.clone(), &[b"repo", b"main"]);
    let unc_main = canonical(unc(b"share"), &[b"repo", b"main"]);
    let cases = [
        ("main itself", main_tree(), Some(main_tree()), "main", 24),
        ("peer", lane_tree(), Some(main_tree()), "lanes/reader", 32),
        (
            "component mismatch",
            unix(&[b"base", b"repo-tools", b"work"]),
            Some(unix(&[b"base", b"repo", b"main"])),
            "repo-tools/work",
            35,
        ),
        (
            "no main",
            unix(&[b"some", b"project", b"nested", b"work"]),
            None,
            "nested/work",
            31,
        ),
        (
            "same drive",
            canonical(drive.clone(), &[b"repo", b"lanes", b"a", b"b"]),
            Some(drive_main.clone()),
            "lanes/a/b",
            29,
        ),
        (
            "another drive",
            canonical(CanonicalRoot::Drive(b'Y'), &[b"solo"]),
            Some(drive_main),
            "solo",
            24,
        ),
        (
            "same UNC share",
            canonical(unc(b"share"), &[b"repo", b"lanes", b"a", b"b"]),
            Some(unc_main.clone()),
            "lanes/a/b",
            29,
        ),
        (
            "another UNC share",
            canonical(unc(b"other"), &[b"repo", b"lanes", b"a", b"b"]),
            Some(unc_main),
            "a/b",
            23,
        ),
    ];
    for (id, selected, main, label, bytes) in cases {
        let mut tree = bound(selected, ResolvedHead::OutsideGit, TreeAccess::Writer);
        tree.main = main;
        let input = table_input(0, Files::Bound(Box::new(tree)));
        let expected =
            format!("branch: main | rev 4201 | live | 0 rows | files @ {label} (no git)");
        assert_rendered_text(id, &header::render_header(&input.header), &expected);
        assert_parts(id, &input, 39, bytes, 0);
    }

    for (kind, root) in [
        ("Unix", CanonicalRoot::Unix),
        ("drive", drive),
        ("UNC", unc(b"share")),
    ] {
        let path = canonical(root, &[]);
        let mut selected = reader(ResolvedHead::OutsideGit);
        selected.selected = path.clone();
        check_witness(
            &format!("S11 {kind}"),
            selected,
            "files @ <root> (no git)",
            "no git",
            "a bound tree",
            [26, 57, 124],
        );
        let mut other = reader(ResolvedHead::OutsideGit);
        other.access = TreeAccess::Reader(Designation::Other(path));
        check_witness(
            &format!("S12 {kind}"),
            other,
            "files @ outside/watch (no git)",
            "no git",
            "tree <root>",
            [33, 56, 130],
        );
    }

    for (id, main, label, widths) in [
        ("S13", unix(&[]), "project/watch", [33, 57, 131]),
        ("S14", unix(&[b"main"]), "site/project/watch", [38, 57, 136]),
    ] {
        let mut tree = reader(ResolvedHead::OutsideGit);
        tree.selected = unix(&[b"site", b"project", b"watch"]);
        tree.main = Some(main);
        check_witness(
            id,
            tree,
            &format!("files @ {label} (no git)"),
            "no git",
            "a bound tree",
            widths,
        );
    }
}

fn capped_label_reader(component: &[u8]) -> BoundTree {
    let other = canonical(CanonicalRoot::Drive(b'X'), &[component]);
    bound(
        unix(&[component]),
        branch("abcdefghijklmnopqrst", Some(HEAD_ONE)),
        TreeAccess::Reader(Designation::Other(other)),
    )
}

#[test]
fn files_header_renders_unborn_and_dirty_age() {
    let mut tree = bound(
        unix(&[b"bare"]),
        branch("topic/long", None),
        designated(Some("release/next")),
    );
    let check = |id: &str, tree, field: &str, bytes| {
        let input = echo_input(Files::Bound(Box::new(tree)));
        let expected = format!(
            "branch: main | rev 4201 | live | 1 row | {field}\n\
             reading only: tree on topic/long, branch expects release/next\n\
             {ECHO_AND_TABLE}"
        );
        assert_rendered_text(id, &render(&input), &expected);
        assert_parts(id, &input, 38, bytes, 0);
    };
    for (millis, age) in [
        (0, "0s"),
        (999, "0s"),
        (1000, "1s"),
        (59_999, "59s"),
        (60_000, "1m"),
        (3_599_999, "59m"),
        (3_600_000, "1h"),
        (86_399_999, "23h"),
        (86_400_000, "1d"),
    ] {
        tree.dirty = Dirty::from_row(Some((17, Duration::from_millis(millis))));
        let field = format!("files @ bare (topic/long unborn, dirty 17 {age} ago)");
        check(age, tree.clone(), &field, 50 + age.len());
    }
    for (id, row) in [
        ("absent dirty row", None),
        ("zero dirty count", Some((0, Duration::from_secs(60)))),
    ] {
        tree.dirty = Dirty::from_row(row);
        check(id, tree.clone(), "files @ bare (topic/long unborn)", 35);
    }

    let mut tree = capped_label_reader(b"abcdefghi0123456789\xff");
    tree.dirty = Dirty::from_row(Some((12_345, Duration::from_secs(123 * 86_400))));
    check_witness(
        "S17",
        tree.clone(),
        r"files @ ...ghi0123456789\xff (...hijklmnopqrst 7c1e0a4, dirty 12345 123d ago)",
        "abcdefghijklmnopqrst",
        r"tree ...23456789\xff",
        [80, 79, 200],
    );
    tree.dirty = Dirty::from_row(Some((123_456, Duration::from_secs(1234 * 86_400))));
    check_witness(
        "wide dirty count and age",
        tree,
        r"files @ ...ghi0123456789\xff (...hijklmnopqrst 7c1e0a4, dirty 123456 1234d ago)",
        "abcdefghijklmnopqrst",
        r"tree ...23456789\xff",
        [82, 79, 202],
    );
}

#[test]
fn files_header_escapes_bare_labels() {
    let tree = bound(
        unix(&[b"a\t\xff"]),
        ResolvedHead::OutsideGit,
        TreeAccess::Reader(Designation::Other(unix(&[b"z\n\x7f"]))),
    );
    let input = echo_input(Files::Bound(Box::new(tree)));
    let note = r"reading only: tree on no git, branch expects tree z\n\u{7f}";
    assert_eq!(note.len(), 59);
    let expected = format!(
        "branch: main | rev 4201 | live | 1 row | files @ a\\t\\xff (no git)\n{note}\n{ECHO_AND_TABLE}"
    );
    assert_rendered_text("escaped echo", &render(&input), &expected);
    assert_parts("escaped echo", &input, 38, 27, 0);

    let cases: [(&str, &[u8], &str, usize); 3] = [
        ("Unicode scalar", "Ω".as_bytes(), "Ω", 22),
        (
            "literal quote and backslash",
            b"\"\\\r\x01",
            "\"\\\\r\\u{1}",
            29,
        ),
        ("literal field delimiter", b"x | y", "x | y", 25),
    ];
    for (id, component, label, bytes) in cases {
        let tree = bound(
            unix(&[component]),
            ResolvedHead::OutsideGit,
            TreeAccess::Writer,
        );
        let input = table_input(0, Files::Bound(Box::new(tree)));
        let expected =
            format!("branch: main | rev 4201 | live | 0 rows | files @ {label} (no git)\n");
        assert_rendered_text(id, &render(&input), &expected);
        assert_parts(id, &input, 39, bytes, 0);
    }

    let witnesses = [
        (
            "S16",
            b"abcdefghi0123456789\xff".as_slice(),
            r"files @ ...ghi0123456789\xff (...hijklmnopqrst 7c1e0a4)",
            r"tree ...23456789\xff",
            [58, 79, 178],
        ),
        (
            "S18",
            b"abcdefghijklmn\xff0123456789",
            r"files @ ...lmn\xff0123456789 (...hijklmnopqrst 7c1e0a4)",
            "tree ...0123456789",
            [58, 77, 176],
        ),
        (
            "S19",
            b"abcdefgh\x7f0123456789abcd",
            "files @ ...0123456789abcd (...hijklmnopqrst 7c1e0a4)",
            "tree ...23456789abcd",
            [55, 79, 175],
        ),
        (
            "S20",
            "abcdefghΩ0123456789abcdef".as_bytes(),
            "files @ ...0123456789abcdef (...hijklmnopqrst 7c1e0a4)",
            "tree ...456789abcdef",
            [57, 79, 177],
        ),
    ];
    for (id, component, files, there, widths) in witnesses {
        let tree = capped_label_reader(component);
        check_witness(id, tree, files, "abcdefghijklmnopqrst", there, widths);
    }
}

#[test]
fn files_header_distinguishes_resolved_head_states() {
    let mut wide = [0x11; 32];
    wide[..4].copy_from_slice(&[0x7c, 0x1e, 0x0a, 0x41]);
    let cases = [
        (
            "S01",
            ResolvedHead::Unreadable,
            "files @ outside/watch (HEAD unreadable)",
            "no git",
            [42, 57, 140],
        ),
        (
            "S02",
            ResolvedHead::NonBranch(Some(HEAD_ONE)),
            "files @ outside/watch (detached 7c1e0a4)",
            "non-branch HEAD",
            [43, 66, 150],
        ),
        (
            "S03",
            ResolvedHead::NonBranch(None),
            "files @ outside/watch (non-branch HEAD)",
            "non-branch HEAD",
            [42, 66, 149],
        ),
        (
            "S04",
            ResolvedHead::Unprintable(Some(HEAD_ONE)),
            "files @ outside/watch (ref unprintable 7c1e0a4)",
            "ref unprintable",
            [50, 66, 157],
        ),
        (
            "S05/S06 (the same resolved class)",
            ResolvedHead::Unprintable(None),
            "files @ outside/watch (ref unprintable)",
            "ref unprintable",
            [42, 66, 149],
        ),
        (
            "S07 (20 bytes)",
            ResolvedHead::Detached(HEAD_ONE),
            "files @ outside/watch (detached 7c1e0a4)",
            "detached 7c1e0a4",
            [43, 67, 151],
        ),
        (
            "S07 (32 bytes)",
            ResolvedHead::Detached(GitCommit::Bytes32(wide)),
            "files @ outside/watch (detached 7c1e0a4)",
            "detached 7c1e0a4",
            [43, 67, 151],
        ),
        (
            "S08",
            branch("topic", None),
            "files @ outside/watch (topic unborn)",
            "topic",
            [39, 56, 136],
        ),
        (
            "S09",
            ResolvedHead::OutsideGit,
            "files @ outside/watch (no git)",
            "no git",
            [33, 57, 131],
        ),
    ];
    for (id, head, files, here, widths) in cases {
        check_witness(id, reader(head), files, here, "a bound tree", widths);
    }
}

#[test]
fn files_header_distinguishes_selected_reader_lines() {
    let mut tree = reader(ResolvedHead::OutsideGit);
    tree.access = designated(None);
    check_witness(
        "S10",
        tree.clone(),
        "files @ outside/watch (no git)",
        "no git",
        "a no-git line",
        [33, 58, 132],
    );
    tree.head = ResolvedHead::Unreadable;
    check_witness(
        "selected in Git with unreadable HEAD",
        tree,
        "files @ outside/watch (HEAD unreadable)",
        "no git",
        "a git line",
        [42, 55, 138],
    );
}

#[test]
fn files_header_cuts_ref_slots_independently() {
    let mut tree = reader(branch("abcdefghijklmΩabcdefghijkl", Some(HEAD_ONE)));
    tree.access = designated(Some("nopqrstuvwxyzΩ0123456789abcdef"));
    check_witness(
        "S15",
        tree,
        "files @ outside/watch (...abcdefghijkl 7c1e0a4)",
        "...klmΩabcdefghijkl",
        "...0123456789abcdef",
        [50, 78, 169],
    );
}

#[test]
fn shape_diff_ordinary() {
    check_case("shape-diff-ordinary");
}

#[test]
fn shape_diff_three_dot() {
    check_case("shape-diff-three-dot");
}

#[test]
fn shape_diff_dry_fragment() {
    check_case("shape-diff-dry-fragment");
}

fn diff_row(
    change: DiffChange,
    id: u64,
    kind: &str,
    aspect: DiffAspect,
    content: DiffContent,
) -> DiffRow {
    DiffRow {
        change,
        id,
        kind: kind.into(),
        aspect,
        name: None,
        content,
        side: None,
        origin: None,
    }
}

#[test]
fn diff_typed_and_serialized_share_goldens() {
    use DiffAspect as Aspect;
    use DiffChange as Change;
    use DiffContent as Content;

    let mut status = diff_row(
        Change::Changed,
        410,
        "task",
        Aspect::Status,
        Content::Values {
            before: LqValue::Enum("open".into()),
            after: LqValue::Enum("done".into()),
        },
    );
    status.name = Some("status".into());
    status.origin = Some(DiffOrigin {
        seq: 1501,
        actor: "dev#2".into(),
    });

    let mut add_edge = diff_row(
        Change::Added,
        412,
        "task",
        Aspect::Edge,
        Content::Edge {
            edge_type: "BLOCKS".into(),
            target: 510,
        },
    );
    add_edge.origin = Some(DiffOrigin {
        seq: 1502,
        actor: "dev#3".into(),
    });

    let mut estimate = diff_row(
        Change::Changed,
        413,
        "task",
        Aspect::Field,
        Content::Values {
            before: LqValue::Absent,
            after: LqValue::Int(2),
        },
    );
    estimate.name = Some("estimate".into());
    let ordinary = vec![
        status,
        diff_row(
            Change::Added,
            411,
            "task",
            Aspect::Exists,
            Content::Created {
                title: "Draft reader".into(),
            },
        ),
        add_edge,
        diff_row(
            Change::Removed,
            412,
            "task",
            Aspect::Edge,
            Content::Edge {
                edge_type: "BLOCKS".into(),
                target: 511,
            },
        ),
        estimate,
    ];

    let mut deleted = diff_row(
        Change::Removed,
        419,
        "task",
        Aspect::Exists,
        Content::Deleted {
            title: "Old reader".into(),
            reason: "superseded in lane".into(),
            replacement: 420,
        },
    );
    deleted.side = Some(DiffSide::Theirs);
    deleted.origin = Some(DiffOrigin {
        seq: 1503,
        actor: "dev#4".into(),
    });

    let mut counted = diff_row(
        Change::Changed,
        421,
        "doc",
        Aspect::Body,
        Content::BodyCounts {
            lines: 5,
            added: 3,
            removed: 2,
        },
    );
    counted.side = Some(DiffSide::Both);
    counted.origin = Some(DiffOrigin {
        seq: 1504,
        actor: "dev#5".into(),
    });

    let mut before_drop = diff_row(
        Change::Changed,
        422,
        "doc",
        Aspect::Body,
        Content::BodyDropped(DiffDropped::Before),
    );
    before_drop.side = Some(DiffSide::Ours);
    let mut after_drop = diff_row(
        Change::Changed,
        423,
        "doc",
        Aspect::Body,
        Content::BodyDropped(DiffDropped::After),
    );
    after_drop.side = Some(DiffSide::Both);
    let three_dot = vec![deleted, counted, before_drop, after_drop];

    let mut priority = diff_row(
        Change::Changed,
        430,
        "task",
        Aspect::Field,
        Content::Values {
            before: LqValue::Priority(3),
            after: LqValue::Priority(1),
        },
    );
    priority.name = Some("priority".into());
    let mut label = diff_row(
        Change::Changed,
        431,
        "task",
        Aspect::Field,
        Content::Values {
            before: LqValue::Text {
                text: "queued".into(),
                free: false,
            },
            after: LqValue::Text {
                text: "needs review".into(),
                free: false,
            },
        },
    );
    label.name = Some("label".into());
    let dry = vec![priority, label];

    fn require_eq<T: Eq>(_: &T) {}

    let cases = cases();
    for (id, mode, rows) in [
        ("shape-diff-ordinary", DiffMode::Ordinary, ordinary),
        ("shape-diff-three-dot", DiffMode::ThreeDot, three_dot),
        ("shape-diff-dry-fragment", DiffMode::DryPreview, dry),
    ] {
        let wire = &cases[id];
        let value_input = input::load_value(wire).expect("value-fed Diff");
        let text_input = input::load(&wire.to_string()).expect("text-fed Diff");
        let mut typed = value_input.clone();
        typed.body = Body::diff_result(mode, rows).expect("typed Diff");
        require_eq(&typed.body.shape);
        assert!(matches!(typed.body.shape, Shape::Diff(_)));
        assert_eq!(typed.body, value_input.body);
        assert_eq!(typed.body, text_input.body);

        let expected = golden_text(id);
        for input in [&typed, &value_input, &text_input] {
            assert_rendered_text(id, &render(input), &expected);
        }
        typed.body.columns.push("injected".into());
        typed.body.rows.push(Row::Cells(vec![LqValue::Int(19)]));
        assert_rendered_text(id, &render(&typed), &expected);
        assert_eq!(render_table(&typed.body), "");
    }

    let empty = Body::diff_result(DiffMode::Ordinary, Vec::new()).expect("empty Diff");
    assert_eq!(render_body(&empty), "");
    let table = Body {
        shape: Shape::Table,
        columns: vec!["item".into()],
        rows: vec![Row::Cells(vec![LqValue::Int(12)])],
    };
    assert_eq!(render_table(&table), "item\n12\n");
    let nonfinite = diff_row(
        Change::Changed,
        1,
        "task",
        Aspect::Field,
        Content::Values {
            before: LqValue::F64(f64::NAN),
            after: LqValue::Absent,
        },
    );
    assert!(Body::diff_result(DiffMode::Ordinary, vec![nonfinite]).is_err());
}

#[test]
fn diff_rejects_malformed_display_input() {
    use serde_json::json;

    let cases = cases();
    let positive = &cases["shape-diff-ordinary"];
    let mut checks = Vec::new();
    let mut check = |name, value: &Value, want: &str| {
        for (entry, got) in [
            ("value", input::load_value(value)),
            ("text", input::load(&value.to_string())),
        ] {
            match got {
                Ok(_) => checks.push(format!("{name}/{entry}: unexpectedly admitted")),
                Err(error) if error != want => checks.push(format!("{name}/{entry}: {error}")),
                Err(_) => {}
            }
        }
    };

    let mut columns = positive.clone();
    columns["body"]["columns"] = json!(["extra"]);
    check(
        "nonempty_columns",
        &columns,
        "input.body.columns: Diff has no generic table columns",
    );

    let mut tag = positive.clone();
    tag["body"]["rows"][0] = json!({"cells": []});
    check(
        "wrong_row_tag",
        &tag,
        "input.body.rows[0]: unknown key `cells`",
    );

    let mut aspect = positive.clone();
    aspect["body"]["rows"][0]["diff"]["aspect"] = json!("body");
    check(
        "incompatible_aspect_and_content",
        &aspect,
        "input.body.rows[0].diff.what: Diff content does not match aspect and change",
    );

    let mut edge = positive.clone();
    edge["body"]["rows"][2]["diff"]["change"] = json!("changed");
    check(
        "changed_edge",
        &edge,
        "input.body.rows[2].diff.change: Diff edge must be added or removed",
    );

    let mut side = positive.clone();
    side["body"]["rows"][0]["diff"]["side"] = json!("ours");
    check(
        "ordinary_side",
        &side,
        "input.body.rows[0].diff.side: Diff side requires three-dot mode",
    );

    let mut dry = cases["shape-diff-dry-fragment"].clone();
    dry["body"]["rows"][0]["diff"]["origin"] = json!({"seq": 1500, "actor": "dev#1"});
    check(
        "dry_origin",
        &dry,
        "input.body.rows[0].diff.origin: dry Diff has no origin",
    );

    let mut origin = positive.clone();
    origin["body"]["rows"][0]["diff"]["origin"] = json!({"seq": 1501});
    check(
        "incomplete_origin",
        &origin,
        "input.body.rows[0].diff.origin: required field `actor` must be a string",
    );

    let mut operand = positive.clone();
    operand["body"]["rows"][0]["diff"]["what"]["before"] = json!({"type": "int", "int": "bad"});
    check(
        "invalid_operand",
        &operand,
        "input.body.rows[0].diff.what.before: required field `int` must be an integer",
    );

    let mut nonfinite = positive.clone();
    nonfinite["body"]["rows"][0]["diff"]["what"]["before"] = json!({
        "type": "map",
        "map": [{"key":"nested","value":{"type":"list","list":[{"type":"f64","f64":"NaN"}]}}]
    });
    check(
        "serialized_nonfinite",
        &nonfinite,
        "input.body.rows[0].diff.what.before.map[0].list[0]: the non-finite f64 `NaN` is refused",
    );

    let mut multiline = positive.clone();
    multiline["body"]["rows"][0]["diff"]["what"]["before"] =
        json!({"type": "enum", "enum": "open\nextra"});
    check(
        "unescaped_line_ending",
        &multiline,
        "input.body.rows[0].diff.what.before: Diff value renders an unescaped line ending",
    );

    let mut table = cases["header-diff"].clone();
    let original =
        input::load_value(&table).expect("existing valid Diff header with ordinary Table");
    assert_eq!(
        input::load(&table.to_string()).expect("original text-fed Table"),
        original
    );
    assert_eq!(original.body.shape, Shape::Table);
    table["body"]["mode"] = json!("ordinary");
    check(
        "ordinary_table_rejects_stray_mode",
        &table,
        "input.body: unknown key `mode`",
    );

    let nested = diff_row(
        DiffChange::Changed,
        410,
        "task",
        DiffAspect::Status,
        DiffContent::Values {
            before: LqValue::Map(vec![(
                "nested".into(),
                LqValue::List(vec![LqValue::F64(f64::INFINITY)]),
            )]),
            after: LqValue::Absent,
        },
    );
    match Body::diff_result(DiffMode::Ordinary, vec![nested]) {
        Ok(_) => checks.push("typed_nested_nonfinite: unexpectedly admitted".into()),
        Err(error) if error != "input.body.rows[0].diff.what.before: non-finite f64 is refused" => {
            checks.push(format!("typed_nested_nonfinite: {error}"));
        }
        Err(_) => {}
    }
    assert!(checks.is_empty(), "{}", checks.join("\n"));
}

fn assert_history_log_bytes(label: &str, input: &Input, expected: &str) {
    assert_rendered_text(label, &render(input), expected);
    assert_rendered_text(label, &render_for_read(input, false), expected);
    let (_, body) = expected.split_once('\n').expect("header has a final LF");
    assert_rendered_text(label, &render_body(&input.body), body);
}

#[test]
fn shape_history_named() {
    let id = "shape-history-named";
    check_case(id);
    assert_history_log_bytes(id, &load_case(id), &golden_text(id));
}

#[test]
fn shape_log_named() {
    let id = "shape-log-named";
    check_case(id);
    assert_history_log_bytes(id, &load_case(id), &golden_text(id));
}

#[test]
fn history_log_rejects_malformed_display_input() {
    use serde_json::json;

    let all = cases();
    let history = &all["shape-history-named"];
    let log = &all["shape-log-named"];
    let check = |fixture: &Value, path: &str| {
        let expected = format!("{path}:");
        for result in [
            input::load_value(fixture),
            input::load(&fixture.to_string()),
        ] {
            let error = result.expect_err("malformed named result must be refused");
            assert!(
                error.starts_with(&expected),
                "expected {expected}, got {error}"
            );
        }
    };
    for (field, bad) in [
        ("c8", json!("ca1b2c3d")),
        ("c8", json!("cA1b2c3d4")),
        ("at", json!("2026-03-04T11:03:00Z")),
        ("at", json!("2026-03-04T11:03")),
        ("via", json!("tx\rnext")),
        ("via", json!("tx\nnext")),
        ("via", json!("")),
        ("what", json!({"kind": "created", "node_kind": "task"})),
    ] {
        let mut fixture = history.clone();
        fixture["body"]["rows"][0]["history"][field] = bad;
        check(&fixture, &format!("input.body.rows[0].history.{field}"));
    }

    for (id, fixture) in [("history", history), ("log", log)] {
        let mut with_column = fixture.clone();
        with_column["body"]["columns"] = json!(["seq"]);
        check(&with_column, "input.body.columns");

        let mut wrong_wrapper = fixture.clone();
        let other = if id == "history" { log } else { history };
        wrong_wrapper["body"]["rows"][0] = other["body"]["rows"][0].clone();
        check(&wrong_wrapper, "input.body.rows[0]");

        let mut foreign_key = fixture.clone();
        foreign_key["body"]["rows"][0][id]["foreign"] = json!(true);
        check(&foreign_key, &format!("input.body.rows[0].{id}"));
    }

    for bad in [
        "invalid-kind",
        "ordinary\n",
        "or\rdinary",
        " ordinary",
        "ordinary ",
        "Merge",
    ] {
        let mut fixture = log.clone();
        fixture["body"]["rows"][0]["log"]["kind"] = json!(bad);
        for result in [
            input::load_value(&fixture),
            input::load(&fixture.to_string()),
        ] {
            assert_eq!(
                result.expect_err("invalid Log kind"),
                "input.body.rows[0].log.kind: expected an F06 commit kind",
            );
        }
    }
}

const HISTORY_LOG_TABLE: &str = concat!(
    "branch: lane/hist | rev 930 | 1 row\n",
    "seq  commit\n",
    "928  ca1b2c3d4\n",
);

#[test]
fn history_log_free_form_table_bytes() {
    use serde_json::json;

    let typed = Input {
        header: Header::base("lane/hist", 930, None, 1),
        reads: Vec::new(),
        body: Body {
            shape: Shape::Table,
            columns: vec!["seq".into(), "commit".into()],
            rows: vec![Row::Cells(vec![
                LqValue::Revision(928),
                LqValue::Commit("ca1b2c3d4".into()),
            ])],
        },
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: false,
            diagnostics: Vec::new(),
        },
    };
    let fixture = json!({
        "header": {"branch": "lane/hist", "rev": {"kind": "seq", "seq": 930}, "rows": 1},
        "reads": [],
        "body": {"shape": "table", "columns": ["seq", "commit"], "rows": [{"cells": [
            {"type": "revision", "revision": 928},
            {"type": "commit", "commit": "ca1b2c3d4"}
        ]}]},
        "footer": {"live_page": false, "duplicate_rows": 0, "diagnostics": []}
    });
    let serialized = input::load_value(&fixture).expect("ordinary Table loads");
    assert_eq!(typed, serialized);
    for (label, input) in [("typed Table", &typed), ("serialized Table", &serialized)] {
        assert_history_log_bytes(label, input, HISTORY_LOG_TABLE);
    }
}

const HISTORY_UNSORTED: &str = concat!(
    "branch: lane/hist | rev 930 | 7 rows\n",
    "rev 922 cf1b2c3d4 lane/hist dev#2 developer 2026-03-04T10:07Z - edge BLOCKS #17 removed \"unlink\" via merge\n",
    "rev 928 ca1b2c3d4 lane/hist dev#2 developer 2026-03-04T11:03Z ~ status open->done \"complete\" via tx.complete\n",
    "rev 925 cc1b2c3d4 lane/hist dev#2 developer 2026-03-04T10:24Z ~ field title \"old\"->\"new\" \"revise\" via tx\n",
);

const LOG_UNSORTED: &str = concat!(
    "branch: main | rev 945 | 7 rows\n",
    "rev 940 c0a1b2c3e lane/hist dev#2 developer 2026-03-04T12:00Z ordinary \"commit\" ops:1\n",
    "rev 943 c0a1b2c3f main dev#1 developer 2026-03-04T12:09Z ordinary \"other\" ops:3\n",
    "rev 941 c0a1b2c3d main gate#1 orchestrator 2026-03-04T12:05Z merge \"merge\\\"lane\\\"\" ops:12\n",
);

const HISTORY_TIED: &str = concat!(
    "branch: lane/hist | rev 930 | 2 rows\n",
    "rev 928 ca1b2c3d4 lane/hist dev#2 developer 2026-03-04T11:03Z ~ status open->done \"complete\" via tx.complete\n",
    "rev 928 cde45abcd lane/hist dev#2 developer 2026-03-04T10:50Z ~ field path old/notes->new/notes \"move\" via file mv\n",
);

const LOG_TIED: &str = concat!(
    "branch: main | rev 945 | 2 rows\n",
    "rev 941 c0a1b2c3d main gate#1 orchestrator 2026-03-04T12:05Z merge \"merge\\\"lane\\\"\" ops:12\n",
    "rev 941 c0a1b2c3e lane/hist dev#2 developer 2026-03-04T12:00Z ordinary \"commit\" ops:1\n",
);

const HISTORY_EMPTY: &str = "branch: lane/hist | rev 930 | 0 rows\n";
const LOG_EMPTY: &str = "branch: main | rev 945 | 0 rows\n";

#[test]
fn history_log_preserves_supplied_order_and_header_count() {
    use serde_json::json;

    let all = cases();
    let history = &all["shape-history-named"];
    let log = &all["shape-log-named"];
    let history_rows = &history["body"]["rows"];
    let log_rows = &log["body"]["rows"];
    let mut other = log_rows[1].clone();
    other["log"]["seq"] = json!(943);
    other["log"]["c8"] = json!("c0a1b2c3f");
    other["log"]["ref"] = json!("main");
    other["log"]["actor"] = json!("dev#1");
    other["log"]["at"] = json!("2026-03-04T12:09Z");
    other["log"]["message"] = json!("other");
    other["log"]["ops"] = json!(3);
    let mut history_tied = history_rows[1].clone();
    history_tied["history"]["seq"] = json!(928);
    let mut log_tied = log_rows[1].clone();
    log_tied["log"]["seq"] = json!(941);

    for (fixture, count, rows, expected) in [
        (
            history,
            7,
            json!([history_rows[6], history_rows[0], history_rows[3]]),
            HISTORY_UNSORTED,
        ),
        (
            log,
            7,
            json!([log_rows[1], other, log_rows[0]]),
            LOG_UNSORTED,
        ),
        (
            history,
            2,
            json!([history_rows[0], history_tied]),
            HISTORY_TIED,
        ),
        (log, 2, json!([log_rows[0], log_tied]), LOG_TIED),
        (history, 0, json!([]), HISTORY_EMPTY),
        (log, 0, json!([]), LOG_EMPTY),
    ] {
        let mut fixture = fixture.clone();
        fixture["header"]["rows"] = json!(count);
        fixture["body"]["rows"] = rows;
        let input = input::load_value(&fixture).expect("named result loads");
        assert_history_log_bytes("fixture order and header count", &input, expected);
    }
}

fn history_log_test_prefix(
    seq: u64,
    c8: &str,
    ref_name: &str,
    actor: &str,
    role: &str,
    time: &str,
) -> input::HistoryPrefix {
    input::HistoryPrefix {
        seq,
        c8: c8.into(),
        ref_name: ref_name.into(),
        actor: actor.into(),
        role: role.into(),
        at: format!("2026-03-04T{time}Z"),
    }
}

fn history_log_test_input(header: Header, body: Body) -> Input {
    Input {
        header,
        reads: Vec::new(),
        body,
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: false,
            diagnostics: Vec::new(),
        },
    }
}

fn typed_history_rows() -> Vec<input::HistoryRow> {
    use DiffAspect::{Body, Edge, Exists, Field, Status};
    use DiffChange::{Added, Changed, Removed};
    use input::HistoryContent as Content;

    let lane =
        |seq, c8, time| history_log_test_prefix(seq, c8, "lane/hist", "dev#2", "developer", time);
    let text = |value: &str| LqValue::Text {
        text: value.into(),
        free: false,
    };
    [
        (
            lane(928, "ca1b2c3d4", "11:03"),
            Changed,
            Status,
            Some("status"),
            Content::Values {
                before: LqValue::Enum("open".into()),
                after: LqValue::Enum("done".into()),
            },
            "complete",
            "tx.complete",
        ),
        (
            lane(927, "cde45abcd", "10:50"),
            Changed,
            Field,
            Some("path"),
            Content::Values {
                before: text("old/notes"),
                after: text("new/notes"),
            },
            "move",
            "file mv",
        ),
        (
            history_log_test_prefix(926, "cb1b2c3d4", "main", "dev#1", "developer", "10:41"),
            Added,
            Exists,
            None,
            Content::Created {
                node_kind: "task".into(),
            },
            "draft\nitem",
            "tx.add",
        ),
        (
            lane(925, "cc1b2c3d4", "10:24"),
            Changed,
            Field,
            Some("title"),
            Content::Values {
                before: text("old"),
                after: text("new"),
            },
            "revise",
            "tx",
        ),
        (
            lane(924, "cd1b2c3d4", "10:18"),
            Changed,
            Body,
            None,
            Content::BodyCounts {
                lines: 8,
                added: 2,
                removed: 1,
            },
            "update",
            "mcp.write",
        ),
        (
            lane(923, "ce1b2c3d4", "10:12"),
            Changed,
            Body,
            None,
            Content::BodyDropped,
            "trim",
            "tx",
        ),
        (
            lane(922, "cf1b2c3d4", "10:07"),
            Removed,
            Edge,
            None,
            Content::Edge {
                edge_type: "BLOCKS".into(),
                target: 17,
            },
            "unlink",
            "merge",
        ),
        (
            lane(921, "c0012abcd", "10:04"),
            Added,
            Edge,
            None,
            Content::Edge {
                edge_type: "BLOCKS".into(),
                target: 19,
            },
            "link",
            "tx",
        ),
        (
            lane(920, "c0123abcd", "10:00"),
            Removed,
            Exists,
            None,
            Content::Deleted {
                title: "old".into(),
                reason: "obsolete".into(),
                replacement: 18,
            },
            "retire",
            "file rm",
        ),
    ]
    .into_iter()
    .map(
        |(prefix, op, aspect, name, content, message, via)| input::HistoryRow {
            prefix,
            op,
            aspect,
            name: name.map(str::to_owned),
            content,
            message: message.into(),
            via: via.into(),
        },
    )
    .collect()
}

fn typed_log_rows() -> [input::LogRow; 2] {
    [
        input::LogRow {
            prefix: history_log_test_prefix(
                941,
                "c0a1b2c3d",
                "main",
                "gate#1",
                "orchestrator",
                "12:05",
            ),
            kind: "merge".into(),
            message: "merge\"lane\"".into(),
            ops: 12,
        },
        input::LogRow {
            prefix: history_log_test_prefix(
                940,
                "c0a1b2c3e",
                "lane/hist",
                "dev#2",
                "developer",
                "12:00",
            ),
            kind: "ordinary".into(),
            message: "commit".into(),
            ops: 1,
        },
    ]
}

#[test]
fn history_log_typed_and_serialized_share_goldens() {
    use serde_json::json;

    let history = typed_history_rows();
    let log = typed_log_rows();
    let history_header = |rows| Header::base("lane/hist", 930, None, rows);
    let log_header = |rows| Header::base("main", 945, None, rows);
    let make_history = |count, rows| {
        history_log_test_input(
            history_header(count),
            Body::history_result(rows).expect("typed History"),
        )
    };
    let make_log = |count, rows| {
        history_log_test_input(
            log_header(count),
            Body::log_result(rows).expect("typed Log"),
        )
    };
    let all = cases();
    let table = Body {
        shape: Shape::Table,
        columns: vec!["seq".into(), "commit".into()],
        rows: vec![Row::Cells(vec![
            LqValue::Revision(928),
            LqValue::Commit("ca1b2c3d4".into()),
        ])],
    };
    for (id, mut typed) in [
        ("shape-history-named", make_history(9, history.clone())),
        ("shape-log-named", make_log(2, log.to_vec())),
    ] {
        let fixture = &all[id];
        let by_value = input::load_value(fixture).expect("load_value admits named result");
        let by_text = input::load(&fixture.to_string()).expect("load admits named result");
        let golden = golden_text(id);
        assert_eq!(typed, by_value);
        assert_eq!(typed, by_text);
        for input in [&typed, &by_value, &by_text] {
            assert_history_log_bytes(id, input, &golden);
        }
        assert!(typed.body.columns.is_empty());
        assert!(typed.body.rows.is_empty());
        typed.body.columns.clone_from(&table.columns);
        typed.body.rows.clone_from(&table.rows);
        assert_eq!(render_table(&typed.body), "");
        assert_history_log_bytes(id, &typed, &golden);
    }
    assert_eq!(render_table(&table), "seq  commit\n928  ca1b2c3d4\n");
    let table_input = history_log_test_input(history_header(1), table);
    assert_history_log_bytes("typed ordinary Table", &table_input, HISTORY_LOG_TABLE);

    let mut history_tied = history[1].clone();
    history_tied.prefix.seq = 928;
    let mut log_tied = log[1].clone();
    log_tied.prefix.seq = 941;
    let log_other = input::LogRow {
        prefix: history_log_test_prefix(943, "c0a1b2c3f", "main", "dev#1", "developer", "12:09"),
        kind: "ordinary".into(),
        message: "other".into(),
        ops: 3,
    };
    for (input, expected) in [
        (
            make_history(
                7,
                vec![history[6].clone(), history[0].clone(), history[3].clone()],
            ),
            HISTORY_UNSORTED,
        ),
        (
            make_log(7, vec![log[1].clone(), log_other, log[0].clone()]),
            LOG_UNSORTED,
        ),
        (
            make_history(2, vec![history[0].clone(), history_tied]),
            HISTORY_TIED,
        ),
        (make_log(2, vec![log[0].clone(), log_tied]), LOG_TIED),
        (make_history(0, Vec::new()), HISTORY_EMPTY),
        (make_log(0, Vec::new()), LOG_EMPTY),
    ] {
        assert_history_log_bytes("typed order and header count", &input, expected);
    }

    let kinds = [
        "ordinary",
        "merge",
        "sync",
        "revert",
        "cherry-pick",
        "checkpoint",
    ];
    let mut kind_fixture = all["shape-log-named"].clone();
    kind_fixture["header"]["rows"] = json!(6);
    let fixture_sample = kind_fixture["body"]["rows"][1].clone();
    let typed_kinds = kinds
        .iter()
        .map(|kind| input::LogRow {
            kind: (*kind).into(),
            ..log[1].clone()
        })
        .collect();
    kind_fixture["body"]["rows"] = json!(kinds.map(|kind| {
        let mut row = fixture_sample.clone();
        row["log"]["kind"] = json!(kind);
        row
    }));
    let expected = concat!(
        "branch: main | rev 945 | 6 rows\n",
        "rev 940 c0a1b2c3e lane/hist dev#2 developer 2026-03-04T12:00Z ordinary \"commit\" ops:1\n",
        "rev 940 c0a1b2c3e lane/hist dev#2 developer 2026-03-04T12:00Z merge \"commit\" ops:1\n",
        "rev 940 c0a1b2c3e lane/hist dev#2 developer 2026-03-04T12:00Z sync \"commit\" ops:1\n",
        "rev 940 c0a1b2c3e lane/hist dev#2 developer 2026-03-04T12:00Z revert \"commit\" ops:1\n",
        "rev 940 c0a1b2c3e lane/hist dev#2 developer 2026-03-04T12:00Z cherry-pick \"commit\" ops:1\n",
        "rev 940 c0a1b2c3e lane/hist dev#2 developer 2026-03-04T12:00Z checkpoint \"commit\" ops:1\n",
    );
    for input in [
        make_log(6, typed_kinds),
        input::load_value(&kind_fixture).expect("fixture Log kinds"),
        input::load(&kind_fixture.to_string()).expect("serialized Log kinds"),
    ] {
        assert_history_log_bytes("all F06 kinds", &input, expected);
    }

    for kind in [
        "invalid-kind",
        "ordinary\n",
        "or\rdinary",
        " ordinary",
        "ordinary ",
        "Merge",
    ] {
        let bad = input::LogRow {
            kind: kind.into(),
            ..log[1].clone()
        };
        assert_eq!(
            Body::log_result(vec![bad]).expect_err("invalid typed Log kind"),
            "input.body.rows[0].log.kind: expected an F06 commit kind",
        );
    }
    for (before, error) in [
        (LqValue::F64(f64::INFINITY), "non-finite f64 is refused"),
        (
            LqValue::Enum("open\nextra".into()),
            "History value renders an unescaped line ending",
        ),
    ] {
        let row = input::HistoryRow {
            content: input::HistoryContent::Values {
                before,
                after: LqValue::Enum("done".into()),
            },
            ..history[0].clone()
        };
        assert_eq!(
            Body::history_result(vec![row]).expect_err("invalid typed History operand"),
            format!("input.body.rows[0].history.what.before: {error}"),
        );
    }
}

struct DeletionShape {
    fixture: &'static str,
    key: &'static str,
    operation_key: &'static str,
    complete_reason: &'static str,
    replacement: u64,
    guard_error: &'static str,
    expected: [&'static str; 6],
}

const DIFF_DELETION: DeletionShape = DeletionShape {
    fixture: "shape-diff-three-dot",
    key: "diff",
    operation_key: "change",
    complete_reason: "superseded in lane",
    replacement: 420,
    guard_error: "Diff content does not match aspect and change",
    expected: [
        concat!(
            "branch: lane/diff | rev 1511 | diff left...right (LCA rev 1490 c0a1b2c3d) | 1 row\n",
            "- #419 task exists \"Old reader\" deleted [theirs] rev 1503 dev#4\n",
        ),
        concat!(
            "branch: lane/diff | rev 1511 | diff left...right (LCA rev 1490 c0a1b2c3d) | 1 row\n",
            "- #419 task exists \"Old reader\" deleted (\"retired \\\"lane\\\"\\\\note\\ncafé\") [theirs] rev 1503 dev#4\n",
        ),
        concat!(
            "branch: lane/diff | rev 1511 | diff left...right (LCA rev 1490 c0a1b2c3d) | 1 row\n",
            "- #419 task exists \"Old reader\" deleted (replaced_by #420) [theirs] rev 1503 dev#4\n",
        ),
        concat!(
            "branch: lane/diff | rev 1511 | diff left...right (LCA rev 1490 c0a1b2c3d) | 1 row\n",
            "- #419 task exists \"Old reader\" deleted (\"\") [theirs] rev 1503 dev#4\n",
        ),
        concat!(
            "branch: lane/diff | rev 1511 | diff left...right (LCA rev 1490 c0a1b2c3d) | 1 row\n",
            "- #419 task exists \"Old reader\" deleted (\"\", replaced_by #420) [theirs] rev 1503 dev#4\n",
        ),
        concat!(
            "branch: lane/diff | rev 1511 | diff left...right (LCA rev 1490 c0a1b2c3d) | 1 row\n",
            "- #419 task exists \"Old reader\" deleted (\"superseded in lane\", replaced_by #420) [theirs] rev 1503 dev#4\n",
        ),
    ],
};

const HISTORY_DELETION: DeletionShape = DeletionShape {
    fixture: "shape-history-named",
    key: "history",
    operation_key: "op",
    complete_reason: "obsolete",
    replacement: 18,
    guard_error: "History content does not match aspect and operation",
    expected: [
        concat!(
            "branch: lane/hist | rev 930 | 1 row\n",
            "rev 920 c0123abcd lane/hist dev#2 developer 2026-03-04T10:00Z - exists \"old\" deleted \"retire\" via file rm\n",
        ),
        concat!(
            "branch: lane/hist | rev 930 | 1 row\n",
            "rev 920 c0123abcd lane/hist dev#2 developer 2026-03-04T10:00Z - exists \"old\" deleted (\"retired \\\"lane\\\"\\\\note\\ncafé\") \"retire\" via file rm\n",
        ),
        concat!(
            "branch: lane/hist | rev 930 | 1 row\n",
            "rev 920 c0123abcd lane/hist dev#2 developer 2026-03-04T10:00Z - exists \"old\" deleted (replaced_by #18) \"retire\" via file rm\n",
        ),
        concat!(
            "branch: lane/hist | rev 930 | 1 row\n",
            "rev 920 c0123abcd lane/hist dev#2 developer 2026-03-04T10:00Z - exists \"old\" deleted (\"\") \"retire\" via file rm\n",
        ),
        concat!(
            "branch: lane/hist | rev 930 | 1 row\n",
            "rev 920 c0123abcd lane/hist dev#2 developer 2026-03-04T10:00Z - exists \"old\" deleted (\"\", replaced_by #18) \"retire\" via file rm\n",
        ),
        concat!(
            "branch: lane/hist | rev 930 | 1 row\n",
            "rev 920 c0123abcd lane/hist dev#2 developer 2026-03-04T10:00Z - exists \"old\" deleted (\"obsolete\", replaced_by #18) \"retire\" via file rm\n",
        ),
    ],
};

const ESCAPED_DELETION_REASON: &str = "retired \"lane\"\\note\ncafé";

#[derive(Clone, Copy)]
struct DeletionCase {
    name: &'static str,
    reason: Option<&'static str>,
    replacement: Option<u64>,
    expected: &'static str,
}

impl DeletionShape {
    fn cases(&self) -> [DeletionCase; 6] {
        let annotations = [
            ("neither", None, None),
            ("escaped-reason-only", Some(ESCAPED_DELETION_REASON), None),
            ("replacement-only", None, Some(self.replacement)),
            ("empty-reason-only", Some(""), None),
            (
                "empty-reason-and-replacement",
                Some(""),
                Some(self.replacement),
            ),
            (
                "complete",
                Some(self.complete_reason),
                Some(self.replacement),
            ),
        ];
        std::array::from_fn(|index| {
            let (name, reason, replacement) = annotations[index];
            DeletionCase {
                name,
                reason,
                replacement,
                expected: self.expected[index],
            }
        })
    }

    fn complete_wire(&self) -> Value {
        let mut fixture = cases().remove(self.fixture).expect("deletion fixture");
        let row = fixture["body"]["rows"]
            .as_array()
            .expect("deletion fixture rows")
            .iter()
            .find(|row| row[self.key]["what"]["kind"] == "deleted")
            .expect("deletion fixture row")
            .clone();
        fixture["header"]["rows"] = Value::from(1);
        fixture["body"]["rows"] = Value::Array(vec![row]);
        fixture
    }

    fn what<'a>(&self, fixture: &'a mut Value) -> &'a mut Map<String, Value> {
        fixture["body"]["rows"][0][self.key]["what"]
            .as_object_mut()
            .expect("deletion fixture what object")
    }

    fn label(&self, case: &str, encoding: &str, route: &str) -> String {
        format!("{}|{case}|{encoding}|{route}", self.key)
    }

    fn error(&self, message: &str) -> String {
        format!("input.body.rows[0].{}.what: {message}", self.key)
    }
}

#[derive(Clone, Copy)]
enum AnnotationField {
    Omitted,
    Null,
    Supplied,
}

impl AnnotationField {
    fn apply(self, what: &mut Map<String, Value>, key: &str, value: Option<impl Into<Value>>) {
        match self {
            Self::Omitted => {
                what.remove(key);
            }
            Self::Null => {
                what.insert(key.into(), Value::Null);
            }
            Self::Supplied => {
                what.insert(key.into(), value.expect("supplied annotation").into());
            }
        }
    }
}

impl DeletionCase {
    fn wire_encodings(&self) -> &'static [(&'static str, AnnotationField, AnnotationField)] {
        use AnnotationField::{Null, Omitted, Supplied};

        match (self.reason, self.replacement) {
            (None, None) => &[
                ("both-omitted", Omitted, Omitted),
                ("both-null", Null, Null),
                ("reason-omitted", Omitted, Null),
                ("replacement-omitted", Null, Omitted),
            ],
            (Some(_), None) => &[
                ("replacement-omitted", Supplied, Omitted),
                ("replacement-null", Supplied, Null),
            ],
            (None, Some(_)) => &[
                ("reason-omitted", Omitted, Supplied),
                ("reason-null", Null, Supplied),
            ],
            (Some(_), Some(_)) => &[("both-supplied", Supplied, Supplied)],
        }
    }
}

#[derive(Default)]
struct DeletionLedger {
    failures: usize,
    rows: Vec<String>,
}

impl DeletionLedger {
    fn record(&mut self, label: &str, matched: bool, outcome: &str) {
        let status = if matched { "ok" } else { "FAILED" };
        self.failures += usize::from(!matched);
        self.rows
            .push(format!("deletion-annotation|{label}|{status}|{outcome}"));
    }

    fn render(&mut self, label: &str, result: input::LoadResult<Input>, expected: &str) {
        match result {
            Ok(input) => {
                let actual = render(&input);
                if actual == expected {
                    self.record(label, true, "exact bytes");
                } else {
                    let actual_bytes = actual.as_bytes();
                    let expected_bytes = expected.as_bytes();
                    let offset = actual_bytes
                        .iter()
                        .zip(expected_bytes)
                        .position(|(actual, expected)| actual != expected)
                        .unwrap_or(actual_bytes.len().min(expected_bytes.len()));
                    self.record(
                        label,
                        false,
                        &format!(
                            "byte {offset}, expected length {}, actual length {}: expected {:?}, actual {:?}",
                            expected_bytes.len(),
                            actual_bytes.len(),
                            line_at(expected, offset),
                            line_at(&actual, offset),
                        ),
                    );
                }
            }
            Err(error) => self.record(label, false, &format!("admission error: {error}")),
        }
    }

    fn refuse<T>(&mut self, label: &str, result: input::LoadResult<T>, expected: &str) {
        match result {
            Err(error) if error == expected => self.record(label, true, &error),
            Err(error) => self.record(label, false, &format!("expected {expected}, got {error}")),
            Ok(_) => self.record(label, false, &format!("expected {expected}, admitted")),
        }
    }

    fn finish(self) {
        for row in self.rows {
            println!("{row}");
        }
        assert_eq!(self.failures, 0, "deletion annotation outcomes differ");
    }
}

fn deletion_wire_routes(
    value: &Value,
    text: &str,
) -> [(&'static str, input::LoadResult<Input>); 2] {
    [
        ("load_value", input::load_value(value)),
        ("load", input::load(text)),
    ]
}

fn check_serialized_deletion(shape: &DeletionShape) {
    let complete = shape.complete_wire();
    let mut ledger = DeletionLedger::default();
    for case in shape.cases() {
        for &(encoding, reason, replacement) in case.wire_encodings() {
            let mut witness = complete.clone();
            let what = shape.what(&mut witness);
            reason.apply(what, "reason", case.reason);
            replacement.apply(what, "replacement", case.replacement);
            for (route, result) in deletion_wire_routes(&witness, &witness.to_string()) {
                let label = shape.label(case.name, encoding, route);
                ledger.render(&label, result, case.expected);
            }
        }
    }
    ledger.finish();
}

#[test]
fn diff_deletion_annotations_serialized_bytes() {
    check_serialized_deletion(&DIFF_DELETION);
}

#[test]
fn history_deletion_annotations_serialized_bytes() {
    check_serialized_deletion(&HISTORY_DELETION);
}

struct DeletionGuard {
    name: &'static str,
    aspect: DiffAspect,
    operation: DiffChange,
    wire_aspect: &'static str,
    diff_change: &'static str,
    history_operation: &'static str,
}

const DELETION_GUARDS: [DeletionGuard; 3] = [
    DeletionGuard {
        name: "exists-added",
        aspect: DiffAspect::Exists,
        operation: DiffChange::Added,
        wire_aspect: "exists",
        diff_change: "added",
        history_operation: "+",
    },
    DeletionGuard {
        name: "exists-changed",
        aspect: DiffAspect::Exists,
        operation: DiffChange::Changed,
        wire_aspect: "exists",
        diff_change: "changed",
        history_operation: "~",
    },
    DeletionGuard {
        name: "field-removed",
        aspect: DiffAspect::Field,
        operation: DiffChange::Removed,
        wire_aspect: "field",
        diff_change: "removed",
        history_operation: "-",
    },
];

const BAD_DELETION_REASON: &str = "field `reason` must be a string or null";
const BAD_DELETION_REPLACEMENT: &str = "field `replacement` must be a non-negative integer or null";
const BAD_DELETION_TITLE: &str = "required field `title` must be a string";

#[test]
fn diff_history_deletion_annotations_reject_malformed_json() {
    let mut ledger = DeletionLedger::default();
    for shape in [&DIFF_DELETION, &HISTORY_DELETION] {
        let complete = shape.complete_wire();
        for (case, field, value, message) in [
            (
                "reason-number",
                "reason",
                Some(Value::from(1)),
                BAD_DELETION_REASON,
            ),
            (
                "reason-bool",
                "reason",
                Some(Value::from(true)),
                BAD_DELETION_REASON,
            ),
            (
                "replacement-negative",
                "replacement",
                Some(Value::from(-1)),
                BAD_DELETION_REPLACEMENT,
            ),
            (
                "replacement-fraction",
                "replacement",
                Some(Value::from(1.5)),
                BAD_DELETION_REPLACEMENT,
            ),
            (
                "replacement-string",
                "replacement",
                Some(Value::from("1")),
                BAD_DELETION_REPLACEMENT,
            ),
            ("title-omitted", "title", None, BAD_DELETION_TITLE),
            ("title-null", "title", Some(Value::Null), BAD_DELETION_TITLE),
            (
                "unknown-key",
                "replaced_by",
                Some(Value::from(shape.replacement)),
                "unknown key `replaced_by`",
            ),
        ] {
            let mut witness = complete.clone();
            let what = shape.what(&mut witness);
            if let Some(value) = value {
                what.insert(field.into(), value);
            } else {
                what.remove(field);
            }
            for (route, result) in deletion_wire_routes(&witness, &witness.to_string()) {
                ledger.refuse(
                    &shape.label(case, "malformed-field", route),
                    result,
                    &shape.error(message),
                );
            }
        }

        let overflow = complete.to_string().replacen(
            &format!("\"replacement\":{}", shape.replacement),
            "\"replacement\":18446744073709551616",
            1,
        );
        let label = |route| shape.label("replacement-overflow", "malformed-field", route);
        match serde_json::from_str::<Value>(&overflow) {
            Ok(parsed) => {
                let replacement = &parsed["body"]["rows"][0][shape.key]["what"]["replacement"];
                ledger.record(
                    &label("serde_json"),
                    replacement.is_number() && replacement.as_u64().is_none(),
                    &format!(
                        "raw token 18446744073709551616 parsed as {replacement}, as_u64={:?}",
                        replacement.as_u64()
                    ),
                );
                ledger.refuse(
                    &label("load_value"),
                    input::load_value(&parsed),
                    &shape.error(BAD_DELETION_REPLACEMENT),
                );
            }
            Err(error) => ledger.record(
                &label("serde_json"),
                false,
                &format!("parse error: {error}"),
            ),
        }
        ledger.refuse(
            &label("load"),
            input::load(&overflow),
            &shape.error(BAD_DELETION_REPLACEMENT),
        );

        let mut reason_only = complete;
        let what = shape.what(&mut reason_only);
        what.insert("reason".into(), Value::from(ESCAPED_DELETION_REASON));
        what.remove("replacement");
        for guard in &DELETION_GUARDS {
            let mut witness = reason_only.clone();
            let row = &mut witness["body"]["rows"][0][shape.key];
            row["aspect"] = Value::from(guard.wire_aspect);
            row[shape.operation_key] = Value::from(if shape.key == "diff" {
                guard.diff_change
            } else {
                guard.history_operation
            });
            for (route, result) in deletion_wire_routes(&witness, &witness.to_string()) {
                ledger.refuse(
                    &shape.label(guard.name, "replacement-omitted", route),
                    result,
                    &shape.error(shape.guard_error),
                );
            }
        }
    }
    ledger.finish();
}

fn check_typed_deletion<C: PartialEq>(
    shape: &DeletionShape,
    legacy: C,
    optional_content: impl Fn(DeletionCase) -> C,
    build: impl Fn(DiffAspect, DiffChange, C) -> input::LoadResult<Body>,
) {
    let mut template = load_case(shape.fixture);
    template.header.rows = 1;
    let with_body = |body| Input {
        body,
        ..template.clone()
    };
    let mut ledger = DeletionLedger::default();
    let cases = shape.cases();
    let (complete, optional_cases) = cases.split_last().expect("complete deletion case");
    for &case in optional_cases {
        let body = build(
            DiffAspect::Exists,
            DiffChange::Removed,
            optional_content(case),
        );
        ledger.render(
            &shape.label(case.name, "optional-carrier", "typed"),
            body.map(&with_body),
            case.expected,
        );
    }

    let optional = optional_content(*complete);
    ledger.record(
        &shape.label(complete.name, "public-content", "typed"),
        legacy != optional,
        "public variants are distinct",
    );
    let legacy_body = build(DiffAspect::Exists, DiffChange::Removed, legacy);
    let optional_body = build(DiffAspect::Exists, DiffChange::Removed, optional);
    ledger.record(
        &shape.label(complete.name, "sealed-body", "typed"),
        matches!((&legacy_body, &optional_body), (Ok(legacy), Ok(optional)) if legacy == optional),
        "both carriers lower to equal bodies",
    );
    for (carrier, body) in [
        ("legacy-carrier", legacy_body),
        ("optional-carrier", optional_body),
    ] {
        ledger.render(
            &shape.label(complete.name, carrier, "typed"),
            body.map(&with_body),
            complete.expected,
        );
    }

    for guard in &DELETION_GUARDS {
        ledger.refuse(
            &shape.label(guard.name, "optional-carrier", "typed"),
            build(guard.aspect, guard.operation, optional_content(cases[1])),
            &shape.error(shape.guard_error),
        );
    }
    ledger.finish();
}

#[test]
fn diff_deletion_annotations_typed_bytes() {
    let shape = &DIFF_DELETION;
    check_typed_deletion(
        shape,
        DiffContent::Deleted {
            title: "Old reader".into(),
            reason: shape.complete_reason.into(),
            replacement: shape.replacement,
        },
        |case| DiffContent::DeletedWithOptionalAnnotations {
            title: "Old reader".into(),
            reason: case.reason.map(str::to_owned),
            replacement: case.replacement,
        },
        |aspect, change, content| {
            let mut row = diff_row(change, 419, "task", aspect, content);
            row.side = Some(DiffSide::Theirs);
            row.origin = Some(DiffOrigin {
                seq: 1503,
                actor: "dev#4".into(),
            });
            Body::diff_result(DiffMode::ThreeDot, vec![row])
        },
    );
}

#[test]
fn history_deletion_annotations_typed_bytes() {
    use input::HistoryContent;

    let shape = &HISTORY_DELETION;
    check_typed_deletion(
        shape,
        HistoryContent::Deleted {
            title: "old".into(),
            reason: shape.complete_reason.into(),
            replacement: shape.replacement,
        },
        |case| HistoryContent::DeletedWithOptionalAnnotations {
            title: "old".into(),
            reason: case.reason.map(str::to_owned),
            replacement: case.replacement,
        },
        |aspect, op, content| {
            Body::history_result(vec![input::HistoryRow {
                prefix: history_log_test_prefix(
                    920,
                    "c0123abcd",
                    "lane/hist",
                    "dev#2",
                    "developer",
                    "10:00",
                ),
                op,
                aspect,
                name: None,
                content,
                message: "retire".into(),
                via: "file rm".into(),
            }])
        },
    );
}
