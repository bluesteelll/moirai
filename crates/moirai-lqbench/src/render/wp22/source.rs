use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde_json::Value;

use crate::input::{
    BoundTree, CanonicalPath, CanonicalRoot, Dirty, GitCommit, LinksAction, LinksHandle, LinksPart,
    LinksState, ResolvedHead, ShortRef, TreeAccess,
};

use super::carrier::*;

const SOURCE_PATH: &str = "fixtures/lq/envelope-paired-facts.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Case {
    Historical,
    Standalone,
    Named,
}

impl Case {
    const ALL: [Self; 3] = [Self::Historical, Self::Standalone, Self::Named];

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Historical => "result-node-as-of-omits-derived",
            Self::Standalone => "result-links-standalone",
            Self::Named => "result-links-broken-named",
        }
    }

    fn family(self) -> &'static str {
        match self {
            Self::Historical => "historical-node",
            Self::Standalone => "standalone-links",
            Self::Named => "broken-named-links",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Historical => 0,
            Self::Standalone => 1,
            Self::Named => 2,
        }
    }

    fn columns(self) -> &'static [&'static str] {
        match self {
            Self::Historical => NODE_COLUMNS,
            Self::Standalone => STANDALONE_COLUMNS,
            Self::Named => NAMED_COLUMNS,
        }
    }

    fn rows(self) -> usize {
        if self == Self::Standalone { 3 } else { 1 }
    }
}

pub(super) fn load(root: &Path, case: Case) -> Result<Facts, String> {
    let source = fs::read(root.join(SOURCE_PATH)).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            format!("missing {SOURCE_PATH}")
        } else {
            format!("could not read {SOURCE_PATH}: {}", error.kind())
        }
    })?;
    decode(&source).map(|facts| {
        facts
            .into_iter()
            .nth(case.index())
            .expect("validated case order")
    })
}

type Loaded<T> = Result<T, String>;

fn decode(bytes: &[u8]) -> Loaded<Vec<Facts>> {
    let value: Value = serde_json::from_slice(bytes).map_err(|error| {
        format!(
            "source: invalid JSON at {}:{}",
            error.line(),
            error.column()
        )
    })?;
    gate(&value, "$")?;
    let root = Record::read(&value, "source".into(), &["schema_version", "cases"])?;
    if root.number("schema_version")?.get() != 1 {
        return Err(root.error("schema_version", "expected schema version 1"));
    }
    let cases = root.array("cases")?;
    if cases.len() != Case::ALL.len() {
        return Err(root.error("cases", "expected exactly three cases"));
    }
    Case::ALL
        .into_iter()
        .zip(cases)
        .map(|(case, value)| load_case(case, value))
        .collect()
}

