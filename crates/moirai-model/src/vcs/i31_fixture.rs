//! The independent I31′ vectors use full synthetic commit IDs and a single typed task key.

use super::{Bases, I31Fold};
use crate::dag::{Commit, Dag};
use crate::merge::{self, Ctx, Op, i25p};
use crate::state::{self, Alloc, Aspect, Conflict, Creator, KState, KVal, Key, Node, State};
use crate::value::{Nid, Uid, Value, hex};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

const PATH: &str = "../../fixtures/canonical/i31-virtual-base-v1.cases";
const MAX_BYTES: usize = 4096;
const MAX_LINE: usize = 128;
const LINE_COUNT: usize = 64;
const TASK: Nid = Nid(1);
const TASK_UID: Uid = Uid(0x1a000000000000000000000000000001u128.to_be_bytes());
const TITLE: &str = "I31 synthetic task";
const QUERIES: [&str; 7] = [
    "equal",
    "dst-holds-forward",
    "dst-holds-reverse",
    "src-holds-forward",
    "src-holds-reverse",
    "different",
    "nested-order",
];
const CRISS_CROSS: &[(&str, u8)] = &[
    ("R", 0x01),
    ("B", 0x20),
    ("A", 0x10),
    ("X", 0x30),
    ("Y", 0x31),
    ("X2", 0x32),
    ("U", 0x33),
    ("V", 0x34),
];
const NESTED: &[(&str, u8)] = &[
    ("R", 0x01),
    ("B", 0x20),
    ("A", 0x10),
    ("D", 0x50),
    ("C", 0x40),
    ("E0", 0x51),
    ("E", 0x05),
    ("P", 0x60),
    ("Q", 0x61),
    ("T", 0x70),
    ("W", 0x71),
];

type Id = [u8; 32];
type Parsed<T> = Result<T, &'static str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Priority {
    Value(u8),
    FieldEdit([u8; 3]),
}

impl Priority {
    fn parse(text: &str) -> Parsed<Self> {
        let digit = |tag: &str| match tag.as_bytes() {
            [b'P', n @ b'0'..=b'4'] => Ok(n - b'0'),
            _ => Err("invalid priority enum"),
        };
        let tokens: Vec<_> = text.split(' ').collect();
        match tokens.as_slice() {
            ["value", "enum", value] => Ok(Self::Value(digit(value)?)),
            [
                "conflict",
                "FieldEdit",
                "enum",
                base,
                "enum",
                ours,
                "enum",
                theirs,
            ] => Ok(Self::FieldEdit([
                digit(base)?,
                digit(ours)?,
                digit(theirs)?,
            ])),
            _ => Err("invalid priority state"),
        }
    }

    fn kstate(self) -> KState {
        let side = |n| Some(KVal::Value(Value::Enum(format!("P{n}"))));
        match self {
            Self::Value(n) => KState::Plain(side(n)),
            Self::FieldEdit([base, ours, theirs]) => KState::Conflict(Box::new(Conflict {
                class: "FieldEdit".into(),
                base: side(base),
                ours: side(ours),
                theirs: side(theirs),
                prov: None,
                images: [None, None, None],
            })),
        }
    }
}

struct Vertex {
    label: &'static str,
    id: Id,
    parents: Vec<usize>,
    priority: Priority,
}

struct Fold {
    prefix: Vec<usize>,
    inner: Vec<usize>,
    result: Priority,
}

struct Query {
    id: &'static str,
    tips: [usize; 2],
    lcas: Vec<usize>,
    folds: Vec<Fold>,
    result: Priority,
}

struct Graph {
    vertices: Vec<Vertex>,
    queries: Vec<Query>,
}

struct Lines<'a> {
    rest: std::str::SplitTerminator<'a, char>,
    number: usize,
}

