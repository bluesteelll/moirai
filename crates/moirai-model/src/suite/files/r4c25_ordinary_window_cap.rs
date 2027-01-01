//! R4C-25: ordinary live exact-window resolution under the published pre-fill F20 profile.

use super::{TREE, bind, env_tree, file_node, in_tree, tip_state, w};
use crate::api::{Cmd, Ctx, Data, Outcome};
use crate::confcmd::FileScope;
use crate::links;
use crate::lq::eval::{QueryReq, V};
use crate::r4::anchor::{self, AResult, AState, Anchor, Consts, Content, Kind, Mode, Watch};
use crate::r4::cascade::{Detail, FileResult, read_content};
use crate::r4::strings::{State as LinkState, detail};
use crate::r4::text::parse_window;
use crate::r4::tree::StatOut;
use crate::r4::{link, tests};
use crate::suite::{S, task, tx};
use crate::tx::Target;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use xxhash_rust::xxh3::xxh3_64;

const VERSION: &str = "r4c25-ordinary-anchor-window-cap-v1";
const FILE: &str = "window.txt";
const MAX_RECIPE_LINES: usize = 1025;
const MAX_READ_BYTES: u64 = 128 * 1024;
const STORED_WINDOW_SIDE_LIMIT: usize = 16;
const OVER_PRESENT: &str = "over-cap-occurrence-present";
const OVER_ABSENT: &str = "over-cap-occurrence-absent";
const AT_PRESENT: &str = "at-cap-occurrence-present";
const AT_ABSENT: &str = "at-cap-occurrence-absent";
const CASE_IDS: [&str; 4] = [OVER_PRESENT, OVER_ABSENT, AT_PRESENT, AT_ABSENT];

#[derive(Debug, PartialEq, Eq)]
struct DraftProfile {
    quote_lines: usize,
    quote_max: usize,
    context: usize,
    context_max: usize,
    win: usize,
    context_margin: (u128, u128),
    window_margin: (u128, u128),
}

const PUBLISHED_F20_PREFILL_DRAFT: DraftProfile = DraftProfile {
    quote_lines: 4,
    quote_max: 128,
    context: 32,
    context_max: 64,
    win: 16,
    context_margin: (1, 10),
    window_margin: (15, 100),
};

struct Case {
    captured: String,
    capture_span: (u32, u32),
    occurrence: Option<u16>,
    current: String,
    max_line_hashes: usize,
    expected: Expected,
}

struct Expected {
    anchor: AResult,
    link: LinkState,
    anchor_name: String,
    link_name: String,
    principal: Option<(&'static str, u8)>,
}

type Grammar<T> = Result<T, &'static str>;

fn positive_decimal<T: std::str::FromStr>(field: &str) -> Grammar<T> {
    if field.is_empty() || field.starts_with('0') || !field.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected positive canonical decimal");
    }
    field.parse().map_err(|_| "decimal out of range")
}

fn recipe(field: &str) -> Grammar<String> {
    let mut expanded = String::new();
    let mut total = 0usize;
    for run in field.split(' ') {
        let (count, line) = run.split_once('*').ok_or("expected count*line")?;
        let count = positive_decimal::<usize>(count)?;
        let line = match line {
            "pad" => "pad\n",
            "pin" => "pin\n",
            _ => return Err("expected pad or pin"),
        };
        total = total
            .checked_add(count)
            .filter(|&n| n <= MAX_RECIPE_LINES)
            .ok_or("recipe exceeds line limit")?;
        expanded.push_str(&line.repeat(count));
    }
    Ok(expanded)
}

fn span(first: &str, last: &str) -> Grammar<(u32, u32)> {
    let first = positive_decimal(first)?;
    let last = positive_decimal(last)?;
    if first > last {
        return Err("expected an ascending inclusive span");
    }
    Ok((first, last))
}

fn expectation(field: &str) -> Grammar<Expected> {
    let [anchor_name, link_name, token, code, first, last] =
        field.split(' ').collect::<Vec<_>>()[..]
    else {
        return Err("expected six fields");
    };
    let (state, link, principal, selected) =
        match (anchor_name, link_name, token, code, first, last) {
            ("unverified", "unverified", "size", "58", "-", "-") => (
                AState::Unverified(58),
                LinkState::Unverified,
                Some(("size", 58)),
                None,
            ),
            ("ambiguous", "stale-anchor", "anchor-ambiguous", "64", "-", "-") => (
                AState::Ambiguous,
                LinkState::StaleAnchor,
                Some(("anchor-ambiguous", 64)),
                None,
            ),
            ("moved", "ok", "-", "-", first, last) => {
                (AState::Moved, LinkState::Ok, None, Some(span(first, last)?))
            }
            _ => return Err("invalid expected state, principal detail or span"),
        };
    Ok(Expected {
        anchor: AResult {
            state,
            span: selected,
            score: None,
            details: vec![],
        },
        link,
        anchor_name: anchor_name.into(),
        link_name: link_name.into(),
        principal,
    })
}