fn gate(value: &Value, path: &str) -> Loaded<()> {
    match value {
        Value::Object(_) => {
            return Err(format!(
                "source[{path}]: native JSON objects are not allowed in source records"
            ));
        }
        Value::Null => {
            return Err(format!(
                "source[{path}]: native JSON null is not allowed in source records"
            ));
        }
        Value::Array(values) => {
            for (index, value) in values.iter().enumerate() {
                gate(value, &format!("{path}[{index}]"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

struct Record<'a> {
    path: String,
    fields: BTreeMap<&'a str, &'a Value>,
}

impl<'a> Record<'a> {
    fn read(value: &'a Value, path: String, allowed: &[&str]) -> Loaded<Self> {
        let entries = value
            .as_array()
            .ok_or_else(|| format!("{path}: expected an entry array"))?;
        let mut fields = BTreeMap::new();
        for (index, entry) in entries.iter().enumerate() {
            let Some([name, value]) = entry.as_array().map(Vec::as_slice) else {
                return Err(format!("{path}[{index}]: expected a two-element entry"));
            };
            let name = text(name, &format!("{path}[{index}][0]"), true)?;
            if !allowed.contains(&name) {
                return Err(format!("{path}.{name}: unknown field"));
            }
            if fields.insert(name, value).is_some() {
                return Err(format!("{path}.{name}: duplicate field"));
            }
        }
        Ok(Self { path, fields })
    }

    fn location(&self, field: &str) -> String {
        format!("{}.{field}", self.path)
    }

    fn error(&self, field: &str, message: &str) -> String {
        format!("{}: {message}", self.location(field))
    }

    fn has(&self, field: &str) -> bool {
        self.fields.contains_key(field)
    }

    fn get(&self, field: &str) -> Loaded<&'a Value> {
        self.fields
            .get(field)
            .copied()
            .ok_or_else(|| self.error(field, "missing field"))
    }

    fn record(&self, field: &str, allowed: &[&str]) -> Loaded<Self> {
        Self::read(self.get(field)?, self.location(field), allowed)
    }

    fn text(&self, field: &str) -> Loaded<&'a str> {
        text(self.get(field)?, &self.location(field), true)
    }

    fn optional_text(&self, field: &str) -> Loaded<Option<&'a str>> {
        self.fields
            .get(field)
            .map(|value| text(value, &self.location(field), true))
            .transpose()
    }

    fn exact(&self, field: &str, expected: &str) -> Loaded<()> {
        if self.text(field)? == expected {
            Ok(())
        } else {
            Err(self.error(field, &format!("expected {expected}")))
        }
    }

    fn omitted(&self, field: &str) -> Loaded<()> {
        if self.has(field) {
            Err(self.error(field, "must be omitted"))
        } else {
            Ok(())
        }
    }

    fn array(&self, field: &str) -> Loaded<&'a [Value]> {
        self.get(field)?
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| self.error(field, "expected array"))
    }

    fn number(&self, field: &str) -> Loaded<SafeInteger> {
        self.get(field)?
            .as_u64()
            .and_then(SafeInteger::new)
            .ok_or_else(|| self.error(field, "expected nonnegative v1 integer"))
    }

    fn id(&self, field: &str) -> Loaded<u64> {
        self.get(field)?
            .as_u64()
            .ok_or_else(|| self.error(field, "expected unsigned id"))
    }

    fn boolean(&self, field: &str) -> Loaded<bool> {
        self.get(field)?
            .as_bool()
            .ok_or_else(|| self.error(field, "expected boolean"))
    }

    fn commit(&self, field: &str) -> Loaded<Commit> {
        Commit::new(self.text(field)?)
            .ok_or_else(|| self.error(field, "expected full LQ commit id"))
    }

    fn cell<T>(
        &self,
        field: &str,
        convert: impl FnOnce(&Value, String) -> Loaded<T>,
    ) -> Loaded<Option<T>> {
        let cell = self.record(field, &["presence", "value"])?;
        match cell.text("presence")? {
            "absent" => {
                cell.omitted("value")?;
                Ok(None)
            }
            "present" => convert(cell.get("value")?, cell.location("value")).map(Some),
            _ => Err(cell.error("presence", "expected absent or present")),
        }
    }
}

fn text<'a>(value: &'a Value, path: &str, nonempty: bool) -> Loaded<&'a str> {
    value
        .as_str()
        .filter(|value| !nonempty || !value.is_empty())
        .ok_or_else(|| {
            format!(
                "{path}: expected {}string",
                if nonempty { "nonempty " } else { "" }
            )
        })
}

fn load_case(case: Case, value: &Value) -> Loaded<Facts> {
    let src = Record::read(
        value,
        format!("source.cases[{}]", case.index()),
        &[
            "id", "family", "request", "view", "tree", "features", "columns", "rows", "budget",
        ],
    )?;
    src.exact("id", case.id())?;
    src.exact("family", case.family())?;
    src.exact("features", "plain-success")?;
    let columns = src.array("columns")?;
    if columns
        .iter()
        .map(Value::as_str)
        .ne(case.columns().iter().copied().map(Some))
    {
        return Err(src.error("columns", "unexpected ordered projection"));
    }
    let rows = src.array("rows")?;
    if rows.len() != case.rows() {
        return Err(src.error("rows", "unexpected row count"));
    }
    let view = load_view(case, &src)?;
    let budget = load_budget(
        case,
        src.record(
            "budget",
            &[
                "work",
                "work_limit",
                "rows",
                "bytes",
                "mem",
                "fs",
                "fs_limit",
            ],
        )?,
    )?;
    let row_path = |index| format!("{}[{index}]", src.location("rows"));
    let rows = match case {
        Case::Historical => Projection::Node(load_node(&rows[0], row_path(0))?),
        Case::Standalone => Projection::Standalone(
            rows.iter()
                .enumerate()
                .map(|(index, row)| load_standalone(row, row_path(index), index, view.seq))
                .collect::<Loaded<Vec<_>>>()?,
        ),
        Case::Named => Projection::Named(load_named(&rows[0], row_path(0))?),
    };
    Ok(Facts { view, rows, budget })
}