impl<'a> Lines<'a> {
    fn next(&mut self) -> Parsed<&'a str> {
        self.number += 1;
        self.rest.next().ok_or("unexpected end of input")
    }

    fn expect(&mut self, literal: &str) -> Parsed<()> {
        if self.next()? != literal {
            return Err("unexpected schema header, directive or task record");
        }
        Ok(())
    }

    fn record(&mut self, query: &str, field: &str) -> Parsed<&'a str> {
        self.next()?
            .strip_prefix(query)
            .and_then(|text| text.strip_prefix(' '))
            .and_then(|text| text.strip_prefix(field))
            .and_then(|text| text.strip_prefix(' '))
            .ok_or("unexpected query expectation record")
    }
}

fn label_index(labels: &[(&str, u8)], label: &str) -> Parsed<usize> {
    labels
        .iter()
        .position(|(name, _)| *name == label)
        .ok_or("unknown label")
}

fn label_list(labels: &[(&str, u8)], text: &str, limit: usize) -> Parsed<Vec<usize>> {
    let mut list = Vec::new();
    for label in text.split(' ') {
        let index = label_index(labels, label)?;
        if list.len() == limit || list.contains(&index) {
            return Err("too many or repeated labels in list");
        }
        list.push(index);
    }
    Ok(list)
}

fn vertex(line: &str, labels: &[(&'static str, u8)], at: usize) -> Parsed<Vertex> {
    let (left, priority) = line.split_once(" : ").ok_or("invalid DAG row")?;
    let (label, tail) = left.split_once(' ').ok_or("missing DAG label or ID")?;
    let (encoded, parents) = tail.split_once(' ').ok_or("missing DAG parent list")?;
    let (expected_label, suffix) = labels[at];
    if label != expected_label
        || encoded.len() != 64
        || !encoded
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid DAG label or full ID encoding");
    }
    let mut id = [0; 32];
    for (i, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&encoded[2 * i..2 * i + 2], 16)
            .map_err(|_| "invalid DAG ID byte")?;
    }
    if id[..31] != [0; 31] || id[31] != suffix {
        return Err("DAG ID outside the admitted label inventory");
    }
    let parents = match (at, parents) {
        (0, "-") => Vec::new(),
        (0, _) => return Err("root must have no parents"),
        (_, text) => label_list(&labels[..at], text, 2)?,
    };
    Ok(Vertex {
        label: expected_label,
        id,
        parents,
        priority: Priority::parse(priority)?,
    })
}

fn parse_query(
    lines: &mut Lines<'_>,
    labels: &[(&str, u8)],
    id: &'static str,
    tips: [usize; 2],
    outer_len: usize,
) -> Parsed<Query> {
    let lcas = label_list(labels, lines.record(id, "lcas")?, outer_len)?;
    if lcas.len() != outer_len {
        return Err("wrong LCA count");
    }
    let fold_count = if outer_len == 2 { 1 } else { 3 };
    let mut folds: Vec<Fold> = Vec::new();
    for _ in 0..fold_count {
        let line = lines.record(id, "fold")?;
        let (prefix, tail) = line
            .split_once(" / ")
            .ok_or("missing fold prefix separator")?;
        let (inner, result) = tail
            .split_once(" / ")
            .ok_or("missing fold inner separator")?;
        let prefix = label_list(labels, prefix, outer_len)?;
        if folds.iter().any(|f| f.prefix == prefix) {
            return Err("duplicate fold prefix");
        }
        folds.push(Fold {
            prefix,
            inner: label_list(labels, inner, 2)?,
            result: Priority::parse(result)?,
        });
    }
    let (recursive, outer) = folds.split_at(fold_count - (outer_len - 1));
    for (i, fold) in outer.iter().enumerate() {
        if fold.prefix != lcas[..i + 2] {
            return Err("fold prefixes do not follow the expected LCA list");
        }
        match recursive {
            [] if fold.inner.len() == 1 => {}
            [child]
                if child.prefix.len() == 2
                    && child.inner.len() == 1
                    && child.prefix == fold.inner
                    && !lcas.starts_with(&child.prefix) => {}
            _ => return Err("recursive fold expectations must precede their callers"),
        }
    }
    let (disposition, result) = lines
        .record(id, "result")?
        .split_once(' ')
        .ok_or("missing result disposition")?;
    let result = Priority::parse(result)?;
    if !matches!(
        (disposition, result),
        ("clean", Priority::Value(_)) | ("field-edit", Priority::FieldEdit(_))
    ) {
        return Err("invalid result disposition for priority state");
    }
    Ok(Query {
        id,
        tips,
        lcas,
        folds,
        result,
    })
}