fn directive<'a>(lines: &mut std::str::Split<'a, char>, prefix: &str) -> Grammar<&'a str> {
    lines
        .next()
        .and_then(|line| line.strip_prefix(prefix))
        .ok_or("missing, unexpected or out-of-order directive")
}

fn record(lines: &mut std::str::Split<'_, char>) -> Grammar<Case> {
    let captured = recipe(directive(lines, "%% captured-lines ")?)?;
    let (first, last) = directive(lines, "%% capture-span ")?
        .split_once(' ')
        .ok_or("expected two capture coordinates")?;
    let capture_span = span(first, last)?;
    if capture_span.1 as usize > captured.lines().count() {
        return Err("capture is outside captured lines");
    }
    let occurrence = match directive(lines, "%% stored-occurrence ")? {
        "-" => None,
        value => Some(positive_decimal(value)?),
    };
    let current = recipe(directive(lines, "%% current-lines ")?)?;
    let max_line_hashes = positive_decimal(directive(lines, "%% max-line-hashes ")?)?;
    let expected = expectation(directive(lines, "%% expect ")?)?;
    if expected
        .anchor
        .span
        .is_some_and(|(_, last)| last as usize > current.lines().count())
    {
        return Err("selected span is outside current lines");
    }
    if lines.next() != Some("%% end") {
        return Err("expected end of case");
    }
    Ok(Case {
        captured,
        capture_span,
        occurrence,
        current,
        max_line_hashes,
        expected,
    })
}

fn decode(bytes: &[u8], selected: &str) -> Result<Case, String> {
    if !bytes.is_ascii() || bytes.contains(&b'\r') {
        return Err("expected ASCII with LF framing".into());
    }
    let text = std::str::from_utf8(bytes)
        .expect("ASCII")
        .strip_suffix('\n')
        .ok_or("missing final LF")?;
    let mut lines = text.split('\n');
    if lines.next() != Some(VERSION) {
        return Err("unexpected version".into());
    }
    let mut cases = BTreeMap::new();
    while let Some(separator) = lines.next() {
        if !separator.is_empty() {
            return Err("expected one blank line before each case".into());
        }
        let id = directive(&mut lines, "%% case ")?;
        if !CASE_IDS.contains(&id) || cases.contains_key(id) {
            return Err(format!("unknown or duplicate case {id:?}"));
        }
        let case = record(&mut lines).map_err(|error| format!("{id}: {error}"))?;
        cases.insert(id, case);
    }
    if cases.len() != CASE_IDS.len() {
        return Err("incomplete case roster".into());
    }
    cases
        .remove(selected)
        .ok_or_else(|| format!("missing {selected}"))
}

fn load(id: &str) -> Case {
    let path = tests::dir().join(format!("{VERSION}.cases"));
    let bytes = std::fs::read(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!(
                "R4C25_FIXTURE_OPEN_ABSENT: {id}: {}: {error}",
                path.display()
            );
        }
        panic!("R4C25_FIXTURE_IO: {id}: {}: {error}", path.display());
    });
    decode(&bytes, id)
        .unwrap_or_else(|error| panic!("R4C25_FIXTURE_GRAMMAR: {id}: {}: {error}", path.display()))
}

fn normalized(bytes: &[u8]) -> &[u8] {
    // The grammar only expands nontrivial ASCII lines with no leading or trailing whitespace.
    bytes
        .strip_suffix(b"\n")
        .expect("expanded recipe ends in LF")
}

fn quote_hits(text: &[u8], quote: &[u8]) -> Vec<(usize, (usize, usize))> {
    text.windows(quote.len())
        .enumerate()
        .filter(|&(_, candidate)| candidate == quote)
        .map(|(offset, candidate)| {
            let first = text[..offset].split(|&b| b == b'\n').count();
            let last = first + candidate.split(|&b| b == b'\n').count() - 1;
            (offset, (first, last))
        })
        .collect()
}

fn context(text: &[u8], offset: usize, quote_len: usize, width: usize) -> (&[u8], &[u8]) {
    let end = offset + quote_len;
    (&text[offset - width..offset], &text[end..end + width])
}