fn load_view(case: Case, src: &Record<'_>) -> Loaded<ViewFacts> {
    let req = src.record(
        "request",
        &["kind", "recompute", "caller_tip", "scope_argument"],
    )?;
    let view = src.record(
        "view",
        &[
            "ref",
            "seq",
            "commit",
            "kind",
            "use",
            "live",
            "commit_source_label",
        ],
    )?;
    let historical = case == Case::Historical;
    view.exact("kind", if historical { "as-of" } else { "tip" })?;
    if view.boolean("live")? == historical {
        return Err(view.error("live", "inconsistent view liveness"));
    }
    let context = if historical {
        src.omitted("tree")?;
        req.exact("kind", "historical-read")?;
        req.exact("recompute", "unset")?;
        req.omitted("scope_argument")?;
        let caller = req.record("caller_tip", &["ref", "seq", "commit"])?;
        view.exact(
            "commit_source_label",
            "wp22-result-node-as-of-omits-derived-s101",
        )?;
        ViewContext::Historical {
            selector: view.text("use")?.into(),
            source_label: view.text("commit_source_label")?.into(),
            caller: CallerTip {
                branch: caller.text("ref")?.into(),
                seq: caller.number("seq")?,
                commit: caller.commit("commit")?,
            },
            recompute: false,
        }
    } else {
        let (kind, scope) = if case == Case::Standalone {
            ("standalone-links", "omitted")
        } else {
            ("named-links-broken", "absent")
        };
        req.exact("kind", kind)?;
        req.exact("scope_argument", scope)?;
        req.omitted("recompute")?;
        req.omitted("caller_tip")?;
        view.omitted("use")?;
        view.omitted("commit_source_label")?;
        load_tree(src.record(
            "tree",
            &[
                "selected_path",
                "main_path",
                "head_ref",
                "head_oid",
                "attachment",
                "access",
                "dirty",
            ],
        )?)?
    };
    Ok(ViewFacts {
        branch: view.text("ref")?.into(),
        seq: view.number("seq")?,
        commit: view.commit("commit")?,
        context,
    })
}

fn load_tree(tree: Record<'_>) -> Loaded<ViewContext> {
    tree.exact("attachment", "eligible")?;
    tree.exact("access", "writer")?;
    tree.exact("dirty", "clean")?;
    let selected = tree.text("selected_path")?;
    let main = tree.text("main_path")?;
    let ref_name = tree
        .text("head_ref")?
        .strip_prefix("refs/heads/")
        .and_then(|name| ShortRef::new(name.into()))
        .ok_or_else(|| tree.error("head_ref", "expected symbolic branch"))?;
    let oid = tree.text("head_oid")?;
    if oid.len() != 40 || !oid.bytes().all(lower_hex) {
        return Err(tree.error("head_oid", "expected full Git object id"));
    }
    let mut bytes = [0; 20];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&oid[index * 2..index * 2 + 2], 16).expect("validated hex byte");
    }
    Ok(ViewContext::Tip {
        selected_path: selected.into(),
        tree: Box::new(BoundTree {
            selected: canonical(selected, tree.location("selected_path"))?,
            main: Some(canonical(main, tree.location("main_path"))?),
            head: ResolvedHead::Branch {
                name: ref_name,
                commit: Some(GitCommit::Bytes20(bytes)),
            },
            dirty: Dirty::Clean,
            access: TreeAccess::Writer,
        }),
    })
}

fn canonical(path: &str, location: String) -> Loaded<CanonicalPath> {
    let invalid = || format!("{location}: expected canonical rooted slash path");
    let rest = path.strip_prefix('/').ok_or_else(invalid)?;
    let mut components = Vec::new();
    if !rest.is_empty() {
        for component in rest.split('/') {
            if component.is_empty()
                || matches!(component, "." | "..")
                || component
                    .bytes()
                    .any(|byte| byte == b'\\' || byte.is_ascii_control())
            {
                return Err(invalid());
            }
            components.push(component.as_bytes().to_vec());
        }
    }
    Ok(CanonicalPath {
        root: CanonicalRoot::Unix,
        components,
    })
}

fn load_budget(case: Case, budget: Record<'_>) -> Loaded<Budget> {
    let fs = if case == Case::Historical {
        budget.omitted("fs")?;
        budget.omitted("fs_limit")?;
        None
    } else {
        Some((budget.number("fs")?, budget.number("fs_limit")?))
    };
    Ok(Budget {
        work: budget.number("work")?,
        work_limit: budget.number("work_limit")?,
        rows: budget.number("rows")?,
        bytes: budget.number("bytes")?,
        mem: budget.number("mem")?,
        fs,
    })
}

fn load_node(value: &Value, path: String) -> Loaded<NodeFacts> {
    let row = Record::read(
        value,
        path,
        &[
            "node_id",
            "kind",
            "status",
            "priority",
            "title",
            "criticality",
            "authority",
            "rev_seq",
            "children_done",
            "children_total",
        ],
    )?;
    row.exact("kind", "task")?;
    row.exact("status", "open")?;
    row.exact("criticality", "normal")?;
    row.exact("authority", "agent")?;
    let children_done = row.number("children_done")?;
    let children_total = row.number("children_total")?;
    if children_done > children_total {
        return Err(row.error("children_done", "cannot exceed children_total"));
    }
    Ok(NodeFacts {
        id: NodeId(row.id("node_id")?),
        title: text(row.get("title")?, &row.location("title"), false)?.into(),
        priority: row.number("priority")?,
        revision: row.number("rev_seq")?,
        children_done,
        children_total,
    })
}