fn parse_graph(
    lines: &mut Lines<'_>,
    header: &str,
    labels: &[(&'static str, u8)],
    ids: &[&'static str],
    outer_len: usize,
) -> Parsed<Graph> {
    lines.expect(header)?;
    lines.expect("%% task")?;
    lines.expect("1a000000000000000000000000000001 task \"I31 synthetic task\" int 7")?;
    lines.expect("%% dag")?;
    let vertices = (0..labels.len())
        .map(|i| vertex(lines.next()?, labels, i))
        .collect::<Parsed<_>>()?;
    lines.expect("%% queries")?;
    let mut tips = Vec::new();
    for id in ids {
        let tokens: Vec<_> = lines.next()?.split(' ').collect();
        let [name, dst, src] = tokens.as_slice() else {
            return Err("invalid query row");
        };
        if name != id || dst == src {
            return Err("unexpected query ID or coincident tips");
        }
        tips.push([label_index(labels, dst)?, label_index(labels, src)?]);
    }
    lines.expect("%% expect")?;
    let queries = ids
        .iter()
        .zip(tips)
        .map(|(&id, tips)| parse_query(lines, labels, id, tips, outer_len))
        .collect::<Parsed<_>>()?;
    lines.expect("%% end")?;
    Ok(Graph { vertices, queries })
}

fn read_graphs() -> [Graph; 2] {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(PATH);
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            panic!("I31P_INPUT_ABSENT: pinned independent fixture")
        }
        Err(err) => panic!("I31P_INPUT_OPEN: {err}"),
    };
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|err| panic!("I31P_INPUT_READ: {err}"));
    assert!(
        bytes.len() <= MAX_BYTES,
        "I31P_INPUT_SIZE: expected at most {MAX_BYTES} bytes"
    );
    assert!(
        bytes.ends_with(b"\n") && bytes.iter().all(|b| matches!(b, b'\n' | b' '..=b'~')),
        "I31P_INPUT_SCHEMA: expected printable ASCII and LF"
    );
    let text = std::str::from_utf8(&bytes).expect("validated ASCII");
    let mut count = 0;
    for line in text.split_terminator('\n') {
        count += 1;
        assert!(
            !line.is_empty()
                && line.len() <= MAX_LINE
                && !line.starts_with(' ')
                && !line.ends_with(' ')
                && !line.contains("  "),
            "I31P_INPUT_SCHEMA: invalid line {count} width or spacing"
        );
    }
    assert_eq!(count, LINE_COUNT, "I31P_INPUT_SCHEMA: wrong line count");
    let mut lines = Lines {
        rest: text.split_terminator('\n'),
        number: 0,
    };
    let graphs = (|| {
        lines.expect("# schema i31-virtual-base-v1")?;
        let criss_cross = parse_graph(
            &mut lines,
            "%% case criss-cross",
            CRISS_CROSS,
            &QUERIES[..6],
            2,
        )?;
        let nested = parse_graph(&mut lines, "%% case nested", NESTED, &QUERIES[6..], 3)?;
        if lines.rest.next().is_some() {
            return Err("surplus records after final case");
        }
        Ok([criss_cross, nested])
    })();
    graphs.unwrap_or_else(|err| panic!("I31P_INPUT_SCHEMA: line {}: {err}", lines.number))
}

struct TaskAlloc;

impl Alloc for TaskAlloc {
    fn uid(&self, n: Nid) -> Uid {
        uid(n)
    }

    fn creator(&self, _: Nid) -> Creator {
        Creator {
            actor: "a".into(),
            role: "orchestrator".into(),
        }
    }
}