fn tokens(lines: &[&[u8]], line: usize, width: usize) -> (Vec<u16>, Vec<u16>) {
    let hashes = |slice: &[&[u8]]| slice.iter().map(|line| xxh3_64(line) as u16).collect();
    let index = line - 1;
    (
        hashes(&lines[index - width..index]),
        hashes(&lines[line..line + width]),
    )
}

fn witness(id: &str, case: &Case, stored: &Anchor, current_bytes: &[u8]) {
    let draft = &PUBLISHED_F20_PREFILL_DRAFT;
    let captured = normalized(case.captured.as_bytes());
    let current = normalized(current_bytes);
    let captured_lines: Vec<_> = captured.split(|&b| b == b'\n').collect();
    let current_lines: Vec<_> = current.split(|&b| b == b'\n').collect();
    let seed_hits = quote_hits(captured, &stored.quote);
    let (hint, last) = case.capture_span;
    assert_eq!(hint, last, "{id}: one-line capture");
    assert!(stored.quote.len() <= draft.quote_max && draft.quote_lines >= 1);
    let hint = hint as usize;
    let (offset, width) = match captured_lines.len() {
        50 => {
            assert_eq!(
                seed_hits,
                [(64, (17, 17)), (132, (34, 34))],
                "{id}: seed hits"
            );
            assert_eq!(hint, 34, "{id}: repeated seed hint");
            for width in [draft.context, draft.context_max] {
                assert_eq!(
                    context(captured, 64, stored.quote.len(), width),
                    context(captured, 132, stored.quote.len(), width),
                    "{id}: seed context tie at width {width}"
                );
            }
            assert_eq!(
                tokens(&captured_lines, 17, draft.win),
                tokens(&captured_lines, 34, draft.win),
                "{id}: seed window tie"
            );
            assert_eq!(stored.occurrence, Some(2), "{id}: second seed hit");
            (132, draft.context_max)
        }
        33 => {
            assert_eq!(seed_hits, [(64, (17, 17))], "{id}: seed hit");
            assert_eq!(hint, 17, "{id}: unique seed hint");
            assert_eq!(stored.occurrence, None, "{id}: unique seed");
            (64, draft.context)
        }
        other => panic!("{id}: unexpected seed line count {other}"),
    };
    let stored_context = (stored.prefix.as_slice(), stored.suffix.as_slice());
    assert_eq!(
        stored_context,
        context(captured, offset, stored.quote.len(), width),
        "{id}: stored context"
    );
    let captured_hash = xxh3_64(captured_lines[hint - 1]);
    let current_hint_hash = xxh3_64(current_lines[hint - 1]);
    assert_eq!(
        stored.span_hash,
        Some(captured_hash),
        "{id}: stored span hash"
    );
    assert_eq!(captured_hash, 0xb132_5383_3f08_86ac, "{id}: pin hash");
    assert_eq!(current_hint_hash, 0xa83f_b354_e802_0c00, "{id}: pad hash");
    assert_ne!(captured_hash, current_hint_hash, "{id}: hint must miss");

    let window = parse_window(&stored.window, STORED_WINDOW_SIDE_LIMIT)
        .unwrap_or_else(|| panic!("{id}: invalid stored window"));
    assert_eq!(
        window,
        tokens(&captured_lines, hint, draft.win),
        "{id}: stored window"
    );
    assert_eq!(
        window,
        (vec![0x0c00; draft.win], vec![0x0c00; draft.win]),
        "{id}: full pad windows"
    );

    assert_eq!(current_bytes.len(), 4100, "{id}: current raw size");
    assert_eq!(current_lines.len(), 1025, "{id}: current line count");
    let current_hits = quote_hits(current, &stored.quote);
    assert_eq!(
        current_hits,
        [(68, (18, 18)), (136, (35, 35))],
        "{id}: current hits"
    );
    assert_eq!(
        xxh3_64(current_lines[34]),
        captured_hash,
        "{id}: unchanged second hit span"
    );
    for (offset, (line, _)) in current_hits {
        assert_eq!(
            context(current, offset, stored.quote.len(), width),
            stored_context,
            "{id}: full context at {line}"
        );
        if current_lines.len() <= case.max_line_hashes {
            assert_eq!(
                current_lines.len(),
                case.max_line_hashes,
                "{id}: admitted at cap equality"
            );
            // Full side-by-side equality gives LCS score 1 for both hits.
            assert_eq!(
                tokens(&current_lines, line, draft.win),
                window,
                "{id}: full window at {line}"
            );
        }
    }
}