fn load_standalone(
    value: &Value,
    path: String,
    index: usize,
    view_seq: SafeInteger,
) -> Loaded<Standalone> {
    let row = Record::read(
        value,
        path,
        &[
            "kind",
            "link",
            "proposal_path",
            "applied_relink",
            "anchor",
            "display",
            "part5_evidence",
            "next_command",
        ],
    )?;
    let link = load_link(&row, index == 1)?;
    let kind = match (index, row.text("kind")?) {
        (0, "file-only") => {
            row.omitted("anchor")?;
            row.exact("applied_relink", "absent")?;
            StandaloneKind::FileOnly {
                proposal_path: row.text("proposal_path")?.into(),
            }
        }
        (1 | 2, "anchor") => {
            row.omitted("proposal_path")?;
            row.omitted("applied_relink")?;
            let src = row.record("anchor", ANCHOR_KEYS)?;
            let facts = load_anchor(&src)?;
            let selected = src.record("selected_selectors", &["bound_view_seq", "scope"])?;
            let bound_view = selected.number("bound_view_seq")?;
            if bound_view != view_seq {
                return Err(selected.error("bound_view_seq", "does not bind the selected view"));
            }
            let scope = selected.cell("scope", load_scope)?;
            let alternatives = if index == 1 {
                Some(load_alternatives(&src, facts.id, view_seq)?)
            } else {
                src.omitted("scope_alternatives")?;
                None
            };
            StandaloneKind::Anchor(Box::new(AnchorSelection {
                facts,
                selected: SelectedScope {
                    view_seq: bound_view,
                    scope,
                    alternatives,
                },
            }))
        }
        _ => return Err(row.error("kind", "unexpected standalone row variant")),
    };
    let evidence = row.cell("part5_evidence", |value, path| {
        if text(value, &path, true)? == "file-id" {
            Ok(Evidence::FileId)
        } else {
            Err(format!("{path}: expected file-id evidence"))
        }
    })?;
    let next = row.cell("next_command", load_next)?;
    Ok(Standalone {
        link,
        kind,
        evidence,
        next,
    })
}

fn load_named(value: &Value, path: String) -> Loaded<Named> {
    let row = Record::read(value, path, &["link", "anchor", "at_relation", "display"])?;
    let link = load_link(&row, false)?;
    let source = row.record("anchor", ANCHOR_KEYS)?;
    source.omitted("selected_selectors")?;
    source.omitted("scope_alternatives")?;
    let anchor = load_anchor(&source)?;
    let at = row.record("at_relation", &["kind", "flagged"])?;
    at.exact("kind", "AT")?;
    if at.boolean("flagged")? {
        return Err(at.error("flagged", "expected an unflagged AT"));
    }
    let edge = AtEdge {
        source: anchor.node,
        file: link.file,
        anchor: anchor.id,
    };
    Ok(Named { link, anchor, edge })
}

const ANCHOR_KEYS: &[&str] = &[
    "source_node",
    "anchor_id",
    "captured_kind",
    "anchor_state",
    "effective_state",
    "captured_text",
    "fuzzy_score",
    "accepted_guess",
    "selected_selectors",
    "scope_alternatives",
];

fn load_anchor(anchor: &Record<'_>) -> Loaded<AnchorFacts> {
    anchor.exact("captured_kind", "range")?;
    let status = match anchor.text("anchor_state")? {
        "fresh" => {
            for field in ["captured_text", "fuzzy_score", "accepted_guess"] {
                anchor.omitted(field)?;
            }
            AnchorStatus::Fresh
        }
        "edited" => {
            anchor.exact("captured_text", "available")?;
            anchor.exact("fuzzy_score", "absent")?;
            anchor.exact("accepted_guess", "absent")?;
            AnchorStatus::EditedWithAvailableText
        }
        _ => return Err(anchor.error("anchor_state", "expected fresh or edited")),
    };
    let effective_state = match anchor.text("effective_state")? {
        "moved-auto" => LinksState::MovedAuto,
        "stale-anchor" => LinksState::StaleAnchor,
        _ => return Err(anchor.error("effective_state", "unexpected resolved anchor state")),
    };
    Ok(AnchorFacts {
        node: NodeId(anchor.id("source_node")?),
        id: AnchorId(anchor.id("anchor_id")?),
        status,
        effective_state,
    })
}