fn uid(n: Nid) -> Uid {
    assert_eq!(n, TASK);
    TASK_UID
}

fn task_state(priority: Priority) -> State {
    let mut state = State::default();
    let mut node = Node::new(TASK_UID, "task", &state.schema, TaskAlloc.creator(TASK));
    node.set_field(&state.schema, "title", Some(Value::Text(TITLE.into())));
    node.set_field(&state.schema, "estimate", Some(Value::Int(7)));
    node.set_kstate(
        &state.schema,
        &Aspect::Field("priority".into()),
        priority.kstate(),
    );
    state.nodes.insert(TASK, node);
    state
}

fn seq(index: usize) -> u64 {
    index as u64 + 1
}

impl Graph {
    fn ids(&self, indices: &[usize]) -> Vec<Id> {
        indices.iter().map(|&i| self.vertices[i].id).collect()
    }

    fn materialize(&self, errors: &mut Vec<String>) -> Dag {
        let empty = State::default();
        let states: Vec<_> = self
            .vertices
            .iter()
            .map(|v| task_state(v.priority))
            .collect();
        let mut dag = Dag::default();
        for (i, vertex) in self.vertices.iter().enumerate() {
            let before = vertex.parents.first().map_or(&empty, |&p| &states[p]);
            let parents: Vec<_> = vertex.parents.iter().copied().map(seq).collect();
            let kind = if parents.len() == 2 {
                "merge"
            } else {
                "ordinary"
            };
            let sequence = seq(i);
            let mut commit = Commit::new(
                sequence,
                0,
                sequence,
                kind,
                parents,
                sequence << 16,
                state::diff(before, &states[i]),
            );
            commit.id = vertex.id;
            dag.insert(commit);
            if *dag.state_at(Some(sequence), &TaskAlloc) != states[i] {
                errors.push(format!(
                    "{} materialization differs at {}",
                    self.queries[0].id, vertex.label
                ));
            }
        }
        let commit = |label| {
            let index = self
                .vertices
                .iter()
                .position(|v| v.label == label)
                .expect("fixed graph label");
            &dag.commits[&seq(index)]
        };
        let tied = |first: &Commit, second: &Commit| {
            first.generation == second.generation
                && first.seq > second.seq
                && first.id[..31] == second.id[..31]
                && first.id < second.id
        };
        if !tied(commit("A"), commit("B")) {
            errors.push(format!(
                "{} missing A/B full-ID and sequence discriminator",
                self.queries[0].id
            ));
        }
        let query = &self.queries[0];
        if query.id == "nested-order" {
            let (c, d, e) = (commit("C"), commit("D"), commit("E"));
            let (a, b) = (commit("A"), commit("B"));
            equal(
                errors,
                "nested-order declared C/D/E discriminator",
                self.ids(&query.lcas).as_slice(),
                &[c.id, d.id, e.id],
            );
            // The parser places the recursive fold before the first outer caller.
            equal(
                errors,
                "nested-order C/D caller declared A/B discriminator",
                self.ids(&query.folds[1].inner).as_slice(),
                &[a.id, b.id],
            );
            if !tied(c, d) || e.generation <= c.generation || e.id >= c.id || e.id >= d.id {
                errors
                    .push("nested-order missing C/D/E generation and full-ID discriminator".into());
            }
        }
        dag
    }

    // Only literal expectations and input post-states supply these values.
    fn expected_priority(&self, query: &Query, scope: &[usize]) -> Priority {
        match scope {
            [index] => self.vertices[*index].priority,
            _ => {
                query
                    .folds
                    .iter()
                    .find(|fold| fold.prefix == scope)
                    .expect("parsed fold prefix")
                    .result
            }
        }
    }
}

struct Replay {
    outer: Vec<Id>,
    virtual_base: bool,
    selected: i25p::Projection,
    folds: Vec<I31Fold>,
    frames: Vec<i25p::Frame>,
    final_frame: usize,
    merged: merge::Merged,
}

