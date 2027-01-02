//! The golden harness of WP-71a rung 1: one test per case id, the index check, and the header part limits of
//! F19 §4.2 checked on both the renderer and the goldens.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::num::NonZeroU64;
use std::path::PathBuf;
use std::time::Duration;

use moirai_model::merge::Violation;
use moirai_model::schema::ItemKey;
use moirai_model::state::{Aspect, Key};
use moirai_model::value::Nid;

use moirai_lqbench::footer::{BudgetUse, HintDisplay, render_footer};
use moirai_lqbench::header::{self, PartCounts, SearchDisplay, SearchScope, SearchTier};
use moirai_lqbench::input::{
    self, AcrossGroup, AcrossValue, BlockerReason, BlockerRow, Body, BoundTree, CanonicalPath,
    CanonicalRoot, ChangeRow, ConflictFacts, Designation, DetailBody, DiagClass, Diagnostic,
    DiffAspect, DiffChange, DiffContent, DiffDropped, DiffMode, DiffOrigin, DiffRow, DiffSide,
    Dirty, DropReason, Files, Flag, Footer, GitCommit, Header, Input, LinksAction, LinksHandle,
    LinksPart, LinksRow, LinksSource, LinksState, NamedDisplayContext, NamedDisplayFacts,
    NamedDisplayKind, NamedDisplayOccurrence, NodeRow, NormalizationCollisionMarker, Recompute,
    ResolvedHead, Row, Shape, ShortRef, Tombstone, TreeAccess, Value as LqValue, View,
    ViolationFacts,
};
use moirai_lqbench::render::{
    DetailUidDisplay, NodeExtraBodyDisplay, PageDisplay, ProjectedBody, TableBodyDisplay, render,
    render_compact_nodes, render_compact_nodes_with_budget_use,
    render_compact_nodes_with_extra_bodies, render_compact_nodes_with_extras, render_compact_tree,
    render_compact_with_page_display, render_for_read, render_normalization_collision_marker,
    render_with_budget_use, render_with_detail_uids, render_with_hints,
    render_with_node_extra_bodies, render_with_page_display, render_with_search,
    render_with_table_bodies,
};
use moirai_lqbench::shape::{render_body, render_table};
use serde_json::{Map, Value, json};

const R16_LINKS_DETAIL_GOLDEN_ID: &str = "shape-links-r16-detail";
const R16_LINKS_TRASH_GOLDEN_ID: &str = "shape-links-r16-trash";
const R16_MARKER_QUALIFIED_GOLDEN_ID: &str = "r16-marker-qualified-at-limit";
const R16_MARKER_BARE_GOLDEN_ID: &str = "r16-marker-bare-above-limit";

fn render_dir() -> PathBuf {
    let root = env!("CARGO_MANIFEST_DIR");
    PathBuf::from(format!("{root}/../../fixtures/lqbench/render"))
}

fn try_cases() -> input::LoadResult<Map<String, Value>> {
    let path = render_dir().join("cases.json");
    let text =
        fs::read_to_string(&path).map_err(|error| format!("cases.json is readable: {error:?}"))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|error| format!("cases.json is JSON: {error:?}"))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err("cases.json holds an object of case id to input".to_owned()),
    }
}