fn load_link(row: &Record<'_>, unrecorded: bool) -> Loaded<LinkFacts> {
    let link = row.record(
        "link",
        &["file_id", "stored_path", "file_state", "recording"],
    )?;
    let file_state = match link.text("file_state")? {
        "ok" => LinksState::Ok,
        "moved-auto" => LinksState::MovedAuto,
        "moved-needs-confirm" => LinksState::MovedNeedsConfirm,
        _ => return Err(link.error("file_state", "unexpected resolved file state")),
    };
    if unrecorded {
        link.exact("recording", "unrecorded-in-writer-tree")?;
    } else {
        link.omitted("recording")?;
    }
    let display = load_display(row.record(
        "display",
        &["handle", "selected_path", "parts", "action", "start_quote"],
    )?)?;
    let codes: Vec<_> = display.parts.iter().map(|part| part.code).collect();
    if (unrecorded && codes.as_slice() != [5, 7]) || (!unrecorded && codes.contains(&7)) {
        return Err(link.error(
            "recording",
            "writer recording requires the stated part 5/7 sequence",
        ));
    }
    Ok(LinkFacts {
        file: NodeId(link.id("file_id")?),
        path: link.text("stored_path")?.into(),
        file_state,
        unrecorded_in_writer_tree: unrecorded,
        display,
    })
}

fn load_display(display: Record<'_>) -> Loaded<DisplayFacts> {
    // The admitted captured-text witnesses independently supply no selected start quote.
    display.omitted("start_quote")?;
    let handle = load_handle(display.get("handle")?, display.location("handle"))?;
    let action = match display.text("action")? {
        "absent" => None,
        "evidence" => Some(LinksAction::Evidence),
        "sync" => Some(LinksAction::Sync),
        _ => return Err(display.error("action", "unexpected display action")),
    };
    let parts = display
        .array("parts")?
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let detail = Record::read(
                value,
                format!("{}[{index}]", display.location("parts")),
                &["code", "text"],
            )?;
            let text = detail.text("text")?;
            if text.chars().any(|ch| ch.is_ascii_control()) {
                return Err(detail.error("text", "expected completed single-line detail"));
            }
            Ok(LinksPart {
                code: detail.id("code")?,
                text: text.into(),
            })
        })
        .collect::<Loaded<Vec<_>>>()?;
    Ok(DisplayFacts {
        handle,
        selected_path: display.optional_text("selected_path")?.map(String::from),
        parts,
        action,
    })
}

fn load_handle(value: &Value, path: String) -> Loaded<LinksHandle> {
    let handle = Record::read(value, path, &["kind", "id"])?;
    let id = handle.id("id")?;
    match handle.text("kind")? {
        "file" => Ok(LinksHandle::File(id)),
        "anchor" => Ok(LinksHandle::Anchor(id)),
        _ => Err(handle.error("kind", "expected file or anchor handle")),
    }
}

fn load_next(value: &Value, path: String) -> Loaded<NextCommand> {
    let next = Record::read(value, path, &["kind", "target"])?;
    match next.text("kind")? {
        "evidence" => Ok(NextCommand::Evidence(load_handle(
            next.get("target")?,
            next.location("target"),
        )?)),
        "sync" => {
            next.omitted("target")?;
            Ok(NextCommand::Sync)
        }
        _ => Err(next.error("kind", "unexpected full command kind")),
    }
}

fn load_scope(value: &Value, path: String) -> Loaded<Scope> {
    let scope = Record::read(value, path, &["language", "segments", "trait_qualifier"])?;
    let segments = scope
        .array("segments")?
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let segment = Record::read(
                value,
                format!("{}[{index}]", scope.location("segments")),
                &["kind", "name"],
            )?;
            Ok(Segment {
                kind: segment.cell("kind", |value, path| {
                    text(value, &path, false).map(String::from)
                })?,
                name: segment.text("name")?.into(),
            })
        })
        .collect::<Loaded<Vec<_>>>()?;
    Ok(Scope {
        language: scope.text("language")?.into(),
        segments,
        trait_qualifier: scope.cell("trait_qualifier", |value, path| {
            text(value, &path, false).map(String::from)
        })?,
    })
}

fn load_alternatives(
    src: &Record<'_>,
    matched: AnchorId,
    view_seq: SafeInteger,
) -> Loaded<[ScopeAlternative; 3]> {
    let alternatives = src.record(
        "scope_alternatives",
        &["earlier_stored", "immutable_captured", "hypothetical_tree"],
    )?;
    let visit = |name, earlier| {
        let alternative = alternatives.record(name, &["anchor_id", "view_seq", "scope"])?;
        let id = AnchorId(alternative.id("anchor_id")?);
        if id != matched {
            return Err(alternative.error("anchor_id", "does not identify the matched anchor"));
        }
        let earlier_view = if earlier {
            let seq = alternative.number("view_seq")?;
            if seq >= view_seq {
                return Err(alternative.error("view_seq", "does not precede the selected view"));
            }
            Some(seq)
        } else {
            alternative.omitted("view_seq")?;
            None
        };
        Ok(ScopeAlternative {
            id,
            earlier_view,
            scope: load_scope(alternative.get("scope")?, alternative.location("scope"))?,
        })
    };
    Ok([
        visit("earlier_stored", true)?,
        visit("immutable_captured", false)?,
        visit("hypothetical_tree", false)?,
    ])
}