fn replay(dag: &Dag, query: &Query) -> Replay {
    let [dst, src] = query.tips.map(|i| Some(seq(i)));
    let [d, s] = [dst, src].map(|tip| dag.state_at(tip, &TaskAlloc));
    let nid = |u| (u == TASK_UID).then_some(TASK);
    let cx = Ctx {
        op: Op::Merge,
        dst_main: false,
        dst_plan: false,
        policy: None,
        auto: &BTreeMap::new(),
        uid: &uid,
        nid: &nid,
        origin: None,
        strict: false,
        dropped: &merge::NO_DROPPED,
    };
    let mut bases = Bases::new(dag, &TaskAlloc, &uid, &nid);
    bases.i31_folds = Some(Vec::new());
    let ((base, final_frame, merged), frames) = i25p::capture(|| {
        let base = bases.base(dst, src, None);
        let final_frame = i25p::frame_count().expect("I31′ ordinary merge capture");
        let merged = merge::merge(&base.st, &d, &s, &cx, &mut bases.fresh);
        (base, final_frame, merged)
    });
    Replay {
        outer: base.lcas.iter().map(|seq| dag.commits[seq].id).collect(),
        virtual_base: base.virtual_base,
        selected: i25p::project(&base.st, &uid),
        folds: bases.i31_folds.take().expect("I31′ fold capture"),
        frames,
        final_frame,
        merged,
    }
}

#[derive(Default)]
struct Checks {
    selector: Vec<String>,
    typed: Vec<String>,
    final_merge: Vec<String>,
}

impl Checks {
    fn report(self, case: &str, errors: &mut Vec<String>) {
        let status = |findings: &[String]| if findings.is_empty() { "ok" } else { "FAILED" };
        eprintln!(
            "I31P {case} selector={} typed={} final={}",
            status(&self.selector),
            status(&self.typed),
            status(&self.final_merge)
        );
        for (phase, findings) in [
            ("selector", self.selector),
            ("typed", self.typed),
            ("final", self.final_merge),
        ] {
            errors.extend(
                findings
                    .into_iter()
                    .map(|error| format!("{case} {phase}: {error}")),
            );
        }
    }
}

fn equal<T: Debug + PartialEq + ?Sized>(errors: &mut Vec<String>, at: &str, got: &T, expected: &T) {
    if got != expected {
        errors.push(format!("{at}: expected {expected:?}, got {got:?}"));
    }
}

fn id_text(ids: &[Id]) -> Vec<String> {
    ids.iter().map(|id| hex(id)).collect()
}

fn priority_key() -> Key {
    Key::Node(TASK, Aspect::Field("priority".into()))
}

fn canonical_priority() -> crate::canon::CKey {
    crate::canon::node_ckey(TASK_UID, &Aspect::Field("priority".into()), &uid, false)
}

fn projection_at(
    errors: &mut Vec<String>,
    at: &str,
    got: &i25p::Projection,
    expected: &i25p::Projection,
) {
    if got != expected {
        let key = canonical_priority();
        errors.push(format!(
            "{at}: state projection differs (expected priority {:?}, got {:?})",
            expected.values.get(&key),
            got.values.get(&key)
        ));
    }
}

fn projection(priority: Priority) -> i25p::Projection {
    i25p::project(&task_state(priority), &uid)
}

struct ExpectedFrame {
    raw: [Priority; 3],
    result: Priority,
    new_conflict: bool,
}