fn assert_link(
    id: &str,
    expected: &Expected,
    file: &FileResult,
    stored: &Anchor,
    result: &AResult,
) {
    let (state, details) = link::link_state(file, stored, result);
    assert_eq!(state, expected.link, "{id}: typed link state");
    let Some((token, code)) = expected.principal else {
        assert_eq!(details, file.details, "{id}: inherited file details");
        return;
    };

    let expected_detail = |code, quote: &[u8]| Detail {
        code,
        paths: Vec::new(),
        scores: Vec::new(),
        git: Vec::new(),
        n: None,
        quote: quote.to_vec(),
    };
    let mut expected_details = vec![expected_detail(code, b"")];
    if code == 64 {
        expected_details.push(expected_detail(66, b"pin"));
    }
    assert_eq!(details, expected_details, "{id}: typed link details");
    assert_eq!(
        detail(details[0].code).token,
        token,
        "{id}: principal detail token"
    );
}

fn run(id: &str) {
    let case = load(id);
    let mut s = S::base();
    let ctx = in_tree();
    let title = "R4C-25 window capture";
    s.ok(tx(vec![task("window_task", title)]), ctx.clone());
    let state = tip_state(&s);
    let tasks: Vec<_> = state
        .nodes
        .iter()
        .filter(|(_, node)| node.live() && node.kind == "task" && node.text("title") == Some(title))
        .map(|(&id, _)| id)
        .collect();
    let [task] = tasks[..] else {
        panic!("{id}: expected one created task, got {tasks:?}");
    };

    s.ok(env_tree(vec![w(FILE, &case.captured)]), Ctx::default());
    let Data::Bind(binding) = bind(&mut s).data else {
        panic!("{id}: expected WorktreeBind data");
    };
    assert_eq!(
        (binding.dir.as_str(), binding.ref_.as_deref()),
        (TREE, Some("main")),
        "{id}: binding"
    );
    assert!(
        binding.designated && binding.expected_ref.is_none() && binding.base.is_none(),
        "{id}: designated no-Git binding"
    );
    let caller = s.st.resolve(&ctx, false).expect("live capture caller");
    let capture_tree = s.st.tree_ctx(&caller, &ctx).expect("capture tree");
    assert_eq!(
        (caller.branch.as_str(), capture_tree.root.as_str()),
        ("main", TREE),
        "{id}: live branch and tree"
    );
    assert!(
        capture_tree.eligible && capture_tree.writer,
        "{id}: eligible writer tree"
    );
    assert_eq!(
        capture_tree.writer_tree.as_deref(),
        Some(TREE),
        "{id}: designated writer tree"
    );

    for (key, value) in [
        ("files.max-read-bytes", "128KiB".into()),
        ("files.max-line-hashes", case.max_line_hashes.to_string()),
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
    let consts = links::anchor_consts(&s.st.conf);
    let Consts {
        quote_lines,
        quote_max,
        context,
        context_max,
        win,
        context_margin,
        window_margin,
        ..
    } = consts;
    assert_eq!(
        DraftProfile {
            quote_lines,
            quote_max,
            context,
            context_max,
            win,
            context_margin,
            window_margin
        },
        PUBLISHED_F20_PREFILL_DRAFT,
        "{id}: effective F20 draft profile"
    );
    assert_eq!(
        consts.max_read_bytes,
        Some(MAX_READ_BYTES),
        "{id}: effective byte cap"
    );
    assert_eq!(
        consts.max_line_hashes,
        Some(case.max_line_hashes),
        "{id}: effective line cap"
    );
    assert!(
        case.captured.len() as u64 <= MAX_READ_BYTES && case.current.len() as u64 <= MAX_READ_BYTES
    );

    let tree = &s.st.files.fs.trees[&capture_tree.root];
    let StatOut::Present(before) = tree.stat(FILE) else {
        panic!("{id}: no capture stat");
    };
    assert!(tree.files.contains_key(FILE), "{id}: regular capture file");
    assert_eq!(
        tree.read(FILE),
        Ok(case.captured.as_bytes()),
        "{id}: capture bytes"
    );

    let (first, last) = case.capture_span;
    let reply = s.ok(
        Cmd::LinkFile {
            node: Target::Id(task),
            specs: vec![format!("{FILE}:{first}-{last}")],
            watch: Some("span".into()),
            planned: false,
            quote: None,
            end: None,
        },
        ctx.clone(),
    );
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Ok, 0),
        "{id}: live capture"
    );
    let tip = s.st.dag.live("main").expect("main branch").tip;
    assert!(
        tip.is_some() && tip == reply.rev_new,
        "{id}: capture lands on live tip"
    );
    let state = tip_state(&s);
    let source = state.live(task).expect("linked live task");
    let edges: Vec<_> = source
        .out
        .iter()
        .filter(|(key, _)| key.kind == "at")
        .collect();
    let [(key, props)] = edges[..] else {
        panic!("{id}: expected one versioned AT edge, got {edges:?}");
    };
    let file = key.dst;
    let registered = file_node(&s, file.0);
    assert_eq!(
        (registered.root.as_str(), registered.path.as_str()),
        ("project", FILE),
        "{id}: linked project file"
    );
    let canon = props.anchor.as_deref().expect("persisted anchor record");
    let stored = Anchor::from_canon(key.disc.expect("AT discriminator"), canon);

    assert!(!stored.text_unavailable, "{id}: stored text availability");
    assert_eq!(stored.quote, b"pin", "{id}: held quote");
    assert!(
        stored.kind == Kind::Quote,
        "R4C25_STORED_KIND: {id}: expected Quote, observed {:?}",
        stored.kind
    );
    assert_eq!(
        (stored.hint, stored.resolver, stored.watch, stored.mode),
        (Some(case.capture_span), 1, Watch::Span, Mode::Live),
        "{id}: stored hint and live selectors"
    );
    assert!(
        stored.end.is_empty() && stored.marker.is_empty() && stored.scope.is_empty(),
        "{id}: ordinary quote selectors"
    );
    assert_eq!(
        stored.occurrence, case.occurrence,
        "{id}: fixture stored occurrence"
    );

    s.ok(env_tree(vec![w(FILE, &case.current)]), Ctx::default());
    let caller = s.st.resolve(&ctx, false).expect("live read caller");
    let tree_ctx = s.st.tree_ctx(&caller, &ctx).expect("live read tree");
    assert_eq!(tree_ctx, capture_tree, "{id}: same capture and read tree");
    assert_eq!(
        s.st.dag.live(&caller.branch).expect("live branch").tip,
        tip,
        "{id}: same live tip"
    );
    let tree = &s.st.files.fs.trees[&tree_ctx.root];
    let StatOut::Present(after) = tree.stat(FILE) else {
        panic!("{id}: no edited stat");
    };
    assert!(tree.files.contains_key(FILE), "{id}: regular edited file");
    assert_eq!(
        (before.disk_path.as_str(), after.disk_path.as_str()),
        (FILE, FILE),
        "{id}: unchanged spelling"
    );
    assert!(before.id.same(&after.id), "{id}: stable file identity");
    assert_ne!(case.captured, case.current, "{id}: different edited bytes");

    let resolved_file =
        s.st.resolve_node(&state, tip, &tree_ctx, &caller.branch, file);
    assert_eq!(
        resolved_file.state,
        LinkState::Ok,
        "{id}: ordinary file state"
    );
    assert_eq!(
        resolved_file.at.as_deref(),
        Some(FILE),
        "{id}: resolved path"
    );
    assert!(
        link::anchor_runs(&resolved_file, &stored),
        "{id}: anchor cascade runs"
    );
    let bytes = read_content(
        tree,
        resolved_file.at.as_deref().unwrap(),
        consts.max_read_bytes,
    )
    .unwrap_or_else(|reason| panic!("{id}: current content unavailable: {reason}"));
    assert_eq!(
        bytes,
        case.current.as_bytes(),
        "{id}: admitted current bytes"
    );
    witness(id, &case, &stored, bytes);

    let algo = s.st.root_algo(&registered.root, &tree_ctx.root);
    let observed = anchor::resolve(&stored, Content::Bytes(bytes), algo, &consts);
    assert_eq!(observed, case.expected.anchor, "R4C25_TYPED_ANCHOR: {id}");
    assert_link(id, &case.expected, &resolved_file, &stored, &observed);

    let query = QueryReq::lq("MATCH (n)-[a:AT]->(f) RETURN n, f, link_state(a), a.state, f.state");
    let outward =
        s.st.query(&query, &ctx)
            .unwrap_or_else(|e| panic!("{id}: ordinary query: {e:?}"));
    assert_eq!(
        outward.rows,
        vec![vec![
            V::Node(task),
            V::Node(file),
            V::text(&case.expected.link_name),
            V::text(&case.expected.anchor_name),
            V::text("ok"),
        ]],
        "{id}: ordinary live query row"
    );
}

#[test]
fn over_cap_occurrence_present() {
    run(OVER_PRESENT);
}

#[test]
fn over_cap_occurrence_absent() {
    run(OVER_ABSENT);
}

#[test]
fn at_cap_occurrence_present() {
    run(AT_PRESENT);
}

#[test]
fn at_cap_occurrence_absent() {
    run(AT_ABSENT);
}