#[test]
fn wp22_source_admission_is_strict() {
    use serde_json::json;

    fn rec<const N: usize>(entries: [(&str, Value); N]) -> Value {
        Value::Array(
            entries
                .into_iter()
                .map(|(key, value)| json!([key, value]))
                .collect(),
        )
    }

    fn field<'a>(value: &'a mut Value, name: &str) -> &'a mut Value {
        &mut value
            .as_array_mut()
            .expect("record")
            .iter_mut()
            .find(|entry| entry[0] == name)
            .expect("known field")[1]
    }

    fn append(value: &mut Value, key: &str, data: Value) {
        value
            .as_array_mut()
            .expect("record")
            .push(json!([key, data]));
    }

    fn absent() -> Value {
        rec([("presence", json!("absent"))])
    }

    fn present(value: Value) -> Value {
        rec([("presence", json!("present")), ("value", value)])
    }

    fn budget(tree: bool) -> Value {
        let mut budget = rec([
            ("work", json!(1)),
            ("work_limit", json!(2)),
            ("rows", json!(3)),
            ("bytes", json!(4)),
            ("mem", json!(5)),
        ]);
        if tree {
            append(&mut budget, "fs", json!(6));
            append(&mut budget, "fs_limit", json!(7));
        }
        budget
    }

    fn scope(name: &str) -> Value {
        rec([
            ("language", json!("rust")),
            (
                "segments",
                json!([rec([
                    ("kind", present(json!("struct"))),
                    ("name", json!(name))
                ])]),
            ),
            ("trait_qualifier", absent()),
        ])
    }

    fn handle(kind: &str, id: u64) -> Value {
        rec([("kind", json!(kind)), ("id", json!(id))])
    }

    fn link(file: u64, state: &str, recording: bool) -> Value {
        let mut value = rec([
            ("file_id", json!(file)),
            ("stored_path", json!("guide/sample")),
            ("file_state", json!(state)),
        ]);
        if recording {
            append(&mut value, "recording", json!("unrecorded-in-writer-tree"));
        }
        value
    }

    fn display(kind: &str, id: u64, codes: &[u64]) -> Value {
        let parts: Vec<_> = codes
            .iter()
            .map(|&code| {
                rec([
                    ("code", json!(code)),
                    (
                        "text",
                        json!(if code == 5 { "file-id" } else { "synthetic" }),
                    ),
                ])
            })
            .collect();
        rec([
            ("handle", handle(kind, id)),
            ("parts", json!(parts)),
            ("action", json!("absent")),
        ])
    }

    fn anchor(id: u64, edited: bool) -> Value {
        let mut value = rec([
            ("source_node", json!(id - 1)),
            ("anchor_id", json!(id)),
            ("captured_kind", json!("range")),
            (
                "anchor_state",
                json!(if edited { "edited" } else { "fresh" }),
            ),
            (
                "effective_state",
                json!(if edited { "stale-anchor" } else { "moved-auto" }),
            ),
        ]);
        if edited {
            append(&mut value, "captured_text", json!("available"));
            append(&mut value, "fuzzy_score", json!("absent"));
            append(&mut value, "accepted_guess", json!("absent"));
        }
        value
    }

    fn base() -> Value {
        let h = Case::Historical;
        let s = Case::Standalone;
        let n = Case::Named;
        let tip = |sequence| {
            rec([
                ("ref", json!("work")),
                ("seq", json!(sequence)),
                ("commit", json!(format!("c{}", "1a".repeat(32)))),
                ("kind", json!("tip")),
                ("live", json!(true)),
            ])
        };
        let request = |kind, scope| rec([("kind", json!(kind)), ("scope_argument", json!(scope))]);
        let tree = || {
            rec([
                ("selected_path", json!("/var/qa")),
                ("main_path", json!("/var/qa")),
                ("head_ref", json!("refs/heads/work")),
                ("head_oid", json!("4b".repeat(20))),
                ("attachment", json!("eligible")),
                ("access", json!("writer")),
                ("dirty", json!("clean")),
            ])
        };
        let historical = rec([
            ("id", json!(h.id())),
            ("family", json!(h.family())),
            ("features", json!("plain-success")),
            (
                "request",
                rec([
                    ("kind", json!("historical-read")),
                    ("recompute", json!("unset")),
                    (
                        "caller_tip",
                        rec([
                            ("ref", json!("work")),
                            ("seq", json!(12)),
                            ("commit", json!(format!("c{}", "2a".repeat(32)))),
                        ]),
                    ),
                ]),
            ),
            (
                "view",
                rec([
                    ("ref", json!("work")),
                    ("seq", json!(11)),
                    ("commit", json!(format!("c{}", "1a".repeat(32)))),
                    ("kind", json!("as-of")),
                    ("use", json!("s11")),
                    ("live", json!(false)),
                    (
                        "commit_source_label",
                        json!("wp22-result-node-as-of-omits-derived-s101"),
                    ),
                ]),
            ),
            (
                "rows",
                json!([rec([
                    ("node_id", json!(9)),
                    ("kind", json!("task")),
                    ("status", json!("open")),
                    ("priority", json!(2)),
                    ("title", json!("synthetic")),
                    ("criticality", json!("normal")),
                    ("authority", json!("agent")),
                    ("rev_seq", json!(9)),
                    ("children_done", json!(1)),
                    ("children_total", json!(2)),
                ])]),
            ),
            ("columns", json!(h.columns())),
            ("budget", budget(false)),
        ]);
        let file = rec([
            ("kind", json!("file-only")),
            ("link", link(17, "moved-needs-confirm", false)),
            ("proposal_path", json!("guide/proposal")),
            ("applied_relink", json!("absent")),
            ("display", display("file", 17, &[10])),
            ("part5_evidence", absent()),
            ("next_command", absent()),
        ]);
        let mut current = anchor(21, false);
        append(
            &mut current,
            "selected_selectors",
            rec([
                ("bound_view_seq", json!(21)),
                ("scope", present(scope("Current"))),
            ]),
        );
        append(
            &mut current,
            "scope_alternatives",
            rec([
                (
                    "earlier_stored",
                    rec([
                        ("anchor_id", json!(21)),
                        ("view_seq", json!(20)),
                        ("scope", scope("Older")),
                    ]),
                ),
                (
                    "immutable_captured",
                    rec([("anchor_id", json!(21)), ("scope", scope("Captured"))]),
                ),
                (
                    "hypothetical_tree",
                    rec([("anchor_id", json!(21)), ("scope", scope("Scanned"))]),
                ),
            ]),
        );
        let found = rec([
            ("kind", json!("anchor")),
            ("link", link(22, "moved-auto", true)),
            ("anchor", current),
            ("display", display("anchor", 21, &[5, 7])),
            ("part5_evidence", present(json!("file-id"))),
            ("next_command", absent()),
        ]);
        let mut edited = anchor(23, true);
        append(
            &mut edited,
            "selected_selectors",
            rec([("bound_view_seq", json!(21)), ("scope", absent())]),
        );
        let edited = rec([
            ("kind", json!("anchor")),
            ("link", link(24, "ok", false)),
            ("anchor", edited),
            ("display", display("anchor", 23, &[62])),
            ("part5_evidence", absent()),
            ("next_command", absent()),
        ]);
        let standalone = rec([
            ("id", json!(s.id())),
            ("family", json!(s.family())),
            ("features", json!("plain-success")),
            ("request", request("standalone-links", "omitted")),
            ("view", tip(21)),
            ("tree", tree()),
            ("rows", json!([file, found, edited])),
            ("columns", json!(s.columns())),
            ("budget", budget(true)),
        ]);
        let named = rec([
            ("id", json!(n.id())),
            ("family", json!(n.family())),
            ("features", json!("plain-success")),
            ("request", request("named-links-broken", "absent")),
            ("view", tip(22)),
            ("tree", tree()),
            (
                "rows",
                json!([rec([
                    ("link", link(26, "moved-auto", false)),
                    ("anchor", anchor(25, true)),
                    (
                        "at_relation",
                        rec([("kind", json!("AT")), ("flagged", json!(false))])
                    ),
                    ("display", display("anchor", 25, &[62])),
                ])]),
            ),
            ("columns", json!(n.columns())),
            ("budget", budget(true)),
        ]);
        rec([
            ("schema_version", json!(1)),
            ("cases", json!([historical, standalone, named])),
        ])
    }

    fn selected_scope(value: &mut Value) -> &mut Value {
        let cases = field(value, "cases");
        let row = &mut field(&mut cases[1], "rows")[1];
        field(field(field(row, "anchor"), "selected_selectors"), "scope")
    }

    const OBJECT: &str = "native JSON objects are not allowed in source records";
    let good = base();
    let decoded = decode(good.to_string().as_bytes()).expect("independent neutral record");
    assert_eq!(decoded.len(), 3);
    let Projection::Standalone(rows) = &decoded[1].rows else {
        panic!("standalone synthetic source has an ordered projection");
    };
    for (index, status) in [
        (1, AnchorStatus::Fresh),
        (2, AnchorStatus::EditedWithAvailableText),
    ] {
        let StandaloneKind::Anchor(anchor) = &rows[index].kind else {
            panic!("synthetic anchor row {index} remains an anchor");
        };
        assert_eq!(anchor.facts.status, status);
    }
    for facts in decoded {
        ReferenceSuccess::new(facts).expect("independent admitted facts");
    }
    let mut failures = Vec::new();
    let mut expect = |name: &str, data: &str, diagnostic: &str| {
        if !matches!(decode(data.as_bytes()), Err(error) if error == diagnostic) {
            failures.push(name.to_string());
        }
    };
    expect(
        "root object",
        r#"{"schema_version":1,"schema_version":1}"#,
        &format!("source[$]: {OBJECT}"),
    );
    expect(
        "nested presence object",
        r#"[["schema_version",1],["cases",[{"presence":"absent","presence":"present"}]]]"#,
        &format!("source[$[1][1][0]]: {OBJECT}"),
    );
    expect(
        "nested kind object",
        r#"[["schema_version",1],["cases",[{"kind":"tip","kind":"as-of"}]]]"#,
        &format!("source[$[1][1][0]]: {OBJECT}"),
    );
    expect(
        "native null",
        r#"[["schema_version",null]]"#,
        "source[$[0][1]]: native JSON null is not allowed in source records",
    );

    let mut duplicate = good.clone();
    append(&mut duplicate, "schema_version", json!(1));
    expect(
        "duplicate schema key",
        &duplicate.to_string(),
        "source.schema_version: duplicate field",
    );
    let escaped =
        duplicate
            .to_string()
            .replacen("\"schema_version\"", r#""schema_vers\u0069on""#, 1);
    expect(
        "decoded duplicate",
        &escaped,
        "source.schema_version: duplicate field",
    );

    let mut presence = good.clone();
    append(selected_scope(&mut presence), "presence", json!("present"));
    expect(
        "duplicate presence",
        &presence.to_string(),
        "source.cases[1].rows[1].anchor.selected_selectors.scope.presence: duplicate field",
    );
    let mut kind = good.clone();
    append(
        &mut field(field(selected_scope(&mut kind), "value"), "segments")[0],
        "kind",
        present(json!("struct")),
    );
    expect(
        "duplicate scope member",
        &kind.to_string(),
        "source.cases[1].rows[1].anchor.selected_selectors.scope.value.segments[0].kind: duplicate field",
    );

    let mut pair = good.clone();
    pair[0] = json!(["schema_version"]);
    expect(
        "malformed pair",
        &pair.to_string(),
        "source[0]: expected a two-element entry",
    );
    let mut version = good.clone();
    *field(&mut version, "schema_version") = json!(2);
    expect(
        "version",
        &version.to_string(),
        "source.schema_version: expected schema version 1",
    );
    let mut id = good.clone();
    *field(&mut field(&mut id, "cases")[1], "id") = json!(Case::Historical.id());
    expect(
        "duplicate case id",
        &id.to_string(),
        "source.cases[1].id: expected result-links-standalone",
    );
    let mut family = good.clone();
    *field(&mut field(&mut family, "cases")[1], "family") = json!("historical-node");
    expect(
        "case family",
        &family.to_string(),
        "source.cases[1].family: expected standalone-links",
    );
    let mut column = good.clone();
    field(&mut field(&mut column, "cases")[1], "columns")
        .as_array_mut()
        .expect("columns")
        .swap(0, 1);
    expect(
        "ordered columns",
        &column.to_string(),
        "source.cases[1].columns: unexpected ordered projection",
    );
    let mut rows = good.clone();
    field(&mut field(&mut rows, "cases")[1], "rows")
        .as_array_mut()
        .expect("rows")
        .pop();
    expect(
        "row count",
        &rows.to_string(),
        "source.cases[1].rows: unexpected row count",
    );
    let mut cell = good.clone();
    *field(selected_scope(&mut cell), "presence") = json!("absent");
    expect(
        "cell presence",
        &cell.to_string(),
        "source.cases[1].rows[1].anchor.selected_selectors.scope.value: must be omitted",
    );
    let mut recording = good.clone();
    let row = &mut field(&mut field(&mut recording, "cases")[1], "rows")[1];
    *field(field(row, "link"), "recording") = json!("other");
    expect(
        "writer recording",
        &recording.to_string(),
        "source.cases[1].rows[1].link.recording: expected unrecorded-in-writer-tree",
    );
    let mut priority = good;
    let row = &mut field(&mut field(&mut priority, "cases")[0], "rows")[0];
    *field(row, "priority") = json!("2");
    expect(
        "typed priority",
        &priority.to_string(),
        "source.cases[0].rows[0].priority: expected nonnegative v1 integer",
    );
    assert!(failures.is_empty(), "{failures:?}");
}