fn check_frame(
    errors: &mut Vec<String>,
    at: &str,
    frame: &i25p::Frame,
    op: Op,
    expected: Option<ExpectedFrame>,
) {
    equal(errors, &format!("{at} operation"), &frame.context.op, &op);
    if frame.effective.is_none() {
        errors.push(format!("{at} missing effective inputs"));
    }
    let expected_effects = expected.as_ref().map(|exp| {
        for (i, name) in ["base", "dst", "src"].into_iter().enumerate() {
            projection_at(
                errors,
                &format!("{at} raw {name}"),
                &frame.raw[i],
                &projection(exp.raw[i]),
            );
        }
        let conflicts = if exp.new_conflict {
            vec![(canonical_priority(), priority_key(), "FieldEdit".into())]
        } else {
            Vec::new()
        };
        (projection(exp.result), conflicts)
    });
    for (phase, result) in [
        ("typed", &frame.typed),
        ("validation input", &frame.validation_entry),
        ("validated", &frame.validated),
    ] {
        let Some(result) = result else {
            errors.push(format!("{at} missing {phase} result"));
            continue;
        };
        if let Some((state, conflicts)) = &expected_effects {
            projection_at(
                errors,
                &format!("{at} {phase} output"),
                &result.state,
                state,
            );
            equal(
                errors,
                &format!("{at} {phase} new conflicts"),
                &result.conflicts,
                conflicts,
            );
        }
        if !result.violations.is_empty()
            || !result.hints.is_empty()
            || !result.skipped.is_empty()
            || !result.keyed_hints.is_empty()
        {
            errors.push(format!(
                "{at} {phase} has unexpected violations, hints or skipped UIDs"
            ));
        }
    }
}

fn check_folds(graph: &Graph, query: &Query, replay: &Replay, checks: &mut Checks) {
    let expected_outer = graph.ids(&query.lcas);
    if replay.outer != expected_outer {
        equal(
            &mut checks.selector,
            "outer LCA IDs",
            &id_text(&replay.outer),
            &id_text(&expected_outer),
        );
    }
    if !replay.virtual_base {
        checks.selector.push("outer base is not virtual".into());
    }
    let recursive_count = query.folds.len() - (query.lcas.len() - 1);
    let (recursive, outer) = query.folds.split_at(recursive_count);
    let mut outer_occurrences = Vec::new();
    let mut joined = BTreeSet::from([replay.final_frame]);
    let mut in_progress = BTreeMap::<&[Id], usize>::new();
    let mut completed = BTreeMap::<&[Id], usize>::new();
    let mut previous = None;
    for fold in &replay.folds {
        let scope = fold.scope.as_slice();
        let incoming = fold.incoming_at;
        let ordinal = fold.frame;
        if incoming == 0 || incoming >= scope.len() {
            checks.selector.push(format!(
                "frame {ordinal}: invalid incoming index {incoming}"
            ));
            continue;
        }
        let at = format!(
            "frame {ordinal} prefix {:?} incoming {}",
            id_text(&scope[..incoming]),
            hex(&scope[incoming])
        );
        let (expected, expected_scope) = if scope == replay.outer {
            outer_occurrences.push(incoming);
            (outer.get(incoming - 1), expected_outer.as_slice())
        } else {
            (
                recursive
                    .iter()
                    .find(|child| graph.ids(&child.prefix) == scope),
                scope,
            )
        };
        let expected = expected.map(|exp| {
            let wanted_prefix = graph.ids(&exp.prefix);
            equal(
                &mut checks.selector,
                &format!("{at} ordered prefix and incoming ID"),
                &id_text(&scope[..=incoming]),
                &id_text(&wanted_prefix),
            );
            equal(
                &mut checks.selector,
                &format!("{at} ordered inner IDs"),
                &id_text(&fold.inner),
                &id_text(&graph.ids(&exp.inner)),
            );
            let raw = [
                graph.expected_priority(query, &exp.inner),
                graph.expected_priority(query, &exp.prefix[..exp.prefix.len() - 1]),
                graph.expected_priority(query, &exp.prefix[exp.prefix.len() - 1..]),
            ];
            ExpectedFrame {
                raw,
                result: exp.result,
                new_conflict: matches!(exp.result, Priority::FieldEdit(_)) && raw[1] != exp.result,
            }
        });
        if expected.is_none() || scope != expected_scope {
            checks
                .selector
                .push(format!("{at}: unexpected fold scope {:?}", id_text(scope)));
        }
        if ordinal >= replay.final_frame
            || previous.is_some_and(|prior| prior >= ordinal)
            || !joined.insert(ordinal)
        {
            checks.typed.push(format!(
                "{at}: duplicate, non-chronological or out-of-range virtual frame"
            ));
            continue;
        }
        previous = Some(ordinal);
        let Some(frame) = replay.frames.get(ordinal) else {
            checks.typed.push(format!("{at}: missing virtual frame"));
            continue;
        };
        check_frame(&mut checks.typed, &at, frame, Op::Virtual, expected);
        if fold.inner.len() >= 2 {
            let child = completed
                .get(fold.inner.as_slice())
                .and_then(|&prior| replay.frames[prior].validated.as_ref());
            if let Some(child) = child {
                projection_at(
                    &mut checks.typed,
                    &format!("{at} raw base from preceding inner chain"),
                    &frame.raw[0],
                    &child.state,
                );
            } else {
                checks.typed.push(format!(
                    "{at}: no completed earlier chain for actual inner IDs {:?}",
                    id_text(&fold.inner)
                ));
            }
        }
        let next = in_progress.entry(scope).or_insert(1);
        if *next != incoming {
            checks.selector.push(format!(
                "{at}: incomplete or out-of-order fold chain, expected incoming index {next}"
            ));
        } else if incoming + 1 == scope.len() {
            in_progress.remove(scope);
            completed.insert(scope, ordinal);
        } else {
            *next += 1;
        }
    }
    equal(
        &mut checks.selector,
        "outer fold occurrences",
        outer_occurrences.as_slice(),
        &(1..query.lcas.len()).collect::<Vec<_>>(),
    );
    if !in_progress.is_empty() {
        checks.selector.push("unfinished virtual fold chain".into());
    }
    for ordinal in 0..replay.frames.len() {
        if !joined.contains(&ordinal) {
            checks.typed.push(format!(
                "frame {ordinal}: no corresponding fold or final call"
            ));
        }
    }
}