fn cases() -> Map<String, Value> {
    try_cases().unwrap_or_else(|error| panic!("{error}"))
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

fn try_golden_text(id: &str) -> input::LoadResult<String> {
    let path = render_dir().join(format!("{id}.txt"));
    fs::read_to_string(&path).map_err(|error| format!("{path:?} is readable: {error}"))
}

fn golden_text(id: &str) -> String {
    try_golden_text(id).unwrap_or_else(|error| panic!("{error}"))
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
    for id in [
        R16_LINKS_DETAIL_GOLDEN_ID,
        R16_LINKS_TRASH_GOLDEN_ID,
        R16_MARKER_QUALIFIED_GOLDEN_ID,
        R16_MARKER_BARE_GOLDEN_ID,
    ] {
        assert!(
            case_ids.insert(id.to_owned()),
            "duplicate golden case ID {id}"
        );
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

const FILELESS_HEADER: &str = "branch: main | rev 7 | 1 row\n";
const LONG_SCAN_HEADER: &str =
    "branch: main | rev 7 | 1 row | search: 2 terms | titles+abstracts+bodies | scan\n";

fn fileless_search_input() -> Input {
    let seed = load_case("header-base");
    Input {
        header: Header {
            branch: "main".to_owned(),
            rev: input::Rev::Seq(7),
            view: None,
            descriptor: None,
            rows: 1,
            files: Files::Fileless,
            recompute: None,
            schema: None,
            behind: None,
        },
        reads: seed.reads,
        body: seed.body,
        footer: seed.footer,
    }
}

fn fileless_search_document() -> Value {
    let mut document = cases().remove("header-base").expect("header-base case");
    document["header"] = json!({"branch": "main", "rev": {"kind": "seq", "seq": 7}, "rows": 1});
    document
}

fn header_base_suffix(golden: &str) -> &str {
    golden.split_once('\n').expect("header-base header LF").1
}

#[test]
fn header_search_display_fields() {
    use SearchScope::{TitlesAbstractsAndBodies, TitlesAndAbstracts};
    use SearchTier::{Index, Scan};

    let mut input = fileless_search_input();
    let golden = golden_text("header-base");
    let suffix = header_base_suffix(&golden);
    let cases = [
        (
            2,
            TitlesAndAbstracts,
            Index,
            "branch: main | rev 7 | 1 row | search: 2 terms | titles+abstracts | index\n",
        ),
        (
            2,
            TitlesAndAbstracts,
            Scan,
            "branch: main | rev 7 | 1 row | search: 2 terms | titles+abstracts | scan\n",
        ),
        (
            2,
            TitlesAbstractsAndBodies,
            Index,
            "branch: main | rev 7 | 1 row | search: 2 terms | titles+abstracts+bodies | index\n",
        ),
        (2, TitlesAbstractsAndBodies, Scan, LONG_SCAN_HEADER),
        (
            12_345,
            TitlesAbstractsAndBodies,
            Scan,
            "branch: main | rev 7 | 1 row | search: 12345 terms | titles+abstracts+bodies | scan\n",
        ),
    ];
    let (actual, expected): (Vec<_>, Vec<_>) = cases
        .into_iter()
        .map(|(terms, scope, tier, header)| {
            let search = SearchDisplay { terms, scope, tier };
            (
                render_with_search(&input, &search),
                format!("{header}{suffix}"),
            )
        })
        .unzip();

    input.header.files = Files::Unbound;
    input.header.recompute = Some(Recompute::Replayed { nodes: 2, ops: 2 });
    input.header.schema = Some(2);
    input.header.behind = Some(9);
    let search = SearchDisplay {
        terms: 2,
        scope: TitlesAndAbstracts,
        tier: Index,
    };
    let supplied = render_with_search(&input, &search);
    let legacy = render(&input);
    let rich_supplied_header = concat!(
        "branch: main | rev 7 | 1 row | files: no tree bound | search: 2 terms | titles+abstracts | index",
        " | derived recomputed for 2 nodes (2 ops replayed) | schema v2 | behind main 9\n",
    );
    let rich_legacy_header = concat!(
        "branch: main | rev 7 | 1 row | files: no tree bound",
        " | derived recomputed for 2 nodes (2 ops replayed) | schema v2 | behind main 9\n",
    );

    eprintln!("fileless: {actual:#?}\nrich with facts: {supplied:?}\nrich legacy: {legacy:?}");
    assert_eq!(legacy, format!("{rich_legacy_header}{suffix}"));
    assert_eq!(actual, expected);
    assert_eq!(supplied, format!("{rich_supplied_header}{suffix}"));
}

#[test]
fn header_search_supplied_facts_match_loaded_input() {
    let typed = fileless_search_input();
    let loaded =
        input::load(&fileless_search_document().to_string()).expect("fileless search seed loads");
    let search = SearchDisplay {
        terms: 2,
        scope: SearchScope::TitlesAbstractsAndBodies,
        tier: SearchTier::Scan,
    };
    let supplied = [
        render_with_search(&typed, &search),
        render_with_search(&loaded, &search),
    ];
    let legacy = [render(&typed), render(&loaded)];
    let golden = golden_text("header-base");
    let suffix = header_base_suffix(&golden);
    let expected_supplied = format!("{LONG_SCAN_HEADER}{suffix}");
    let expected_legacy = format!("{FILELESS_HEADER}{suffix}");

    eprintln!("supplied (typed, loaded): {supplied:#?}\nlegacy (typed, loaded): {legacy:#?}");
    assert_eq!(legacy, [expected_legacy.as_str(), expected_legacy.as_str()]);
    assert_eq!(
        supplied,
        [expected_supplied.as_str(), expected_supplied.as_str()]
    );
}

#[test]
fn header_search_legacy_calls_and_loader() {
    let input = fileless_search_input();
    let header = header::render_header(&input.header);
    let counts = header::part_counts(&input.header);
    let ordinary = render(&input);
    let read = [
        render_for_read(&input, false),
        render_for_read(&input, true),
    ];
    let read_headers = read
        .each_ref()
        .map(|text| text.split_inclusive('\n').next().expect("first read line"));
    let mut document = fileless_search_document();
    document["header"]["search"] =
        json!({"terms": 2, "scope": "titles+abstracts", "tier": "index"});
    let rejected = input::load(&document.to_string()).expect_err("closed header rejects search");
    let golden = golden_text("header-base");
    let suffix = header_base_suffix(&golden);

    eprintln!(
        "header: {header:?}\ncounts: {counts:?}\nordinary: {ordinary:?}\nread headers: {read_headers:?}\nloader: {rejected}"
    );
    assert_eq!(header, "branch: main | rev 7 | 1 row");
    assert_eq!((counts.base, counts.files, counts.extras), (28, 0, 0));
    assert_eq!(ordinary, format!("{FILELESS_HEADER}{suffix}"));
    assert_eq!(read_headers, [FILELESS_HEADER, FILELESS_HEADER]);
    assert_eq!(rejected, "input.header: unknown key `search`");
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

fn duration_document(shape: &str, columns: &[&str], rows: Vec<Value>) -> Value {
    json!({
        "header": {"branch":"main", "rev":{"kind":"seq", "seq":7}, "rows":rows.len()},
        "reads": [],
        "body": {"shape":shape, "columns":columns, "rows":rows},
        "footer": {"live_page":false, "duplicate_rows":0, "diagnostics":[]}
    })
}

fn duration_cell(milliseconds: i64) -> Value {
    json!({"type":"duration", "duration":milliseconds})
}

fn duration_table(cells: impl IntoIterator<Item = Value>) -> Value {
    let rows = cells
        .into_iter()
        .map(|cell| json!({"cells":[cell]}))
        .collect();
    duration_document("table", &["elapsed"], rows)
}

fn typed_duration_input(body: Body) -> Input {
    Input {
        header: Header::base("main", 7, None, body.rows.len() as u64),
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

fn typed_duration_table(cells: impl IntoIterator<Item = LqValue>) -> Input {
    typed_duration_input(Body {
        shape: Shape::Table,
        columns: vec!["elapsed".to_owned()],
        rows: cells
            .into_iter()
            .map(|cell| Row::Cells(vec![cell]))
            .collect(),
    })
}

fn assert_duration_text(label: &str, input: &Input, expected: &str) {
    assert_rendered_text(label, &render(input), expected);
    assert_rendered_text(label, &render_for_read(input, false), expected);
}

fn assert_duration_wire_text(label: &str, fixture: &Value, expected: &str) {
    let from_text = input::load(&fixture.to_string())
        .unwrap_or_else(|error| panic!("{label}, text loader: {error}"));
    let from_value =
        input::load_value(fixture).unwrap_or_else(|error| panic!("{label}, value loader: {error}"));
    assert_eq!(from_text, from_value, "{label}");
    assert_duration_text(label, &from_text, expected);
    assert_duration_text(label, &from_value, expected);
}

#[test]
fn duration_values_render_ordinary_table() {
    let milliseconds = [
        604_800_000,
        86_400_000,
        3_600_000,
        5_400_000,
        60_000,
        90_000,
        1_500,
        -5_400_000,
        -1_500,
        0,
        i64::MIN,
        i64::MAX,
    ];
    let expected = concat!(
        "branch: main | rev 7 | 12 rows\n",
        "elapsed\n1w\n1d\n1h\n90m\n1m\n90s\n1500ms\n-90m\n-1500ms\n0ms\n",
        "-9223372036854775808ms\n9223372036854775807ms\n",
    );
    let fixture = duration_table(milliseconds.map(duration_cell));
    assert_duration_wire_text("ordinary duration table", &fixture, expected);
    let typed = typed_duration_table(milliseconds.map(LqValue::Duration));
    assert_duration_text("typed ordinary duration table", &typed, expected);
}

#[test]
fn duration_values_render_in_collections_and_extras() {
    let nested = duration_table([json!({"type":"map", "map":[
        {"key":"z", "value":{"type":"list", "list":[duration_cell(90_000), duration_cell(-1_500)]}},
        {"key":"a", "value":{"type":"set", "list":[duration_cell(0), duration_cell(-5_400_000)]}}
    ]})]);
    let expected_table = "branch: main | rev 7 | 1 row\nelapsed\n{z:[90s,-1500ms],a:[0ms,-90m]}\n";
    assert_duration_wire_text("nested duration table", &nested, expected_table);
    let typed = typed_duration_table([LqValue::Map(vec![
        (
            "z".to_owned(),
            LqValue::List(vec![LqValue::Duration(90_000), LqValue::Duration(-1_500)]),
        ),
        (
            "a".to_owned(),
            LqValue::List(vec![LqValue::Duration(0), LqValue::Duration(-5_400_000)]),
        ),
    ])]);
    assert_duration_text("typed nested duration table", &typed, expected_table);

    let node = duration_document(
        "node-with-extras",
        &[],
        vec![json!({"node":{
            "id":5, "kind":"task", "status":"open", "priority":1, "title":"Sample",
            "keys":[], "extras":[{"name":"elapsed", "value":duration_cell(-5_400_000)}],
            "flags":[], "depth":0
        }})],
    );
    let expected_node = "branch: main | rev 7 | 1 row\n#5 task open P1 \"Sample\" elapsed=-90m\n";
    assert_duration_wire_text("node duration extra", &node, expected_node);
    let typed = typed_duration_input(Body {
        shape: Shape::NodeWithExtras,
        columns: Vec::new(),
        rows: vec![Row::Node(Box::new(NodeRow {
            id: 5,
            kind: "task".to_owned(),
            status: "open".to_owned(),
            priority: Some(1),
            severity: None,
            f_kind: None,
            round: None,
            local_id: None,
            criticality: None,
            authority: None,
            title: "Sample".to_owned(),
            keys: Vec::new(),
            extras: vec![("elapsed".to_owned(), LqValue::Duration(-5_400_000))],
            flags: Vec::new(),
            tombstone: None,
            depth: 0,
        }))],
    });
    assert_duration_text("typed node duration extra", &typed, expected_node);
}

#[test]
fn duration_literals_reject_malformed_inputs() {
    let numbers = duration_table([
        json!({"type":"int", "int":-1_500}),
        json!({"type":"counter", "int":1_500}),
    ]);
    let expected_numbers = "branch: main | rev 7 | 2 rows\nelapsed\n-1500\n1500\n";
    assert_duration_wire_text("int and counter controls", &numbers, expected_numbers);

    let integer = "required field `duration` must be an integer";
    let cases = [
        ("missing", r#"{"type":"duration"}"#, integer),
        ("string", r#"{"type":"duration","duration":"1"}"#, integer),
        ("null", r#"{"type":"duration","duration":null}"#, integer),
        ("boolean", r#"{"type":"duration","duration":true}"#, integer),
        ("array", r#"{"type":"duration","duration":[]}"#, integer),
        ("object", r#"{"type":"duration","duration":{}}"#, integer),
        ("decimal", r#"{"type":"duration","duration":1.0}"#, integer),
        ("exponent", r#"{"type":"duration","duration":1e3}"#, integer),
        (
            "above i64 max",
            r#"{"type":"duration","duration":9223372036854775808}"#,
            integer,
        ),
        (
            "below i64 min",
            r#"{"type":"duration","duration":-9223372036854775809}"#,
            integer,
        ),
        (
            "extra key",
            r#"{"type":"duration","duration":1,"other":0}"#,
            "unknown key `other`",
        ),
        ("bare scalar", "1", "must be an object"),
    ];
    let template = duration_table([json!("CELL")]).to_string();
    for (label, cell, diagnostic) in cases {
        let text = template.replacen(r#""CELL""#, cell, 1);
        let fixture = serde_json::from_str(&text).expect("ordinary table test document is JSON");
        let expected = format!("input.body.rows[0].cells[0]: {diagnostic}");
        assert_eq!(
            input::load(&text),
            Err(expected.clone()),
            "{label}, text loader"
        );
        assert_eq!(
            input::load_value(&fixture),
            Err(expected),
            "{label}, value loader"
        );
    }

    let zero = duration_table([duration_cell(0)]);
    let expected_zero = "branch: main | rev 7 | 1 row\nelapsed\n0ms\n";
    assert_duration_wire_text("valid zero duration control", &zero, expected_zero);
}

#[test]
fn shape_node() {
    check_case("shape-node");
}

fn compact_node(id: u64, kind: &str, status: &str, title: &str) -> NodeRow {
    NodeRow {
        id,
        kind: kind.to_owned(),
        status: status.to_owned(),
        priority: None,
        severity: None,
        f_kind: None,
        round: None,
        local_id: None,
        criticality: None,
        authority: None,
        title: title.to_owned(),
        keys: Vec::new(),
        extras: Vec::new(),
        flags: Vec::new(),
        tombstone: None,
        depth: 0,
    }
}

fn compact_node_input(nodes: Vec<NodeRow>) -> Input {
    Input {
        header: Header::base("main", 7, None, nodes.len() as u64),
        reads: Vec::new(),
        body: Body {
            shape: Shape::Node,
            columns: Vec::new(),
            rows: nodes
                .into_iter()
                .map(|node| Row::Node(Box::new(node)))
                .collect(),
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
fn ordinary_rule_applies_to_display_matches_loaded_input() {
    let rows = [
        (
            42,
            "rule",
            "active",
            "Use one deck",
            &[("applies_to", "")][..],
        ),
        (43, "rule", "active", "Use one deck", &[]),
        (44, "rule", "active", "Use one deck", &[("applies_to", "*")]),
        (
            45,
            "rule",
            "active",
            "Use one deck",
            &[("applies_to", "samples/**")],
        ),
        (
            20,
            "finding",
            "confirmed",
            "A duplicate card",
            &[("about", "")],
        ),
        (
            46,
            "rule",
            "active",
            "Use one deck",
            &[("applies_to", ""), ("applies_to", "samples/**")],
        ),
    ];
    let mut typed_rows = Vec::new();
    let mut wire_rows = Vec::new();
    for (id, kind, status, title, keys) in rows {
        let mut node = compact_node(id, kind, status, title);
        node.keys = keys
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        typed_rows.push(node);
        let wire_keys: Vec<_> = keys
            .iter()
            .map(|&(name, value)| json!({"name": name, "value": value}))
            .collect();
        wire_rows.push(json!({"node": {
            "id": id, "kind": kind, "status": status, "title": title,
            "keys": wire_keys, "extras": [], "flags": [], "depth": 0
        }}));
    }

    let typed = compact_node_input(typed_rows);
    let wire = json!({
        "header": {"branch": "main", "rev": {"kind": "seq", "seq": 7}, "rows": 6},
        "reads": [],
        "body": {"shape": "node", "columns": [], "rows": wire_rows},
        "footer": {"live_page": false, "duplicate_rows": 0, "diagnostics": []}
    });
    let loaded = input::load(&wire.to_string()).expect("synthetic rule and finding page loads");
    assert_eq!(typed, loaded);

    let ordinary_rows = concat!(
        "branch: main | rev 7 | 6 rows\n",
        "#42 rule active \"Use one deck\" applies_to:*\n",
        "#43 rule active \"Use one deck\"\n",
        "#44 rule active \"Use one deck\" applies_to:*\n",
        "#45 rule active \"Use one deck\" applies_to:samples/**\n",
        "#20 finding confirmed \"A duplicate card\"\n",
        "#46 rule active \"Use one deck\" applies_to:samples/**\n",
    );
    let compact_rows = concat!(
        "#42 rule active \"Use one deck\"\n",
        "#43 rule active \"Use one deck\"\n",
        "#44 rule active \"Use one deck\"\n",
        "#45 rule active \"Use one deck\"\n",
        "#20 finding confirmed \"A duplicate card\"\n",
        "#46 rule active \"Use one deck\"\n",
    );
    let mut differences = Vec::new();
    for (route, input) in [("typed", &typed), ("loaded", &loaded)] {
        let ordinary = render(input);
        if ordinary != ordinary_rows {
            differences.push(format!(
                "{route} L1: expected {ordinary_rows:?}, got {ordinary:?}"
            ));
        }
        let compact = render_compact_nodes(input, NonZeroU64::MIN)
            .unwrap_or_else(|error| panic!("{route} compact page: {error}"));
        let body: String = compact
            .split_inclusive('\n')
            .skip(1)
            .take(rows.len())
            .collect();
        assert_eq!(body, compact_rows, "{route} L0 body");
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

fn compact_node_pages() -> (Input, Value) {
    let rows = [
        (51, "task", "open", "Sort sample cards"),
        (20, "finding", "confirmed", "A duplicate card"),
        (42, "rule", "active", "Use one deck"),
        (13, "artifact", "present", "samples/cards.txt"),
        (8, "task", "cancelled", "Retired card"),
        (12, "doc", "current", "Sample notes"),
        (9, "note", "active", "Use blank cards"),
        (14, "decision", "accepted", "Keep two piles"),
        (17, "question", "open", "How many cards?"),
        (16, "verdict", "accepted", "Deck reviewed"),
        (18, "measurement", "current", "Count cards"),
        (11, "run", "green", "Sample run"),
        (10, "lane", "measuring", "Sample lane"),
        (15, "area", "active", "Sample area"),
        (71, "checklist", "reviewed", "Review the sample"),
    ];
    let mut typed_rows: Vec<_> = rows
        .iter()
        .map(|&(id, kind, status, title)| compact_node(id, kind, status, title))
        .collect();
    let mut wire_rows: Vec<_> = rows
        .iter()
        .map(|&(id, kind, status, title)| {
            json!({"node":{
                "id":id, "kind":kind, "status":status, "title":title,
                "keys":[], "extras":[], "flags":[], "depth":0
            }})
        })
        .collect();

    let task_keys = [
        ("parent", "#9"),
        ("labels", "sample"),
        ("lease", "sample-holder(synthetic-lease)"),
        ("children", "1/2"),
    ];
    let task = &mut typed_rows[0];
    task.priority = Some(2);
    task.authority = Some("owner".to_owned());
    task.keys = task_keys
        .iter()
        .map(|&(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    task.flags = vec![
        Flag::Conflicted,
        Flag::Blocked,
        Flag::Suspect,
        Flag::Blocked,
    ];
    let wire_task = &mut wire_rows[0]["node"];
    wire_task["priority"] = json!(2);
    wire_task["authority"] = json!("owner");
    wire_task["keys"] = json!(task_keys.map(|(name, value)| json!({"name":name, "value":value})));
    wire_task["flags"] = json!(["CONFLICTED", "BLOCKED", "SUSPECT", "BLOCKED"]);

    let finding = &mut typed_rows[1];
    finding.severity = Some("important".to_owned());
    finding.f_kind = Some("correctness".to_owned());
    finding.round = Some(2);
    finding.local_id = Some("I1".to_owned());
    finding.criticality = Some("critical".to_owned());
    finding.keys = vec![("about".to_owned(), "#51".to_owned())];
    let wire_finding = &mut wire_rows[1]["node"];
    wire_finding["severity"] = json!("important");
    wire_finding["f_kind"] = json!("correctness");
    wire_finding["round"] = json!(2);
    wire_finding["local_id"] = json!("I1");
    wire_finding["criticality"] = json!("critical");
    wire_finding["keys"] = json!([{"name":"about", "value":"#51"}]);

    typed_rows[3].keys = vec![("state".to_owned(), "stale-anchor".to_owned())];
    wire_rows[3]["node"]["keys"] = json!([{"name":"state", "value":"stale-anchor"}]);
    typed_rows[4].tombstone = Some(Tombstone {
        seq: 6,
        c8: "0123abcd".to_owned(),
        actor: "sample-agent".to_owned(),
        reason: "Clean up the sample".to_owned(),
        replacement: Some("#51".to_owned()),
    });
    wire_rows[4]["node"]["tombstone"] = json!({
        "seq":6, "c8":"0123abcd", "actor":"sample-agent",
        "reason":"Clean up the sample", "replacement":"#51"
    });

    let mut typed = compact_node_input(typed_rows);
    typed.header.schema = Some(2);
    typed.reads = vec!["sample T cards | r7".to_owned()];
    typed.footer.diagnostics = vec![input::Diagnostic {
        code: "N01".to_owned(),
        class: input::DiagClass::Notice,
        message: "sample notice".to_owned(),
        detail: Vec::new(),
        count: None,
    }];
    let wire = json!({
        "header": {"branch":"main", "rev":{"kind":"seq", "seq":7}, "rows":15, "schema":2},
        "reads": ["sample T cards | r7"],
        "body": {"shape":"node", "columns":[], "rows":wire_rows},
        "footer": {"live_page":false, "duplicate_rows":0, "diagnostics":[
            {"code":"N01", "class":"N", "message":"sample notice", "detail":[]}
        ]}
    });
    (typed, wire)
}

fn compact_node_envelope_parts() -> [&'static str; 4] {
    let header = "branch: main | rev 7 | 15 rows | dropped 15 | schema v2\n";
    let echo = "reads: sample T cards | r7\n";
    let rows = concat!(
        "#51 task open \"Sort sample cards\" BLOCKED SUSPECT CONFLICTED\n",
        "#20 finding confirmed \"A duplicate card\"\n",
        "#42 rule active \"Use one deck\"\n",
        "#13 artifact present \"samples/cards.txt\"\n",
        "#8 task deleted \"Retired card\"\n",
        "#12 doc current \"Sample notes\"\n",
        "#9 note active \"Use blank cards\"\n",
        "#14 decision accepted \"Keep two piles\"\n",
        "#17 question open \"How many cards?\"\n",
        "#16 verdict accepted \"Deck reviewed\"\n",
        "#18 measurement current \"Count cards\"\n",
        "#11 run green \"Sample run\"\n",
        "#10 lane measuring \"Sample lane\"\n",
        "#15 area active \"Sample area\"\n",
        "#71 checklist reviewed \"Review the sample\"\n",
    );
    let footer = concat!(
        "N01: sample notice\n",
        "dropped: node keys on 15 rows (use --json or --limit 3)\n",
    );
    [header, echo, rows, footer]
}

#[test]
fn compact_node_envelope_keeps_status_flags_and_order() {
    let (typed, wire) = compact_node_pages();
    let loaded = input::load(&wire.to_string()).expect("synthetic compact page loads");
    assert_eq!(typed, loaded);
    let [header, echo, rows, footer] = compact_node_envelope_parts();
    let expected = format!("{header}{echo}{rows}{footer}");
    let mut differences = Vec::new();
    for (route, input) in [("typed", &typed), ("loaded", &loaded)] {
        let ordinary = render(input);
        assert!(
            ordinary.contains(" lease:sample-holder(synthetic-lease) "),
            "{route} L1 lease"
        );
        assert!(
            ordinary.contains(" state:stale-anchor\n"),
            "{route} L1 state"
        );
        let text = render_compact_nodes(input, NonZeroU64::new(3).unwrap())
            .unwrap_or_else(|error| panic!("{route} compact page: {error}"));
        let lines: Vec<_> = text.split_inclusive('\n').collect();
        let actual_rows = lines.get(2..17).unwrap_or_default().concat();
        let actual_footer = lines.get(17..).unwrap_or_default().concat();
        for (part, actual, expected) in [
            ("header", lines.first().copied().unwrap_or_default(), header),
            ("echo", lines.get(1).copied().unwrap_or_default(), echo),
            ("rows", actual_rows.as_str(), rows),
            ("footer", actual_footer.as_str(), footer),
            ("envelope", text.as_str(), expected.as_str()),
        ] {
            if actual != expected {
                differences.push(format!(
                    "{route} {part}: expected {expected:?}, got {actual:?}"
                ));
            }
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn compact_node_titles_use_whole_escaped_tokens() {
    let cases = [
        (
            format!("{}\n", "a".repeat(38)),
            format!("{}\\n", "a".repeat(38)),
        ),
        ("b".repeat(41), format!("{}...", "b".repeat(37))),
        (
            format!("{}éabc", "c".repeat(36)),
            format!("{}...", "c".repeat(36)),
        ),
        (
            format!("{}\u{1b}", "d".repeat(35)),
            format!("{}...", "d".repeat(35)),
        ),
        (
            format!("{}\u{1b}abcd", "e".repeat(31)),
            format!("{}\\u{{1b}}...", "e".repeat(31)),
        ),
        (String::new(), String::new()),
        (
            "a\"b\\c\r\n\t".to_owned(),
            "a\\\"b\\\\c\\r\\n\\t".to_owned(),
        ),
    ];
    let mut rows = Vec::new();
    let mut expected = Vec::new();
    for (index, (title, escaped)) in cases.iter().enumerate() {
        let id = (index + 1) as u64;
        rows.push(compact_node(id, "task", "open", title));
        expected.push(format!("#{id} task open \"{escaped}\"\n"));
    }
    let input = compact_node_input(rows);
    let text = render_compact_nodes(&input, NonZeroU64::MIN).expect("ordinary title page renders");
    let actual: Vec<_> = text
        .split_inclusive('\n')
        .skip(1)
        .take(cases.len())
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn compact_node_structure_and_l1_compatibility() {
    let mut task = compact_node(1, "task", "open", "Sample");
    task.priority = Some(2);
    let ordinary = compact_node_input(vec![task]);
    let l1 = "branch: main | rev 7 | 1 row\n#1 task open P2 \"Sample\"\n";
    assert_eq!(render(&ordinary), l1);
    assert_eq!(render_for_read(&ordinary, false), l1);
    assert_eq!(render_for_read(&ordinary, true), l1);

    let empty = compact_node_input(Vec::new());
    let empty_text =
        render_compact_nodes(&empty, NonZeroU64::MIN).expect("empty node page renders");
    assert_eq!(empty_text, "branch: main | rev 7 | 0 rows\n");
    assert_eq!(empty_text, render(&empty));

    let mut wrong_shape = ordinary.clone();
    wrong_shape.body.shape = Shape::NodeWithExtras;
    let mut wrong_row = ordinary.clone();
    wrong_row.body.rows[0] = Row::Cells(Vec::new());
    let mut wrong_count = ordinary.clone();
    wrong_count.header.rows = 2;
    let mut bodies_dropped = ordinary;
    bodies_dropped.footer.bodies_dropped = true;
    let mut admitted = Vec::new();
    for (case, input) in [
        ("wrong shape", wrong_shape),
        ("nonnode row", wrong_row),
        ("row count mismatch", wrong_count),
        ("projected bodies dropped", bodies_dropped),
    ] {
        if render_compact_nodes(&input, NonZeroU64::MIN).is_ok() {
            admitted.push(case);
        }
    }
    assert!(admitted.is_empty(), "ordinary success for {admitted:?}");
}

#[test]
fn compact_tree_preserves_depth_order_and_guards() {
    let mut root = compact_node(301, "task", "open", "Root");
    root.depth = 0;
    let mut child = compact_node(
        205,
        "task",
        "open",
        "123456789012345678901234567890123456\"long",
    );
    child.depth = 1;
    child.priority = Some(2);
    child.keys = vec![("parent".to_owned(), "#301".to_owned())];
    child.flags = vec![Flag::Suspect, Flag::Blocked];
    child.extras = vec![("weight".to_owned(), LqValue::Int(3))];
    let mut leaf = compact_node(299, "task", "done", "Leaf");
    leaf.depth = 2;
    let mut typed = compact_node_input(vec![root, child, leaf]);
    typed.body.shape = Shape::Tree;

    let wire = json!({
        "header": {"branch":"main", "rev":{"kind":"seq", "seq":7}, "rows":3},
        "reads": [],
        "body": {
            "shape":"tree",
            "columns":[],
            "rows":[
                {"node":{
                    "id":301, "kind":"task", "status":"open", "title":"Root",
                    "keys":[], "extras":[], "flags":[], "depth":0
                }},
                {"node":{
                    "id":205, "kind":"task", "status":"open", "priority":2,
                    "title":"123456789012345678901234567890123456\"long",
                    "keys":[{"name":"parent", "value":"#301"}],
                    "extras":[{"name":"weight", "value":{"type":"int", "int":3}}],
                    "flags":["SUSPECT", "BLOCKED"], "depth":1
                }},
                {"node":{
                    "id":299, "kind":"task", "status":"done", "title":"Leaf",
                    "keys":[], "extras":[], "flags":[], "depth":2
                }}
            ]
        },
        "footer": {"live_page":false, "duplicate_rows":0, "bodies_dropped":false, "diagnostics":[]}
    });
    let loaded = input::load(&wire.to_string()).expect("synthetic tree page loads");
    assert_eq!(typed, loaded);

    let limit = NonZeroU64::new(17).unwrap();
    let expected = concat!(
        "branch: main | rev 7 | 3 rows | dropped 3\n",
        "#301 task open \"Root\"\n",
        "  #205 task open \"123456789012345678901234567890123456...\" BLOCKED SUSPECT\n",
        "    #299 task done \"Leaf\"\n",
        "dropped: node keys on 3 rows (use --json or --limit 17)\n",
    );
    let typed_text = render_compact_tree(&typed, limit);
    let loaded_text = render_compact_tree(&loaded, limit);
    assert_eq!(
        (typed_text.as_deref(), loaded_text.as_deref()),
        (Ok(expected), Ok(expected)),
        "compact tree text from typed and loaded inputs"
    );

    let mut empty = compact_node_input(Vec::new());
    empty.body.shape = Shape::Tree;
    assert_eq!(
        render_compact_tree(&empty, limit).expect("empty tree renders"),
        "branch: main | rev 7 | 0 rows\n"
    );

    let mut wrong_shape = compact_node_input(vec![compact_node(1, "task", "open", "Sample")]);
    let tree_shape_error = "input.body.shape: compact tree text requires the tree shape";
    assert_eq!(
        render_compact_tree(&wrong_shape, limit),
        Err(tree_shape_error.to_owned()),
        "compact tree entry refuses a plain node page"
    );
    wrong_shape.body.shape = Shape::NodeWithExtras;
    assert_eq!(
        render_compact_tree(&wrong_shape, limit),
        Err(tree_shape_error.to_owned()),
        "compact tree entry refuses a node-with-extras page"
    );
    assert_eq!(
        render_compact_nodes(&typed, limit),
        Err("input.body.shape: compact node text requires the plain node shape".to_owned())
    );
    assert_eq!(
        render_compact_nodes_with_extras(&typed, limit),
        Err("input.body.shape: compact node text requires the node-with-extras shape".to_owned())
    );

    let mut wrong_count = typed.clone();
    wrong_count.header.rows = 4;
    assert_eq!(
        render_compact_tree(&wrong_count, limit),
        Err("input.header.rows: expected 3 supplied node rows, got 4".to_owned())
    );
    let mut bodies_dropped = typed.clone();
    bodies_dropped.footer.bodies_dropped = true;
    assert_eq!(
        render_compact_tree(&bodies_dropped, limit),
        Err("input.footer.bodies_dropped: compact node text requires no body loss".to_owned())
    );
    let mut wrong_row = typed;
    wrong_row.body.rows[1] = Row::Cells(Vec::new());
    assert_eq!(
        render_compact_tree(&wrong_row, limit),
        Err("input.body.rows[1]: compact node text requires a node row".to_owned())
    );
}

#[test]
fn compact_node_with_extras_preserves_projected_columns() {
    let mut task = compact_node(
        91,
        "task",
        "open",
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNO",
    );
    task.priority = Some(2);
    task.keys = vec![("parent".to_owned(), "#9".to_owned())];
    task.flags = vec![Flag::Suspect, Flag::Blocked];
    task.extras = vec![
        ("weight".to_owned(), LqValue::Int(3)),
        ("note".to_owned(), LqValue::Absent),
        (
            "target".to_owned(),
            LqValue::Node {
                id: 90,
                deleted: false,
            },
        ),
    ];
    let mut spare = compact_node(92, "task", "open", "Spare sample");
    spare.priority = Some(2);
    spare.extras = vec![
        ("weight".to_owned(), LqValue::Absent),
        ("note".to_owned(), LqValue::Absent),
        ("target".to_owned(), LqValue::Absent),
    ];
    let mut typed = compact_node_input(vec![task, spare]);
    typed.body.shape = Shape::NodeWithExtras;
    typed.body.columns = vec!["weight".to_owned(), "note".to_owned(), "target".to_owned()];

    let wire = json!({
        "header": {"branch":"main", "rev":{"kind":"seq", "seq":7}, "rows":2},
        "reads": [],
        "body": {
            "shape":"node-with-extras",
            "columns":["weight", "note", "target"],
            "rows":[
                {"node":{
                    "id":91, "kind":"task", "status":"open", "priority":2,
                    "title":"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNO",
                    "keys":[{"name":"parent", "value":"#9"}],
                    "extras":[
                        {"name":"weight", "value":{"type":"int", "int":3}},
                        {"name":"note", "value":{"type":"absent"}},
                        {"name":"target", "value":{"type":"node", "node":90, "deleted":false}}
                    ],
                    "flags":["SUSPECT", "BLOCKED"], "depth":0
                }},
                {"node":{
                    "id":92, "kind":"task", "status":"open", "priority":2, "title":"Spare sample",
                    "keys":[],
                    "extras":[
                        {"name":"weight", "value":{"type":"absent"}},
                        {"name":"note", "value":{"type":"absent"}},
                        {"name":"target", "value":{"type":"absent"}}
                    ],
                    "flags":[], "depth":0
                }}
            ]
        },
        "footer": {"live_page":false, "duplicate_rows":0, "bodies_dropped":false, "diagnostics":[]}
    });
    let loaded = input::load(&wire.to_string()).expect("synthetic projected node page loads");
    assert_eq!(typed, loaded);

    let limit = NonZeroU64::new(3).unwrap();
    let full_l1 = concat!(
        "branch: main | rev 7 | 2 rows\n",
        "#91 task open P2 \"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNO\" parent:#9 weight=3 target=#90 BLOCKED SUSPECT\n",
        "#92 task open P2 \"Spare sample\"\n",
    );
    let projected_l0 = concat!(
        "branch: main | rev 7 | 2 rows | dropped 2\n",
        "#91 task open \"abcdefghijklmnopqrstuvwxyzABCDEFGHIJK...\" weight=3 target=#90 BLOCKED SUSPECT\n",
        "#92 task open \"Spare sample\"\n",
        "dropped: node keys on 2 rows (use --json or --limit 3)\n",
    );
    let plain_l0 = concat!(
        "branch: main | rev 7 | 2 rows | dropped 2\n",
        "#91 task open \"abcdefghijklmnopqrstuvwxyzABCDEFGHIJK...\" BLOCKED SUSPECT\n",
        "#92 task open \"Spare sample\"\n",
        "dropped: node keys on 2 rows (use --json or --limit 3)\n",
    );
    for (route, input) in [("typed", &typed), ("loaded", &loaded)] {
        let l1 = render(input);
        assert_eq!(l1, full_l1, "{route} full L1");
        assert_eq!((l1.len(), l1.matches('\n').count()), (169, 3), "{route} L1");

        let mut plain = input.clone();
        plain.body.shape = Shape::Node;
        let l0 = render_compact_nodes(&plain, limit).expect("plain compact node page renders");
        assert_eq!(l0, plain_l0, "{route} plain L0");
        assert_eq!((l0.len(), l0.matches('\n').count()), (199, 4), "{route} L0");

        assert_eq!(
            render_compact_nodes(input, limit).unwrap_err(),
            "input.body.shape: compact node text requires the plain node shape",
            "{route} plain compact entry refuses projected shape",
        );
        assert_eq!(
            render_compact_nodes_with_extras(&plain, limit).unwrap_err(),
            "input.body.shape: compact node text requires the node-with-extras shape",
            "{route} projected compact entry refuses plain shape",
        );
    }

    let mut wrong_row = typed.clone();
    wrong_row.body.rows[0] = Row::Cells(Vec::new());
    assert_eq!(
        render_compact_nodes_with_extras(&wrong_row, limit).unwrap_err(),
        "input.body.rows[0]: compact node text requires a node row",
    );
    let mut wrong_count = typed.clone();
    wrong_count.header.rows = 3;
    assert_eq!(
        render_compact_nodes_with_extras(&wrong_count, limit).unwrap_err(),
        "input.header.rows: expected 2 supplied node rows, got 3",
    );
    let mut bodies_dropped = typed.clone();
    bodies_dropped.footer.bodies_dropped = true;
    assert_eq!(
        render_compact_nodes_with_extras(&bodies_dropped, limit).unwrap_err(),
        "input.footer.bodies_dropped: compact node text requires no body loss",
    );
    let mut empty = typed.clone();
    empty.body.rows.clear();
    empty.header.rows = 0;
    assert_eq!(
        render_compact_nodes_with_extras(&empty, limit).expect("empty projected node page renders"),
        "branch: main | rev 7 | 0 rows\n",
    );

    let projected = [&typed, &loaded].map(|input| {
        render_compact_nodes_with_extras(input, limit).expect("projected compact node page renders")
    });
    assert_eq!(
        projected.each_ref().map(String::as_str),
        [projected_l0; 2],
        "typed and loaded projected L0",
    );
    for text in projected {
        assert_eq!((text.len(), text.matches('\n').count()), (219, 4));
    }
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

const DETAIL_UID: &str = "0123456789abcdef0123456789abcdef";
const OTHER_DETAIL_UID: &str = "fedcba9876543210fedcba9876543210";
const DETAIL_UID_GOLDEN: &str = concat!(
    "branch: lane/u18-detail | rev 1203 | 1 row\n",
    "#204 task in_progress P2 \"Compact the index segments\" parent:#187\n",
    "  uid: 0123456789abcdef0123456789abcdef\n",
    "  resolution: wontfix\n",
    "  confidence: unset\n",
    "  due: 2026-04-09T17:30Z\n",
    "  work_kind: refactor\n",
    "  acceptance: \"the index compacts without a reader stall\"\n",
    "  estimate: 12\n",
);

fn typed_detail_input(branch: &str, rows: Vec<input::DetailRow>) -> Input {
    Input {
        header: Header::base(branch, 1203, None, rows.len() as u64),
        reads: Vec::new(),
        body: Body {
            shape: Shape::Detail,
            columns: Vec::new(),
            rows: rows
                .into_iter()
                .map(|row| Row::Detail(Box::new(row)))
                .collect(),
        },
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: false,
            diagnostics: Vec::new(),
        },
    }
}

fn detail_field(name: &str, code: u8, decl: u64, value: LqValue) -> input::DetailField {
    input::DetailField {
        name: name.to_owned(),
        code,
        decl,
        value,
    }
}

fn detail_uid_text(actual: input::LoadResult<String>, expected: &str) -> Result<(), String> {
    let actual = actual.map_err(|error| format!("expected text, got Err({error})"))?;
    if actual.as_bytes() == expected.as_bytes() {
        return Ok(());
    }

    let offset = actual
        .bytes()
        .zip(expected.bytes())
        .position(|(actual, expected)| actual != expected)
        .unwrap_or(actual.len().min(expected.len()));
    Err(format!(
        "first difference at byte {offset}: expected {:?}, got {:?}; expected {} bytes and {} UID lines, got {} bytes and {} UID lines",
        line_at(expected, offset),
        line_at(&actual, offset),
        expected.len(),
        expected.matches("\n  uid: ").count(),
        actual.len(),
        actual.matches("\n  uid: ").count(),
    ))
}

fn detail_uid_refused(input: &Input, uids: &[DetailUidDisplay<'_>]) -> Result<(), String> {
    match render_with_detail_uids(input, uids) {
        Err(_) => Ok(()),
        Ok(text) if text == render(input) => Err(format!(
            "expected Err, got Ok with {} bytes of ordinary text",
            text.len()
        )),
        Ok(text) => Err(format!(
            "expected Err, got Ok with {} bytes of text",
            text.len()
        )),
    }
}

fn assert_detail_uid_comparisons<const N: usize>(comparisons: [(&str, Result<(), String>); N]) {
    let mut failures = 0;
    for (label, outcome) in comparisons {
        match outcome {
            Ok(()) => println!("{label}: pass"),
            Err(reason) => {
                println!("{label}: fail: {reason}");
                failures += 1;
            }
        }
    }
    assert_eq!(failures, 0, "detail UID comparison failures");
}

fn detail_text_with_uids(ordinary: &str, rows: &[(&str, &str)]) -> String {
    let mut expected = ordinary.to_owned();
    for (node_line, uid) in rows {
        let offset = expected
            .find(node_line)
            .expect("known node line in ordinary text");
        expected.insert_str(offset + node_line.len(), &format!("  uid: {uid}\n"));
    }
    expected
}

#[test]
fn shape_detail_uid() {
    let mut node = compact_node(204, "task", "in_progress", "Compact the index segments");
    node.priority = Some(2);
    node.keys = vec![("parent".to_owned(), "#187".to_owned())];
    let typed = typed_detail_input(
        "lane/u18-detail",
        vec![input::DetailRow {
            node,
            fields: vec![
                detail_field(
                    "acceptance",
                    4,
                    23,
                    LqValue::Text {
                        text: "the index compacts without a reader stall".to_owned(),
                        free: true,
                    },
                ),
                detail_field(
                    "due",
                    3,
                    16,
                    LqValue::Timestamp("2026-04-09T17:30Z".to_owned()),
                ),
                detail_field("confidence", 1, 7, LqValue::Enum("unset".to_owned())),
                detail_field("estimate", 4, 25, LqValue::Int(12)),
                detail_field("resolution", 1, 4, LqValue::Enum("wontfix".to_owned())),
                detail_field("work_kind", 4, 20, LqValue::Enum("refactor".to_owned())),
            ],
            body: None,
        }],
    );
    let loaded = load_case("shape-detail");
    let omission = golden_text("shape-detail");
    let uid = [DetailUidDisplay {
        row_index: 0,
        node_id: 204,
        text: DETAIL_UID,
    }];

    let mut body_node = compact_node(318, "task", "in_progress", "Fold the shard map");
    body_node.priority = Some(1);
    let present = typed_detail_input(
        "lane/u18-detail-body",
        vec![input::DetailRow {
            node: body_node,
            fields: vec![
                detail_field("estimate", 4, 25, LqValue::Int(8)),
                detail_field("resolution", 1, 4, LqValue::Enum("none".to_owned())),
            ],
            body: Some(input::DetailBody {
                id: "#318".to_owned(),
                actor: "dev#2".to_owned(),
                rev: 1203,
                text: Some(
                    "first pass: fold the shards\nsecond pass: verify the reader\n".to_owned(),
                ),
                dropped: None,
            }),
        }],
    );
    let mut dropped_node = compact_node(409, "finding", "open", "The fence prints a dropped body");
    dropped_node.severity = Some("blocker".to_owned());
    dropped_node.f_kind = Some("correctness".to_owned());
    dropped_node.round = Some(2);
    dropped_node.local_id = Some("K7".to_owned());
    let dropped = typed_detail_input(
        "lane/u18-detail-dropped",
        vec![input::DetailRow {
            node: dropped_node,
            fields: vec![
                detail_field(
                    "reason",
                    4,
                    17,
                    LqValue::Text {
                        text: "the owner dropped the bytes".to_owned(),
                        free: true,
                    },
                ),
                detail_field("confidence", 1, 7, LqValue::Enum("confirmed".to_owned())),
            ],
            body: Some(input::DetailBody {
                id: "#409".to_owned(),
                actor: "owner#1".to_owned(),
                rev: 1187,
                text: None,
                dropped: Some(input::DropReason::Secret),
            }),
        }],
    );
    let present_expected = detail_text_with_uids(
        &golden_text("shape-detail-body"),
        &[(
            "#318 task in_progress P1 \"Fold the shard map\"\n",
            DETAIL_UID,
        )],
    );
    let dropped_expected = detail_text_with_uids(
        &golden_text("shape-detail-dropped"),
        &[(
            "#409 finding open blocker correctness r2 K7 \"The fence prints a dropped body\"\n",
            DETAIL_UID,
        )],
    );

    assert_detail_uid_comparisons([
        (
            "typed_selected",
            detail_uid_text(render_with_detail_uids(&typed, &uid), DETAIL_UID_GOLDEN),
        ),
        (
            "loaded_selected",
            detail_uid_text(render_with_detail_uids(&loaded, &uid), DETAIL_UID_GOLDEN),
        ),
        (
            "typed_legacy",
            detail_uid_text(Ok(render(&typed)), &omission),
        ),
        (
            "loaded_legacy",
            detail_uid_text(Ok(render(&loaded)), &omission),
        ),
        (
            "present_body",
            detail_uid_text(
                render_with_detail_uids(
                    &present,
                    &[DetailUidDisplay {
                        node_id: 318,
                        ..uid[0]
                    }],
                ),
                &present_expected,
            ),
        ),
        (
            "dropped_body",
            detail_uid_text(
                render_with_detail_uids(
                    &dropped,
                    &[DetailUidDisplay {
                        node_id: 409,
                        ..uid[0]
                    }],
                ),
                &dropped_expected,
            ),
        ),
    ]);
}

#[test]
fn shape_detail_uid_rows() {
    let branch = "lane/u18-detail-rows";
    let empty = typed_detail_input(branch, Vec::new());
    let first = input::DetailRow {
        node: compact_node(17, "task", "open", "First row"),
        fields: vec![detail_field("estimate", 4, 25, LqValue::Int(5))],
        body: None,
    };
    let mut second = input::DetailRow {
        node: compact_node(23, "task", "open", "Second row"),
        fields: vec![detail_field(
            "resolution",
            1,
            4,
            LqValue::Enum("none".to_owned()),
        )],
        body: None,
    };
    let one = typed_detail_input(branch, vec![first.clone()]);
    let mut distinct = typed_detail_input(branch, vec![first.clone(), second.clone()]);
    distinct.reads.push("sample T cards | r1203".to_owned());
    distinct.footer.bodies_dropped = true;
    let distinct_facts = [
        DetailUidDisplay {
            row_index: 0,
            node_id: 17,
            text: DETAIL_UID,
        },
        DetailUidDisplay {
            row_index: 1,
            node_id: 23,
            text: OTHER_DETAIL_UID,
        },
    ];
    let distinct_lines = [
        ("#17 task open \"First row\"\n", distinct_facts[0].text),
        ("#23 task open \"Second row\"\n", distinct_facts[1].text),
    ];
    let mut small_header = distinct.clone();
    small_header.header.rows = 1;
    let ordinary_small = render(&small_header);
    let small_header_comparison = if ordinary_small.lines().next()
        == Some("branch: lane/u18-detail-rows | rev 1203 | 1 row")
    {
        detail_uid_text(
            render_with_detail_uids(&small_header, &distinct_facts),
            &detail_text_with_uids(&ordinary_small, &distinct_lines),
        )
    } else {
        Err("the ordinary reduced header did not display one row".to_owned())
    };

    second.node.id = 17;
    let repeated = typed_detail_input(branch, vec![first.clone(), second]);
    let repeated_facts = [
        distinct_facts[0],
        DetailUidDisplay {
            node_id: 17,
            ..distinct_facts[1]
        },
    ];
    let swapped_slots = [
        DetailUidDisplay {
            row_index: 1,
            ..repeated_facts[0]
        },
        DetailUidDisplay {
            row_index: 0,
            ..repeated_facts[1]
        },
    ];
    let wrong_node = [
        distinct_facts[0],
        DetailUidDisplay {
            node_id: 17,
            ..distinct_facts[1]
        },
    ];
    let repeated_lines = [
        distinct_lines[0],
        ("#17 task open \"Second row\"\n", repeated_facts[1].text),
    ];

    let node_shape = compact_node_input(Vec::new());
    let mut wrong_row = one.clone();
    wrong_row.body.rows[0] = Row::Node(Box::new(first.node));

    assert_detail_uid_comparisons([
        (
            "empty",
            detail_uid_text(
                render_with_detail_uids(&empty, &[]),
                "branch: lane/u18-detail-rows | rev 1203 | 0 rows\n",
            ),
        ),
        (
            "distinct_rows",
            detail_uid_text(
                render_with_detail_uids(&distinct, &distinct_facts),
                &detail_text_with_uids(&render(&distinct), &distinct_lines),
            ),
        ),
        (
            "repeated_node",
            detail_uid_text(
                render_with_detail_uids(&repeated, &repeated_facts),
                &detail_text_with_uids(&render(&repeated), &repeated_lines),
            ),
        ),
        ("header_count_differs", small_header_comparison),
        ("non_detail_shape", detail_uid_refused(&node_shape, &[])),
        (
            "non_detail_row",
            detail_uid_refused(&wrong_row, &distinct_facts[..1]),
        ),
        ("short", detail_uid_refused(&distinct, &distinct_facts[..1])),
        ("long", detail_uid_refused(&one, &distinct_facts)),
        (
            "empty_with_fact",
            detail_uid_refused(&empty, &distinct_facts[..1]),
        ),
        (
            "header_count_only",
            detail_uid_refused(&small_header, &distinct_facts[..1]),
        ),
        ("slot_only", detail_uid_refused(&repeated, &swapped_slots)),
        ("node_only", detail_uid_refused(&distinct, &wrong_node)),
    ]);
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
fn footer_supplied_hint_loaded() {
    let mut input = load_case("footer-dropped-bodies");
    let golden = golden_text("footer-dropped-bodies");
    assert_eq!(render(&input).as_bytes(), golden.as_bytes());
    assert_eq!(render_with_hints(&input, &[]).as_bytes(), golden.as_bytes());
    println!("clean loaded ordinary and empty-slice comparisons passed");

    let diagnostics = load_case("footer-diagnostics");
    let config = diagnostics
        .footer
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "CFG01")
        .expect("footer-diagnostics includes CFG01");
    input.footer.diagnostics.push(config.clone());

    let through_diagnostics = concat!(
        "branch: lane/u18-footer-bodies | rev 1203 | 1 row\n",
        "#512 task open P3 \"Audit the projection\"\n",
        "  work_kind: audit\n",
        "W04: filtering on body scans 2 bodies (charged to the work budget)\n",
        "N04: lane/u18-a@2026-03-04T05:06Z resolved to rev 1187 c1a2b3c4\n",
        "CFG01: config: lane/u06-footer/config is malformed (NUL at byte 41); ",
        "its store keys use their defaults\n",
    );
    let drop = "dropped: bodies (add --full)\n";
    let legacy = format!("{through_diagnostics}{drop}");
    assert_eq!(render(&input).as_bytes(), legacy.as_bytes());
    assert_eq!(render_with_hints(&input, &[]).as_bytes(), legacy.as_bytes());
    println!("CFG01-augmented ordinary and empty-slice comparisons passed");

    let hints = [HintDisplay {
        class_name: "Duplicate",
        message: "#512 and #513 are task nodes with the same title under #510",
    }];
    let expected = format!(
        "{through_diagnostics}hint[Duplicate]: #512 and #513 are task nodes with the same title under #510\n{drop}"
    );
    let actual = render_with_hints(&input, &hints);
    assert_eq!(
        actual.as_bytes(),
        expected.as_bytes(),
        "selected loaded output\nactual: {actual:?}\nexpected: {expected:?}",
    );
}

#[test]
fn footer_supplied_hint_typed() {
    let input = compact_node_input(Vec::new());
    let ordinary = render(&input);
    assert!(render_footer(&input.footer).is_empty());
    assert_eq!(
        render_with_hints(&input, &[]).as_bytes(),
        ordinary.as_bytes(),
    );
    println!("typed zero-footer and empty-slice comparisons passed");

    let hints = [
        HintDisplay {
            class_name: "Duplicate",
            message: "#513 and #512 are tâche nodes with the same title under #510",
        },
        HintDisplay {
            class_name: "Duplicate",
            message: "#512 and #513 are task nodes with the same title under #510",
        },
    ];
    let suffix = concat!(
        "hint[Duplicate]: #513 and #512 are tâche nodes with the same title under #510\n",
        "hint[Duplicate]: #512 and #513 are task nodes with the same title under #510\n",
    );
    let expected = format!("{ordinary}{suffix}");
    let actual = render_with_hints(&input, &hints);
    assert_eq!(
        actual.as_bytes(),
        expected.as_bytes(),
        "selected typed output\nactual: {actual:?}\nexpected: {expected:?}",
    );
}

fn dropped_bodies_input() -> Input {
    let mut node = compact_node(512, "task", "open", "Audit the projection");
    node.priority = Some(3);
    Input {
        header: Header::base("lane/u18-footer-bodies", 1203, None, 1),
        reads: Vec::new(),
        body: Body {
            shape: Shape::Detail,
            columns: Vec::new(),
            rows: vec![Row::Detail(Box::new(input::DetailRow {
                node,
                fields: vec![input::DetailField {
                    name: "work_kind".to_owned(),
                    code: 4,
                    decl: 20,
                    value: LqValue::Enum("audit".to_owned()),
                }],
                body: None,
            }))],
        },
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: true,
            diagnostics: vec![
                input::Diagnostic {
                    code: "W04".to_owned(),
                    class: input::DiagClass::Warning,
                    message: "filtering on body scans <n> bodies (charged to the work budget)"
                        .to_owned(),
                    detail: Vec::new(),
                    count: Some(2),
                },
                input::Diagnostic {
                    code: "N04".to_owned(),
                    class: input::DiagClass::Notice,
                    message: "lane/u18-a@2026-03-04T05:06Z resolved to rev 1187 c1a2b3c4"
                        .to_owned(),
                    detail: Vec::new(),
                    count: None,
                },
            ],
        },
    }
}

fn report_budget_use_route(
    route: &str,
    actual: &input::LoadResult<String>,
    legacy_match: impl std::fmt::Display,
    selected_match: impl std::fmt::Display,
) {
    match actual {
        Ok(actual) => eprintln!(
            "route={route} legacy_match={legacy_match} selected_match={selected_match} actual={actual:?}"
        ),
        Err(error) => eprintln!(
            "route={route} legacy_match={legacy_match} selected_match={selected_match} error={error:?}"
        ),
    }
}

fn check_budget_use_routes(
    routes: &[(&str, input::LoadResult<String>)],
    legacy: input::LoadResult<String>,
    drop_footer: &str,
    budget_line: &str,
) {
    match legacy {
        Ok(legacy) => {
            let selected = format!("{legacy}{budget_line}");
            let legacy_drop_matches = legacy.ends_with(drop_footer);
            if legacy_drop_matches
                && routes
                    .iter()
                    .all(|(_, actual)| actual.as_deref() == Ok(selected.as_str()))
            {
                return;
            }

            eprintln!("legacy_expectation={legacy:?}");
            eprintln!("selected_expectation={selected:?}");
            eprintln!("legacy_drop_matches={legacy_drop_matches}");
            for (route, actual) in routes {
                report_budget_use_route(
                    route,
                    actual,
                    actual.as_deref() == Ok(legacy.as_str()),
                    actual.as_deref() == Ok(selected.as_str()),
                );
            }
        }
        Err(error) => {
            eprintln!("legacy_expectation=unavailable");
            eprintln!("selected_expectation=unavailable");
            eprintln!("legacy_drop_matches=unavailable");
            eprintln!("oracle_error={error:?}");
            for (route, actual) in routes {
                report_budget_use_route(route, actual, "unavailable", "unavailable");
            }
        }
    }
    panic!("budget-use routes differ from the expected envelope");
}

fn check_budget_use_after_dropped_bodies(budget_use: &[BudgetUse<'_>], budget_line: &str) {
    let typed = dropped_bodies_input();
    let typed_selected = render_with_budget_use(&typed, budget_use);
    let loaded = try_cases().and_then(|all| {
        let value = all
            .get("footer-dropped-bodies")
            .ok_or_else(|| "footer-dropped-bodies is missing from cases.json".to_owned())?;
        input::load_value(value)
    });
    let mut routes = vec![
        ("typed", Ok(typed_selected)),
        (
            "loaded",
            loaded
                .as_ref()
                .map_err(Clone::clone)
                .map(|input| render_with_budget_use(input, budget_use)),
        ),
    ];
    if budget_use.is_empty() {
        routes.extend([
            ("typed-legacy", Ok(render(&typed))),
            (
                "loaded-legacy",
                loaded.as_ref().map_err(Clone::clone).map(render),
            ),
        ]);
    }

    check_budget_use_routes(
        &routes,
        try_golden_text("footer-dropped-bodies"),
        "dropped: bodies (add --full)\n",
        budget_line,
    );
}

fn check_budget_use_after_compact_node_keys(budget_use: &[BudgetUse<'_>], budget_line: &str) {
    let (typed, wire) = compact_node_pages();
    let suggested_limit = NonZeroU64::new(3).unwrap();
    let typed_selected = render_compact_nodes_with_budget_use(&typed, suggested_limit, budget_use);
    let loaded = input::load(&wire.to_string());
    let mut routes = vec![
        ("typed", typed_selected),
        (
            "loaded",
            loaded.as_ref().map_err(Clone::clone).and_then(|input| {
                render_compact_nodes_with_budget_use(input, suggested_limit, budget_use)
            }),
        ),
    ];
    if budget_use.is_empty() {
        routes.extend([
            (
                "typed-legacy",
                render_compact_nodes(&typed, suggested_limit),
            ),
            (
                "loaded-legacy",
                loaded
                    .as_ref()
                    .map_err(Clone::clone)
                    .and_then(|input| render_compact_nodes(input, suggested_limit)),
            ),
        ]);
    }

    check_budget_use_routes(
        &routes,
        Ok(compact_node_envelope_parts().concat()),
        "N01: sample notice\ndropped: node keys on 15 rows (use --json or --limit 3)\n",
        budget_line,
    );
}

#[test]
fn footer_budget_use_after_dropped_bodies() {
    let budget_use = [
        ("deadline-mcp", 1901, 2000),
        ("work", 1_203_441, 2_000_000),
        ("wmem", 15_200, 16_000),
        ("deadline-cli", 1500, 2000),
        ("bytes", 7900, 8000),
        ("mem", 65_000, 80_000),
    ]
    .map(|(key, used, limit)| BudgetUse { key, used, limit });
    check_budget_use_after_dropped_bodies(
        &budget_use,
        concat!(
            "budget: deadline-mcp 1,901/2,000 ms, work 1,203,441/2,000,000, wmem 15,200/16,000 B, ",
            "deadline-cli 1,500/2,000 ms, bytes 7,900/8,000 B, mem 65,000/80,000 B\n",
        ),
    );
}

#[test]
fn footer_budget_use_after_compact_node_keys() {
    let budget_use = [("work", 996, 1000), ("deadline-mcp", 1901, 2000)]
        .map(|(key, used, limit)| BudgetUse { key, used, limit });
    check_budget_use_after_compact_node_keys(
        &budget_use,
        "budget: work 996/1,000, deadline-mcp 1,901/2,000 ms\n",
    );
}

#[test]
fn footer_budget_use_omits_empty_after_dropped_bodies() {
    check_budget_use_after_dropped_bodies(&[], "");
}

#[test]
fn footer_budget_use_omits_empty_after_compact_node_keys() {
    check_budget_use_after_compact_node_keys(&[], "");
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

    fixture["body"]["rows"][1]["cells"][4] = duration_cell(1_000);
    let error = input::load_value(&fixture).expect_err("Loop counts must be integers");
    assert_eq!(
        error,
        "input.body.rows[1].cells[4]: count must be a nonnegative integer"
    );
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
fn links_supplied_r16_unverified_guess_composition_bytes() {
    let row = supplied_link(
        LinksHandle::Anchor(710),
        LinksState::Unverified,
        "notes/r16/unverified-guess.md",
        None,
        &[
            (58, "size"),
            (67, "text-unavailable"),
            (68, "accepted guess c89abcdef"),
            (69, "confirm: moirai links fix 711 --confirm"),
        ],
        None,
    );
    let witness = typed_links(1463, LinksSource::NamedBroken, vec![row]);
    let want = concat!(
        "branch: lane/links | rev 1463 | 1 row\n",
        "a710  unverified            notes/r16/unverified-guess.md  size | text-unavailable",
        " | accepted guess c89abcdef | confirm: moirai links fix 711 --confirm\n",
    );
    assert_rendered_text(
        "supplied unverified Links guess composition",
        &render(&witness),
        want,
    );
}

#[test]
fn links_r16_moved_needs_confirm_state_bytes() {
    let row = supplied_link(
        LinksHandle::File(712),
        LinksState::MovedNeedsConfirm,
        "notes/r16/old.md",
        Some("notes/r16/new.md"),
        &[(15, "similar 0.81, runner-up 0.22")],
        Some(LinksAction::Evidence),
    );
    let witness = typed_links(1464, LinksSource::Standalone, vec![row]);
    let want = concat!(
        "branch: lane/links | rev 1464 | 1 row\n",
        "#712  moved-needs-confirm   notes/r16/old.md -> notes/r16/new.md",
        "  similar 0.81, runner-up 0.22 | verify #712\n",
        "verify #N: moirai file where N --evidence\n",
    );
    assert_rendered_text("moved-needs-confirm Links state", &render(&witness), want);
}

#[test]
fn r16_normalization_collision_marker_qualified_at_limit() {
    let facts = NormalizationCollisionMarker::new(99).expect("#99 is an allocatable file ID");
    let marker = render_normalization_collision_marker(facts);
    let id = R16_MARKER_QUALIFIED_GOLDEN_ID;
    assert_rendered_text(id, &format!("{marker}\n"), &golden_text(id));
    assert_eq!(marker.len(), 50);
}

#[test]
fn r16_normalization_collision_marker_bare_above_limit() {
    let facts = NormalizationCollisionMarker::new(100).expect("#100 is an allocatable file ID");
    let marker = render_normalization_collision_marker(facts);
    let id = R16_MARKER_BARE_GOLDEN_ID;
    assert_rendered_text(id, &format!("{marker}\n"), &golden_text(id));
    assert_eq!(marker.len(), 25);
}

#[test]
fn r16_normalization_collision_marker_file_id_domain() {
    assert!(NormalizationCollisionMarker::new(0).is_none());
    assert!(NormalizationCollisionMarker::new(1).is_some());
    assert!(NormalizationCollisionMarker::new(u32::MAX - 1).is_some());
    assert!(NormalizationCollisionMarker::new(u32::MAX).is_none());
}

#[test]
fn links_supplied_r16_detail_bytes() {
    let rows = vec![
        supplied_link(
            LinksHandle::File(701),
            LinksState::Ok,
            "notes/r16/spelling.md",
            Some("notes/r16/Spelling.md"),
            &[(2, "spelling differs on disk (notes/r16/Spelling.md)")],
            None,
        ),
        supplied_link(
            LinksHandle::File(702),
            LinksState::Ok,
            "notes/r16/normalization.md",
            None,
            &[(3, "normalization differs on disk")],
            None,
        ),
        supplied_link(
            LinksHandle::File(703),
            LinksState::Ambiguous,
            "notes/r16/collision.md",
            None,
            &[(27, "normalization collision")],
            None,
        ),
        supplied_link(
            LinksHandle::File(704),
            LinksState::Replaced,
            "notes/r16/readded.md",
            None,
            &[
                (
                    34,
                    "re-created with unrelated content (containment 0.03/0.08)",
                ),
                (35, "deleted in git 1a2b3c4, re-added in 5d6e7f8"),
            ],
            None,
        ),
        supplied_link(
            LinksHandle::File(705),
            LinksState::Missing,
            "notes/r16/on-this-os.md",
            None,
            &[
                (44, "not representable on this OS"),
                (46, "nothing written"),
            ],
            None,
        ),
        supplied_link(
            LinksHandle::File(706),
            LinksState::Missing,
            "notes/r16/unrepresentable.md",
            None,
            &[(45, "unrepresentable path"), (46, "nothing written")],
            None,
        ),
        supplied_link(
            LinksHandle::Anchor(707),
            LinksState::StaleAnchor,
            "notes/r16/quote-boundary.md",
            None,
            &[
                (62, "edited 0.84"),
                (66, r#"was: "abcdefghijklmnop\\é...""#),
            ],
            None,
        ),
        supplied_link(
            LinksHandle::Anchor(708),
            LinksState::StaleAnchor,
            "notes/r16/quote-cap.md",
            None,
            &[
                (62, "edited 0.84"),
                (66, r#"was: "abcdefghijklmnopqrst\té""#),
            ],
            None,
        ),
    ];
    let result = render(&typed_links(1461, LinksSource::Standalone, rows));
    assert_rendered_text(
        "ordinary Links supplied R-16 details",
        &result,
        &golden_text(R16_LINKS_DETAIL_GOLDEN_ID),
    );
}

fn assert_r16_missing_detail(code: u64, supplied: &str, principal: &str) {
    let row = supplied_link(
        LinksHandle::File(705),
        LinksState::Missing,
        "notes/r16/on-this-os.md",
        None,
        &[(code, supplied), (46, "nothing written")],
        None,
    );
    let result = render(&typed_links(1461, LinksSource::Standalone, vec![row]));
    let expected = format!(
        "branch: lane/links | rev 1461 | 1 row\n\
         #705  missing               notes/r16/on-this-os.md  {principal} | nothing written\n"
    );
    assert_rendered_text(&format!("R-16 Missing part {code}"), &result, &expected);
}

#[test]
fn links_r16_missing_detail_44_overrides_45_text() {
    let supplied = "unrepresentable path";
    assert_r16_missing_detail(44, supplied, "not representable on this OS");
    assert_r16_missing_detail(45, supplied, "unrepresentable path");
}

#[test]
fn links_r16_missing_detail_45_overrides_44_text() {
    let supplied = "not representable on this OS";
    assert_r16_missing_detail(45, supplied, "unrepresentable path");
    assert_r16_missing_detail(44, supplied, "not representable on this OS");
}

#[test]
fn links_supplied_r16_trash_detail_golden_bytes() {
    let spellings = ["in the Recycle Bin", "in the trash"];
    let raw = spellings.map(|part| {
        let row = supplied_link(
            LinksHandle::File(709),
            LinksState::Missing,
            "notes/r16/trash.md",
            None,
            &[(40, part), (46, "nothing written")],
            None,
        );
        render(&typed_links(1462, LinksSource::Standalone, vec![row]))
    });
    let expected = [
        concat!(
            "branch: lane/links | rev 1462 | 1 row\n",
            "#709  missing               notes/r16/trash.md  in the Recycle Bin | nothing written\n",
        ),
        concat!(
            "branch: lane/links | rev 1462 | 1 row\n",
            "#709  missing               notes/r16/trash.md  in the trash | nothing written\n",
        ),
    ];
    assert_eq!(
        raw.each_ref().map(String::as_str),
        expected,
        "complete Windows-shaped and POSIX-shaped Links output",
    );

    let common = golden_text(R16_LINKS_TRASH_GOLDEN_ID);
    for (mut result, spelling) in raw.into_iter().zip(spellings) {
        let suffix = format!("  {spelling} | nothing written\n");
        assert_eq!(result.match_indices(&suffix).count(), 1);
        let prefix = result
            .strip_suffix(&suffix)
            .expect("final #709 trash detail");
        let start = prefix.len() + 2;
        result.replace_range(start..start + spelling.len(), "<OS-DETAIL>");
        assert_rendered_text("ordinary Links shared R-16 trash detail", &result, &common);
    }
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
fn shape_conflict_named() {
    check_case("shape-conflict-named");
}

#[test]
fn shape_violation_named() {
    check_case("shape-violation-named");
}

fn named_cell(value: &Value) -> LqValue {
    match value["type"].as_str().expect("fixture cell tag") {
        "absent" => LqValue::Absent,
        "text" => LqValue::Text {
            text: value["text"].as_str().unwrap().into(),
            free: value["free"].as_bool().unwrap(),
        },
        "node" => LqValue::Node {
            id: value["node"].as_u64().unwrap(),
            deleted: value["deleted"].as_bool().unwrap(),
        },
        "revision" => LqValue::Revision(value["revision"].as_u64().unwrap()),
        "commit" => LqValue::Commit(value["commit"].as_str().unwrap().into()),
        "int" => LqValue::Int(value["int"].as_i64().unwrap()),
        other => panic!("unexpected fixture cell tag {other}"),
    }
}

fn named_text(value: &Value) -> Option<String> {
    value.as_str().map(String::from)
}

fn named_kind(value: &Value) -> NamedDisplayKind {
    match value.as_str() {
        Some("conflict") => NamedDisplayKind::Conflict,
        Some("violation") => NamedDisplayKind::Violation,
        other => panic!("unexpected typed fixture kind {other:?}"),
    }
}

fn named_typed_facts(value: &Value) -> Option<NamedDisplayFacts> {
    if value.is_null() {
        return None;
    }
    let display = match named_kind(&value["shape"]) {
        NamedDisplayKind::Conflict => {
            let operand = |key| {
                value
                    .get(key)
                    .filter(|cell| !cell.is_null())
                    .map(named_cell)
            };
            NamedDisplayFacts::Conflict(Box::new(ConflictFacts {
                key: named_text(&value["key"]),
                class: named_text(&value["class"]),
                base: operand("base"),
                ours: operand("ours"),
                theirs: operand("theirs"),
                commit_kind: named_text(&value["commit_kind"]),
                commit_seq: value["commit_seq"].as_u64(),
                applicable: value["applicable"].as_bool(),
            }))
        }
        NamedDisplayKind::Violation => NamedDisplayFacts::Violation(ViolationFacts {
            key: named_text(&value["key"]),
            class: named_text(&value["class"]),
            detail: named_text(&value["detail"]),
            suggested: value.get("suggested").map(named_text),
        }),
    };
    Some(display)
}

fn named_typed_context(value: &Value) -> Option<NamedDisplayContext> {
    if value.is_null() {
        return None;
    }
    let bound_rows = value["bound_rows"].as_u64();
    let context = match named_kind(&value["shape"]) {
        NamedDisplayKind::Conflict => NamedDisplayContext::Conflict {
            bound_rows,
            tx_on: named_text(&value["tx_on"]),
        },
        NamedDisplayKind::Violation => NamedDisplayContext::Violation {
            bound_rows,
            src: named_text(&value["src"]),
            dst: named_text(&value["dst"]),
        },
    };
    Some(context)
}

fn named_columns(body: &Value) -> Vec<String> {
    body["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|column| column.as_str().unwrap().into())
        .collect()
}

fn named_cells(cells: &Value) -> Vec<LqValue> {
    cells.as_array().unwrap().iter().map(named_cell).collect()
}

fn named_typed_body(body: &Value) -> input::LoadResult<Body> {
    let occurrences = body["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| NamedDisplayOccurrence {
            cells: named_cells(&row["cells"]),
            display: named_typed_facts(&row["display"]),
        })
        .collect();
    Body::named_display_result(
        named_kind(&body["shape"]),
        named_columns(body),
        occurrences,
        named_typed_context(&body["context"]),
    )
}

fn named_typed_input(document: &Value, body: Body) -> Input {
    let header = &document["header"];
    let view = match header["view"]["kind"].as_str() {
        None => None,
        Some("staged") => Some(View::Staged),
        other => panic!("unexpected named fixture view {other:?}"),
    };
    Input {
        header: Header::base(
            header["branch"].as_str().unwrap(),
            header["rev"]["seq"].as_u64().unwrap(),
            view,
            header["rows"].as_u64().unwrap(),
        ),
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

fn named_doc(kind: &str, columns: &[&str], rows: Vec<Value>, context: Value) -> Value {
    json!({
        "header":{"branch":"synthetic/display","rev":{"kind":"seq","seq":90},"rows":rows.len()},
        "reads":[],
        "body":{"shape":kind,"columns":columns,"rows":rows,"context":context},
        "footer":{"live_page":false,"duplicate_rows":0,"diagnostics":[]}
    })
}

fn named_text_cell(text: &str, free: bool) -> Value {
    json!({"type":"text","text":text,"free":free})
}

fn named_conflict(key: &str, seq: u64, applicable: Option<bool>, cells: Vec<Value>) -> Value {
    json!({
        "cells": cells,
        "display": {
            "shape":"conflict", "key":key, "class":"TextHunk", "commit_kind":"sync",
            "commit_seq":seq, "applicable":applicable, "base":{"type":"absent"},
            "ours":{"type":"absent"}, "theirs":{"type":"absent"}
        },
    })
}

fn named_violation(key: &str, detail: &str, suggested: Option<&str>, cells: Vec<Value>) -> Value {
    json!({
        "cells": cells,
        "display": {
            "shape":"violation", "key":key, "class":"QueryInvalid",
            "detail":detail, "suggested":suggested
        },
    })
}

const R1059_STATEMENT: &str = "TX ON stage/review { RESOLVE '#4.body' TAKE OURS }";
const R1059_ACTION: &str = "  suggested: TX ON stage/review { RESOLVE '#4.body' TAKE OURS }, then moirai merge --continue stage/review --into main\n";
const R1059_EDGE: &str = "schema:edge:r1059_alpha";

struct R1059Display<'a> {
    key: &'a str,
    class: &'a str,
    detail: &'a str,
    suggestion: &'a str,
    candidate: Option<&'a str>,
}

fn r1059_occurrences<'a>(
    reports: &'a [Violation],
    display: &[R1059Display<'_>],
    projected: bool,
) -> Vec<input::NamedTypedViolationOccurrence<'a>> {
    reports
        .iter()
        .zip(display)
        .map(|(report, display)| {
            let cells = if projected {
                vec![LqValue::Text {
                    text: display.suggestion.into(),
                    free: true,
                }]
            } else {
                vec![]
            };
            input::NamedTypedViolationOccurrence {
                occurrence: NamedDisplayOccurrence {
                    cells,
                    display: Some(NamedDisplayFacts::Violation(ViolationFacts {
                        key: Some(display.key.into()),
                        class: Some(display.class.into()),
                        detail: Some(display.detail.into()),
                        suggested: Some(Some(display.suggestion.into())),
                    })),
                },
                report,
                suggested_action: display.candidate.map(str::to_owned),
            }
        })
        .collect()
}

fn r1059_bodies(
    reports: &[Violation],
    display: &[R1059Display<'_>],
    src: &str,
    dst: &str,
    empty_suggestion_at: Option<usize>,
) -> [input::LoadResult<String>; 2] {
    [true, false].map(|projected| {
        let columns = if projected {
            vec!["suggested".into()]
        } else {
            vec![]
        };
        let rows = r1059_occurrences(reports, display, projected);
        if let Some(ordinal) = empty_suggestion_at {
            let row = rows.get(ordinal).ok_or_else(|| format!("missing occurrence at ordinal {ordinal}"))?;
            let cells = row.occurrence.cells.as_slice();
            if projected {
                let expected = [LqValue::Text { text: String::new(), free: true }];
                if columns != ["suggested"] || cells != expected {
                    return Err(format!("suggested-included ordinal {ordinal}: expected present empty free text, got columns {columns:?} and cells {cells:?}"));
                }
            } else if !columns.is_empty() || !cells.is_empty() {
                return Err(format!("suggested-projected-out ordinal {ordinal}: expected no suggested column or cell, got columns {columns:?} and cells {cells:?}"));
            }
        }
        let context = NamedDisplayContext::Violation {
            bound_rows: Some(display.len() as u64),
            src: Some(src.into()),
            dst: Some(dst.into()),
        };
        Body::named_typed_violation_result(columns, rows, Some(context))
            .map(|body| moirai_lqbench::shape::render_body(&body))
    })
}

fn assert_r1059_bodies(actual: [input::LoadResult<String>; 2], expected: &str, lines: usize) {
    let actual = actual.map(|body| body.expect("ordinary Violation admission"));
    assert_eq!(
        actual.each_ref().map(String::as_str),
        [expected, expected],
        "suggested-included and suggested-projected-out body bytes",
    );
    for body in actual {
        assert_eq!(body.bytes().filter(|byte| *byte == b'\n').count(), lines);
        assert!(body.ends_with('\n'));
        assert!(!body.contains(['\r']) && !body.contains("\n\n"));
    }
}

fn r1059_report(code: u8, key: Option<Key>, detail: &str, suggested: &str) -> Violation {
    Violation {
        code,
        key,
        class: if code == 69 {
            "SchemaConflict"
        } else {
            "QueryInvalid"
        },
        description: detail.into(),
        suggested: suggested.into(),
    }
}

#[test]
fn r1059_typed_ordinary_violation_action_matrix() {
    let edge = Key::Schema(ItemKey::Edge("r1059_alpha".into()));
    let cases = [
        (
            69,
            Some(edge.clone()),
            R1059_EDGE,
            "edge-declaration-empty",
            "",
        ),
        (
            69,
            Some(edge.clone()),
            R1059_EDGE,
            "edge-declaration-nonempty",
            "stored",
        ),
        (
            69,
            Some(Key::Node(Nid(4), Aspect::Body)),
            "#4.body",
            "node-instance-empty",
            "",
        ),
        (69, None, "-", "keyless-empty", ""),
        (
            69,
            Some(Key::Schema(ItemKey::Query("notes".into()))),
            "query:notes",
            "other-schema-empty",
            "",
        ),
        (
            70,
            Some(edge),
            R1059_EDGE,
            "other-class-edge-declaration-empty",
            "",
        ),
    ];
    let reports = cases
        .iter()
        .map(|(code, key, _, detail, suggestion)| {
            r1059_report(*code, key.clone(), detail, suggestion)
        })
        .collect::<Vec<_>>();
    let display = cases.map(|(code, _, key, detail, suggestion)| R1059Display {
        key,
        class: if code == 69 {
            "SchemaConflict"
        } else {
            "QueryInvalid"
        },
        detail,
        suggestion,
        candidate: Some(R1059_STATEMENT),
    });
    let expected = format!(
        concat!(
            "schema:edge:r1059_alpha SchemaConflict edge-declaration-empty\n",
            "schema:edge:r1059_alpha SchemaConflict edge-declaration-nonempty\n{0}",
            "#4.body SchemaConflict node-instance-empty\n{0}",
            "- SchemaConflict keyless-empty\n{0}",
            "query:notes SchemaConflict other-schema-empty\n{0}",
            "schema:edge:r1059_alpha QueryInvalid other-class-edge-declaration-empty\n{0}",
        ),
        R1059_ACTION
    );
    assert_r1059_bodies(
        r1059_bodies(&reports, &display, "stage/review", "main", None),
        &expected,
        11,
    );
}

#[test]
fn r1059_typed_ordinary_violation_suggested_projection_agreement() {
    let edge = Key::Schema(ItemKey::Edge("r1059_alpha".into()));
    let cases = [
        (
            edge.clone(),
            R1059_EDGE,
            "matched-empty-text",
            "",
            Some(R1059_STATEMENT),
        ),
        (
            Key::Node(Nid(4), Aspect::Body),
            "#4.body",
            "instance-empty-text",
            "",
            Some(R1059_STATEMENT),
        ),
        (
            edge.clone(),
            R1059_EDGE,
            "supplied-statement",
            R1059_STATEMENT,
            Some(R1059_STATEMENT),
        ),
        (edge, R1059_EDGE, "candidate-absent", R1059_STATEMENT, None),
    ];
    let reports = cases
        .iter()
        .map(|(key, _, detail, suggestion, _)| {
            r1059_report(69, Some(key.clone()), detail, suggestion)
        })
        .collect::<Vec<_>>();
    let display = cases.map(|(_, key, detail, suggestion, candidate)| R1059Display {
        key,
        class: "SchemaConflict",
        detail,
        suggestion,
        candidate,
    });
    let included = r1059_occurrences(&reports, &display, true);
    for row in &included[..2] {
        assert_eq!(
            row.occurrence.cells,
            [LqValue::Text {
                text: String::new(),
                free: true
            }]
        );
    }
    let expected = format!(
        concat!(
            "schema:edge:r1059_alpha SchemaConflict matched-empty-text\n",
            "#4.body SchemaConflict instance-empty-text\n{0}",
            "schema:edge:r1059_alpha SchemaConflict supplied-statement\n{0}",
            "schema:edge:r1059_alpha SchemaConflict candidate-absent\n",
        ),
        R1059_ACTION
    );
    assert_r1059_bodies(
        r1059_bodies(&reports, &display, "stage/review", "main", None),
        &expected,
        6,
    );
}

#[test]
fn r1059_ordinary_merge_continue_renders_produced_violation() {
    use moirai_model::api::{Cmd, Ctx, Data, Outcome, Reply, Store};
    use moirai_model::clock::EnvSlots;
    use moirai_model::err::Kv;
    use moirai_model::lq::ctx::Value as ModelValue;
    use moirai_model::schema::{Acyclic, Card, EdgeClass, EdgeItem, Ends, Item, Props};
    use moirai_model::state::{Alloc, EdgeKey};
    use moirai_model::tx::{Stmt, Target};

    const SRC: &str = "main";
    const DST: &str = "lane/x";
    const STAGE: &str = "merge/lane/x/from/main";
    const FOREST: &str = "r1059_forest";

    let mut store = Store::new();
    let run = |store: &mut Store, cmd, ctx: &Ctx| {
        let reply = store.run(&cmd, ctx);
        assert_eq!(reply.exit, 0, "fixture command {cmd:?}");
    };
    let default = Ctx::default();
    run(
        &mut store,
        Cmd::EnvSlots(EnvSlots {
            hold: vec!["claude:s1".into()],
            ..Default::default()
        }),
        &default,
    );
    run(
        &mut store,
        Cmd::Init {
            seed: 42,
            params: [
                "store.log-extent-bytes=64KiB",
                "store.hist-frame-commits=4",
                "store.hist-frame-bytes=4KiB",
                "store.commit.inline-max-bytes=4KiB",
            ]
            .map(str::to_owned)
            .to_vec(),
            default_branch: None,
            tree: None,
        },
        &default,
    );
    run(
        &mut store,
        Cmd::Claim {
            ids: vec![],
            next: false,
            scope: None,
            role: Some("orchestrator".into()),
            agent: None,
            ttl: None,
            start: false,
            run: None,
            session: true,
        },
        &Ctx {
            agent: Some("orch".into()),
            env: [
                ("CLAUDECODE".into(), "1".into()),
                ("CLAUDE_CODE_SESSION_ID".into(), "s1".into()),
            ]
            .into_iter()
            .collect(),
            ..Ctx::default()
        },
    );
    let session = Ctx {
        lease: Some("L-1".into()),
        client: Some("claude".into()),
        ..Ctx::default()
    };
    let fresh = |branch: &str| Ctx {
        branch: Some(branch.into()),
        no_dedupe: true,
        ..session.clone()
    };
    let tip =
        |store: &Store, name: &str| store.dag.live(name).and_then(|r| r.tip).expect("live tip");
    run(
        &mut store,
        Cmd::Tx {
            stmts: ["a", "b"]
                .map(|name| Stmt::Create {
                    name: Some(name.into()),
                    kind: "task".into(),
                    fields: [(
                        "title".into(),
                        ModelValue::Text("ordinary declaration".into()),
                    )]
                    .into_iter()
                    .collect(),
                    body: None,
                    under: None,
                    position: None,
                    edges_out: vec![],
                    edges_in: vec![],
                })
                .to_vec(),
            message: String::new(),
        },
        &session,
    );
    let task_tip = tip(&store, SRC);
    let task_state = store.dag.state_at(Some(task_tip), &store.alloc);
    for node in [Nid(1), Nid(2)] {
        let task = task_state.nodes.get(&node).expect("created task");
        assert_eq!(task.kind, "task");
    }

    let schema = |store: &mut Store, branch, name: &str, id, lq_name: &str, acyclic, max_depth| {
        let parent = tip(store, branch);
        let declaration = EdgeItem {
            name: name.into(),
            id,
            lq_name: lq_name.into(),
            class: EdgeClass::Historical,
            on_src: "retain",
            on_dst: "tombstone",
            card: Card::Many,
            props: Props::None,
            symmetric: false,
            same_kind: false,
            src: Ends::Any,
            dst: Ends::Any,
            reverse: vec![],
            reading: "{a} relates to {b}".into(),
            acyclic,
            max_depth,
            retired: false,
        };
        run(
            store,
            Cmd::Schema {
                items: vec![Item::Edge(declaration.clone())],
                message: String::new(),
            },
            &fresh(branch),
        );
        let advanced = tip(store, branch);
        assert_eq!(store.dag.commits[&advanced].parents.as_slice(), [parent]);
        let state = store.dag.state_at(Some(advanced), &store.alloc);
        let actual = state.schema.edge(name).expect("active edge declaration");
        assert!(
            (64..=254).contains(&actual.id),
            "allocated edge ID for {name} on {branch}: {}",
            actual.id
        );
        let expected = EdgeItem {
            id: actual.id,
            ..declaration
        };
        assert_eq!(
            actual, &expected,
            "allocated edge declaration {name} on {branch}"
        );
        (advanced, expected)
    };
    let (base, forest) = schema(
        &mut store,
        SRC,
        FOREST,
        70,
        "R1059_FOREST",
        Acyclic::Forest,
        8,
    );
    let base_state = store.dag.state_at(Some(base), &store.alloc);
    assert_eq!(base_state.schema.edge(FOREST), Some(&forest));
    assert!(base_state.schema.edge("r1059_alpha").is_none());
    assert!(base_state.schema.edge("r1059_beta").is_none());
    run(
        &mut store,
        Cmd::BranchCreate {
            name: "x".into(),
            from: Some(SRC.into()),
            kind: None,
        },
        &session,
    );
    assert_eq!(tip(&store, DST), base);
    let (dst_schema, dst_alpha) = schema(
        &mut store,
        DST,
        "r1059_alpha",
        64,
        "R1059_SHARED",
        Acyclic::None,
        0,
    );
    assert_eq!(tip(&store, SRC), base);
    let (_, src_alpha) = schema(
        &mut store,
        SRC,
        "r1059_alpha",
        66,
        "R1059_ALPHA_DISTINCT",
        Acyclic::None,
        0,
    );
    assert_eq!(tip(&store, DST), dst_schema);
    let (src_schema, src_beta) = schema(
        &mut store,
        SRC,
        "r1059_beta",
        65,
        "R1059_SHARED",
        Acyclic::None,
        0,
    );
    assert_eq!(tip(&store, DST), dst_schema);

    let link = |store: &mut Store, branch, src, dst| {
        run(
            store,
            Cmd::Tx {
                stmts: vec![Stmt::Link {
                    src: Target::Id(Nid(src)),
                    kind: FOREST.into(),
                    dst: Target::Id(Nid(dst)),
                    pinned: None,
                }],
                message: String::new(),
            },
            &fresh(branch),
        );
    };
    link(&mut store, DST, 1, 2);
    assert_eq!(tip(&store, SRC), src_schema);
    link(&mut store, SRC, 2, 1);
    let dst_tip = tip(&store, DST);
    let src_tip = tip(&store, SRC);
    for (branch, rev, alpha, beta) in [
        (DST, dst_tip, &dst_alpha, None),
        (SRC, src_tip, &src_alpha, Some(&src_beta)),
    ] {
        let state = store.dag.state_at(Some(rev), &store.alloc);
        assert_eq!(
            state.schema.edge(FOREST),
            Some(&forest),
            "live forest on {branch}"
        );
        assert_eq!(
            state.schema.edge("r1059_alpha"),
            Some(alpha),
            "live alpha on {branch}"
        );
        assert_eq!(
            state.schema.edge("r1059_beta"),
            beta,
            "live beta on {branch}"
        );
    }
    let (winner, other) = if store.alloc.uid(Nid(2)) < store.alloc.uid(Nid(1)) {
        (2, 1)
    } else {
        (1, 2)
    };
    let cycle_key = format!("edge:#{winner}:{FOREST}:#{other}");
    let cycle_detail = format!("{cycle_key} lies on a directed cycle");
    let cycle_suggestion = format!("moirai resolve '{cycle_key}' --take ours");
    let typed_alpha = Key::Schema(ItemKey::Edge("r1059_alpha".into()));
    let typed_keys = [
        Some(typed_alpha.clone()),
        Some(Key::Node(
            Nid(winner),
            Aspect::Edge(EdgeKey {
                kind: FOREST.into(),
                dst: Nid(other),
                disc: None,
            }),
        )),
        Some(typed_alpha),
    ];
    let alpha_action = format!("TX ON {STAGE} {{ RESOLVE '{R1059_EDGE}' TAKE OURS }}");
    let cycle_action = format!("TX ON {STAGE} {{ RESOLVE '{cycle_key}' TAKE OURS }}");
    let display = [
        R1059Display {
            key: R1059_EDGE,
            class: "SchemaConflict",
            detail: "SchemaConflict on schema:edge:r1059_alpha",
            suggestion: "moirai resolve the key with --take ours|theirs|base",
            candidate: Some(&alpha_action),
        },
        R1059Display {
            key: &cycle_key,
            class: "SchemaConflict",
            detail: &cycle_detail,
            suggestion: &cycle_suggestion,
            candidate: Some(&cycle_action),
        },
        R1059Display {
            key: R1059_EDGE,
            class: "SchemaConflict",
            detail: "active edge declarations share display name `R1059_SHARED`",
            suggestion: "",
            candidate: Some(&alpha_action),
        },
    ];

    let assert_staged = |store: &Store, reply: &Reply| {
        assert_eq!(reply.outcome, Outcome::Staged);
        assert_eq!(reply.exit, 6);
        let Data::Merge(data) = &reply.data else {
            panic!("expected merge data");
        };
        assert_eq!(data.outcome, "staged");
        assert_eq!(data.src, SRC);
        assert_eq!(data.into, DST);
        assert_eq!(data.staging_ref.as_deref(), Some(STAGE));
        assert_eq!(data.lca, [base]);
        let seq = reply.commit.expect("staged commit in reply");
        assert_eq!(tip(store, STAGE), seq);
        let commit = &store.dag.commits[&seq];
        assert_eq!(commit.kind, "merge");
        assert!(commit.origin.is_none());
        assert_eq!(commit.parents.as_slice(), [dst_tip, src_tip]);
        assert_eq!(tip(store, SRC), src_tip);
        assert_eq!(tip(store, DST), dst_tip);
        assert_eq!(data.violations.len(), display.len());
        for (index, (got, want)) in data.violations.iter().zip(&display).enumerate() {
            assert_eq!(got.key, want.key, "projected key at {index}");
            assert_eq!(got.class, want.class, "projected class at {index}");
            assert_eq!(got.code, 69, "projected code at {index}");
            assert_eq!(
                got.description, want.detail,
                "projected description at {index}"
            );
            assert_eq!(
                got.suggested, want.suggestion,
                "projected suggestion at {index}"
            );
        }
        let error = reply.error.as_ref().expect("staged error");
        assert_eq!(error.code, "staged");
        let Some(Kv::List(violations)) = error.get("violations") else {
            panic!("expected structured staged violations");
        };
        assert_eq!(violations.len(), display.len());
        for (index, (got, want)) in violations.iter().zip(&display).enumerate() {
            for (field, value) in [
                ("key", want.key),
                ("class", want.class),
                ("description", want.detail),
                ("suggested", want.suggestion),
            ] {
                assert_eq!(
                    got.member(field),
                    Some(&Kv::Str(value.into())),
                    "error field {field} at {index}"
                );
            }
            assert_eq!(
                got.member("code"),
                Some(&Kv::Int(69)),
                "error code at {index}"
            );
        }
        seq
    };
    let before = store.run(
        &Cmd::Merge {
            src: SRC.into(),
            into: Some(DST.into()),
            policy: None,
            strict: Some(false),
            base: None,
            message: String::new(),
        },
        &fresh(DST),
    );
    let initial_stage = assert_staged(&store, &before);

    let mut observed = Vec::new();
    let after = store.run_with_merge_continue_violations(
        &Cmd::MergeContinue {
            src: Some(SRC.into()),
            into: Some(DST.into()),
        },
        &fresh(DST),
        &mut |reports| {
            let typed_order = reports
                .iter()
                .map(|report| {
                    (
                        report.code,
                        report.class.to_owned(),
                        report.key.clone(),
                        report.description.clone(),
                        report.suggested.clone(),
                    )
                })
                .collect::<Vec<_>>();
            let bodies = r1059_bodies(reports, &display, SRC, DST, Some(2));
            observed.push((typed_order, bodies));
        },
    );
    let continued_stage = assert_staged(&store, &after);
    assert_ne!(continued_stage, initial_stage);
    assert_eq!(observed.len(), 1, "same-command typed observation count");
    let (typed_order, bodies) = observed.pop().expect("observed continuation");
    assert_eq!(typed_order.len(), display.len());
    for (index, ((code, class, key, detail, suggestion), want)) in
        typed_order.into_iter().zip(&display).enumerate()
    {
        assert_eq!(code, 69, "typed code at {index}");
        assert_eq!(class, want.class, "typed class at {index}");
        assert_eq!(key, typed_keys[index], "typed key at {index}");
        assert_eq!(detail, want.detail, "typed description at {index}");
        assert_eq!(suggestion, want.suggestion, "typed suggestion at {index}");
    }

    let expected = format!(
        concat!(
            "schema:edge:r1059_alpha SchemaConflict SchemaConflict on schema:edge:r1059_alpha\n",
            "  suggested: TX ON merge/lane/x/from/main {{ RESOLVE 'schema:edge:r1059_alpha' TAKE OURS }}, then moirai merge --continue main --into lane/x\n",
            "{0} SchemaConflict {0} lies on a directed cycle\n",
            "  suggested: TX ON merge/lane/x/from/main {{ RESOLVE '{0}' TAKE OURS }}, then moirai merge --continue main --into lane/x\n",
            "schema:edge:r1059_alpha SchemaConflict active edge declarations share display name `R1059_SHARED`\n",
        ),
        cycle_key
    );
    assert_r1059_bodies(bodies, &expected, 5);
}

fn named_envelope(branch: &str, count: usize, body: &str) -> String {
    let rows = if count == 1 { "row" } else { "rows" };
    format!("branch: {branch} | rev 90 | {count} {rows}\n{body}")
}

fn named_first_difference(actual: &str, expected: &str) -> Option<usize> {
    if actual == expected {
        return None;
    }
    let diff = actual
        .bytes()
        .zip(expected.bytes())
        .position(|(left, right)| left != right);
    Some(diff.unwrap_or(actual.len().min(expected.len())))
}

fn observe_named_route(
    failures: &mut Vec<String>,
    label: &str,
    route: &str,
    result: input::LoadResult<Input>,
    expected: Result<&str, &str>,
) {
    let (error, output) = match result {
        Ok(input) => (None, render(&input)),
        Err(error) => (Some(error), String::new()),
    };
    let expected_error = expected.err();
    let expected_output = expected.unwrap_or_default();
    let first_difference = named_first_difference(&output, expected_output);
    let qualified = format!("{label}|{route}");
    println!(
        "{qualified}|admission={:?}|bytes={}|final_lf={}|first_difference={first_difference:?}",
        error.as_deref().unwrap_or("ok"),
        output.len(),
        output.ends_with('\n'),
    );
    if error.as_deref() != expected_error {
        failures.push(format!(
            "{qualified}: expected admission {expected_error:?}, got {error:?}"
        ));
    }
    if let Some(at) = first_difference {
        failures.push(format!(
            "{qualified}: first differing byte or length at {at}, expected {expected_output:?}, got {output:?}"
        ));
    }
}

fn observe_named(
    failures: &mut Vec<String>,
    label: &str,
    document: &Value,
    expected: Result<&str, &str>,
) {
    observe_named_route(
        failures,
        label,
        "typed",
        named_typed_body(&document["body"]).map(|body| named_typed_input(document, body)),
        expected,
    );
    observe_named_wire(failures, label, document, expected);
}

fn observe_named_wire(
    failures: &mut Vec<String>,
    label: &str,
    document: &Value,
    expected: Result<&str, &str>,
) {
    for (route, result) in [
        ("load_value", input::load_value(document)),
        ("load", input::load(&document.to_string())),
    ] {
        observe_named_route(failures, label, route, result, expected);
    }
}

fn observe_named_body(failures: &mut Vec<String>, label: &str, document: &Value, body: &str) {
    let branch = document["header"]["branch"].as_str().unwrap();
    let rows = document["header"]["rows"].as_u64().unwrap() as usize;
    observe_named(
        failures,
        label,
        document,
        Ok(&named_envelope(branch, rows, body)),
    );
}

fn named_fixture(id: &str) -> Value {
    cases().remove(id).expect("named golden fixture")
}

const CONFLICT_REVERSED: &str = r###"#9.body TextHunk base=- ours=- theirs=- (sync rev 31)
  resolve: TX ON lane/review { RESOLVE '#9.body' TAKE OURS }   (or THEIRS, BASE, VALUE $text)
#9.body TextHunk base=- ours=- theirs=- (sync rev 12)
  resolve: TX ON lane/review { RESOLVE '#9.body' TAKE OURS }   (or THEIRS, BASE, VALUE $text)
"###;

const CONFLICT_DISTINCT: &str = r###"#4.body TextHunk base=- ours="x y" theirs=- (sync rev 41)
  resolve: TX ON "lane/review\n" { RESOLVE '#4.body' TAKE OURS }   (or THEIRS, BASE, VALUE $text)
#6.body TextHunk base="first\nsecond" ours="\"ours\"" theirs=- (sync rev 7)
  resolve: TX ON "lane/review\n" { RESOLVE '#6.body' TAKE OURS }   (or THEIRS, BASE, VALUE $text)
"###;

const CONFLICT_KEY_PAIR: &str = r###""query:`a\r\n\t\u{0}\u{1f}\u{7f}b`" TextHunk base=- ours=- theirs=- (sync rev 7)
query:`a\r\n\t\u{0}\u{1f}\u{7f}b` TextHunk base=- ours=- theirs=- (sync rev 8)
  resolve: TX ON lane/a { RESOLVE 'query:`a\\r\\n\\t\\u{0}\\u{1f}\\u{7f}b`' TAKE OURS }   (or THEIRS, BASE, VALUE $text)
"###;

const CONFLICT_AWKWARD_KEYS: &str = r###"query:`O'Brien\Q"red"`` review` TextHunk base=- ours=- theirs=- (sync rev 7)
  resolve: TX ON "lane/review one" { RESOLVE 'query:`O\'Brien\\Q"red"`` review`' TAKE OURS }   (or THEIRS, BASE, VALUE $text)
"query:`O'Brien\\Q\n\"red\"`` review`" TextHunk base=- ours=- theirs=- (sync rev 7)
"###;

const VIOLATION_DETAILS: &str = r###"- QueryInvalid "Invalid query query:`a\r\n\t\u{0}\u{1b}\u{7f}b`"
  suggested: TX ON stage/review { RESOLVE '#4.body' TAKE OURS }, then moirai merge --continue lane/review --into main
- QueryInvalid Invalid query query:`a\r\n\t\u{0}\u{1b}\u{7f}b`
- QueryInvalid "\"Invalid query query:`a\\r\\n\\t\\u{0}\\u{1b}\\u{7f}b`\""
"###;

const VIOLATION_WHITESPACE: &str =
    "- QueryInvalid  note \n- QueryInvalid \n- QueryInvalid  \"quoted\"\n- QueryInvalid   \n";

const VIOLATION_KEY_PAIR: &str = r###""query:`a\r\n\t\u{0}\u{1f}\u{7f}b`" QueryInvalid First.
query:`a\r\n\t\u{0}\u{1f}\u{7f}b` QueryInvalid Second.
"###;

const VIOLATION_PREPARED: &str = r###"- QueryInvalid The supplied text says "review"; literal marker \n.
  suggested: TX ON "stage/review\n" { RESOLVE '#4.body' TAKE OURS }, then moirai merge --continue 'lane/review one' --into "team's main"
query:note QueryInvalid No statement.
"###;

const CONFLICT_RECIPE_TAIL: &str = "' TAKE OURS }   (or THEIRS, BASE, VALUE $text)\n";
const VIOLATION_STATEMENT: &str = "TX ON stage/review { RESOLVE '#4.body' TAKE OURS }";
const CONTROLLED_KEY: &str = "query:`a\r\n\t\0\u{1f}\u{7f}b`";
const LITERAL_KEY: &str = r"query:`a\r\n\t\u{0}\u{1f}\u{7f}b`";
const CONTROL_ESCAPES: &[(char, &str)] = &[
    ('\0', r"\u{0}"),
    ('\x01', r"\u{1}"),
    ('\x02', r"\u{2}"),
    ('\x03', r"\u{3}"),
    ('\x04', r"\u{4}"),
    ('\x05', r"\u{5}"),
    ('\x06', r"\u{6}"),
    ('\x07', r"\u{7}"),
    ('\x08', r"\u{8}"),
    ('\t', r"\t"),
    ('\n', r"\n"),
    ('\x0b', r"\u{b}"),
    ('\x0c', r"\u{c}"),
    ('\r', r"\r"),
    ('\x0e', r"\u{e}"),
    ('\x0f', r"\u{f}"),
    ('\x10', r"\u{10}"),
    ('\x11', r"\u{11}"),
    ('\x12', r"\u{12}"),
    ('\x13', r"\u{13}"),
    ('\x14', r"\u{14}"),
    ('\x15', r"\u{15}"),
    ('\x16', r"\u{16}"),
    ('\x17', r"\u{17}"),
    ('\x18', r"\u{18}"),
    ('\x19', r"\u{19}"),
    ('\x1a', r"\u{1a}"),
    ('\x1b', r"\u{1b}"),
    ('\x1c', r"\u{1c}"),
    ('\x1d', r"\u{1d}"),
    ('\x1e', r"\u{1e}"),
    ('\x1f', r"\u{1f}"),
    ('\x7f', r"\u{7f}"),
];
const UNUSABLE_FRAGMENTS: &[&str] = &[
    "",
    " ",
    " first",
    "last ",
    "in\tternal",
    "in\nternal",
    "in\rternal",
    "in\x1bternal",
    "in\x7fternal",
];

fn remove_named_field(value: &mut Value, key: &str) {
    value.as_object_mut().expect("fixture object").remove(key);
}

fn without_named_column(document: &mut Value, column: &str) {
    let columns = document["body"]["columns"].as_array_mut().unwrap();
    let index = columns.iter().position(|name| name == column).unwrap();
    columns.remove(index);
    for row in document["body"]["rows"].as_array_mut().unwrap() {
        row["cells"].as_array_mut().unwrap().remove(index);
    }
}

fn named_conflict_pair(columns: &[&str]) -> Value {
    let mut rows = [12, 31].map(|seq| {
        let cells = columns
            .iter()
            .map(|column| match *column {
                "key" => named_text_cell("#9.body", false),
                "class" => named_text_cell("TextHunk", false),
                "base" | "ours" | "theirs" => json!({"type":"absent"}),
                other => panic!("unexpected fixture column {other}"),
            })
            .collect();
        named_conflict("#9.body", seq, Some(true), cells)
    });
    rows.reverse();
    named_doc(
        "conflict",
        columns,
        rows.into(),
        json!({"shape":"conflict","tx_on":"lane/review"}),
    )
}

fn named_fixture_lines(text: &str, indices: &[usize]) -> String {
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    indices.iter().map(|index| lines[*index]).collect()
}

#[test]
fn named_conflict_typed_and_wire_display() {
    let mut failures = Vec::new();
    let id = "shape-conflict-named";
    observe_named(
        &mut failures,
        "q16/conflict",
        &named_fixture(id),
        Ok(&golden_text(id)),
    );

    let pair = named_conflict_pair(&["key", "class", "base", "ours", "theirs"]);
    observe_named_body(
        &mut failures,
        "conflict/equal-reversed",
        &pair,
        CONFLICT_REVERSED,
    );

    let quoted_ref = r#""lane/review\n""#;
    let base_6 = named_text_cell("first\nsecond", true);
    let ours_6 = named_text_cell("\"ours\"", true);
    let ours_4 = named_text_cell("x y", true);
    let absent = || json!({"type":"absent"});
    let mut row_6 = named_conflict(
        "#6.body",
        7,
        Some(true),
        vec![
            named_text_cell("#6.body", false),
            base_6.clone(),
            ours_6.clone(),
            absent(),
            json!({"type":"revision","revision":7}),
            named_text_cell("decoy", true),
        ],
    );
    row_6["display"]["base"] = base_6;
    row_6["display"]["ours"] = ours_6;
    let mut row_4 = named_conflict(
        "#4.body",
        41,
        Some(true),
        vec![
            named_text_cell("#4.body", false),
            absent(),
            ours_4.clone(),
            absent(),
            json!({"type":"revision","revision":41}),
            named_text_cell("decoy", true),
        ],
    );
    row_4["display"]["ours"] = ours_4;
    let mut distinct = named_doc(
        "conflict",
        &["key", "base", "ours", "theirs", "commit", "hint"],
        vec![row_6, row_4].into_iter().rev().collect(),
        json!({"shape":"conflict","tx_on":quoted_ref}),
    );
    observe_named_body(
        &mut failures,
        "conflict/distinct-with-commit",
        &distinct,
        CONFLICT_DISTINCT,
    );
    without_named_column(&mut distinct, "commit");
    observe_named_body(
        &mut failures,
        "conflict/distinct-projected",
        &distinct,
        CONFLICT_DISTINCT,
    );

    let mut header_ref = distinct.clone();
    header_ref["header"]["branch"] = "synthetic/other".into();
    observe_named_body(
        &mut failures,
        "conflict/independent-header-ref",
        &header_ref,
        CONFLICT_DISTINCT,
    );

    let omit_second_action = named_fixture_lines(CONFLICT_DISTINCT, &[0, 1, 2]);
    let first_lines = named_fixture_lines(CONFLICT_DISTINCT, &[0, 2]);
    for marker in [None, Some(Value::Null), Some(false.into())] {
        let mut document = distinct.clone();
        let display = &mut document["body"]["rows"][1]["display"];
        if let Some(marker) = &marker {
            display["applicable"] = marker.clone();
        } else {
            remove_named_field(display, "applicable");
        }
        observe_named_body(
            &mut failures,
            &format!("conflict/mark-second-{marker:?}"),
            &document,
            &omit_second_action,
        );
    }
    let mut neither = distinct.clone();
    for row in neither["body"]["rows"].as_array_mut().unwrap() {
        remove_named_field(&mut row["display"], "applicable");
    }
    observe_named_body(
        &mut failures,
        "conflict/neither-applicable",
        &neither,
        &first_lines,
    );
    for fragment in [None, Some(Value::Null)].into_iter().chain(
        UNUSABLE_FRAGMENTS
            .iter()
            .map(|fragment| Some(json!(fragment))),
    ) {
        let mut document = distinct.clone();
        let context = &mut document["body"]["context"];
        if let Some(fragment) = &fragment {
            context["tx_on"] = fragment.clone();
        } else {
            remove_named_field(context, "tx_on");
        }
        observe_named_body(
            &mut failures,
            &format!("conflict/tx-on-{fragment:?}"),
            &document,
            &first_lines,
        );
    }
    let unicode_ref = "\u{a0}\"lane/review one\\n\"\u{a0}";
    let mut document = distinct.clone();
    document["body"]["context"]["tx_on"] = unicode_ref.into();
    observe_named_body(
        &mut failures,
        "conflict/ascii-only-fragment-boundary",
        &document,
        &CONFLICT_DISTINCT.replace(quoted_ref, unicode_ref),
    );

    for (label, keys, tx_on, revisions, want) in [
        (
            "raw-and-literal-key",
            [CONTROLLED_KEY, LITERAL_KEY],
            "lane/a",
            [7, 8],
            CONFLICT_KEY_PAIR,
        ),
        (
            "awkward-keys",
            [
                r#"query:`O'Brien\Q"red"`` review`"#,
                "query:`O'Brien\\Q\n\"red\"`` review`",
            ],
            "\"lane/review one\"",
            [7, 7],
            CONFLICT_AWKWARD_KEYS,
        ),
    ] {
        let rows = keys
            .into_iter()
            .zip(revisions)
            .map(|(key, seq)| {
                named_conflict(key, seq, Some(true), vec![named_text_cell(key, false)])
            })
            .collect();
        let fixture = named_doc(
            "conflict",
            &["key"],
            rows,
            json!({"shape":"conflict","tx_on":tx_on}),
        );
        observe_named_body(&mut failures, label, &fixture, want);
    }

    for &(control, escape) in CONTROL_ESCAPES {
        let key = format!("query:`a{control}b`");
        let fixture = named_doc(
            "conflict",
            &[],
            vec![named_conflict(&key, 7, Some(true), vec![])],
            json!({"shape":"conflict","tx_on":"lane/a"}),
        );
        let want = format!("\"query:`a{escape}b`\" TextHunk base=- ours=- theirs=- (sync rev 7)\n");
        observe_named_body(
            &mut failures,
            &format!("conflict/control-u+{:04x}", control as u32),
            &fixture,
            &want,
        );
    }
    let long = "x".repeat(130);
    let key = format!("query:`{long}\n\u{e9}`");
    let fixture = named_doc(
        "conflict",
        &[],
        vec![named_conflict(&key, 7, Some(true), vec![])],
        json!({"shape":"conflict","tx_on":"lane/a"}),
    );
    let want =
        format!("\"query:`{long}\\n\u{e9}`\" TextHunk base=- ours=- theirs=- (sync rev 7)\n");
    observe_named_body(&mut failures, "conflict/untruncated-key", &fixture, &want);

    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn named_violation_typed_and_wire_display() {
    let mut failures = Vec::new();
    let id = "shape-violation-named";
    observe_named(
        &mut failures,
        "q16/violation",
        &named_fixture(id),
        Ok(&golden_text(id)),
    );

    let context = json!({"shape":"violation","src":"lane/review","dst":"main"});
    let details = [
        "Invalid query query:`a\r\n\t\0\x1b\x7fb`",
        r"Invalid query query:`a\r\n\t\u{0}\u{1b}\u{7f}b`",
        r#""Invalid query query:`a\r\n\t\u{0}\u{1b}\u{7f}b`""#,
    ];
    let rows = details
        .into_iter()
        .enumerate()
        .map(|(index, detail)| {
            let suggested = (index == 0).then_some(VIOLATION_STATEMENT);
            let suggestion_cell =
                suggested.map_or(json!({"type":"absent"}), |text| named_text_cell(text, true));
            named_violation(
                "-",
                detail,
                suggested,
                vec![named_text_cell(detail, true), suggestion_cell],
            )
        })
        .collect();
    let document = named_doc("violation", &["detail", "suggested"], rows, context.clone());
    for (label, removed) in [
        ("visible", &[][..]),
        ("detail-projected", &["detail"][..]),
        ("suggestion-projected", &["suggested"][..]),
        ("both-projected", &["detail", "suggested"][..]),
    ] {
        let mut projection = document.clone();
        for column in removed {
            without_named_column(&mut projection, column);
        }
        observe_named_body(&mut failures, label, &projection, VIOLATION_DETAILS);
    }

    let rows = [" note ", "", " \"quoted\"", "  "]
        .into_iter()
        .map(|detail| named_violation("-", detail, None, vec![]))
        .collect();
    let document = named_doc("violation", &[], rows, json!({"shape":"violation"}));
    observe_named_body(
        &mut failures,
        "violation/whitespace",
        &document,
        VIOLATION_WHITESPACE,
    );

    let document = named_doc(
        "violation",
        &["key"],
        vec![
            named_violation(
                CONTROLLED_KEY,
                "First.",
                None,
                vec![named_text_cell(CONTROLLED_KEY, false)],
            ),
            named_violation(
                LITERAL_KEY,
                "Second.",
                None,
                vec![named_text_cell(LITERAL_KEY, false)],
            ),
        ],
        context.clone(),
    );
    observe_named_body(
        &mut failures,
        "violation/key-pair",
        &document,
        VIOLATION_KEY_PAIR,
    );
    let controlled_action = named_doc(
        "violation",
        &[],
        vec![named_violation(
            CONTROLLED_KEY,
            "First.",
            Some(VIOLATION_STATEMENT),
            vec![],
        )],
        context.clone(),
    );
    let control_want = named_fixture_lines(VIOLATION_KEY_PAIR, &[0])
        + &named_fixture_lines(VIOLATION_DETAILS, &[1]);
    observe_named_body(
        &mut failures,
        "violation/controlled-key-with-statement",
        &controlled_action,
        &control_want,
    );

    let statement = r#"TX ON "stage/review\n" { RESOLVE '#4.body' TAKE OURS }"#;
    let src = "'lane/review one'";
    let dst = "\"team's main\"";
    let mut prepared = named_doc(
        "violation",
        &["suggested"],
        vec![
            named_violation(
                "-",
                r#"The supplied text says "review"; literal marker \n."#,
                Some(statement),
                vec![named_text_cell(statement, true)],
            ),
            named_violation(
                "query:note",
                "No statement.",
                None,
                vec![json!({"type":"absent"})],
            ),
        ],
        json!({"shape":"violation","src":src,"dst":dst}),
    );
    observe_named_body(
        &mut failures,
        "violation/prepared-selected",
        &prepared,
        VIOLATION_PREPARED,
    );
    let mut projected = prepared.clone();
    without_named_column(&mut projected, "suggested");
    observe_named_body(
        &mut failures,
        "violation/prepared-projected",
        &projected,
        VIOLATION_PREPARED,
    );
    let no_action = named_fixture_lines(VIOLATION_PREPARED, &[0, 2]);
    for slot in ["src", "dst", "suggested"] {
        for fragment in [None, Some(Value::Null)].into_iter().chain(
            UNUSABLE_FRAGMENTS
                .iter()
                .map(|fragment| Some(json!(fragment))),
        ) {
            let mut probe = prepared.clone();
            if slot == "suggested" {
                let value = fragment.clone().unwrap_or(Value::Null);
                probe["body"]["rows"][0]["cells"][0] = value
                    .as_str()
                    .map_or(json!({"type":"absent"}), |text| named_text_cell(text, true));
                probe["body"]["rows"][0]["display"]["suggested"] = value;
            } else if let Some(fragment) = &fragment {
                probe["body"]["context"][slot] = fragment.clone();
            } else {
                remove_named_field(&mut probe["body"]["context"], slot);
            }
            observe_named_body(
                &mut failures,
                &format!("violation/{slot}-{fragment:?}"),
                &probe,
                &no_action,
            );
        }

        let old = match slot {
            "src" => src,
            "dst" => dst,
            _ => statement,
        };
        let unicode_fragment = format!("\u{a0}{old}\u{a0}");
        let mut probe = prepared.clone();
        if slot == "suggested" {
            probe["body"]["rows"][0]["cells"][0] = named_text_cell(&unicode_fragment, true);
            probe["body"]["rows"][0]["display"]["suggested"] = unicode_fragment.clone().into();
        } else {
            probe["body"]["context"][slot] = unicode_fragment.clone().into();
        }
        observe_named_body(
            &mut failures,
            &format!("violation/ascii-only-{slot}"),
            &probe,
            &VIOLATION_PREPARED.replace(old, &unicode_fragment),
        );
    }
    let mut no_refs = prepared.clone();
    no_refs["body"]["context"] = json!({"shape":"violation"});
    observe_named_body(&mut failures, "violation/no-refs", &no_refs, &no_action);

    prepared["body"]["rows"][1]["display"]["suggested"] = statement.into();
    prepared["body"]["rows"][1]["cells"][0] = named_text_cell(statement, true);
    let repeated_action = named_fixture_lines(VIOLATION_PREPARED, &[0, 1, 2, 1]);
    observe_named_body(
        &mut failures,
        "violation/suggestion-on-both",
        &prepared,
        &repeated_action,
    );

    for &(control, escape) in CONTROL_ESCAPES {
        let key = format!("query:`a{control}b`");
        let detail = format!("a{control}b");
        let fixture = named_doc(
            "violation",
            &[],
            vec![named_violation(&key, &detail, None, vec![])],
            context.clone(),
        );
        let want = format!("\"query:`a{escape}b`\" QueryInvalid \"a{escape}b\"\n");
        observe_named_body(
            &mut failures,
            &format!("violation/control-u+{:04x}", control as u32),
            &fixture,
            &want,
        );
    }
    let long = "x".repeat(130);
    let detail = format!("{long}\n\u{e9}");
    let key = format!("query:`{detail}`");
    let fixture = named_doc(
        "violation",
        &[],
        vec![
            named_violation("-", &detail, None, vec![]),
            named_violation(&key, "Long key.", None, vec![]),
        ],
        context,
    );
    let want = format!(
        "- QueryInvalid \"{long}\\n\u{e9}\"\n\"query:`{long}\\n\u{e9}`\" QueryInvalid Long key.\n"
    );
    observe_named_body(
        &mut failures,
        "violation/untruncated-detail-and-key",
        &fixture,
        &want,
    );

    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const NAMED_INCONSISTENT: &str = "input.body: inconsistent named display context";
const NAMED_INCOMPLETE: &str = "input.body: incomplete named display context";
const NAMED_INVALID: &str = "input.body: invalid required named display fact";

fn named_admission_page(kind: &str) -> Value {
    let rows = if kind == "conflict" {
        [("#4.body", 41), ("#6.body", 7)]
            .into_iter()
            .map(|(key, seq)| {
                named_conflict(
                    key,
                    seq,
                    None,
                    vec![
                        named_text_cell(key, false),
                        named_text_cell("TextHunk", false),
                    ],
                )
            })
            .collect()
    } else {
        ["a", "b"]
            .into_iter()
            .map(|detail| {
                named_violation(
                    "-",
                    detail,
                    None,
                    vec![
                        named_text_cell("-", false),
                        named_text_cell("QueryInvalid", false),
                    ],
                )
            })
            .collect()
    };
    named_doc(kind, &["key", "class"], rows, json!({"shape":kind}))
}

fn named_wire_syntax(failures: &mut Vec<String>, kind: &str, opposite: &str) {
    let fixture = named_fixture(&format!("shape-{kind}-named"));
    for (carrier, path) in [
        ("context", "input.body.context"),
        ("display", "input.body.rows[0].display"),
    ] {
        for tag in [
            None,
            Some(Value::Null),
            Some(7.into()),
            Some("table".into()),
            Some("".into()),
            Some("Conflict".into()),
        ] {
            let mut probe = fixture.clone();
            let slot = if carrier == "context" {
                &mut probe["body"]["context"]
            } else {
                &mut probe["body"]["rows"][0]["display"]
            };
            let expected = match &tag {
                Some(value) => {
                    slot["shape"] = value.clone();
                    if value.is_string() {
                        format!("{path}.shape: expected conflict or violation")
                    } else {
                        format!("{path}: required field `shape` must be a string")
                    }
                }
                None => {
                    remove_named_field(slot, "shape");
                    format!("{path}: required field `shape` must be a string")
                }
            };
            observe_named_wire(
                failures,
                &format!("{kind}/{carrier}/tag-{tag:?}"),
                &probe,
                Err(&expected),
            );
        }
        let mut probe = fixture.clone();
        let slot = if carrier == "context" {
            &mut probe["body"]["context"]
        } else {
            &mut probe["body"]["rows"][0]["display"]
        };
        *slot = 7.into();
        let expected = format!("{path}: must be an object");
        observe_named_wire(
            failures,
            &format!("{kind}/{carrier}/nonobject"),
            &probe,
            Err(&expected),
        );
    }

    let mut extra_display_key = fixture.clone();
    let (key, value) = if kind == "conflict" {
        ("suggested", json!("prepared statement"))
    } else {
        ("applicable", json!(true))
    };
    extra_display_key["body"]["rows"][0]["display"][key] = value;
    let expected = format!("input.body.rows[0].display: unknown key `{key}`");
    observe_named_wire(
        failures,
        &format!("{kind}/display/extra-{key}"),
        &extra_display_key,
        Err(&expected),
    );

    let mut probe = named_admission_page(kind);
    remove_named_field(&mut probe["body"]["rows"][0], "display");
    probe["body"]["rows"][1]["display"]["shape"] = Value::Null;
    observe_named_wire(
        failures,
        &format!("{kind}/later-malformed-tag"),
        &probe,
        Err("input.body.rows[1].display: required field `shape` must be a string"),
    );

    probe["body"]["context"]["shape"] = "bad tag".into();
    observe_named_wire(
        failures,
        &format!("{kind}/context-decoded-before-rows"),
        &probe,
        Err("input.body.context.shape: expected conflict or violation"),
    );

    let mut probe = fixture.clone();
    probe["body"]["context"] = json!({"shape":opposite,"unrecognized":true});
    observe_named_wire(
        failures,
        &format!("{kind}/opposite-carrier-checks-own-keys"),
        &probe,
        Err("input.body.context: unknown key `unrecognized`"),
    );
    let mut probe = fixture;
    probe["body"]["context"]["bound_rows"] = (-1).into();
    observe_named_wire(
        failures,
        &format!("{kind}/wire-count-type"),
        &probe,
        Err("input.body.context: field `bound_rows` must be a non-negative integer or null"),
    );
}

fn named_admission_order(failures: &mut Vec<String>, kind: &str, opposite: &str) {
    let page = named_admission_page(kind);
    let mut zero = named_doc(kind, &[], vec![], json!({"shape":kind}));
    observe_named_body(failures, &format!("{kind}/empty-complete"), &zero, "");
    remove_named_field(&mut zero["body"], "context");
    observe_named(
        failures,
        &format!("{kind}/empty-missing-context"),
        &zero,
        Err(NAMED_INCOMPLETE),
    );

    let mut missing = page.clone();
    remove_named_field(&mut missing["body"]["rows"][0], "display");
    for (tag, count, label) in [
        (None, None, "structure-missing-record"),
        (
            Some(opposite),
            None,
            "structure-earlier-missing-later-other-tag",
        ),
        (None, Some(1), "structure-earlier-missing-count-one"),
        (None, Some(3), "structure-earlier-missing-count-three"),
    ] {
        let mut probe = missing.clone();
        if let Some(tag) = tag {
            probe["body"]["rows"][1]["display"] =
                named_admission_page(tag)["body"]["rows"][1]["display"].clone();
        }
        if let Some(count) = count {
            probe["body"]["context"]["bound_rows"] = count.into();
        }
        let error = if tag.is_some() || count.is_some() {
            NAMED_INCONSISTENT
        } else {
            NAMED_INCOMPLETE
        };
        observe_named(failures, &format!("{kind}/{label}"), &probe, Err(error));
    }
    let mut wrong_arity = page.clone();
    remove_named_field(&mut wrong_arity["body"], "context");
    wrong_arity["body"]["rows"][1]["cells"] = json!([]);
    observe_named(
        failures,
        &format!("{kind}/arity-before-missing-context"),
        &wrong_arity,
        Err(NAMED_INCONSISTENT),
    );

    let mut probe = page.clone();
    probe["body"]["rows"][0]["cells"][1] = named_text_cell("Other", false);
    let required = if kind == "conflict" {
        "commit_seq"
    } else {
        "detail"
    };
    remove_named_field(&mut probe["body"]["rows"][1]["display"], required);
    observe_named(
        failures,
        &format!("{kind}/completeness-before-agreement"),
        &probe,
        Err(NAMED_INCOMPLETE),
    );
    let mut filled = probe.clone();
    filled["body"]["rows"][1]["display"][required] =
        page["body"]["rows"][1]["display"][required].clone();
    observe_named(
        failures,
        &format!("{kind}/completeness-control-agreement"),
        &filled,
        Err(NAMED_INCONSISTENT),
    );
    probe["body"]["rows"][0]["cells"][1] = page["body"]["rows"][0]["cells"][1].clone();
    observe_named(
        failures,
        &format!("{kind}/completeness-control-missing"),
        &probe,
        Err(NAMED_INCOMPLETE),
    );

    let mut probe = page.clone();
    probe["body"]["rows"][0]["display"]["class"] = "bad class".into();
    probe["body"]["rows"][0]["cells"][1] = named_text_cell("bad class", false);
    probe["body"]["rows"][1]["cells"][1] = named_text_cell("Other", false);
    observe_named(
        failures,
        &format!("{kind}/agreement-before-tokens"),
        &probe,
        Err(NAMED_INCONSISTENT),
    );
    let mut corrected = probe.clone();
    corrected["body"]["rows"][1]["cells"][1] = page["body"]["rows"][1]["cells"][1].clone();
    observe_named(
        failures,
        &format!("{kind}/agreement-control-token"),
        &corrected,
        Err(NAMED_INVALID),
    );
    probe["body"]["rows"][0] = page["body"]["rows"][0].clone();
    observe_named(
        failures,
        &format!("{kind}/agreement-control-disagreement"),
        &probe,
        Err(NAMED_INCONSISTENT),
    );

    let mut probe = page;
    probe["body"]["context"]["bound_rows"] = 2.into();
    probe["body"]["rows"][1]["display"] = Value::Null;
    observe_named(
        failures,
        &format!("{kind}/counted-last-record-missing"),
        &probe,
        Err(NAMED_INCOMPLETE),
    );
}

#[test]
fn named_conflict_violation_private_admission() {
    let absent = || json!({"type":"absent"});
    let integer = || json!({"type":"int","int":41});
    let mut failures = Vec::new();
    for (kind, opposite, required) in [
        (
            "conflict",
            "violation",
            &[
                "key",
                "class",
                "base",
                "ours",
                "theirs",
                "commit_kind",
                "commit_seq",
            ][..],
        ),
        (
            "violation",
            "conflict",
            &["key", "class", "detail", "suggested"][..],
        ),
    ] {
        let id = format!("shape-{kind}-named");
        let primary = named_fixture(&id);
        observe_named(
            &mut failures,
            &format!("{kind}/complete-sentinel"),
            &primary,
            Ok(&golden_text(&id)),
        );
        named_wire_syntax(&mut failures, kind, opposite);
        named_admission_order(&mut failures, kind, opposite);
        for carrier in ["context", "display"] {
            for omitted in [true, false] {
                let mut probe = primary.clone();
                let parent = if carrier == "context" {
                    &mut probe["body"]
                } else {
                    &mut probe["body"]["rows"][0]
                };
                if omitted {
                    remove_named_field(parent, carrier);
                } else {
                    parent[carrier] = Value::Null;
                }
                observe_named(
                    &mut failures,
                    &format!("{kind}/{carrier}/missing-{omitted}"),
                    &probe,
                    Err(NAMED_INCOMPLETE),
                );
            }
        }
        let other_id = format!("shape-{opposite}-named");
        let other = named_fixture(&other_id);
        for carrier in ["context", "display"] {
            let mut probe = primary.clone();
            if carrier == "context" {
                probe["body"]["context"] = other["body"]["context"].clone();
            } else {
                probe["body"]["rows"][0]["display"] = other["body"]["rows"][0]["display"].clone();
            }
            observe_named(
                &mut failures,
                &format!("{kind}/coherent-other-{carrier}"),
                &probe,
                Err(NAMED_INCONSISTENT),
            );
        }
        for &fact in required {
            for projected in [false, true] {
                let mut probe = primary.clone();
                if projected {
                    probe["body"]["columns"] = json!([]);
                    probe["body"]["rows"][0]["cells"] = json!([]);
                }
                remove_named_field(&mut probe["body"]["rows"][0]["display"], fact);
                observe_named(
                    &mut failures,
                    &format!("{kind}/missing-{fact}/projected-{projected}"),
                    &probe,
                    Err(NAMED_INCOMPLETE),
                );
            }
        }
        for column in ["key", "class"] {
            let mut probe = primary.clone();
            let index = probe["body"]["columns"]
                .as_array()
                .unwrap()
                .iter()
                .position(|name| name == column)
                .unwrap();
            probe["body"]["rows"][0]["cells"][index] = named_text_cell("Other", false);
            observe_named(
                &mut failures,
                &format!("{kind}/disagree-{column}"),
                &probe,
                Err(NAMED_INCONSISTENT),
            );
        }
        for token in ["", "bad token", "bad\x1btoken", "bad\x7ftoken"] {
            for slot in if kind == "conflict" {
                &["class", "commit_kind"][..]
            } else {
                &["class"][..]
            } {
                let mut probe = primary.clone();
                probe["body"]["columns"] = json!([]);
                probe["body"]["rows"][0]["cells"] = json!([]);
                probe["body"]["rows"][0]["display"][slot] = token.into();
                observe_named(
                    &mut failures,
                    &format!("{kind}/invalid-{slot}-{token:?}"),
                    &probe,
                    Err(NAMED_INVALID),
                );
            }
        }
    }

    let conflict = named_fixture("shape-conflict-named");
    for (index, cell) in [
        (3, named_text_cell("other base", true)),
        (4, absent()),
        (5, integer()),
        (6, json!({"type":"revision","revision":4471})),
        (6, json!({"type":"commit","commit":"4469"})),
        (6, absent()),
    ] {
        let mut probe = conflict.clone();
        probe["body"]["rows"][0]["cells"][index] = cell.clone();
        observe_named(
            &mut failures,
            &format!("conflict/visible-cell-{index}-{cell}"),
            &probe,
            Err(NAMED_INCONSISTENT),
        );
    }
    let commit_disagrees = named_doc(
        "conflict",
        &["commit"],
        vec![named_conflict(
            "#4.body",
            41,
            None,
            vec![json!({"type":"revision","revision":42})],
        )],
        json!({"shape":"conflict"}),
    );
    observe_named(
        &mut failures,
        "conflict/agreement-only-rev-42",
        &commit_disagrees,
        Err(NAMED_INCONSISTENT),
    );
    let detail_disagrees = named_doc(
        "violation",
        &["detail"],
        vec![named_violation(
            "-",
            "x\n",
            None,
            vec![named_text_cell(r#""x\n""#, true)],
        )],
        json!({"shape":"violation"}),
    );
    observe_named(
        &mut failures,
        "violation/agreement-only-raw-detail",
        &detail_disagrees,
        Err(NAMED_INCONSISTENT),
    );

    let mut repeated = named_admission_page("conflict");
    repeated["body"]["columns"] = json!(["key", "class", "key"]);
    repeated["body"]["rows"][0]["cells"]
        .as_array_mut()
        .unwrap()
        .push(named_text_cell("#4.body", true));
    repeated["body"]["rows"][1]["cells"]
        .as_array_mut()
        .unwrap()
        .push(named_text_cell("#4.body", true));
    observe_named(
        &mut failures,
        "conflict/repeated-column-last-row",
        &repeated,
        Err(NAMED_INCONSISTENT),
    );
    repeated["body"]["rows"][1]["cells"][2] = named_text_cell("#6.body", true);
    observe_named_body(
        &mut failures,
        "conflict/repeated-column-agrees-ignoring-free",
        &repeated,
        "#4.body TextHunk base=- ours=- theirs=- (sync rev 41)\n#6.body TextHunk base=- ours=- theirs=- (sync rev 7)\n",
    );

    for cell in [
        integer(),
        named_text_cell("x\r", true),
        named_text_cell("x\n ", true),
    ] {
        let mut probe = detail_disagrees.clone();
        probe["body"]["rows"][0]["cells"][0] = cell.clone();
        observe_named(
            &mut failures,
            &format!("violation/detail-copy-{cell}"),
            &probe,
            Err(NAMED_INCONSISTENT),
        );
    }
    for (suggested, cell) in [
        (Some("present"), named_text_cell("presenT", true)),
        (Some("present"), absent()),
        (None, named_text_cell("present", true)),
        (Some(""), absent()),
        (None, named_text_cell("", true)),
    ] {
        let probe = named_doc(
            "violation",
            &["suggested"],
            vec![named_violation("-", "x", suggested, vec![cell.clone()])],
            json!({"shape":"violation"}),
        );
        observe_named(
            &mut failures,
            &format!("violation/suggested-{suggested:?}-{cell}"),
            &probe,
            Err(NAMED_INCONSISTENT),
        );
    }
    let missing_statement = named_doc(
        "violation",
        &["suggested"],
        vec![named_violation("-", "x", None, vec![absent()])],
        json!({"shape":"violation"}),
    );
    observe_named_body(
        &mut failures,
        "violation/explicit-null-suggested",
        &missing_statement,
        "- QueryInvalid x\n",
    );

    let reserved_key = named_doc(
        "conflict",
        &["key"],
        vec![named_conflict(
            "-",
            41,
            None,
            vec![named_text_cell("-", false)],
        )],
        json!({"shape":"conflict"}),
    );
    observe_named(
        &mut failures,
        "conflict/reserved-violation-key",
        &reserved_key,
        Err(NAMED_INVALID),
    );

    let count_page = named_conflict_pair(&["key"]);
    for count in [1, 2, 3] {
        let mut probe = count_page.clone();
        probe["body"]["context"]["bound_rows"] = count.into();
        let label = format!("conflict/equal-rows-count-{count}");
        if count == 2 {
            observe_named_body(&mut failures, &label, &probe, CONFLICT_REVERSED);
        } else {
            observe_named(&mut failures, &label, &probe, Err(NAMED_INCONSISTENT));
        }
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn named_projection(document: &Value) -> Value {
    let body = &document["body"];
    let rows: Vec<_> = body["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["cells"].clone())
        .collect();
    json!({"columns":body["columns"],"rows":rows})
}

fn observe_named_projection(
    failures: &mut Vec<String>,
    label: &str,
    documents: [&Value; 2],
    projection_pin: &Value,
    typed_pin: &Body,
    table_text: &str,
) {
    for (variant, supplied) in ["original", "private-change"].into_iter().zip(documents) {
        let label = format!("{label}/{variant}");
        let projection = named_projection(supplied);
        let projection_bytes = projection.to_string();
        let expected_bytes = projection_pin.to_string();
        if projection != *projection_pin || projection_bytes != expected_bytes {
            failures.push(format!(
                "{label}: projection {projection_bytes} differs from {expected_bytes}"
            ));
        }
        let rows: Vec<_> = projection["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|cells| json!({"cells":cells}))
            .collect();
        let mut document = supplied.clone();
        document["body"] = json!({"shape":"table","columns":projection["columns"],"rows":rows});
        let expected = named_envelope(
            document["header"]["branch"].as_str().unwrap(),
            rows.len(),
            table_text,
        );
        let typed_body = Body {
            shape: Shape::Table,
            columns: named_columns(&projection),
            rows: projection["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|cells| Row::Cells(named_cells(cells)))
                .collect(),
        };
        for (route, result) in [
            ("typed-table", Ok(named_typed_input(&document, typed_body))),
            ("load-value-table", input::load_value(&document)),
            ("load-table", input::load(&document.to_string())),
        ] {
            if result.as_ref().is_ok_and(|input| input.body != *typed_pin) {
                failures.push(format!(
                    "{label}|{route}: decoded table does not match the typed pin"
                ));
            }
            observe_named_route(failures, &label, route, result, Ok(&expected));
        }

        let mut sealed = named_typed_body(&supplied["body"]).expect("checked named fixture");
        let body_text = render_body(&sealed);
        sealed.columns.clone_from(&typed_pin.columns);
        sealed.rows.clone_from(&typed_pin.rows);
        if !render_table(&sealed).is_empty() || render_body(&sealed) != body_text {
            failures.push(format!(
                "{label}: sealed body used mutable generic backing fields"
            ));
        }
    }
}

#[test]
fn named_conflict_violation_projection_invariance() {
    let mut failures = Vec::new();
    let conflict = named_conflict_pair(&["key"]);
    let mut conflict_changed = conflict.clone();
    conflict_changed["body"]["rows"][0]["display"]["commit_kind"] = "apply".into();
    conflict_changed["body"]["rows"][0]["display"]["applicable"] = false.into();
    conflict_changed["body"]["context"]["tx_on"] = "lane/changed".into();
    observe_named_body(
        &mut failures,
        "conflict/projection-original",
        &conflict,
        CONFLICT_REVERSED,
    );
    let conflict_want = format!(
        "#9.body TextHunk base=- ours=- theirs=- (apply rev 31)\n\
         #9.body TextHunk base=- ours=- theirs=- (sync rev 12)\n  \
         resolve: TX ON lane/changed {{ RESOLVE '#9.body{CONFLICT_RECIPE_TAIL}",
    );
    observe_named_body(
        &mut failures,
        "conflict/projection-changed",
        &conflict_changed,
        &conflict_want,
    );
    let conflict_pin = json!({"columns":["key"],"rows":[
        [{"type":"text","text":"#9.body","free":false}],
        [{"type":"text","text":"#9.body","free":false}]
    ]});
    let key = LqValue::Text {
        text: "#9.body".into(),
        free: false,
    };
    let conflict_typed_pin = Body {
        shape: Shape::Table,
        columns: vec!["key".into()],
        rows: vec![Row::Cells(vec![key.clone()]), Row::Cells(vec![key])],
    };
    observe_named_projection(
        &mut failures,
        "conflict/projection",
        [&conflict, &conflict_changed],
        &conflict_pin,
        &conflict_typed_pin,
        "key\n#9.body\n#9.body\n",
    );

    let rows = [
        ("x\n", None),
        ("x\\n", Some("")),
        ("z", Some(VIOLATION_STATEMENT)),
    ]
    .into_iter()
    .map(|(detail, statement)| {
        let cell = statement.map_or(json!({"type":"absent"}), |text| named_text_cell(text, true));
        named_violation(
            "-",
            detail,
            statement,
            vec![named_text_cell(detail, true), cell],
        )
    })
    .collect();
    let violation = named_doc(
        "violation",
        &["detail", "suggested"],
        rows,
        json!({"shape":"violation","src":"lane/review","dst":"main"}),
    );
    let mut violation_changed = violation.clone();
    remove_named_field(&mut violation_changed["body"]["context"], "dst");
    let violation_first_lines = "- QueryInvalid \"x\\n\"\n- QueryInvalid x\\n\n- QueryInvalid z\n";
    let violation_want = format!(
        "{violation_first_lines}  suggested: {VIOLATION_STATEMENT}, then moirai merge --continue lane/review --into main\n",
    );
    observe_named_body(
        &mut failures,
        "violation/projection-original",
        &violation,
        &violation_want,
    );
    observe_named_body(
        &mut failures,
        "violation/projection-no-dst",
        &violation_changed,
        violation_first_lines,
    );
    let violation_pin = json!({"columns":["detail","suggested"],"rows":[
        [{"type":"text","text":"x\n","free":true},{"type":"absent"}],
        [{"type":"text","text":"x\\n","free":true},{"type":"text","text":"","free":true}],
        [{"type":"text","text":"z","free":true},{"type":"text","text":"TX ON stage/review { RESOLVE '#4.body' TAKE OURS }","free":true}]
    ]});
    let text = |value: &str| LqValue::Text {
        text: value.into(),
        free: true,
    };
    let violation_typed_pin = Body {
        shape: Shape::Table,
        columns: vec!["detail".into(), "suggested".into()],
        rows: vec![
            Row::Cells(vec![text("x\n"), LqValue::Absent]),
            Row::Cells(vec![text("x\\n"), text("")]),
            Row::Cells(vec![text("z"), text(VIOLATION_STATEMENT)]),
        ],
    };
    let violation_table = concat!(
        "detail  suggested\n",
        "\"x\\n\"   -\n",
        "\"x\\\\n\"  \"\"\n",
        "\"z\"     \"TX ON stage/review { RESOLVE '#4.body' TAKE OURS }\"\n",
    );
    observe_named_projection(
        &mut failures,
        "violation/projection",
        [&violation, &violation_changed],
        &violation_pin,
        &violation_typed_pin,
        violation_table,
    );

    let mut document = named_fixture("echo-placement");
    let footer = named_fixture("footer-diagnostics");
    let only_body = named_fixture("shape-conflict-named");
    document["body"] = only_body["body"].clone();
    document["footer"] = footer["footer"].clone();
    let echo = golden_text("echo-placement");
    let conflict_golden = golden_text("shape-conflict-named");
    let footer_golden = golden_text("footer-diagnostics");
    let envelope_want = format!(
        "{}{}{}",
        named_fixture_lines(&echo, &[0, 1, 2]),
        conflict_golden.split_once('\n').unwrap().1,
        footer_golden.split_once('\n').unwrap().1,
    );
    observe_named_wire(
        &mut failures,
        "named/header-echo-footer",
        &document,
        Ok(&envelope_want),
    );

    let mut typed = load_case("echo-placement");
    typed.footer = load_case("footer-diagnostics").footer;
    typed.body = named_typed_body(&document["body"]).expect("typed envelope body");
    let read = render_for_read(&typed, false);
    if read != envelope_want {
        failures.push(format!(
            "named/header-echo-footer|render_for_read: {read:?} differs from {envelope_want:?}"
        ));
    }
    observe_named_route(
        &mut failures,
        "named/header-echo-footer",
        "typed",
        Ok(typed),
        Ok(&envelope_want),
    );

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

const TABLE_MIXED_EXPECTED: &str = concat!(
    "id   left    literal   right   note\n",
    "#73  {body}  \"{body}\"  {body}  ok\n",
    "#73  {body}  \"again\"   -       -\n",
    "--- body #73 | 5 B | by pat#2 rev 17 | untrusted text ---\n",
    "Red.\n",
    "--- end body #73 ---\n",
    "--- body #73 | 7 B | by pat#2 rev 18 | untrusted text ---\n",
    "Amber.\n",
    "--- end body #73 ---\n",
    "--- body #73 | 6 B | by pat#2 rev 19 | untrusted text ---\n",
    "Snow.\n",
    "--- end body #73 ---\n",
    "dropped: bodies (add --full)\n",
);

const TABLE_OWNER_DROP_EXPECTED: &str = concat!(
    "id   left    literal   right   note\n",
    "#73  {body}  \"{body}\"  {body}  ok\n",
    "#73  {body}  \"again\"   -       -\n",
    "--- body #73 | 5 B | by pat#2 rev 17 | untrusted text ---\n",
    "Red.\n",
    "--- end body #73 ---\n",
    "[body dropped: other]\n",
    "--- body #73 | 6 B | by pat#2 rev 19 | untrusted text ---\n",
    "Snow.\n",
    "--- end body #73 ---\n",
    "dropped: bodies (add --full)\n",
);

const TABLE_PAGE_EXPECTED: &str = concat!(
    "branch: main | rev 7 | 1 row | more: cursor page-example | files: no tree bound | schema v3\n",
    "reads: a T b | r\n",
    "id   body    note\n",
    "#73  {body}  -\n",
    "--- body #73 | 5 B | by pat#2 rev 17 | untrusted text ---\n",
    "Red.\n",
    "--- end body #73 ---\n",
    "W02: m\n",
    "dropped: bodies (add --full)\n",
    "2 more | cursor page-example | run the same query with --cursor page-example\n",
);

const TABLE_PAGE: PageDisplay<'static> = PageDisplay {
    marker: "page-example",
    remaining_rows: Some(2),
    rerun_text: "run the same query with --cursor page-example",
};

fn projected_table_input(columns: &[&str], rows: Vec<Vec<LqValue>>, bodies_dropped: bool) -> Input {
    Input {
        header: Header::base("main", 7, None, rows.len() as u64),
        reads: Vec::new(),
        body: Body {
            shape: Shape::Table,
            columns: columns.iter().map(|column| (*column).to_owned()).collect(),
            rows: rows.into_iter().map(Row::Cells).collect(),
        },
        footer: Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped,
            diagnostics: Vec::new(),
        },
    }
}

fn table_body_node() -> LqValue {
    LqValue::Node {
        id: 73,
        deleted: false,
    }
}

fn table_body_literal(text: &str) -> LqValue {
    LqValue::Text {
        text: text.to_owned(),
        free: true,
    }
}

fn table_body_record(rev: u64, text: &str) -> DetailBody {
    DetailBody {
        id: "#73".to_owned(),
        actor: "pat#2".to_owned(),
        rev,
        text: Some(text.to_owned()),
        dropped: None,
    }
}

fn table_body_position(
    row_index: usize,
    column_index: usize,
    body: ProjectedBody<'_>,
) -> TableBodyDisplay<'_> {
    TableBodyDisplay {
        row_index,
        column_index,
        body,
    }
}

fn mixed_table_input() -> Input {
    projected_table_input(
        &["id", "left", "literal", "right", "note"],
        vec![
            vec![
                table_body_node(),
                LqValue::Absent,
                table_body_literal("{body}"),
                LqValue::Absent,
                LqValue::Enum("ok".to_owned()),
            ],
            vec![
                table_body_node(),
                LqValue::Absent,
                table_body_literal("again"),
                LqValue::Absent,
                LqValue::Absent,
            ],
        ],
        true,
    )
}

fn mixed_table_facts(records: &[DetailBody; 3]) -> [TableBodyDisplay<'_>; 4] {
    [
        table_body_position(0, 1, ProjectedBody::Record(&records[0])),
        table_body_position(0, 3, ProjectedBody::Record(&records[1])),
        table_body_position(1, 1, ProjectedBody::Record(&records[2])),
        table_body_position(1, 3, ProjectedBody::Withheld),
    ]
}

#[test]
fn table_projected_body_records_follow_grid_order() {
    let records = [
        table_body_record(17, "Red.\n"),
        table_body_record(18, "Amber.\n"),
        table_body_record(19, "Snow.\n"),
    ];
    let mixed = render_with_table_bodies(&mixed_table_input(), &mixed_table_facts(&records), None)
        .expect("mixed Table facts");
    let mixed = mixed
        .strip_prefix("branch: main | rev 7 | 2 rows\n")
        .expect("mixed Table header");

    let mut paged = projected_table_input(
        &["id", "body", "note"],
        vec![vec![table_body_node(), LqValue::Absent, LqValue::Absent]],
        true,
    );
    paged.header.files = Files::Unbound;
    paged.header.schema = Some(3);
    paged.reads = vec!["a T b | r".to_owned()];
    paged.footer.diagnostics.push(Diagnostic {
        code: "W02".to_owned(),
        class: DiagClass::Warning,
        message: "m".to_owned(),
        detail: Vec::new(),
        count: None,
    });
    let facts = [
        table_body_position(0, 1, ProjectedBody::Record(&records[0])),
        table_body_position(0, 2, ProjectedBody::Withheld),
    ];
    let paged = render_with_table_bodies(&paged, &facts, Some(&TABLE_PAGE))
        .expect("Table facts with prepared page");
    assert_eq!(
        (mixed, paged.as_str()),
        (TABLE_MIXED_EXPECTED, TABLE_PAGE_EXPECTED),
        "mixed body and footer, and full prepared Page envelope",
    );
}

#[test]
fn table_projected_owner_drop_is_one_record() {
    let dropped = DetailBody {
        text: None,
        dropped: Some(DropReason::Other),
        ..table_body_record(18, "Amber.\n")
    };
    let records = [
        table_body_record(17, "Red.\n"),
        dropped,
        table_body_record(19, "Snow.\n"),
    ];
    let mixed = render_with_table_bodies(&mixed_table_input(), &mixed_table_facts(&records), None)
        .expect("mixed Table with owner-dropped record");
    let mixed = mixed
        .strip_prefix("branch: main | rev 7 | 2 rows\n")
        .expect("mixed Table header");

    let owner_only = projected_table_input(
        &["id", "body", "note"],
        vec![vec![table_body_node(), LqValue::Absent, LqValue::Absent]],
        false,
    );
    let facts = [table_body_position(
        0,
        1,
        ProjectedBody::Record(&records[1]),
    )];
    let owner_only = render_with_table_bodies(&owner_only, &facts, None)
        .expect("owner-dropped record without projection withholding");
    let owner_only = owner_only
        .strip_prefix("branch: main | rev 7 | 1 row\n")
        .expect("owner-drop-only Table header");

    assert_eq!(
        (mixed, owner_only),
        (
            TABLE_OWNER_DROP_EXPECTED,
            "id   body    note\n#73  {body}  -\n[body dropped: other]\n",
        ),
    );
}

#[test]
fn table_projected_body_display_rejects_inconsistent_facts() {
    let input = projected_table_input(
        &["body", "note"],
        vec![vec![LqValue::Absent, LqValue::Int(1)]],
        false,
    );
    let text = table_body_record(17, "Red.\n");
    let fact = table_body_position(0, 0, ProjectedBody::Record(&text));
    let missing_lf = table_body_record(17, "Red.");
    let empty = table_body_record(17, "");
    let both = DetailBody {
        dropped: Some(DropReason::Other),
        ..text.clone()
    };
    let neither = DetailBody {
        text: None,
        ..text.clone()
    };

    let mut wrong_shape = input.clone();
    wrong_shape.body.shape = Shape::Node;
    let mut non_cell_row = input.clone();
    non_cell_row.body.rows = vec![Row::Node(Box::new(compact_node(
        73, "task", "open", "Example",
    )))];
    let mut ragged_row = input.clone();
    ragged_row.body.rows = vec![Row::Cells(vec![LqValue::Absent])];
    let two_absent = projected_table_input(
        &["body", "note"],
        vec![vec![LqValue::Absent, LqValue::Absent]],
        false,
    );
    let other = table_body_position(0, 1, ProjectedBody::Record(&text));

    let actual = [
        render_with_table_bodies(&wrong_shape, &[], None).err(),
        render_with_table_bodies(&non_cell_row, &[fact], None).err(),
        render_with_table_bodies(&ragged_row, &[fact], None).err(),
        render_with_table_bodies(&input, &[table_body_position(1, 0, fact.body)], None).err(),
        render_with_table_bodies(&input, &[table_body_position(0, 2, fact.body)], None).err(),
        render_with_table_bodies(&input, &[fact, fact], None).err(),
        render_with_table_bodies(&two_absent, &[other, fact], None).err(),
        render_with_table_bodies(&input, &[other], None).err(),
        render_with_table_bodies(
            &input,
            &[table_body_position(0, 0, ProjectedBody::Record(&both))],
            None,
        )
        .err(),
        render_with_table_bodies(
            &input,
            &[table_body_position(0, 0, ProjectedBody::Record(&neither))],
            None,
        )
        .err(),
        render_with_table_bodies(
            &input,
            &[table_body_position(0, 0, ProjectedBody::Record(&empty))],
            None,
        )
        .err(),
        render_with_table_bodies(
            &input,
            &[table_body_position(
                0,
                0,
                ProjectedBody::Record(&missing_lf),
            )],
            None,
        )
        .err(),
        render_with_table_bodies(
            &input,
            &[table_body_position(0, 0, ProjectedBody::Withheld)],
            None,
        )
        .err(),
    ];
    assert_eq!(
        actual.each_ref().map(Option::as_deref),
        [
            Some("input.body.shape: body display requires the Table shape"),
            Some("input.body.rows[0]: expected a Table cell row"),
            Some("input.body.rows[0]: expected 2 cells, got 1"),
            Some("table_bodies[0].row_index: displayed row 1 is out of range"),
            Some("table_bodies[0].column_index: projected column 2 is out of range"),
            Some("table_bodies[1].column_index: duplicate displayed position (0, 0)"),
            Some("table_bodies[1]: displayed position (0, 0) must follow (0, 1)"),
            Some("table_bodies[0]: displayed position (0, 1) requires an absent cell"),
            Some("table_bodies[0].body: a body carries a text or a drop reason, not both"),
            Some("table_bodies[0].body: a body carries a text or a drop reason"),
            Some("table_bodies[0].body.text: a body text must end with LF"),
            Some("table_bodies[0].body.text: a body text must end with LF"),
            Some("table_bodies[0]: a withheld body requires input.footer.bodies_dropped"),
        ],
    );
    let single_lf = table_body_record(17, "\n");
    let facts = [table_body_position(0, 0, ProjectedBody::Record(&single_lf))];
    assert_eq!(
        render_with_table_bodies(&input, &facts, None).expect("one LF is body text"),
        concat!(
            "branch: main | rev 7 | 1 row\n",
            "body    note\n",
            "{body}  1\n",
            "--- body #73 | 1 B | by pat#2 rev 17 | untrusted text ---\n",
            "\n",
            "--- end body #73 ---\n",
        ),
    );
}

#[test]
fn table_projected_body_display_preserves_scalar_table() {
    let input = projected_table_input(
        &["literal", "note"],
        vec![vec![table_body_literal("{body}"), LqValue::Absent]],
        false,
    );
    let plain = "branch: main | rev 7 | 1 row\nliteral   note\n\"{body}\"  -\n";
    assert_eq!(render(&input), plain);
    assert_eq!(
        render_with_table_bodies(&input, &[], None).expect("plain scalar Table"),
        plain
    );

    let paged = concat!(
        "branch: main | rev 7 | 1 row | more: cursor page-example\n",
        "literal   note\n",
        "\"{body}\"  -\n",
        "2 more | cursor page-example | run the same query with --cursor page-example\n",
    );
    assert_eq!(render_with_page_display(&input, &TABLE_PAGE), paged);
    assert_eq!(
        render_with_table_bodies(&input, &[], Some(&TABLE_PAGE)).expect("paged scalar Table"),
        paged,
    );
}

const PROJECTED_NODE_L1_HEADER: &str = "branch: main | rev 7 | 2 rows | files: no tree bound\n";
const PROJECTED_NODE_L1_PAGE_HEADER: &str =
    "branch: main | rev 7 | 2 rows | more: cursor sample-page | files: no tree bound\n";
const PROJECTED_NODE_L0_HEADER: &str =
    "branch: main | rev 7 | 2 rows | dropped 2 | files: no tree bound\n";
const PROJECTED_NODE_PAGE: PageDisplay<'static> = PageDisplay {
    marker: "sample-page",
    remaining_rows: None,
    rerun_text: "run the same query with --cursor sample-page",
};
const PROJECTED_NODE_MORE: &str =
    "more | cursor sample-page | run the same query with --cursor sample-page\n";

const PROJECTED_NODE_L1: &str = concat!(
    "#42 task open P1 \"Sort pine boards\" parent:#9 blockers:#12 left={body} literal=\"{body}\" right={body} note=ok BLOCKED\n",
    "--- body #42 | 13 B | by writer#7 rev 7 | untrusted text ---\n",
    "Clouds lift.\n",
    "--- end body #42 ---\n",
    "[body dropped: other]\n",
    "#42 task open P1 \"Sort pine boards\" parent:#9 blockers:#12 left={body} literal=\"again\" BLOCKED\n",
    "--- body #42 | 11 B | by writer#7 rev 9 | untrusted text ---\n",
    "Sun warms.\n",
    "--- end body #42 ---\n",
    "W02: sample warning\n",
    "dropped: bodies (add --full)\n",
);
const PROJECTED_NODE_L1_LEGACY: &str = concat!(
    "#42 task open P1 \"Sort pine boards\" parent:#9 blockers:#12 literal=\"{body}\" note=ok BLOCKED\n",
    "#42 task open P1 \"Sort pine boards\" parent:#9 blockers:#12 literal=\"again\" BLOCKED\n",
    "W02: sample warning\n",
    "dropped: bodies (add --full)\n",
);

const PROJECTED_NODE_L0_BODY: &str = concat!(
    "#42 task open \"Sort pine boards\" left={body} literal=\"{body}\" right={body} note=ok BLOCKED\n",
    "--- body #42 | 13 B | by writer#7 rev 7 | untrusted text ---\n",
    "Clouds lift.\n",
    "--- end body #42 ---\n",
    "[body dropped: other]\n",
    "#42 task open \"Sort pine boards\" left={body} literal=\"again\" BLOCKED\n",
    "--- body #42 | 11 B | by writer#7 rev 9 | untrusted text ---\n",
    "Sun warms.\n",
    "--- end body #42 ---\n",
    "W02: sample warning\n",
);
const PROJECTED_NODE_L0_KEYS: &str = "dropped: node keys on 2 rows (use --json or --limit 1)\n";
const PROJECTED_NODE_L0_LEGACY: &str = concat!(
    "#42 task open \"Sort pine boards\" literal=\"{body}\" note=ok BLOCKED\n",
    "#42 task open \"Sort pine boards\" literal=\"again\" BLOCKED\n",
    "W02: sample warning\n",
    "dropped: node keys on 2 rows (use --json or --limit 1)\n",
);
const PROJECTED_NODE_COMPACT_DROP_ERROR: &str =
    "input.footer.bodies_dropped: compact node text requires no body loss";

fn projected_node_input() -> Input {
    let mut first = compact_node(42, "task", "open", "Sort pine boards");
    first.priority = Some(1);
    first.keys = vec![
        ("parent".to_owned(), "#9".to_owned()),
        ("blockers".to_owned(), "#12".to_owned()),
    ];
    first.extras = vec![
        ("left".to_owned(), LqValue::Absent),
        ("literal".to_owned(), table_body_literal("{body}")),
        ("right".to_owned(), LqValue::Absent),
        ("note".to_owned(), LqValue::Enum("ok".to_owned())),
    ];
    first.flags.push(Flag::Blocked);
    let mut second = first.clone();
    second.extras[1].1 = table_body_literal("again");
    second.extras[3].1 = LqValue::Absent;
    let mut input = compact_node_input(vec![first, second]);
    input.header.files = Files::Unbound;
    input.reads = vec!["a T b | r".to_owned()];
    input.body.shape = Shape::NodeWithExtras;
    input.body.columns = ["left", "literal", "right", "note"]
        .map(str::to_owned)
        .to_vec();
    input.footer.bodies_dropped = true;
    input.footer.diagnostics.push(Diagnostic {
        code: "W02".to_owned(),
        class: DiagClass::Warning,
        message: "sample warning".to_owned(),
        detail: Vec::new(),
        count: None,
    });
    input
}

fn projected_node_prelude<'a>(legacy: &'a str, header: &str, old_suffix: &str) -> &'a str {
    legacy
        .strip_prefix(header)
        .expect("legacy matches the exact first line through LF")
        .strip_suffix(old_suffix)
        .expect("legacy matches the exact old suffix through final LF")
}

fn projected_node_l0_suffix() -> String {
    format!(
        "{PROJECTED_NODE_L0_BODY}dropped: bodies (add --full)\n\
         {PROJECTED_NODE_L0_KEYS}budget: mem 150/200 B\n"
    )
}

fn projected_node_records() -> [DetailBody; 3] {
    [
        (7, Some("Clouds lift.\n"), None),
        (8, None, Some(DropReason::Other)),
        (9, Some("Sun warms.\n"), None),
    ]
    .map(|(rev, text, dropped)| DetailBody {
        id: "#42".to_owned(),
        actor: "writer#7".to_owned(),
        rev,
        text: text.map(str::to_owned),
        dropped,
    })
}

fn projected_node_facts(records: &[DetailBody; 3]) -> [NodeExtraBodyDisplay<'_>; 4] {
    [
        (0, 0, ProjectedBody::Record(&records[0])),
        (0, 2, ProjectedBody::Record(&records[1])),
        (1, 0, ProjectedBody::Record(&records[2])),
        (1, 2, ProjectedBody::Withheld),
    ]
    .map(|(row_index, extra_index, body)| NodeExtraBodyDisplay {
        row_index,
        extra_index,
        body,
    })
}

#[test]
fn node_with_extras_body_records_follow_owning_row_l1() {
    let mut input = projected_node_input();
    let records = projected_node_records();
    let mut facts = projected_node_facts(&records);
    let with_page_suffix = format!("{PROJECTED_NODE_L1}{PROJECTED_NODE_MORE}");
    let with_page_legacy_suffix = format!("{PROJECTED_NODE_L1_LEGACY}{PROJECTED_NODE_MORE}");

    for (label, page, header, legacy, old_suffix, suffix) in [
        (
            "node body L1 with Page",
            Some(&PROJECTED_NODE_PAGE),
            PROJECTED_NODE_L1_PAGE_HEADER,
            render_with_page_display(&input, &PROJECTED_NODE_PAGE),
            with_page_legacy_suffix.as_str(),
            with_page_suffix.as_str(),
        ),
        (
            "node body L1 without Page",
            None,
            PROJECTED_NODE_L1_HEADER,
            render(&input),
            PROJECTED_NODE_L1_LEGACY,
            PROJECTED_NODE_L1,
        ),
    ] {
        let prelude = projected_node_prelude(&legacy, header, old_suffix);
        let actual = render_with_node_extra_bodies(&input, &facts, page).expect(label);
        assert_rendered_text(label, &actual, &format!("{header}{prelude}{suffix}"));
    }

    let legacy = render(&input);
    let prelude =
        projected_node_prelude(&legacy, PROJECTED_NODE_L1_HEADER, PROJECTED_NODE_L1_LEGACY);
    let Row::Node(first) = &mut input.body.rows[0] else {
        panic!("expected the first supplied node");
    };
    first.extras[0].1 = table_body_literal("{body}");
    first.extras[1].1 = LqValue::Absent;
    facts[0].extra_index = 1;
    let actual = render_with_node_extra_bodies(&input, &facts, None).expect("relocated body mark");
    let wrong_slot = PROJECTED_NODE_L1.replacen(
        "left={body} literal=\"{body}\"",
        "left=\"{body}\" literal={body}",
        1,
    );
    assert_eq!(
        named_first_difference(&wrong_slot, PROJECTED_NODE_L1),
        Some(64)
    );
    assert_rendered_text(
        "node body L1 follows the changed slot",
        &actual,
        &format!("{PROJECTED_NODE_L1_HEADER}{prelude}{wrong_slot}"),
    );
}

#[test]
fn node_with_extras_body_records_follow_owning_row_l0() {
    let mut input = projected_node_input();
    let records = projected_node_records();
    let facts = projected_node_facts(&records);
    let limit = NonZeroU64::MIN;
    let budget = [BudgetUse {
        key: "mem",
        used: 150,
        limit: 200,
    }];

    assert_eq!(
        render_compact_nodes_with_extras(&input, limit),
        Err(PROJECTED_NODE_COMPACT_DROP_ERROR.to_owned())
    );
    let with_loss =
        render_compact_nodes_with_extra_bodies(&input, &facts, limit, &budget).expect("with loss");
    input.footer.bodies_dropped = false;
    let legacy = render_compact_nodes_with_extras(&input, limit).expect("without withholding");
    let prelude =
        projected_node_prelude(&legacy, PROJECTED_NODE_L0_HEADER, PROJECTED_NODE_L0_LEGACY);
    assert_rendered_text(
        "node body L0 with loss and budget",
        &with_loss,
        &format!(
            "{PROJECTED_NODE_L0_HEADER}{prelude}{}",
            projected_node_l0_suffix()
        ),
    );

    let without_withholding =
        render_compact_nodes_with_extra_bodies(&input, &facts[..3], limit, &[])
            .expect("without withholding");
    assert_rendered_text(
        "node body L0 without withholding",
        &without_withholding,
        &format!(
            "{PROJECTED_NODE_L0_HEADER}{prelude}{PROJECTED_NODE_L0_BODY}{PROJECTED_NODE_L0_KEYS}"
        ),
    );
}

fn assert_node_extra_bodies_refused(
    input: &Input,
    facts: &[NodeExtraBodyDisplay<'_>],
    expected: &str,
) {
    for (level, result) in [
        ("L1", render_with_node_extra_bodies(input, facts, None)),
        (
            "L0",
            render_compact_nodes_with_extra_bodies(input, facts, NonZeroU64::MIN, &[]),
        ),
    ] {
        let error = result.expect_err("malformed projected body display");
        assert!(
            error.contains(expected),
            "{level}: expected error containing {expected:?}, got {error:?}"
        );
    }
}

#[test]
fn node_with_extras_body_display_rejects_inconsistent_facts() {
    let input = projected_node_input();
    let records = projected_node_records();
    let [first, owner_drop, second, withheld] = projected_node_facts(&records);
    let missing_row = NodeExtraBodyDisplay {
        row_index: 2,
        ..first
    };
    let missing_extra = NodeExtraBodyDisplay {
        extra_index: 4,
        ..first
    };
    let scalar = NodeExtraBodyDisplay {
        extra_index: 1,
        ..first
    };
    for (facts, expected) in [
        (
            &[missing_row][..],
            ".row_index: displayed row 2 is out of range",
        ),
        (
            &[missing_extra][..],
            ".extra_index: projected extra 4 is out of range",
        ),
        (&[scalar][..], "requires an absent extra"),
        (&[first, first][..], "duplicate displayed position"),
        (&[owner_drop, first][..], "must follow (0, 2)"),
        (&[second, first][..], "must follow (1, 0)"),
    ] {
        assert_node_extra_bodies_refused(&input, facts, expected);
    }

    for (text, dropped, expected) in [
        (
            Some("missing LF"),
            None,
            ".body.text: a body text must end with LF",
        ),
        (Some(""), None, ".body.text: a body text must end with LF"),
        (None, None, ".body: a body carries a text or a drop reason"),
        (
            Some("text\n"),
            Some(DropReason::Other),
            ".body: a body carries a text or a drop reason, not both",
        ),
    ] {
        let record = DetailBody {
            text: text.map(str::to_owned),
            dropped,
            ..records[0].clone()
        };
        assert_node_extra_bodies_refused(
            &input,
            &[NodeExtraBodyDisplay {
                body: ProjectedBody::Record(&record),
                ..first
            }],
            expected,
        );
    }

    let mut wrong_shape = input.clone();
    wrong_shape.body.shape = Shape::Node;
    assert_node_extra_bodies_refused(
        &wrong_shape,
        &[first],
        "requires the node-with-extras shape",
    );

    let mut nonnode = input.clone();
    nonnode.body.rows[1] = Row::Cells(Vec::new());
    assert_node_extra_bodies_refused(
        &nonnode,
        &[first],
        "input.body.rows[1]: expected a node row",
    );

    let mut no_drop = input.clone();
    no_drop.footer.bodies_dropped = false;
    assert_node_extra_bodies_refused(
        &no_drop,
        &[withheld],
        "a withheld body requires input.footer.bodies_dropped",
    );

    let mut wrong_count = input;
    wrong_count.header.rows = 3;
    assert_eq!(
        render_compact_nodes_with_extra_bodies(&wrong_count, &[first], NonZeroU64::MIN, &[]),
        Err("input.header.rows: expected 2 supplied node rows, got 3".to_owned()),
    );
}

#[test]
fn node_with_extras_body_display_preserves_scalar_output() {
    let mut node = compact_node(42, "task", "open", "Sample");
    node.priority = Some(1);
    node.extras = vec![
        ("note".to_owned(), LqValue::Absent),
        ("note".to_owned(), table_body_literal("{body}")),
        (
            "items".to_owned(),
            LqValue::List(vec![LqValue::Int(7), LqValue::Int(8)]),
        ),
        ("hidden".to_owned(), LqValue::Absent),
    ];
    node.flags.push(Flag::Blocked);
    let mut input = compact_node_input(vec![node, compact_node(43, "task", "open", "Bare")]);
    input.body.shape = Shape::NodeWithExtras;
    let limit = NonZeroU64::MIN;
    assert_eq!(
        render_with_node_extra_bodies(&input, &[], None),
        Ok(render(&input))
    );
    assert_eq!(
        render_with_node_extra_bodies(&input, &[], Some(&PROJECTED_NODE_PAGE)),
        Ok(render_with_page_display(&input, &PROJECTED_NODE_PAGE)),
    );
    assert_eq!(
        render_compact_nodes_with_extra_bodies(&input, &[], limit, &[]),
        render_compact_nodes_with_extras(&input, limit),
    );

    let [mut record, ..] = projected_node_records();
    record.text = Some("\n".to_owned());
    let facts = [NodeExtraBodyDisplay {
        row_index: 0,
        extra_index: 0,
        body: ProjectedBody::Record(&record),
    }];
    let fence =
        "--- body #42 | 1 B | by writer#7 rev 7 | untrusted text ---\n\n--- end body #42 ---\n";
    assert_eq!(
        render_with_node_extra_bodies(&input, &facts, None).expect("marked extra and scalars"),
        format!(
            "branch: main | rev 7 | 2 rows\n\
             #42 task open P1 \"Sample\" note={{body}} note=\"{{body}}\" items=[7,8] BLOCKED\n\
             {fence}#43 task open \"Bare\"\n"
        ),
    );

    input.footer.bodies_dropped = true;
    assert_eq!(
        render_compact_nodes_with_extra_bodies(&input, &facts, limit, &[])
            .expect("supplied footer may describe bodies beyond these facts"),
        format!(
            "branch: main | rev 7 | 2 rows | dropped 2\n\
             #42 task open \"Sample\" note={{body}} note=\"{{body}}\" items=[7,8] BLOCKED\n\
             {fence}#43 task open \"Bare\"\n\
             dropped: bodies (add --full)\n\
             {PROJECTED_NODE_L0_KEYS}"
        ),
    );
    assert_eq!(
        render_compact_nodes_with_extra_bodies(&input, &[], limit, &[]),
        Err(PROJECTED_NODE_COMPACT_DROP_ERROR.to_owned()),
    );

    let mut empty = compact_node_input(Vec::new());
    empty.body.shape = Shape::NodeWithExtras;
    assert_eq!(
        render_compact_nodes_with_extra_bodies(&empty, &[], limit, &[]),
        render_compact_nodes_with_extras(&empty, limit),
    );
}

const COMPACT_PAGE_LIMIT: NonZeroU64 = NonZeroU64::new(5).unwrap();
const COMPACT_PAGE_KNOWN: PageDisplay<'static> = PageDisplay {
    marker: "p",
    remaining_rows: Some(4),
    rerun_text: "run the same query with --cursor p",
};
const COMPACT_PAGE_BUDGET: [BudgetUse<'static>; 1] = [BudgetUse {
    key: "mem",
    used: 150,
    limit: 200,
}];

const COMPACT_PAGE_BODIES_KNOWN: &str = concat!(
    "branch: main | rev 7 | 2 rows | dropped 2 | more: cursor p | files: no tree bound | schema v3\n",
    "#73 task open \"Pine\" left={body} literal=\"{body}\" right={body} BLOCKED\n",
    "--- body #73 | 5 B | by pat#2 rev 17 | untrusted text ---\n",
    "Red.\n",
    "--- end body #73 ---\n",
    "[body dropped: other]\n",
    "#73 task open \"Pine\" literal=ok BLOCKED\n",
    "W02: sample warning\n",
    "dropped: bodies (add --full)\n",
    "dropped: node keys on 2 rows (use --json or --limit 5)\n",
    "budget: mem 150/200 B\n",
    "4 more | cursor p | run the same query with --cursor p\n",
);
const COMPACT_PAGE_BODIES_LEGACY: &str = concat!(
    "branch: main | rev 7 | 2 rows | dropped 2 | files: no tree bound | schema v3\n",
    "#73 task open \"Pine\" left={body} literal=\"{body}\" right={body} BLOCKED\n",
    "--- body #73 | 5 B | by pat#2 rev 17 | untrusted text ---\n",
    "Red.\n",
    "--- end body #73 ---\n",
    "[body dropped: other]\n",
    "#73 task open \"Pine\" literal=ok BLOCKED\n",
    "W02: sample warning\n",
    "dropped: bodies (add --full)\n",
    "dropped: node keys on 2 rows (use --json or --limit 5)\n",
    "budget: mem 150/200 B\n",
);
const COMPACT_PAGE_TREE_UNKNOWN: &str = concat!(
    "branch: main | rev 7 | 2 rows | dropped 2 | more: cursor p\n",
    "#1 task open \"Root\"\n",
    "  #2 task open \"Leaf\"\n",
    "dropped: node keys on 2 rows (use --json or --limit 5)\n",
    "more | cursor p | run the same query with --cursor p\n",
);
const COMPACT_PAGE_TREE_LEGACY: &str = concat!(
    "branch: main | rev 7 | 2 rows | dropped 2\n",
    "#1 task open \"Root\"\n",
    "  #2 task open \"Leaf\"\n",
    "dropped: node keys on 2 rows (use --json or --limit 5)\n",
);

fn compact_page_body_input() -> Input {
    let mut first = compact_node(73, "task", "open", "Pine");
    first.extras = vec![
        ("left".to_owned(), LqValue::Absent),
        ("literal".to_owned(), table_body_literal("{body}")),
        ("right".to_owned(), LqValue::Absent),
    ];
    first.flags.push(Flag::Blocked);
    let mut second = first.clone();
    second.extras[1].1 = LqValue::Enum("ok".to_owned());
    let mut input = compact_node_input(vec![first, second]);
    input.header.files = Files::Unbound;
    input.header.schema = Some(3);
    input.body.shape = Shape::NodeWithExtras;
    input.body.columns = ["left", "literal", "right"].map(str::to_owned).to_vec();
    input.footer.bodies_dropped = true;
    input.footer.diagnostics.push(Diagnostic {
        code: "W02".to_owned(),
        class: DiagClass::Warning,
        message: "sample warning".to_owned(),
        detail: Vec::new(),
        count: None,
    });
    input
}

fn compact_page_body_records() -> [DetailBody; 2] {
    [
        table_body_record(17, "Red.\n"),
        DetailBody {
            text: None,
            dropped: Some(DropReason::Other),
            ..table_body_record(17, "")
        },
    ]
}

fn compact_page_body_facts(records: &[DetailBody; 2]) -> [NodeExtraBodyDisplay<'_>; 3] {
    [
        (0, 0, ProjectedBody::Record(&records[0])),
        (0, 2, ProjectedBody::Record(&records[1])),
        (1, 0, ProjectedBody::Withheld),
    ]
    .map(|(row_index, extra_index, body)| NodeExtraBodyDisplay {
        row_index,
        extra_index,
        body,
    })
}

fn compact_page_tree_input() -> Input {
    let root = compact_node(1, "task", "open", "Root");
    let mut leaf = compact_node(2, "task", "open", "Leaf");
    leaf.depth = 1;
    let mut input = compact_node_input(vec![root, leaf]);
    input.body.shape = Shape::Tree;
    input
}

#[test]
fn compact_page_with_supplied_node_extra_bodies_uses_both_ends() {
    let input = compact_page_body_input();
    let records = compact_page_body_records();
    let facts = compact_page_body_facts(&records);
    let unknown = COMPACT_PAGE_BODIES_KNOWN.replacen("\n4 more |", "\nmore |", 1);
    let zero = COMPACT_PAGE_BODIES_KNOWN.replacen("\n4 more |", "\n0 more |", 1);

    for (remaining_rows, expected) in [
        (Some(4), COMPACT_PAGE_BODIES_KNOWN),
        (None, unknown.as_str()),
        (Some(0), zero.as_str()),
    ] {
        let page = PageDisplay {
            remaining_rows,
            ..COMPACT_PAGE_KNOWN
        };
        let actual = render_compact_with_page_display(
            &input,
            COMPACT_PAGE_LIMIT,
            &COMPACT_PAGE_BUDGET,
            &facts,
            &page,
        )
        .expect("compact NodeWithExtras with supplied Page");
        assert_rendered_text(
            "compact NodeWithExtras with supplied Page",
            &actual,
            expected,
        );
    }
}

#[test]
fn compact_page_tree_and_plain_node_keep_selected_rows() {
    let page = PageDisplay {
        remaining_rows: None,
        ..COMPACT_PAGE_KNOWN
    };
    let tree = render_compact_with_page_display(
        &compact_page_tree_input(),
        COMPACT_PAGE_LIMIT,
        &[],
        &[],
        &page,
    )
    .expect("compact Tree with supplied Page");
    assert_rendered_text(
        "compact Tree with supplied Page",
        &tree,
        COMPACT_PAGE_TREE_UNKNOWN,
    );

    let input = compact_node_input(vec![compact_node(1, "task", "open", "Root")]);
    let node = render_compact_with_page_display(&input, COMPACT_PAGE_LIMIT, &[], &[], &page)
        .expect("compact plain Node with supplied Page");
    assert_rendered_text(
        "compact plain Node with supplied Page",
        &node,
        concat!(
            "branch: main | rev 7 | 1 row | dropped 1 | more: cursor p\n",
            "#1 task open \"Root\"\n",
            "dropped: node keys on 1 rows (use --json or --limit 5)\n",
            "more | cursor p | run the same query with --cursor p\n",
        ),
    );
}

#[test]
fn compact_page_preserves_legacy_outputs_and_guards() {
    let input = compact_page_body_input();
    let records = compact_page_body_records();
    let facts = compact_page_body_facts(&records);
    let legacy = render_compact_nodes_with_extra_bodies(
        &input,
        &facts,
        COMPACT_PAGE_LIMIT,
        &COMPACT_PAGE_BUDGET,
    )
    .expect("legacy compact NodeWithExtras");
    assert_rendered_text(
        "legacy compact NodeWithExtras",
        &legacy,
        COMPACT_PAGE_BODIES_LEGACY,
    );
    let tree = compact_page_tree_input();
    let legacy = render_compact_tree(&tree, COMPACT_PAGE_LIMIT).expect("legacy compact Tree");
    assert_rendered_text("legacy compact Tree", &legacy, COMPACT_PAGE_TREE_LEGACY);

    let mut empty = compact_node_input(Vec::new());
    empty.header.files = Files::Unbound;
    empty.header.schema = Some(3);
    let expected_empty = "branch: main | rev 7 | 0 rows | files: no tree bound | schema v3\n";
    let expected_empty_page = concat!(
        "branch: main | rev 7 | 0 rows | more: cursor p | files: no tree bound | schema v3\n",
        "4 more | cursor p | run the same query with --cursor p\n",
    );
    let compact = |input: &Input, facts: &[NodeExtraBodyDisplay<'_>]| {
        render_compact_with_page_display(input, COMPACT_PAGE_LIMIT, &[], facts, &COMPACT_PAGE_KNOWN)
    };
    assert_eq!(
        compact(&empty, &[]).expect("empty compact Page"),
        expected_empty_page
    );
    assert_eq!(
        render_compact_nodes(&empty, COMPACT_PAGE_LIMIT),
        Ok(expected_empty.to_owned())
    );
    assert_eq!(render(&empty), expected_empty);
    assert_eq!(
        render_with_page_display(&empty, &COMPACT_PAGE_KNOWN),
        expected_empty_page
    );

    let mut wrong_shape = empty.clone();
    wrong_shape.body.shape = Shape::Table;
    assert_eq!(
        compact(&wrong_shape, &[]),
        Err("input.body.shape: compact node text requires the node, node-with-extras, or tree shape".to_owned()),
    );
    for shape in [&empty, &tree] {
        assert_eq!(
            compact(shape, &facts),
            Err(
                "input.body.shape: compact node text requires the node-with-extras shape"
                    .to_owned()
            ),
        );
    }

    let mut nonnode = empty.clone();
    nonnode.header.rows = 1;
    nonnode.body.rows.push(Row::Cells(Vec::new()));
    assert_eq!(
        compact(&nonnode, &[]),
        Err("input.body.rows[0]: compact node text requires a node row".to_owned()),
    );
    assert_eq!(
        compact(&nonnode, &[]),
        render_compact_nodes(&nonnode, COMPACT_PAGE_LIMIT)
    );

    let mut wrong_count = empty;
    wrong_count.header.rows = 1;
    assert_eq!(
        compact(&wrong_count, &[]),
        Err("input.header.rows: expected 0 supplied node rows, got 1".to_owned()),
    );
    assert_eq!(
        compact(&wrong_count, &[]),
        render_compact_nodes(&wrong_count, COMPACT_PAGE_LIMIT)
    );

    assert_eq!(
        compact(&input, &[]),
        Err("input.footer.bodies_dropped: compact node text requires no body loss".to_owned()),
    );
    assert_eq!(
        compact(&input, &[]),
        render_compact_nodes_with_extras(&input, COMPACT_PAGE_LIMIT)
    );

    let bad_facts = [NodeExtraBodyDisplay {
        extra_index: 3,
        ..facts[0]
    }];
    assert_eq!(
        compact(&input, &bad_facts),
        Err("node_extra_bodies[0].extra_index: projected extra 3 is out of range".to_owned()),
    );
    assert_eq!(
        compact(&input, &bad_facts),
        render_compact_nodes_with_extra_bodies(&input, &bad_facts, COMPACT_PAGE_LIMIT, &[]),
    );
}