fn check_final(graph: &Graph, query: &Query, replay: &Replay, errors: &mut Vec<String>) {
    let base = graph.expected_priority(query, &query.lcas);
    let tips = query.tips.map(|i| graph.vertices[i].priority);
    let new_conflict = matches!(query.result, Priority::FieldEdit(_));
    equal(
        errors,
        "sole ordinary frame position",
        &replay.frames.len(),
        &(replay.final_frame + 1),
    );
    projection_at(
        errors,
        "selected virtual state",
        &replay.selected,
        &projection(base),
    );
    if let Some(frame) = replay.frames.get(replay.final_frame) {
        projection_at(
            errors,
            "ordinary raw base from returned selector state",
            &frame.raw[0],
            &replay.selected,
        );
        let expected = ExpectedFrame {
            raw: [base, tips[0], tips[1]],
            result: query.result,
            new_conflict,
        };
        check_frame(errors, "ordinary frame", frame, Op::Merge, Some(expected));
    }
    equal(
        errors,
        "returned priority key",
        &replay.merged.st.kstate(&priority_key()),
        &query.result.kstate(),
    );
    let conflicts = if new_conflict {
        vec![(priority_key(), "FieldEdit".into())]
    } else {
        Vec::new()
    };
    equal(
        errors,
        "returned new conflicts",
        &replay.merged.conflicts,
        &conflicts,
    );
    if !replay.merged.violations.is_empty() || !replay.merged.hints.is_empty() {
        errors.push("ordinary merge returned unexpected violations or hints".into());
    }
}

#[test]
fn i31p_virtual_base_independent_fixture() {
    let mut checked = Vec::new();
    let mut errors = Vec::new();
    for graph in read_graphs() {
        let dag = graph.materialize(&mut errors);
        for query in &graph.queries {
            let replay = replay(&dag, query);
            let mut checks = Checks::default();
            check_folds(&graph, query, &replay, &mut checks);
            check_final(&graph, query, &replay, &mut checks.final_merge);
            checks.report(query.id, &mut errors);
            checked.push(query.id);
        }
    }
    equal(
        &mut errors,
        "executed case inventory",
        checked.as_slice(),
        &QUERIES[..],
    );
    assert!(errors.is_empty(), "I31P_SEMANTIC:\n{}", errors.join("\n"));
}
