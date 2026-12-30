//! The renderer's input model and its strict JSON loader (WP-71a, rung 1).
//!
//! The renderer takes one `Input` value. The typed Violation builder accepts borrowed model reports for action
//! selection. The loader is hand-written over `serde_json::Value` and refuses an unknown key, a missing or
//! mistyped required field, a
//! non-finite `f64`, a `count` on a code whose text carries none, a foreign occurrence of W06 or N09, two
//! occurrences of one code that disagree on `count`, a kind key the row's kind does not carry, a diagnostic
//! whose rendered text exceeds 600 bytes, a detail field whose storage code never prints as a detail line, an
//! unknown storage code, a `uid`, `status`, `priority`, `criticality`, `authority` or `parent` detail field, an
//! `owner_quote` detail field that is not a free text of storage code 4, a body carrying both or neither of a text
//! and a drop reason, an unknown drop reason, a body text that does not end with LF, a body over the 65,536-byte
//! bound, a mistyped `bodies_dropped`, and a fenced body together with a positive `bodies_dropped`.

use std::collections::BTreeSet;
use std::num::NonZeroU64;
use std::time::Duration;

use moirai_model::merge::Violation;
use moirai_model::schema::ItemKey;
use moirai_model::state::Key;
use serde_json::{Map, Value as Json};

use crate::value::{contains_display_control, render_value};

/// The loader's refusal: the path and the reason, in one line.
pub type LoadError = String;

/// What the loader returns.
pub type LoadResult<T> = Result<T, LoadError>;

/// A parsed JSON object.
pub type Fields = Map<String, Json>;

/// The byte bound of one printed diagnostic (`docs/spec/lq/errors.md:209-210`).
pub const DIAGNOSTIC_LIMIT: usize = 600;

/// The byte bound of one body (`docs/spec/format/08-data-model.md:477`, [F08 §7.2]: a body is at most 65,536
/// bytes). Stated as an input-domain bound: the closing-fence growth of §5.16 rescans every body line per step.
pub const BODY_LIMIT: usize = 65_536;

/// The codes whose text carries a count (`docs/spec/lq/errors.md:213-214`).
const COUNTED_CODES: [&str; 7] = ["W01", "W04", "W05", "W10", "N09", "N10", "N13"];

const ROOT_KEYS: &[&str] = &["header", "reads", "body", "footer"];

const HEADER_KEYS: &[&str] = &[
    "branch",
    "rev",
    "view",
    "descriptor",
    "rows",
    "recompute",
    "schema",
    "behind",
];

const NODE_KEYS: &[&str] = &[
    "id",
    "kind",
    "status",
    "priority",
    "severity",
    "f_kind",
    "round",
    "local_id",
    "criticality",
    "authority",
    "title",
    "keys",
    "extras",
    "flags",
    "tombstone",
    "depth",
];

const TOMBSTONE_KEYS: &[&str] = &["seq", "c8", "actor", "reason", "replacement"];

/// The kind keys of §5.3 item 7, in the order the chapter prints them; a kind the item does not name carries none
/// (`docs/spec/lq/envelope.md:225-228`).
pub fn kind_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "task" => &[
            "parent",
            "blockers",
            "inherited",
            "labels",
            "lease",
            "children",
        ],
        "finding" => &["about"],
        "rule" => &["applies_to"],
        "artifact" => &["state"],
        _ => &[],
    }
}

/// The whole input of one render: the four parts of the layout of a text result.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub header: Header,
    pub reads: Vec<String>,
    pub body: Body,
    pub footer: Footer,
}

/// The read header's fields; `search`, `moved` and `dropped` left rung 1 and have no field.
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub branch: String,
    pub rev: Rev,
    pub view: Option<View>,
    pub descriptor: Option<Descriptor>,
    pub rows: u64,
    pub files: Files,
    pub recompute: Option<Recompute>,
    pub schema: Option<u64>,
    pub behind: Option<u64>,
}

impl Header {
    /// A header with the base fields only: one ref, one sequence number, an optional view flag, a row count.
    pub fn base(branch: &str, seq: u64, view: Option<View>, rows: u64) -> Header {
        Header {
            branch: branch.to_string(),
            rev: Rev::Seq(seq),
            view,
            descriptor: None,
            rows,
            files: Files::Fileless,
            recompute: None,
            schema: None,
            behind: None,
        }
    }
}

/// Whether this result reads files and, if so, the already resolved tree facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Files {
    Fileless,
    Unbound,
    Bound(Box<BoundTree>),
}

/// The display facts of a selected tree. The caller has evaluated binding and writer eligibility.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundTree {
    pub selected: CanonicalPath,
    pub main: Option<CanonicalPath>,
    pub head: ResolvedHead,
    pub dirty: Dirty,
    pub access: TreeAccess,
}

/// A canonical root identity and its path components, supplied by the caller.
/// Each component is nonempty and contains no separator or dot traversal in its source path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonicalPath {
    pub root: CanonicalRoot,
    pub components: Vec<Vec<u8>>,
}

/// Roots use the canonical spelling and identity of the source path, independent of the renderer's host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CanonicalRoot {
    Unix,
    Drive(u8),
    Unc { server: Vec<u8>, share: Vec<u8> },
}

/// A validated nonempty, UTF-8 short ref. The caller supplies the original short spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortRef(String);

impl ShortRef {
    /// Accepts the already validated short spelling unless it is empty.
    pub fn new(name: String) -> Option<Self> {
        (!name.is_empty()).then_some(Self(name))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// A full resolved Git commit object ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitCommit {
    Bytes20([u8; 20]),
    Bytes32([u8; 32]),
}

/// The resolved repository and HEAD state, before choosing its display spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedHead {
    OutsideGit,
    Unreadable,
    Branch {
        name: ShortRef,
        commit: Option<GitCommit>,
    },
    Detached(GitCommit),
    NonBranch(Option<GitCommit>),
    Unprintable(Option<GitCommit>),
}

/// Absent rows and rows with zero changes are clean. A positive row carries its elapsed age.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dirty {
    Clean,
    Changed { count: NonZeroU64, age: Duration },
}

impl Dirty {
    /// Converts the resolved dirty row, if present, to its display facts.
    pub fn from_row(row: Option<(u64, Duration)>) -> Self {
        match row {
            Some((count, age)) => match NonZeroU64::new(count) {
                Some(count) => Self::Changed { count, age },
                None => Self::Clean,
            },
            None => Self::Clean,
        }
    }
}

/// A writer is the designated tree with writer eligibility already established.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeAccess {
    Writer,
    Reader(Designation),
}

/// The designation relation was resolved upstream, including the identity of any other tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Designation {
    None,
    Other(CanonicalPath),
    Selected { expected: Option<ShortRef> },
}

/// The rev part: one sequence number, or the composite of several parts.
#[derive(Clone, Debug, PartialEq)]
pub enum Rev {
    Seq(u64),
    Composite {
        parts: Vec<RevPart>,
        ops: Vec<SetOp>,
    },
}

/// One part of a composite rev part: an optional revspec, the sequence number and the ` (as-of)` mark.
#[derive(Clone, Debug, PartialEq)]
pub struct RevPart {
    pub revspec: Option<String>,
    pub seq: u64,
    pub as_of: bool,
}

/// The written set operator between two parts of a composite rev part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetOp {
    Union,
    UnionAll,
    Except,
    Intersect,
}

/// The view flag: at most one per header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    AsOf { revspec: String },
    Staged,
    Live,
}

/// At most one descriptor per header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Descriptor {
    Across { pairs: Vec<(String, String)> },
    Diff { range: String, lca: Option<Lca> },
}

/// The LCA clause of a `diff` descriptor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lca {
    pub seq: u64,
    pub c8: String,
}

/// The `recompute` extra: the node count and the op count, in either spelling of the clause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recompute {
    ReverseApplied { nodes: u64, ops: u64 },
    Replayed { nodes: u64, ops: u64 },
}

/// The body: the shape, the column names and the rows.
#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    pub shape: Shape,
    pub columns: Vec<String>,
    pub rows: Vec<Row>,
}

impl Body {
    /// Build named Across text from ordered diverged groups whose values differ.
    pub fn across_result(supplied_groups: Vec<AcrossGroup>) -> LoadResult<Self> {
        let mut keys = BTreeSet::new();
        let mut groups = Vec::with_capacity(supplied_groups.len());
        for (index, group) in supplied_groups.into_iter().enumerate() {
            let path = format!("input.body.rows[{index}].across");
            if !is_across_token(&group.name) {
                return Err(format!("{path}.name: expected an Across bare token"));
            }
            if !keys.insert((group.id, group.name.clone())) {
                return Err(format!("{path}: duplicate Across group"));
            }
            if group.values.len() < 2 {
                return Err(format!(
                    "{path}.values: Across group requires at least two refs"
                ));
            }

            let mut refs = BTreeSet::new();
            let mut values = Vec::with_capacity(group.values.len());
            for (index, entry) in group.values.into_iter().enumerate() {
                let path = format!("{path}.values[{index}]");
                if !is_across_token(&entry.ref_name) {
                    return Err(format!("{path}.ref: expected an Across bare token"));
                }
                if !refs.insert(entry.ref_name.clone()) {
                    return Err(format!("{path}.ref: duplicate Across ref"));
                }
                if !value_is_finite(&entry.value) {
                    return Err(format!(
                        "{path}.value: Across value contains a non-finite f64"
                    ));
                }
                let value = render_value(&entry.value);
                if value.contains(['\r', '\n']) {
                    return Err(format!(
                        "{path}.value: Across value must render on one line"
                    ));
                }
                values.push((entry.ref_name, value));
            }
            groups.push(AcrossDisplayGroup {
                id: group.id,
                name: group.name,
                values,
            });
        }
        Ok(Self {
            shape: Shape::Across(AcrossBody { groups }),
            columns: Vec::new(),
            rows: Vec::new(),
        })
    }

    /// Build named Blockers text from upstream resolved display facts.
    pub fn blockers_result(supplied_rows: Vec<BlockerRow>) -> LoadResult<Self> {
        let mut rows = Vec::with_capacity(supplied_rows.len());
        for (index, row) in supplied_rows.into_iter().enumerate() {
            if !row.node.extras.is_empty() {
                return Err(format!(
                    "input.body.rows[{index}].blocker.node.extras: Blockers requires empty node extras"
                ));
            }
            let via = match row.via {
                None => None,
                Some(Value::Node { id, deleted }) => Some(BlockerVia { id, deleted }),
                Some(_) => {
                    return Err(format!(
                        "input.body.rows[{index}].blocker.via: Blockers via must be a node"
                    ));
                }
            };
            rows.push(BlockerDisplayRow {
                node: row.node,
                depth: row.depth,
                via,
                reason: row.reason,
                flagged: row.flagged,
                elsewhere_ref: row.elsewhere_ref,
            });
        }
        Ok(Self {
            shape: Shape::Blockers(BlockersBody { rows }),
            columns: Vec::new(),
            rows: Vec::new(),
        })
    }

    /// Build the shared Changes and Delta text body from supplied display rows.
    pub fn changes_result(rows: Vec<ChangeRow>) -> Self {
        Self {
            shape: Shape::Changes(ChangesBody { rows }),
            columns: Vec::new(),
            rows: Vec::new(),
        }
    }

    /// Build the formatted Links rows from already resolved facts.
    pub fn links_result(source: LinksSource, supplied_rows: Vec<LinksRow>) -> LoadResult<Self> {
        let mut rows = Vec::with_capacity(supplied_rows.len());
        for (index, row) in supplied_rows.into_iter().enumerate() {
            row.check(source, index)?;
            rows.push(row.into_display());
        }
        Ok(Self {
            shape: Shape::Links(LinksBody { rows }),
            columns: Vec::new(),
            rows: Vec::new(),
        })
    }

    /// Build ordered Diff text rows from resolved display facts.
    pub fn diff_result(mode: DiffMode, supplied_rows: Vec<DiffRow>) -> LoadResult<Self> {
        let rows = supplied_rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| row.into_display(mode, &format!("input.body.rows[{index}].diff")))
            .collect::<LoadResult<Vec<_>>>()?;
        Ok(Self {
            shape: Shape::Diff(DiffBody { rows }),
            columns: Vec::new(),
            rows: Vec::new(),
        })
    }

    /// Admit row-attached facts for ordinary Conflict or Violation reference text.
    pub fn named_display_result(
        kind: NamedDisplayKind,
        columns: Vec<String>,
        occurrences: Vec<NamedDisplayOccurrence>,
        context: Option<NamedDisplayContext>,
    ) -> LoadResult<Self> {
        Self::named_display_with_actions(kind, columns, occurrences, context, || None)
    }

    /// Admit ordinary Violation facts and an independently prepared action per model occurrence.
    pub fn named_typed_violation_result(
        columns: Vec<String>,
        rows: Vec<NamedTypedViolationOccurrence<'_>>,
        context: Option<NamedDisplayContext>,
    ) -> LoadResult<Self> {
        let (occurrences, actions): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .map(|row| (row.occurrence, (row.report, row.suggested_action)))
            .unzip();
        let mut actions = actions.into_iter();
        Self::named_display_with_actions(
            NamedDisplayKind::Violation,
            columns,
            occurrences,
            context,
            || {
                actions.next().map(|(report, candidate)| {
                    if report.code == 69
                        && matches!(report.key.as_ref(), Some(Key::Schema(ItemKey::Edge(_))))
                        && report.suggested.is_empty()
                    {
                        None
                    } else {
                        candidate
                    }
                })
            },
        )
    }

    fn named_display_with_actions(
        kind: NamedDisplayKind,
        columns: Vec<String>,
        occurrences: Vec<NamedDisplayOccurrence>,
        context: Option<NamedDisplayContext>,
        violation_action: impl FnMut() -> Option<Option<String>>,
    ) -> LoadResult<Self> {
        check_named_structure(kind, &columns, &occurrences, context.as_ref())?;
        check_named_completeness(&occurrences, context.as_ref())?;
        check_named_agreement(&columns, &occurrences)?;
        check_named_tokens(&occurrences)?;

        let shape = context
            .expect("checked complete context")
            .seal(occurrences, violation_action)?;
        Ok(Self {
            shape,
            columns: Vec::new(),
            rows: Vec::new(),
        })
    }

    /// Build ordered History text rows from resolved display facts.
    pub fn history_result(supplied_rows: Vec<HistoryRow>) -> LoadResult<Self> {
        let rows = supplied_rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| row.into_display(&format!("input.body.rows[{index}].history")))
            .collect::<LoadResult<Vec<_>>>()?;
        Ok(Self {
            shape: Shape::History(HistoryBody {
                rows: HistoryRows::History(rows),
            }),
            columns: Vec::new(),
            rows: Vec::new(),
        })
    }

    /// Build ordered Log text rows from resolved display facts.
    pub fn log_result(supplied_rows: Vec<LogRow>) -> LoadResult<Self> {
        let rows = supplied_rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| row.into_display(&format!("input.body.rows[{index}].log")))
            .collect::<LoadResult<Vec<_>>>()?;
        Ok(Self {
            shape: Shape::History(HistoryBody {
                rows: HistoryRows::Log(rows),
            }),
            columns: Vec::new(),
            rows: Vec::new(),
        })
    }

    /// Build a resolved Loop result from its ordered table of round and finding counts.
    pub fn loop_result(columns: Vec<String>, rows: Vec<Row>) -> LoadResult<Self> {
        let headings = ["round", "raised", "confirmed", "refuted", "blocking"];
        if columns != headings {
            return Err(
                "input.body.columns: must be round, raised, confirmed, refuted, blocking".into(),
            );
        }
        if rows.is_empty() {
            return Err("input.body.rows: must contain a resolved round".into());
        }
        for (row_index, row) in rows.iter().enumerate() {
            let Row::Cells(cells) = row else {
                return Err(format!("input.body.rows[{row_index}]: must be a cell row"));
            };
            if cells.len() != headings.len() {
                return Err(format!(
                    "input.body.rows[{row_index}].cells: must contain five integers"
                ));
            }
            if !matches!(cells[0], Value::Int(_)) {
                return Err(format!(
                    "input.body.rows[{row_index}].cells[0]: round must be an integer"
                ));
            }
            for (index, cell) in cells.iter().enumerate().skip(1) {
                if !matches!(cell, Value::Int(count) if *count >= 0) {
                    return Err(format!(
                        "input.body.rows[{row_index}].cells[{index}]: count must be a nonnegative integer"
                    ));
                }
            }
        }
        Ok(Self {
            shape: Shape::Loop(LoopTable { columns, rows }),
            columns: Vec::new(),
            rows: Vec::new(),
        })
    }
}

/// The shapes this rung renders, at L1 only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    Node,
    NodeWithExtras,
    Table,
    Tree,
    Detail,
    Loop(LoopTable),
    Links(LinksBody),
    Changes(ChangesBody),
    Diff(DiffBody),
    History(HistoryBody),
    Blockers(BlockersBody),
    Across(AcrossBody),
    Conflict(ConflictBody),
    Violation(ViolationBody),
}

const INCONSISTENT_NAMED_DISPLAY: &str = "input.body: inconsistent named display context";
const INCOMPLETE_NAMED_DISPLAY: &str = "input.body: incomplete named display context";
const INVALID_NAMED_DISPLAY_FACT: &str = "input.body: invalid required named display fact";

/// The kind selected for ordinary reference text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedDisplayKind {
    Conflict,
    Violation,
}

impl NamedDisplayKind {
    fn from_wire(tag: &str) -> Option<Self> {
        match tag {
            "conflict" => Some(Self::Conflict),
            "violation" => Some(Self::Violation),
            _ => None,
        }
    }
}

/// One supplied occurrence and its visible cells in column order.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedDisplayOccurrence {
    pub cells: Vec<Value>,
    pub display: Option<NamedDisplayFacts>,
}

/// One prepared Violation occurrence with its originating report and independent action candidate.
pub struct NamedTypedViolationOccurrence<'a> {
    pub occurrence: NamedDisplayOccurrence,
    pub report: &'a Violation,
    pub suggested_action: Option<String>,
}

/// Prepared fragments for the result, shared by every row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NamedDisplayContext {
    Conflict {
        bound_rows: Option<u64>,
        tx_on: Option<String>,
    },
    Violation {
        bound_rows: Option<u64>,
        src: Option<String>,
        dst: Option<String>,
    },
}

impl NamedDisplayContext {
    fn kind(&self) -> NamedDisplayKind {
        match self {
            Self::Conflict { .. } => NamedDisplayKind::Conflict,
            Self::Violation { .. } => NamedDisplayKind::Violation,
        }
    }

    fn bound_rows(&self) -> Option<u64> {
        match self {
            Self::Conflict { bound_rows, .. } | Self::Violation { bound_rows, .. } => *bound_rows,
        }
    }

    fn seal(
        self,
        occurrences: Vec<NamedDisplayOccurrence>,
        mut violation_action: impl FnMut() -> Option<Option<String>>,
    ) -> LoadResult<Shape> {
        let facts = occurrences
            .into_iter()
            .map(|row| row.display.expect("checked complete display"));
        match self {
            Self::Conflict { tx_on, .. } => {
                let rows = facts
                    .enumerate()
                    .map(|(index, display)| {
                        let NamedDisplayFacts::Conflict(display) = display else {
                            unreachable!("checked Conflict tag")
                        };
                        display.seal(index)
                    })
                    .collect::<LoadResult<_>>()?;
                Ok(Shape::Conflict(ConflictBody {
                    rows,
                    tx_on: usable_fragment(tx_on),
                }))
            }
            Self::Violation { src, dst, .. } => {
                let rows = facts
                    .map(|display| {
                        let NamedDisplayFacts::Violation(display) = display else {
                            unreachable!("checked Violation tag")
                        };
                        display.seal(violation_action())
                    })
                    .collect();
                Ok(Shape::Violation(ViolationBody {
                    rows,
                    src: usable_fragment(src),
                    dst: usable_fragment(dst),
                }))
            }
        }
    }
}

/// The private facts attached to an individual occurrence before admission.
#[derive(Clone, Debug, PartialEq)]
pub enum NamedDisplayFacts {
    Conflict(Box<ConflictFacts>),
    Violation(ViolationFacts),
}

impl NamedDisplayFacts {
    fn kind(&self) -> NamedDisplayKind {
        match self {
            Self::Conflict(_) => NamedDisplayKind::Conflict,
            Self::Violation(_) => NamedDisplayKind::Violation,
        }
    }

    fn is_complete(&self) -> bool {
        match self {
            Self::Conflict(facts) => {
                facts.key.is_some()
                    && facts.class.is_some()
                    && facts.base.is_some()
                    && facts.ours.is_some()
                    && facts.theirs.is_some()
                    && facts.commit_kind.is_some()
                    && facts.commit_seq.is_some()
            }
            Self::Violation(facts) => {
                facts.key.is_some()
                    && facts.class.is_some()
                    && facts.detail.is_some()
                    && facts.suggested.is_some()
            }
        }
    }

    fn agrees(&self, column: &str, cell: &Value) -> bool {
        match self {
            Self::Conflict(facts) => match column {
                "key" => agrees_text(cell, facts.key.as_deref()),
                "class" => agrees_text(cell, facts.class.as_deref()),
                "base" => facts.base.as_ref() == Some(cell),
                "ours" => facts.ours.as_ref() == Some(cell),
                "theirs" => facts.theirs.as_ref() == Some(cell),
                "commit" => matches!(cell, Value::Revision(seq) if Some(*seq) == facts.commit_seq),
                _ => true,
            },
            Self::Violation(facts) => match column {
                "key" => agrees_text(cell, facts.key.as_deref()),
                "class" => agrees_text(cell, facts.class.as_deref()),
                "detail" => agrees_text(cell, facts.detail.as_deref()),
                "suggested" => match facts.suggested.as_ref() {
                    Some(None) => matches!(cell, Value::Absent),
                    Some(Some(text)) => agrees_text(cell, Some(text)),
                    None => false,
                },
                _ => true,
            },
        }
    }

    fn tokens_are_valid(&self) -> bool {
        match self {
            Self::Conflict(facts) => {
                facts.key.as_deref() != Some("-")
                    && facts.class.as_deref().is_some_and(is_named_token)
                    && facts.commit_kind.as_deref().is_some_and(is_named_token)
            }
            Self::Violation(facts) => facts.class.as_deref().is_some_and(is_named_token),
        }
    }
}

fn agrees_text(cell: &Value, raw: Option<&str>) -> bool {
    matches!(cell, Value::Text { text, .. } if Some(text.as_str()) == raw)
}

fn is_named_token(text: &str) -> bool {
    !text.is_empty() && !text.contains(' ') && !contains_display_control(text)
}

fn usable_fragment(text: Option<String>) -> Option<String> {
    text.filter(|piece| {
        !piece.is_empty()
            && !piece.starts_with(' ')
            && !piece.ends_with(' ')
            && !contains_display_control(piece)
    })
}

fn check_named_structure(
    kind: NamedDisplayKind,
    columns: &[String],
    rows: &[NamedDisplayOccurrence],
    context: Option<&NamedDisplayContext>,
) -> LoadResult<()> {
    if context.is_some_and(|context| {
        context.kind() != kind
            || context
                .bound_rows()
                .is_some_and(|count| count != rows.len() as u64)
    }) || rows.iter().any(|row| {
        row.cells.len() != columns.len()
            || row
                .display
                .as_ref()
                .is_some_and(|display| display.kind() != kind)
    }) {
        return Err(INCONSISTENT_NAMED_DISPLAY.into());
    }
    Ok(())
}

fn check_named_completeness(
    rows: &[NamedDisplayOccurrence],
    context: Option<&NamedDisplayContext>,
) -> LoadResult<()> {
    if context.is_none()
        || rows.iter().any(|row| {
            !row.display
                .as_ref()
                .is_some_and(NamedDisplayFacts::is_complete)
        })
    {
        return Err(INCOMPLETE_NAMED_DISPLAY.into());
    }
    Ok(())
}

fn check_named_agreement(columns: &[String], rows: &[NamedDisplayOccurrence]) -> LoadResult<()> {
    for row in rows {
        let display = row.display.as_ref().expect("checked complete display");
        if !columns
            .iter()
            .zip(&row.cells)
            .all(|(column, cell)| display.agrees(column, cell))
        {
            return Err(INCONSISTENT_NAMED_DISPLAY.into());
        }
    }
    Ok(())
}

fn check_named_tokens(rows: &[NamedDisplayOccurrence]) -> LoadResult<()> {
    if rows.iter().any(|row| {
        !row.display
            .as_ref()
            .expect("checked complete display")
            .tokens_are_valid()
    }) {
        return Err(INVALID_NAMED_DISPLAY_FACT.into());
    }
    Ok(())
}

/// Supplied Conflict facts, including explicitly absent operands.
#[derive(Clone, Debug, PartialEq)]
pub struct ConflictFacts {
    pub key: Option<String>,
    pub class: Option<String>,
    pub base: Option<Value>,
    pub ours: Option<Value>,
    pub theirs: Option<Value>,
    pub commit_kind: Option<String>,
    pub commit_seq: Option<u64>,
    pub applicable: Option<bool>,
}

impl ConflictFacts {
    fn seal(self, index: usize) -> LoadResult<ConflictDisplayRow> {
        let path = format!("input.body.rows[{index}].display");
        let operand = |value: Option<Value>, slot| {
            display_value_leaf(
                &value.expect("checked complete operand"),
                &format!("{path}.{slot}"),
                "Conflict",
            )
        };
        Ok(ConflictDisplayRow {
            key: self.key.expect("checked complete key"),
            class: self.class.expect("checked complete class"),
            base: operand(self.base, "base")?,
            ours: operand(self.ours, "ours")?,
            theirs: operand(self.theirs, "theirs")?,
            commit_kind: self.commit_kind.expect("checked complete kind"),
            commit_seq: self.commit_seq.expect("checked complete sequence"),
            applicable: self.applicable == Some(true),
        })
    }
}

/// Supplied Violation facts. A key of "-" is unkeyed. Some(None) is an explicitly absent suggestion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViolationFacts {
    pub key: Option<String>,
    pub class: Option<String>,
    pub detail: Option<String>,
    pub suggested: Option<Option<String>>,
}

impl ViolationFacts {
    fn seal(self, typed_action: Option<Option<String>>) -> ViolationDisplayRow {
        let action = typed_action
            .unwrap_or_else(|| self.suggested.expect("checked complete suggested state"));
        ViolationDisplayRow {
            key: self.key.expect("checked complete key"),
            class: self.class.expect("checked complete class"),
            detail: self.detail.expect("checked complete detail"),
            suggested: usable_fragment(action),
        }
    }
}

/// Checked Conflict rows in supplied occurrence order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictBody {
    pub(crate) rows: Vec<ConflictDisplayRow>,
    pub(crate) tx_on: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConflictDisplayRow {
    pub(crate) key: String,
    pub(crate) class: String,
    pub(crate) base: String,
    pub(crate) ours: String,
    pub(crate) theirs: String,
    pub(crate) commit_kind: String,
    pub(crate) commit_seq: u64,
    pub(crate) applicable: bool,
}

/// Checked Violation rows in supplied occurrence order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViolationBody {
    pub(crate) rows: Vec<ViolationDisplayRow>,
    pub(crate) src: Option<String>,
    pub(crate) dst: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ViolationDisplayRow {
    pub(crate) key: String,
    pub(crate) class: String,
    pub(crate) detail: String,
    pub(crate) suggested: Option<String>,
}

/// One resolved Across display group, in supplied ref order.
#[derive(Clone, Debug, PartialEq)]
pub struct AcrossGroup {
    pub id: u64,
    pub name: String,
    pub values: Vec<AcrossValue>,
}

/// One ref and its supplied display value, including any free-text classification.
#[derive(Clone, Debug, PartialEq)]
pub struct AcrossValue {
    pub ref_name: String,
    pub value: Value,
}

/// A sealed ordered Across payload with prepared display leaves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcrossBody {
    groups: Vec<AcrossDisplayGroup>,
}

impl AcrossBody {
    pub(crate) fn groups(&self) -> &[AcrossDisplayGroup] {
        &self.groups
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AcrossDisplayGroup {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) values: Vec<(String, String)>,
}

/// Across uses the bare-token alphabet and byte limit of §5.2.
fn is_across_token(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_./:@#+*?~^%!-".contains(&byte))
}

/// The resolved presentation mode of a Diff result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffMode {
    Ordinary,
    ThreeDot,
    DryPreview,
}

/// The change marker supplied by the resolved result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffChange {
    Added,
    Removed,
    Changed,
}

impl DiffChange {
    pub(crate) fn marker(self) -> char {
        match self {
            Self::Added => '+',
            Self::Removed => '-',
            Self::Changed => '~',
        }
    }
}

/// The named Diff aspect rendered before the change content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffAspect {
    Field,
    Status,
    Exists,
    Body,
    Edge,
}

impl DiffAspect {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Field => "field",
            Self::Status => "status",
            Self::Exists => "exists",
            Self::Body => "body",
            Self::Edge => "edge",
        }
    }
}

/// The optional side supplied for a three-dot row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffSide {
    Ours,
    Theirs,
    Both,
}

impl DiffSide {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Ours => "ours",
            Self::Theirs => "theirs",
            Self::Both => "both",
        }
    }
}

/// Which side carries the resolved dropped-body fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffDropped {
    Before,
    After,
    Both,
}

/// The origin of the row, independently supplied from the envelope view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffOrigin {
    pub seq: u64,
    pub actor: String,
}

/// The typed content of a resolved Diff row.
#[derive(Clone, Debug, PartialEq)]
pub enum DiffContent {
    Values {
        before: Value,
        after: Value,
    },
    Created {
        title: String,
    },
    Deleted {
        title: String,
        reason: String,
        replacement: u64,
    },
    DeletedWithOptionalAnnotations {
        title: String,
        reason: Option<String>,
        replacement: Option<u64>,
    },
    BodyCounts {
        lines: u64,
        added: u64,
        removed: u64,
    },
    BodyDropped(DiffDropped),
    Edge {
        edge_type: String,
        target: u64,
    },
}

/// The resolved facts for one Diff row, before checked display lowering.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffRow {
    pub change: DiffChange,
    pub id: u64,
    pub kind: String,
    pub aspect: DiffAspect,
    pub name: Option<String>,
    pub content: DiffContent,
    pub side: Option<DiffSide>,
    pub origin: Option<DiffOrigin>,
}

/// A sealed ordered Diff payload with prepared display leaves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffBody {
    rows: Vec<DiffDisplayRow>,
}

impl DiffBody {
    pub(crate) fn rows(&self) -> &[DiffDisplayRow] {
        &self.rows
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiffDisplayRow {
    pub(crate) change: DiffChange,
    pub(crate) id: u64,
    pub(crate) kind: String,
    pub(crate) aspect: DiffAspect,
    pub(crate) name: Option<String>,
    pub(crate) content: DiffDisplayContent,
    pub(crate) side: Option<DiffSide>,
    pub(crate) origin: Option<DiffOrigin>,
}

/// Prepared deletion text shared by ordinary Diff and History.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeletionDisplay {
    pub(crate) title: String,
    pub(crate) reason: Option<String>,
    pub(crate) replacement: Option<u64>,
}

impl DeletionDisplay {
    fn new(title: &str, reason: Option<&str>, replacement: Option<u64>) -> Self {
        use crate::value::quote;

        Self {
            title: quote(title),
            reason: reason.map(quote),
            replacement,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DiffDisplayContent {
    Values {
        before: String,
        after: String,
    },
    Created {
        title: String,
    },
    Deleted(DeletionDisplay),
    BodyCounts {
        lines: u64,
        added: u64,
        removed: u64,
    },
    BodyDropped(DiffDropped),
    Edge {
        edge_type: String,
        target: u64,
        added: bool,
    },
}

impl DiffRow {
    fn into_display(self, mode: DiffMode, path: &str) -> LoadResult<DiffDisplayRow> {
        use crate::value::{quote, render_text};

        if self.side.is_some() && mode != DiffMode::ThreeDot {
            return Err(format!("{path}.side: Diff side requires three-dot mode"));
        }
        if self.origin.is_some() && mode == DiffMode::DryPreview {
            return Err(format!("{path}.origin: dry Diff has no origin"));
        }
        let content = match (self.aspect, self.change, self.content) {
            (DiffAspect::Field | DiffAspect::Status, _, DiffContent::Values { before, after }) => {
                DiffDisplayContent::Values {
                    before: display_value_leaf(&before, &format!("{path}.what.before"), "Diff")?,
                    after: display_value_leaf(&after, &format!("{path}.what.after"), "Diff")?,
                }
            }
            (DiffAspect::Exists, DiffChange::Added, DiffContent::Created { title }) => {
                DiffDisplayContent::Created {
                    title: quote(&title),
                }
            }
            (
                DiffAspect::Exists,
                DiffChange::Removed,
                DiffContent::Deleted {
                    title,
                    reason,
                    replacement,
                },
            ) => DiffDisplayContent::Deleted(DeletionDisplay::new(
                &title,
                Some(&reason),
                Some(replacement),
            )),
            (
                DiffAspect::Exists,
                DiffChange::Removed,
                DiffContent::DeletedWithOptionalAnnotations {
                    title,
                    reason,
                    replacement,
                },
            ) => DiffDisplayContent::Deleted(DeletionDisplay::new(
                &title,
                reason.as_deref(),
                replacement,
            )),
            (
                DiffAspect::Body,
                _,
                DiffContent::BodyCounts {
                    lines,
                    added,
                    removed,
                },
            ) => DiffDisplayContent::BodyCounts {
                lines,
                added,
                removed,
            },
            (DiffAspect::Body, _, DiffContent::BodyDropped(dropped)) => {
                DiffDisplayContent::BodyDropped(dropped)
            }
            (DiffAspect::Edge, DiffChange::Changed, DiffContent::Edge { .. }) => {
                return Err(format!("{path}.change: Diff edge must be added or removed"));
            }
            (DiffAspect::Edge, change, DiffContent::Edge { edge_type, target }) => {
                DiffDisplayContent::Edge {
                    edge_type: render_text(&edge_type, false),
                    target,
                    added: change == DiffChange::Added,
                }
            }
            _ => {
                return Err(format!(
                    "{path}.what: Diff content does not match aspect and change"
                ));
            }
        };
        Ok(DiffDisplayRow {
            change: self.change,
            id: self.id,
            kind: render_text(&self.kind, false),
            aspect: self.aspect,
            name: self
                .name
                .filter(|name| name != self.aspect.label())
                .map(|name| render_text(&name, false)),
            content,
            side: self.side,
            origin: self.origin.map(|origin| DiffOrigin {
                seq: origin.seq,
                actor: render_text(&origin.actor, false),
            }),
        })
    }
}

fn display_value_leaf(value: &Value, path: &str, shape: &str) -> LoadResult<String> {
    if !value_is_finite(value) {
        return Err(format!("{path}: non-finite f64 is refused"));
    }
    let text = crate::value::render_value(value);
    if text.contains(['\n', '\r']) {
        return Err(format!(
            "{path}: {shape} value renders an unescaped line ending"
        ));
    }
    Ok(text)
}

fn value_is_finite(value: &Value) -> bool {
    match value {
        Value::F64(number) => number.is_finite(),
        Value::List(items) => items.iter().all(value_is_finite),
        Value::Map(items) => items.iter().all(|(_, value)| value_is_finite(value)),
        _ => true,
    }
}

/// Row-level revision display facts shared by History and Log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryPrefix {
    pub seq: u64,
    pub c8: String,
    pub ref_name: String,
    pub actor: String,
    pub role: String,
    pub at: String,
}

impl HistoryPrefix {
    fn check(&self, path: &str) -> LoadResult<()> {
        if !self.c8.strip_prefix('c').is_some_and(|hex| {
            hex.len() == 8
                && hex
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        }) {
            return Err(format!(
                "{path}.c8: expected c and eight lower-case hex digits"
            ));
        }
        let at = self.at.as_bytes();
        if at.len() != 17
            || !at.iter().enumerate().all(|(index, byte)| match index {
                4 | 7 => *byte == b'-',
                10 => *byte == b'T',
                13 => *byte == b':',
                16 => *byte == b'Z',
                _ => byte.is_ascii_digit(),
            })
        {
            return Err(format!("{path}.at: expected YYYY-MM-DDTHH:MMZ"));
        }
        Ok(())
    }
}

/// One resolved History change. `Deleted` carries both annotations.
/// `DeletedWithOptionalAnnotations` allows either annotation to be absent.
#[derive(Clone, Debug, PartialEq)]
pub enum HistoryContent {
    Values {
        before: Value,
        after: Value,
    },
    Created {
        node_kind: String,
    },
    Deleted {
        title: String,
        reason: String,
        replacement: u64,
    },
    DeletedWithOptionalAnnotations {
        title: String,
        reason: Option<String>,
        replacement: Option<u64>,
    },
    BodyCounts {
        lines: u64,
        added: u64,
        removed: u64,
    },
    BodyDropped,
    Edge {
        edge_type: String,
        target: u64,
    },
}

/// Resolved facts for one History row.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryRow {
    pub prefix: HistoryPrefix,
    pub op: DiffChange,
    pub aspect: DiffAspect,
    pub name: Option<String>,
    pub content: HistoryContent,
    pub message: String,
    pub via: String,
}

/// Resolved facts for one Log row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogRow {
    pub prefix: HistoryPrefix,
    pub kind: String,
    pub message: String,
    pub ops: u64,
}

/// A sealed, ordered payload for the History shape shared by History and Log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryBody {
    rows: HistoryRows,
}

impl HistoryBody {
    pub(crate) fn rows(&self) -> &HistoryRows {
        &self.rows
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HistoryRows {
    History(Vec<HistoryDisplayRow>),
    Log(Vec<LogDisplayRow>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HistoryDisplayRow {
    pub(crate) prefix: HistoryPrefix,
    pub(crate) op: DiffChange,
    pub(crate) aspect: DiffAspect,
    pub(crate) name: Option<String>,
    pub(crate) content: HistoryDisplayContent,
    pub(crate) message: String,
    pub(crate) via: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HistoryDisplayContent {
    Values {
        before: String,
        after: String,
    },
    Created {
        node_kind: String,
    },
    Deleted(DeletionDisplay),
    BodyCounts {
        lines: u64,
        added: u64,
        removed: u64,
    },
    BodyDropped,
    Edge {
        edge_type: String,
        target: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LogDisplayRow {
    pub(crate) prefix: HistoryPrefix,
    pub(crate) kind: String,
    pub(crate) message: String,
    pub(crate) ops: u64,
}

impl HistoryRow {
    fn into_display(self, path: &str) -> LoadResult<HistoryDisplayRow> {
        use crate::value::{quote, render_text};

        self.prefix.check(path)?;
        if self.via.is_empty() || self.via.chars().any(char::is_control) {
            return Err(format!(
                "{path}.via: expected nonempty display text without controls"
            ));
        }
        let content = match (self.aspect, self.op, self.content) {
            (
                DiffAspect::Field | DiffAspect::Status,
                _,
                HistoryContent::Values {
                    mut before,
                    mut after,
                },
            ) => {
                if self.aspect == DiffAspect::Field
                    && self.name.as_deref().is_some_and(history_free_text_field)
                {
                    for operand in [&mut before, &mut after] {
                        if let Value::Text { free, .. } = operand {
                            *free = true;
                        }
                    }
                }
                HistoryDisplayContent::Values {
                    before: display_value_leaf(&before, &format!("{path}.what.before"), "History")?,
                    after: display_value_leaf(&after, &format!("{path}.what.after"), "History")?,
                }
            }
            (DiffAspect::Exists, DiffChange::Added, HistoryContent::Created { node_kind }) => {
                HistoryDisplayContent::Created {
                    node_kind: render_text(&node_kind, false),
                }
            }
            (
                DiffAspect::Exists,
                DiffChange::Removed,
                HistoryContent::Deleted {
                    title,
                    reason,
                    replacement,
                },
            ) => HistoryDisplayContent::Deleted(DeletionDisplay::new(
                &title,
                Some(&reason),
                Some(replacement),
            )),
            (
                DiffAspect::Exists,
                DiffChange::Removed,
                HistoryContent::DeletedWithOptionalAnnotations {
                    title,
                    reason,
                    replacement,
                },
            ) => HistoryDisplayContent::Deleted(DeletionDisplay::new(
                &title,
                reason.as_deref(),
                replacement,
            )),
            (
                DiffAspect::Body,
                _,
                HistoryContent::BodyCounts {
                    lines,
                    added,
                    removed,
                },
            ) => HistoryDisplayContent::BodyCounts {
                lines,
                added,
                removed,
            },
            (DiffAspect::Body, _, HistoryContent::BodyDropped) => {
                HistoryDisplayContent::BodyDropped
            }
            (
                DiffAspect::Edge,
                DiffChange::Added | DiffChange::Removed,
                HistoryContent::Edge { edge_type, target },
            ) => HistoryDisplayContent::Edge {
                edge_type: render_text(&edge_type, false),
                target,
            },
            _ => {
                return Err(format!(
                    "{path}.what: History content does not match aspect and operation"
                ));
            }
        };
        Ok(HistoryDisplayRow {
            prefix: self.prefix,
            op: self.op,
            aspect: self.aspect,
            name: self
                .name
                .filter(|name| name != self.aspect.label())
                .map(|name| render_text(&name, false)),
            content,
            message: quote(&self.message),
            via: self.via,
        })
    }
}

fn history_free_text_field(name: &str) -> bool {
    name.ends_with("_quote")
        || matches!(
            name,
            "title"
                | "abstract"
                | "body"
                | "text"
                | "message"
                | "summary"
                | "reason"
                | "failure_scenario"
                | "answer"
        )
}

impl LogRow {
    fn into_display(self, path: &str) -> LoadResult<LogDisplayRow> {
        self.prefix.check(path)?;
        if !matches!(
            self.kind.as_str(),
            "ordinary" | "merge" | "sync" | "revert" | "cherry-pick" | "checkpoint"
        ) {
            return Err(format!("{path}.kind: expected an F06 commit kind"));
        }
        Ok(LogDisplayRow {
            prefix: self.prefix,
            kind: self.kind,
            message: crate::value::quote(&self.message),
            ops: self.ops,
        })
    }
}

/// One supplied blocker and its already-resolved display extras.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockerRow {
    pub node: NodeRow,
    pub depth: i64,
    pub via: Option<Value>,
    pub reason: BlockerReason,
    pub flagged: bool,
    pub elsewhere_ref: Option<String>,
}

/// The closed display label for a Blockers result row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockerReason {
    Direct,
    Inherited,
}

impl BlockerReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Inherited => "inherited",
        }
    }
}

/// Checked named Blockers rows, without a generic table projection.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockersBody {
    rows: Vec<BlockerDisplayRow>,
}

// Checked nodes have empty extras, and the separate via field stores only a node identifier and
// deletion marker. No non-reflexive Value reaches this payload.
impl Eq for BlockersBody {}

impl BlockersBody {
    pub(crate) fn rows(&self) -> &[BlockerDisplayRow] {
        &self.rows
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BlockerDisplayRow {
    pub(crate) node: NodeRow,
    pub(crate) depth: i64,
    via: Option<BlockerVia>,
    pub(crate) reason: BlockerReason,
    pub(crate) flagged: bool,
    pub(crate) elsewhere_ref: Option<String>,
}

impl BlockerDisplayRow {
    pub(crate) fn via(&self) -> Option<Value> {
        self.via.map(|via| Value::Node {
            id: via.id,
            deleted: via.deleted,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlockerVia {
    id: u64,
    deleted: bool,
}

/// One supplied ordinary node result row for Changes or Delta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeRow {
    pub seq: i64,
    pub reference: String,
    pub id: u64,
    pub op: String,
    pub aspect: String,
    pub name: Option<String>,
    pub actor: String,
}

/// The ordered display facts for the Changes shape, without a generic table projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangesBody {
    rows: Vec<ChangeRow>,
}

impl ChangesBody {
    pub(crate) fn rows(&self) -> &[ChangeRow] {
        &self.rows
    }
}

/// The producer of a resolved Links reference result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinksSource {
    Standalone,
    NamedBroken,
    NoTreeVerb,
}

/// The handle already selected for the formatted row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinksHandle {
    File(u64),
    Anchor(u64),
}

impl std::fmt::Display for LinksHandle {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File(id) => write!(out, "#{id}"),
            Self::Anchor(id) => write!(out, "a{id}"),
        }
    }
}

/// Supplied facts for a file-level ambiguous marker with principal detail 27.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NormalizationCollisionMarker {
    file_id: u32,
}

impl NormalizationCollisionMarker {
    /// Accepts the resolved file's ID if it is in the allocatable node ID range (F08 §2.1).
    pub fn new(file_id: u32) -> Option<Self> {
        (1..u32::MAX).contains(&file_id).then_some(Self { file_id })
    }

    pub(crate) fn handle(self) -> LinksHandle {
        LinksHandle::File(u64::from(self.file_id))
    }
}

/// A combined, resolved Links state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinksState {
    Ok,
    MovedAuto,
    MovedNeedsConfirm,
    Ambiguous,
    Deleted,
    Replaced,
    StaleAnchor,
    Missing,
    AbsentInTree,
    Pending,
    Planned,
    Unverified,
}

impl LinksState {
    const ALL: [Self; 12] = [
        Self::Ok,
        Self::MovedAuto,
        Self::MovedNeedsConfirm,
        Self::Ambiguous,
        Self::Deleted,
        Self::Replaced,
        Self::StaleAnchor,
        Self::Missing,
        Self::AbsentInTree,
        Self::Pending,
        Self::Planned,
        Self::Unverified,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::MovedAuto => "moved-auto",
            Self::MovedNeedsConfirm => "moved-needs-confirm",
            Self::Ambiguous => "ambiguous",
            Self::Deleted => "deleted",
            Self::Replaced => "replaced",
            Self::StaleAnchor => "stale-anchor",
            Self::Missing => "missing",
            Self::AbsentInTree => "absent-in-tree",
            Self::Pending => "pending",
            Self::Planned => "planned",
            Self::Unverified => "unverified",
        }
    }
}

/// A numbered F18 detail part with spelling already supplied by the producer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinksPart {
    pub code: u64,
    pub text: String,
}

/// A producer-selected action in the closed reference-text vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinksAction {
    Evidence,
    Sync,
    ConfirmFile { id: u64 },
}

/// Resolved producer facts before path spelling and admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinksRow {
    pub handle: LinksHandle,
    pub state: LinksState,
    pub path: String,
    pub resolved_path: Option<String>,
    pub parts: Vec<LinksPart>,
    pub action: Option<LinksAction>,
}

/// The checked, ordered Links display rows, without a generic table projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinksBody {
    rows: Vec<LinksDisplayRow>,
}

impl LinksBody {
    pub(crate) fn rows(&self) -> &[LinksDisplayRow] {
        &self.rows
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinksDisplayRow {
    pub(crate) handle: LinksHandle,
    pub(crate) state: LinksState,
    pub(crate) path: String,
    pub(crate) now: Option<String>,
    pub(crate) parts: Vec<LinksPart>,
    pub(crate) action: Option<LinksAction>,
}

impl LinksRow {
    fn check(&self, source: LinksSource, index: usize) -> LoadResult<()> {
        let path = format!("input.body.rows[{index}].link");
        let anchor = matches!(self.handle, LinksHandle::Anchor(_));
        if source != LinksSource::Standalone && !anchor {
            return Err(format!(
                "{path}.handle.kind: this source requires an anchor"
            ));
        }
        if source == LinksSource::NamedBroken && self.state == LinksState::Ok {
            return Err(format!("{path}.state: named broken links cannot be ok"));
        }
        if self.state == LinksState::StaleAnchor && !anchor {
            return Err(format!("{path}.state: stale-anchor requires an anchor"));
        }
        if source == LinksSource::NoTreeVerb && self.state != LinksState::Unverified {
            return Err(format!(
                "{path}.state: the no-tree witness requires unverified"
            ));
        }
        for (part_index, part) in self.parts.iter().enumerate() {
            let code = part.code;
            if code == 67 && !anchor {
                return Err(format!(
                    "{path}.parts[{part_index}].code: part 67 requires an anchor"
                ));
            }
            if (code == 56 && source != LinksSource::NoTreeVerb)
                || (source == LinksSource::NoTreeVerb && part_index == 0 && code != 56)
            {
                return Err(format!(
                    "{path}.parts[{part_index}].code: part 56 is reserved for the no-tree witness"
                ));
            }
            if part.text.is_empty() || part.text.chars().any(|ch| ch.is_ascii_control()) {
                return Err(format!(
                    "{path}.parts[{part_index}].text: expected nonempty single-line detail"
                ));
            }
            if let Some(expected) = unverified_detail(code)
                && part.text != expected
            {
                return Err(format!(
                    "{path}.parts[{part_index}].text: expected the fixed unverified detail"
                ));
            }
        }
        check_links_part_order(self.state, &self.parts, &path)
    }

    fn into_display(self) -> LinksDisplayRow {
        let spell = |text| render_value(&Value::Text { text, free: false });
        let now = self
            .resolved_path
            .filter(|path| path != &self.path)
            .map(spell);
        LinksDisplayRow {
            handle: self.handle,
            state: self.state,
            path: spell(self.path),
            now,
            parts: self.parts,
            action: self.action,
        }
    }
}

fn unverified_detail(code: u64) -> Option<&'static str> {
    Some(match code {
        53 => "budget",
        54 => "cloud-only",
        55 => "commit not in this repository",
        56 => "no tree",
        57 => "git: moirai links sync | moirai check",
        58 => "size",
        59 => "unreadable",
        60 => "unmapped root",
        61 => "oid algorithm differs",
        _ => return None,
    })
}

fn check_links_part_order(state: LinksState, parts: &[LinksPart], path: &str) -> LoadResult<()> {
    use LinksState as State;
    use PartSlot::{Optional, Required};
    // F18 §4.7: slots list the admissible range, in display order.
    enum PartSlot {
        Optional(u64, u64),
        Required(u64, u64),
    }
    let slots: &[PartSlot] = match state {
        State::Ok => &[
            Optional(1, 1),
            Optional(2, 3),
            Optional(4, 4),
            Optional(67, 67),
        ],
        State::MovedAuto => &[
            Required(5, 5),
            Required(6, 9),
            Optional(4, 4),
            Optional(67, 67),
        ],
        State::MovedNeedsConfirm => &[Required(10, 21)],
        State::Ambiguous => &[Required(22, 29)],
        State::Deleted => &[Required(30, 31), Optional(32, 32), Optional(33, 33)],
        State::Replaced => &[Required(34, 34), Optional(35, 35)],
        State::StaleAnchor => &[Required(62, 65), Optional(66, 67)],
        State::Missing => &[Optional(36, 36), Required(37, 45), Required(46, 46)],
        State::AbsentInTree => &[Required(47, 48), Optional(49, 49)],
        State::Pending => &[Required(50, 50), Optional(51, 51)],
        State::Planned => &[Optional(52, 52)],
        State::Unverified => &[Required(53, 61), Optional(67, 67)],
    };
    let mut index = 0;
    let invalid = |index| {
        format!(
            "{path}.parts[{index}].code: unexpected or missing detail part for {state}",
            state = state.as_str()
        )
    };
    for slot in slots {
        let (Optional(first, last) | Required(first, last)) = slot;
        if parts
            .get(index)
            .is_some_and(|part| (*first..=*last).contains(&part.code))
        {
            index += 1;
        } else if matches!(slot, Required(_, _)) {
            return Err(invalid(index));
        }
    }
    if !matches!(state, State::Deleted | State::Planned)
        && parts.get(index).is_some_and(|part| part.code == 68)
    {
        index += 1;
        if parts.get(index).is_none_or(|part| part.code != 69) {
            return Err(invalid(index));
        }
        index += 1;
    }
    if index != parts.len() {
        return Err(invalid(index));
    }
    Ok(())
}

/// A checked Loop table. Its last row also supplies the result's round and blocking count.
#[derive(Clone, Debug, PartialEq)]
pub struct LoopTable {
    columns: Vec<String>,
    rows: Vec<Row>,
}

// Checked Loop tables contain only integer cells, for which equality is reflexive.
impl Eq for LoopTable {}

impl LoopTable {
    pub(crate) fn table(&self) -> (&[String], &[Row]) {
        (&self.columns, &self.rows)
    }

    pub(crate) fn final_round_and_blocking(&self) -> (i64, i64) {
        let Some(Row::Cells(cells)) = self.rows.last() else {
            unreachable!("a Loop table has a final cell row");
        };
        let [Value::Int(round), _, _, _, Value::Int(blocking)] = cells.as_slice() else {
            unreachable!("a Loop cell row has five integers");
        };
        (*round, *blocking)
    }
}

/// One row: a node line's fields, a table row's cells or a detail row.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Node(Box<NodeRow>),
    Cells(Vec<Value>),
    Detail(Box<DetailRow>),
}

/// One present field of a detail row: its name, its [F08 §8.4.2] storage code, its `decl` and its value. The
/// input states the code and the `decl` because §5.6's order is the chapter's rule and not a fact of the input.
#[derive(Clone, Debug, PartialEq)]
pub struct DetailField {
    pub name: String,
    pub code: u8,
    pub decl: u64,
    pub value: Value,
}

/// A detail row of §5.6: the node line's fields, the fields that print as detail lines and the body of §5.16.
#[derive(Clone, Debug, PartialEq)]
pub struct DetailRow {
    pub node: NodeRow,
    pub fields: Vec<DetailField>,
    pub body: Option<DetailBody>,
}

/// The body of a detail row: the fence's `<id>`, `<actor>` and `<seq>`, and either the body bytes or the
/// reason the owner dropped them. Both states carry the three facts; only the bytes are withheld.
#[derive(Clone, Debug, PartialEq)]
pub struct DetailBody {
    pub id: String,
    pub actor: String,
    pub rev: u64,
    pub text: Option<String>,
    pub dropped: Option<DropReason>,
}

/// Why the owner dropped a body's bytes (`docs/spec/lq/envelope.md:310-311`, [F06 §8.1] DB-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    Secret,
    Private,
    Other,
}

/// The fields of a node line, in the order the line prints them.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeRow {
    pub id: u64,
    pub kind: String,
    pub status: String,
    pub priority: Option<u64>,
    pub severity: Option<String>,
    pub f_kind: Option<String>,
    pub round: Option<u64>,
    pub local_id: Option<String>,
    pub criticality: Option<String>,
    pub authority: Option<String>,
    pub title: String,
    pub keys: Vec<(String, String)>,
    pub extras: Vec<(String, Value)>,
    pub flags: Vec<Flag>,
    pub tombstone: Option<Tombstone>,
    pub depth: u64,
}

/// A node line's flag, in the order the line prints them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    Blocked,
    Suspect,
    Conflicted,
    DeletedElsewhere,
    SettledElsewhere,
}

/// The tombstone clause of a node line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tombstone {
    pub seq: u64,
    pub c8: String,
    pub actor: String,
    pub reason: String,
    pub replacement: Option<String>,
}

/// A value of §5.2; durations are signed millisecond counts.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Node {
        id: u64,
        deleted: bool,
    },
    Edge {
        src: String,
        kind: String,
        dst: String,
        flagged: bool,
    },
    AtEdge {
        src: String,
        anchor_id: String,
        anchor_kind: String,
    },
    Int(i64),
    Duration(i64),
    F64(f64),
    Bool(bool),
    Absent,
    Enum(String),
    Priority(u64),
    Revision(u64),
    Commit(String),
    Timestamp(String),
    Text {
        text: String,
        free: bool,
    },
    List(Vec<Value>),
    Map(Vec<(String, Value)>),
}

/// The footer block's facts: the facts of the two renderer diagnostics and the foreign diagnostics.
#[derive(Clone, Debug, PartialEq)]
pub struct Footer {
    pub live_page: bool,
    pub duplicate_rows: u64,
    pub bodies_dropped: bool,
    pub diagnostics: Vec<Diagnostic>,
}

/// The class of a footer diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagClass {
    Warning,
    Notice,
    Config,
}

/// One occurrence of a foreign diagnostic; the renderer authors the text of no code but W06 and N09.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub class: DiagClass,
    pub message: String,
    pub detail: Vec<String>,
    pub count: Option<u64>,
}

/// Whether a code's text carries a count.
pub fn is_counted_code(code: &str) -> bool {
    COUNTED_CODES.contains(&code)
}

/// The text of one printed diagnostic: the class prefix, the message with the summed count substituted for
/// `<n>`, and the detail lines with the class's continuation indent, each line ended by LF.
pub fn diagnostic_text(diagnostic: &Diagnostic) -> String {
    let code = &diagnostic.code;
    let prefix = format!("{code}: ");
    let indent = " ".repeat(prefix.len());
    let message = match diagnostic.count {
        Some(count) => diagnostic.message.replace("<n>", &count.to_string()),
        None => diagnostic.message.clone(),
    };
    let mut text = prefix;
    text.push_str(&message);
    text.push('\n');
    for line in &diagnostic.detail {
        text.push_str(&indent);
        text.push_str(line);
        text.push('\n');
    }
    text
}

/// The printed diagnostics of a footer: once per code, in the order of first appearance, with the first
/// occurrence's values and the counts summed; two occurrences that disagree on `count` are refused.
pub fn printed_diagnostics(diagnostics: &[Diagnostic]) -> LoadResult<Vec<Diagnostic>> {
    let mut printed: Vec<Diagnostic> = Vec::new();
    for diagnostic in diagnostics {
        let mut seen = false;
        for first in &mut printed {
            if first.code == diagnostic.code {
                seen = true;
                match (first.count, diagnostic.count) {
                    (Some(total), Some(count)) => first.count = Some(total + count),
                    (None, None) => {}
                    _ => {
                        let code = &diagnostic.code;
                        let reason = "two occurrences disagree on count";
                        return Err(format!("diagnostic {code}: {reason}"));
                    }
                }
            }
        }
        if !seen {
            printed.push(diagnostic.clone());
        }
    }
    Ok(printed)
}

/// Loads one input from JSON text.
pub fn load(text: &str) -> LoadResult<Input> {
    let value: Json = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => return Err(format!("input: invalid JSON: {error}")),
    };
    load_value(&value)
}

/// Loads one input from a parsed JSON value.
pub fn load_value(value: &Json) -> LoadResult<Input> {
    let root = object(value, "input")?;
    check_keys(&root, ROOT_KEYS, "input")?;
    let header = load_header(req_object(&root, "header", "input")?)?;
    let reads = load_reads(req_array(&root, "reads", "input")?)?;
    let body = load_body(req_object(&root, "body", "input")?)?;
    let footer = load_footer(req_object(&root, "footer", "input")?)?;
    check_bodies_dropped(&body, &footer)?;
    Ok(Input {
        header,
        reads,
        body,
        footer,
    })
}

fn required(path: &str, key: &str, expected: &str) -> LoadError {
    format!("{path}: required field `{key}` must be {expected}")
}

fn mistyped(path: &str, key: &str, expected: &str) -> LoadError {
    format!("{path}: field `{key}` must be {expected} or null")
}

fn check_keys(o: &Fields, allowed: &[&str], path: &str) -> LoadResult<()> {
    for key in o.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("{path}: unknown key `{key}`"));
        }
    }
    Ok(())
}

fn object(value: &Json, path: &str) -> LoadResult<Fields> {
    match value {
        Json::Object(map) => Ok(map.clone()),
        _ => Err(format!("{path}: must be an object")),
    }
}

fn req_object(o: &Fields, key: &str, path: &str) -> LoadResult<Fields> {
    match o.get(key) {
        Some(value) => object(value, &format!("{path}.{key}")),
        None => Err(required(path, key, "an object")),
    }
}

fn req_array(o: &Fields, key: &str, path: &str) -> LoadResult<Vec<Json>> {
    match o.get(key) {
        Some(Json::Array(items)) => Ok(items.clone()),
        _ => Err(required(path, key, "an array")),
    }
}

fn req_string(o: &Fields, key: &str, path: &str) -> LoadResult<String> {
    match o.get(key).and_then(Json::as_str) {
        Some(text) => Ok(text.to_string()),
        None => Err(required(path, key, "a string")),
    }
}

fn opt_string(o: &Fields, key: &str, path: &str) -> LoadResult<Option<String>> {
    let present = o.get(key);
    if present.is_none_or(Json::is_null) {
        return Ok(None);
    }
    match present.and_then(Json::as_str) {
        Some(text) => Ok(Some(text.to_string())),
        None => Err(mistyped(path, key, "a string")),
    }
}

fn req_u64(o: &Fields, key: &str, path: &str) -> LoadResult<u64> {
    match o.get(key).and_then(Json::as_u64) {
        Some(count) => Ok(count),
        None => Err(required(path, key, "a non-negative integer")),
    }
}

fn opt_u64(o: &Fields, key: &str, path: &str) -> LoadResult<Option<u64>> {
    let present = o.get(key);
    if present.is_none_or(Json::is_null) {
        return Ok(None);
    }
    match present.and_then(Json::as_u64) {
        Some(count) => Ok(Some(count)),
        None => Err(mistyped(path, key, "a non-negative integer")),
    }
}

fn req_i64(o: &Fields, key: &str, path: &str) -> LoadResult<i64> {
    match o.get(key).and_then(Json::as_i64) {
        Some(number) => Ok(number),
        None => Err(required(path, key, "an integer")),
    }
}

fn req_bool(o: &Fields, key: &str, path: &str) -> LoadResult<bool> {
    match o.get(key).and_then(Json::as_bool) {
        Some(flag) => Ok(flag),
        None => Err(required(path, key, "a boolean")),
    }
}

fn req_string_array(o: &Fields, key: &str, path: &str) -> LoadResult<Vec<String>> {
    let items = req_array(o, key, path)?;
    let mut out: Vec<String> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item.as_str() {
            Some(text) => out.push(text.to_string()),
            None => return Err(format!("{path}.{key}[{index}]: must be a string")),
        }
    }
    Ok(out)
}

fn load_header(o: Fields) -> LoadResult<Header> {
    let path = "input.header";
    check_keys(&o, HEADER_KEYS, path)?;
    let branch = req_string(&o, "branch", path)?;
    let rev = load_rev(req_object(&o, "rev", path)?)?;
    let view = load_view(&o, path)?;
    let descriptor = load_descriptor(&o, path)?;
    let rows = req_u64(&o, "rows", path)?;
    let recompute = load_recompute(&o, path)?;
    let schema = opt_u64(&o, "schema", path)?;
    let behind = opt_u64(&o, "behind", path)?;
    Ok(Header {
        branch,
        rev,
        view,
        descriptor,
        rows,
        files: Files::Fileless,
        recompute,
        schema,
        behind,
    })
}

fn load_rev(o: Fields) -> LoadResult<Rev> {
    let path = "input.header.rev";
    let kind = req_string(&o, "kind", path)?;
    match kind.as_str() {
        "seq" => {
            check_keys(&o, &["kind", "seq"], path)?;
            Ok(Rev::Seq(req_u64(&o, "seq", path)?))
        }
        "composite" => {
            check_keys(&o, &["kind", "parts", "ops"], path)?;
            let items = req_array(&o, "parts", path)?;
            let mut parts: Vec<RevPart> = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let item_path = format!("{path}.parts[{index}]");
                parts.push(load_rev_part(object(item, &item_path)?)?);
            }
            let items = req_array(&o, "ops", path)?;
            let mut ops: Vec<SetOp> = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let item_path = format!("{path}.ops[{index}]");
                ops.push(load_set_op(item, &item_path)?);
            }
            Ok(Rev::Composite { parts, ops })
        }
        other => Err(format!("{path}: unknown kind `{other}`")),
    }
}

fn load_rev_part(o: Fields) -> LoadResult<RevPart> {
    let path = "input.header.rev.parts[]";
    check_keys(&o, &["revspec", "seq", "as_of"], path)?;
    let revspec = opt_string(&o, "revspec", path)?;
    let seq = req_u64(&o, "seq", path)?;
    let as_of = req_bool(&o, "as_of", path)?;
    Ok(RevPart {
        revspec,
        seq,
        as_of,
    })
}

fn load_set_op(value: &Json, path: &str) -> LoadResult<SetOp> {
    match value.as_str() {
        Some("UNION") => Ok(SetOp::Union),
        Some("UNION ALL") => Ok(SetOp::UnionAll),
        Some("EXCEPT") => Ok(SetOp::Except),
        Some("INTERSECT") => Ok(SetOp::Intersect),
        _ => Err(format!("{path}: must be a written set operator")),
    }
}

fn load_view(o: &Fields, path: &str) -> LoadResult<Option<View>> {
    match o.get("view") {
        None | Some(Json::Null) => Ok(None),
        Some(value) => {
            let view_path = format!("{path}.view");
            let view = object(value, &view_path)?;
            let kind = req_string(&view, "kind", &view_path)?;
            let out = match kind.as_str() {
                "as-of" => {
                    check_keys(&view, &["kind", "revspec"], &view_path)?;
                    let revspec = req_string(&view, "revspec", &view_path)?;
                    View::AsOf { revspec }
                }
                "staged" => {
                    check_keys(&view, &["kind"], &view_path)?;
                    View::Staged
                }
                "live" => {
                    check_keys(&view, &["kind"], &view_path)?;
                    View::Live
                }
                other => return Err(format!("{view_path}: unknown kind `{other}`")),
            };
            Ok(Some(out))
        }
    }
}

fn load_descriptor(o: &Fields, path: &str) -> LoadResult<Option<Descriptor>> {
    match o.get("descriptor") {
        None | Some(Json::Null) => Ok(None),
        Some(value) => {
            let dpath = format!("{path}.descriptor");
            let d = object(value, &dpath)?;
            let kind = req_string(&d, "kind", &dpath)?;
            let out = match kind.as_str() {
                "across" => {
                    check_keys(&d, &["kind", "pairs"], &dpath)?;
                    let items = req_array(&d, "pairs", &dpath)?;
                    let mut pairs: Vec<(String, String)> = Vec::new();
                    for (index, item) in items.iter().enumerate() {
                        let item_path = format!("{dpath}.pairs[{index}]");
                        let pair = object(item, &item_path)?;
                        check_keys(&pair, &["ref", "c8"], &item_path)?;
                        let name = req_string(&pair, "ref", &item_path)?;
                        let c8 = req_string(&pair, "c8", &item_path)?;
                        pairs.push((name, c8));
                    }
                    Descriptor::Across { pairs }
                }
                "diff" => {
                    check_keys(&d, &["kind", "range", "lca"], &dpath)?;
                    let range = req_string(&d, "range", &dpath)?;
                    let lca = match d.get("lca") {
                        None | Some(Json::Null) => None,
                        Some(value) => {
                            let lpath = format!("{dpath}.lca");
                            let l = object(value, &lpath)?;
                            check_keys(&l, &["seq", "c8"], &lpath)?;
                            let seq = req_u64(&l, "seq", &lpath)?;
                            let c8 = req_string(&l, "c8", &lpath)?;
                            Some(Lca { seq, c8 })
                        }
                    };
                    Descriptor::Diff { range, lca }
                }
                other => return Err(format!("{dpath}: unknown kind `{other}`")),
            };
            Ok(Some(out))
        }
    }
}

fn load_recompute(o: &Fields, path: &str) -> LoadResult<Option<Recompute>> {
    match o.get("recompute") {
        None | Some(Json::Null) => Ok(None),
        Some(value) => {
            let rpath = format!("{path}.recompute");
            let r = object(value, &rpath)?;
            check_keys(&r, &["kind", "nodes", "ops"], &rpath)?;
            let kind = req_string(&r, "kind", &rpath)?;
            let nodes = req_u64(&r, "nodes", &rpath)?;
            let ops = req_u64(&r, "ops", &rpath)?;
            match kind.as_str() {
                "reverse-applied" => Ok(Some(Recompute::ReverseApplied { nodes, ops })),
                "replayed" => Ok(Some(Recompute::Replayed { nodes, ops })),
                other => Err(format!("{rpath}: unknown kind `{other}`")),
            }
        }
    }
}

fn load_reads(items: Vec<Json>) -> LoadResult<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item.as_str() {
            Some(text) => out.push(text.to_string()),
            None => return Err(format!("input.reads[{index}]: must be a string")),
        }
    }
    Ok(out)
}

fn load_body(o: Fields) -> LoadResult<Body> {
    let path = "input.body";
    if let Some(kind) = o
        .get("shape")
        .and_then(Json::as_str)
        .and_then(NamedDisplayKind::from_wire)
    {
        return load_named_display_body(&o, kind, path);
    }
    if o.get("shape").and_then(Json::as_str) == Some("links") {
        return load_links_body(&o, path);
    }
    if o.get("shape").and_then(Json::as_str) == Some("diff") {
        return load_diff_body(&o, path);
    }
    check_keys(&o, &["shape", "columns", "rows"], path)?;
    let shape = match req_string(&o, "shape", path)?.as_str() {
        "node" => Some(Shape::Node),
        "node-with-extras" => Some(Shape::NodeWithExtras),
        "table" => Some(Shape::Table),
        "tree" => Some(Shape::Tree),
        "detail" => Some(Shape::Detail),
        "loop" => None,
        "across" => return load_across_body(&o, path),
        "changes" => return load_changes_body(&o, path),
        "blockers" => return load_blockers_body(&o, path),
        "history" => {
            return Body::history_result(load_history_rows(&o, path, "history", load_history_row)?);
        }
        "log" => return Body::log_result(load_history_rows(&o, path, "log", load_log_row)?),
        other => return Err(format!("{path}: unknown shape `{other}`")),
    };
    let columns = req_string_array(&o, "columns", path)?;
    let items = req_array(&o, "rows", path)?;
    let mut rows: Vec<Row> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{path}.rows[{index}]");
        rows.push(load_row(item, &item_path)?);
    }
    match shape {
        Some(shape) => Ok(Body {
            shape,
            columns,
            rows,
        }),
        None => Body::loop_result(columns, rows),
    }
}

fn load_named_display_body(o: &Fields, kind: NamedDisplayKind, path: &str) -> LoadResult<Body> {
    check_keys(o, &["shape", "columns", "rows", "context"], path)?;
    let context = load_named_context(o.get("context"), &format!("{path}.context"))?;
    let columns = req_string_array(o, "columns", path)?;
    let occurrences = req_array(o, "rows", path)?
        .iter()
        .enumerate()
        .map(|(index, item)| load_named_occurrence(item, &format!("{path}.rows[{index}]")))
        .collect::<LoadResult<_>>()?;
    Body::named_display_result(kind, columns, occurrences, context)
}

fn load_named_occurrence(value: &Json, path: &str) -> LoadResult<NamedDisplayOccurrence> {
    let row = object(value, path)?;
    check_keys(&row, &["cells", "display"], path)?;
    let cells = req_array(&row, "cells", path)?
        .iter()
        .enumerate()
        .map(|(index, cell)| load_value_cell(cell, &format!("{path}.cells[{index}]")))
        .collect::<LoadResult<_>>()?;
    let display = load_named_facts(row.get("display"), &format!("{path}.display"))?;
    Ok(NamedDisplayOccurrence { cells, display })
}

fn load_named_carrier(
    value: Option<&Json>,
    path: &str,
) -> LoadResult<Option<(NamedDisplayKind, Fields)>> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let carrier = object(value, path)?;
    let tag = req_string(&carrier, "shape", path)?;
    let kind = NamedDisplayKind::from_wire(&tag)
        .ok_or_else(|| format!("{path}.shape: expected conflict or violation"))?;
    Ok(Some((kind, carrier)))
}

fn load_named_context(value: Option<&Json>, path: &str) -> LoadResult<Option<NamedDisplayContext>> {
    let Some((kind, carrier)) = load_named_carrier(value, path)? else {
        return Ok(None);
    };
    let context = match kind {
        NamedDisplayKind::Conflict => {
            check_keys(&carrier, &["shape", "bound_rows", "tx_on"], path)?;
            NamedDisplayContext::Conflict {
                bound_rows: opt_u64(&carrier, "bound_rows", path)?,
                tx_on: opt_string(&carrier, "tx_on", path)?,
            }
        }
        NamedDisplayKind::Violation => {
            check_keys(&carrier, &["shape", "bound_rows", "src", "dst"], path)?;
            NamedDisplayContext::Violation {
                bound_rows: opt_u64(&carrier, "bound_rows", path)?,
                src: opt_string(&carrier, "src", path)?,
                dst: opt_string(&carrier, "dst", path)?,
            }
        }
    };
    Ok(Some(context))
}

fn load_named_facts(value: Option<&Json>, path: &str) -> LoadResult<Option<NamedDisplayFacts>> {
    let Some((kind, carrier)) = load_named_carrier(value, path)? else {
        return Ok(None);
    };
    let facts = match kind {
        NamedDisplayKind::Conflict => {
            check_keys(
                &carrier,
                &[
                    "shape",
                    "key",
                    "class",
                    "base",
                    "ours",
                    "theirs",
                    "commit_kind",
                    "commit_seq",
                    "applicable",
                ],
                path,
            )?;
            let operand = |key| {
                carrier
                    .get(key)
                    .filter(|value| !value.is_null())
                    .map(|value| load_value_cell(value, &format!("{path}.{key}")))
                    .transpose()
            };
            let applicable = carrier
                .get("applicable")
                .filter(|value| !value.is_null())
                .map(|value| {
                    value
                        .as_bool()
                        .ok_or_else(|| mistyped(path, "applicable", "a boolean"))
                })
                .transpose()?;
            NamedDisplayFacts::Conflict(Box::new(ConflictFacts {
                key: opt_string(&carrier, "key", path)?,
                class: opt_string(&carrier, "class", path)?,
                base: operand("base")?,
                ours: operand("ours")?,
                theirs: operand("theirs")?,
                commit_kind: opt_string(&carrier, "commit_kind", path)?,
                commit_seq: opt_u64(&carrier, "commit_seq", path)?,
                applicable,
            }))
        }
        NamedDisplayKind::Violation => {
            check_keys(
                &carrier,
                &["shape", "key", "class", "detail", "suggested"],
                path,
            )?;
            NamedDisplayFacts::Violation(ViolationFacts {
                key: opt_string(&carrier, "key", path)?,
                class: opt_string(&carrier, "class", path)?,
                detail: opt_string(&carrier, "detail", path)?,
                suggested: carrier
                    .contains_key("suggested")
                    .then(|| opt_string(&carrier, "suggested", path))
                    .transpose()?,
            })
        }
    };
    Ok(Some(facts))
}

fn load_across_body(o: &Fields, path: &str) -> LoadResult<Body> {
    if !req_array(o, "columns", path)?.is_empty() {
        return Err(format!(
            "{path}.columns: Across has no generic table columns"
        ));
    }
    let rows = req_array(o, "rows", path)?;
    let mut groups = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let path = format!("{path}.rows[{index}]");
        let row = object(row, &path)?;
        check_keys(&row, &["across"], &path)?;
        let group = req_object(&row, "across", &path)?;
        let path = format!("{path}.across");
        check_keys(&group, &["id", "name", "values"], &path)?;
        let id = req_u64(&group, "id", &path)?;
        let name = req_string(&group, "name", &path)?;
        let items = req_array(&group, "values", &path)?;
        let mut values = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let path = format!("{path}.values[{index}]");
            let entry = object(item, &path)?;
            check_keys(&entry, &["ref", "value"], &path)?;
            let ref_name = req_string(&entry, "ref", &path)?;
            let value = entry
                .get("value")
                .ok_or_else(|| format!("{path}: required field `value` is missing"))?;
            let value = load_value_cell(value, &format!("{path}.value"))?;
            values.push(AcrossValue { ref_name, value });
        }
        groups.push(AcrossGroup { id, name, values });
    }
    Body::across_result(groups)
}

fn load_diff_body(o: &Fields, path: &str) -> LoadResult<Body> {
    check_keys(o, &["shape", "mode", "columns", "rows"], path)?;
    let mode = match req_string(o, "mode", path)?.as_str() {
        "ordinary" => DiffMode::Ordinary,
        "three-dot" => DiffMode::ThreeDot,
        "dry" => DiffMode::DryPreview,
        _ => return Err(format!("{path}.mode: expected ordinary, three-dot or dry")),
    };
    if !req_string_array(o, "columns", path)?.is_empty() {
        return Err(format!("{path}.columns: Diff has no generic table columns"));
    }
    let rows = req_array(o, "rows", path)?
        .iter()
        .enumerate()
        .map(|(index, item)| load_diff_row(item, &format!("{path}.rows[{index}]")))
        .collect::<LoadResult<Vec<_>>>()?;
    Body::diff_result(mode, rows)
}

fn load_diff_row(value: &Json, path: &str) -> LoadResult<DiffRow> {
    let row = object(value, path)?;
    check_keys(&row, &["diff"], path)?;
    let diff = req_object(&row, "diff", path)?;
    let path = format!("{path}.diff");
    check_keys(
        &diff,
        &[
            "change", "id", "kind", "aspect", "name", "what", "side", "origin",
        ],
        &path,
    )?;
    let change = match req_string(&diff, "change", &path)?.as_str() {
        "added" => DiffChange::Added,
        "removed" => DiffChange::Removed,
        "changed" => DiffChange::Changed,
        _ => return Err(format!("{path}.change: expected added, removed or changed")),
    };
    let aspect = load_display_aspect(&diff, &path)?;
    let side = match opt_string(&diff, "side", &path)?.as_deref() {
        None => None,
        Some("ours") => Some(DiffSide::Ours),
        Some("theirs") => Some(DiffSide::Theirs),
        Some("both") => Some(DiffSide::Both),
        Some(_) => return Err(format!("{path}.side: expected ours, theirs or both")),
    };
    let origin = diff
        .get("origin")
        .filter(|value| !value.is_null())
        .map(|value| load_diff_origin(value, &format!("{path}.origin")))
        .transpose()?;
    Ok(DiffRow {
        change,
        id: req_u64(&diff, "id", &path)?,
        kind: req_string(&diff, "kind", &path)?,
        aspect,
        name: opt_string(&diff, "name", &path)?,
        content: load_diff_content(&req_object(&diff, "what", &path)?, &format!("{path}.what"))?,
        side,
        origin,
    })
}

fn load_display_aspect(row: &Fields, path: &str) -> LoadResult<DiffAspect> {
    let aspect = match req_string(row, "aspect", path)?.as_str() {
        "field" => DiffAspect::Field,
        "status" => DiffAspect::Status,
        "exists" => DiffAspect::Exists,
        "body" => DiffAspect::Body,
        "edge" => DiffAspect::Edge,
        _ => {
            return Err(format!(
                "{path}.aspect: expected field, status, exists, body or edge"
            ));
        }
    };
    Ok(aspect)
}

fn load_diff_origin(value: &Json, path: &str) -> LoadResult<DiffOrigin> {
    let origin = object(value, path)?;
    check_keys(&origin, &["seq", "actor"], path)?;
    Ok(DiffOrigin {
        seq: req_u64(&origin, "seq", path)?,
        actor: req_string(&origin, "actor", path)?,
    })
}

fn load_diff_content(what: &Fields, path: &str) -> LoadResult<DiffContent> {
    match req_string(what, "kind", path)?.as_str() {
        "values" => {
            check_keys(what, &["kind", "before", "after"], path)?;
            Ok(DiffContent::Values {
                before: load_display_operand(what, "before", path)?,
                after: load_display_operand(what, "after", path)?,
            })
        }
        "created" => {
            check_keys(what, &["kind", "title"], path)?;
            Ok(DiffContent::Created {
                title: req_string(what, "title", path)?,
            })
        }
        "deleted" => {
            check_keys(what, &["kind", "title", "reason", "replacement"], path)?;
            Ok(DiffContent::DeletedWithOptionalAnnotations {
                title: req_string(what, "title", path)?,
                reason: opt_string(what, "reason", path)?,
                replacement: opt_u64(what, "replacement", path)?,
            })
        }
        "body-counts" => {
            check_keys(what, &["kind", "lines", "added", "removed"], path)?;
            Ok(DiffContent::BodyCounts {
                lines: req_u64(what, "lines", path)?,
                added: req_u64(what, "added", path)?,
                removed: req_u64(what, "removed", path)?,
            })
        }
        "body-dropped" => {
            check_keys(what, &["kind", "dropped"], path)?;
            let dropped = match req_string(what, "dropped", path)?.as_str() {
                "before" => DiffDropped::Before,
                "after" => DiffDropped::After,
                "both" => DiffDropped::Both,
                _ => return Err(format!("{path}.dropped: expected before, after or both")),
            };
            Ok(DiffContent::BodyDropped(dropped))
        }
        "edge" => {
            check_keys(what, &["kind", "edge_type", "target"], path)?;
            Ok(DiffContent::Edge {
                edge_type: req_string(what, "edge_type", path)?,
                target: req_u64(what, "target", path)?,
            })
        }
        _ => Err(format!("{path}.kind: unknown Diff content kind")),
    }
}

fn load_display_operand(o: &Fields, key: &str, path: &str) -> LoadResult<Value> {
    let operand = o
        .get(key)
        .ok_or_else(|| required(path, key, "a typed value"))?;
    load_value_cell(operand, &format!("{path}.{key}"))
}

fn load_history_rows<T>(
    o: &Fields,
    path: &str,
    shape: &str,
    load: fn(&Fields, &str) -> LoadResult<T>,
) -> LoadResult<Vec<T>> {
    if !req_string_array(o, "columns", path)?.is_empty() {
        return Err(format!(
            "{path}.columns: {shape} has no generic table columns"
        ));
    }
    req_array(o, "rows", path)?
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let path = format!("{path}.rows[{index}]");
            let row = object(item, &path)?;
            check_keys(&row, &[shape], &path)?;
            load(&req_object(&row, shape, &path)?, &format!("{path}.{shape}"))
        })
        .collect()
}

fn load_history_prefix(row: &Fields, path: &str) -> LoadResult<HistoryPrefix> {
    Ok(HistoryPrefix {
        seq: req_u64(row, "seq", path)?,
        c8: req_string(row, "c8", path)?,
        ref_name: req_string(row, "ref", path)?,
        actor: req_string(row, "actor", path)?,
        role: req_string(row, "role", path)?,
        at: req_string(row, "at", path)?,
    })
}

fn load_history_row(row: &Fields, path: &str) -> LoadResult<HistoryRow> {
    check_keys(
        row,
        &[
            "seq", "c8", "ref", "actor", "role", "at", "op", "aspect", "name", "what", "message",
            "via",
        ],
        path,
    )?;
    let op = match req_string(row, "op", path)?.as_str() {
        "+" => DiffChange::Added,
        "-" => DiffChange::Removed,
        "~" => DiffChange::Changed,
        _ => return Err(format!("{path}.op: expected +, - or ~")),
    };
    Ok(HistoryRow {
        prefix: load_history_prefix(row, path)?,
        op,
        aspect: load_display_aspect(row, path)?,
        name: opt_string(row, "name", path)?,
        content: load_history_content(&req_object(row, "what", path)?, &format!("{path}.what"))?,
        message: req_string(row, "message", path)?,
        via: req_string(row, "via", path)?,
    })
}

fn load_history_content(what: &Fields, path: &str) -> LoadResult<HistoryContent> {
    match req_string(what, "kind", path)?.as_str() {
        "values" => {
            check_keys(what, &["kind", "before", "after"], path)?;
            Ok(HistoryContent::Values {
                before: load_display_operand(what, "before", path)?,
                after: load_display_operand(what, "after", path)?,
            })
        }
        "created" => {
            check_keys(what, &["kind", "node_kind"], path)?;
            Ok(HistoryContent::Created {
                node_kind: req_string(what, "node_kind", path)?,
            })
        }
        "deleted" => {
            check_keys(what, &["kind", "title", "reason", "replacement"], path)?;
            Ok(HistoryContent::DeletedWithOptionalAnnotations {
                title: req_string(what, "title", path)?,
                reason: opt_string(what, "reason", path)?,
                replacement: opt_u64(what, "replacement", path)?,
            })
        }
        "body-counts" => {
            check_keys(what, &["kind", "lines", "added", "removed"], path)?;
            Ok(HistoryContent::BodyCounts {
                lines: req_u64(what, "lines", path)?,
                added: req_u64(what, "added", path)?,
                removed: req_u64(what, "removed", path)?,
            })
        }
        "body-dropped" => {
            check_keys(what, &["kind"], path)?;
            Ok(HistoryContent::BodyDropped)
        }
        "edge" => {
            check_keys(what, &["kind", "edge_type", "target"], path)?;
            Ok(HistoryContent::Edge {
                edge_type: req_string(what, "edge_type", path)?,
                target: req_u64(what, "target", path)?,
            })
        }
        _ => Err(format!("{path}.kind: unknown History content kind")),
    }
}

fn load_log_row(row: &Fields, path: &str) -> LoadResult<LogRow> {
    check_keys(
        row,
        &[
            "seq", "c8", "ref", "actor", "role", "at", "kind", "message", "ops",
        ],
        path,
    )?;
    Ok(LogRow {
        prefix: load_history_prefix(row, path)?,
        kind: req_string(row, "kind", path)?,
        message: req_string(row, "message", path)?,
        ops: req_u64(row, "ops", path)?,
    })
}

fn load_blockers_body(o: &Fields, path: &str) -> LoadResult<Body> {
    if !req_string_array(o, "columns", path)?.is_empty() {
        return Err(format!(
            "{path}.columns: Blockers has no generic table columns"
        ));
    }
    let items = req_array(o, "rows", path)?;
    let rows = items
        .iter()
        .enumerate()
        .map(|(index, item)| load_blocker_row(item, &format!("{path}.rows[{index}]")))
        .collect::<LoadResult<Vec<_>>>()?;
    Body::blockers_result(rows)
}

fn load_blocker_row(value: &Json, path: &str) -> LoadResult<BlockerRow> {
    let row = object(value, path)?;
    check_keys(&row, &["blocker"], path)?;
    let blocker = req_object(&row, "blocker", path)?;
    let path = format!("{path}.blocker");
    check_keys(
        &blocker,
        &["node", "depth", "via", "reason", "flagged", "elsewhere_ref"],
        &path,
    )?;
    let node = load_node_row(req_object(&blocker, "node", &path)?)?;
    let depth = req_i64(&blocker, "depth", &path)?;
    let via = blocker
        .get("via")
        .filter(|value| !value.is_null())
        .map(|value| load_value_cell(value, &format!("{path}.via")))
        .transpose()?;
    let reason = match req_string(&blocker, "reason", &path)?.as_str() {
        "direct" => BlockerReason::Direct,
        "inherited" => BlockerReason::Inherited,
        _ => return Err(format!("{path}.reason: expected direct or inherited")),
    };
    Ok(BlockerRow {
        node,
        depth,
        via,
        reason,
        flagged: req_bool(&blocker, "flagged", &path)?,
        elsewhere_ref: opt_string(&blocker, "elsewhere_ref", &path)?,
    })
}

fn load_changes_body(o: &Fields, path: &str) -> LoadResult<Body> {
    if !req_string_array(o, "columns", path)?.is_empty() {
        return Err(format!("{path}.columns: must be empty for changes"));
    }
    let items = req_array(o, "rows", path)?;
    let rows = items
        .iter()
        .enumerate()
        .map(|(index, item)| load_change_row(item, &format!("{path}.rows[{index}]")))
        .collect::<LoadResult<Vec<_>>>()?;
    Ok(Body::changes_result(rows))
}

fn load_change_row(value: &Json, path: &str) -> LoadResult<ChangeRow> {
    let row = object(value, path)?;
    check_keys(&row, &["change"], path)?;
    let change = req_object(&row, "change", path)?;
    let path = format!("{path}.change");
    check_keys(
        &change,
        &["seq", "ref", "id", "op", "aspect", "name", "actor"],
        &path,
    )?;
    Ok(ChangeRow {
        seq: req_i64(&change, "seq", &path)?,
        reference: req_string(&change, "ref", &path)?,
        id: req_u64(&change, "id", &path)?,
        op: req_string(&change, "op", &path)?,
        aspect: req_string(&change, "aspect", &path)?,
        name: opt_string(&change, "name", &path)?,
        actor: req_string(&change, "actor", &path)?,
    })
}

fn load_links_body(o: &Fields, path: &str) -> LoadResult<Body> {
    check_keys(o, &["shape", "source", "columns", "rows"], path)?;
    let source = match req_string(o, "source", path)?.as_str() {
        "standalone-links" => LinksSource::Standalone,
        "named-links-broken" => LinksSource::NamedBroken,
        other => return Err(format!("{path}.source: unknown Links source {other:?}")),
    };
    if !req_string_array(o, "columns", path)?.is_empty() {
        return Err(format!(
            "{path}.columns: Links has no generic table columns"
        ));
    }
    let items = req_array(o, "rows", path)?;
    let mut rows = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let row_path = format!("{path}.rows[{index}]");
        let row = object(item, &row_path)?;
        check_keys(&row, &["link"], &row_path)?;
        let link = req_object(&row, "link", &row_path)?;
        rows.push(load_links_row(&link, &format!("{row_path}.link"))?);
    }
    Body::links_result(source, rows)
}

fn load_links_row(row: &Fields, path: &str) -> LoadResult<LinksRow> {
    check_keys(
        row,
        &[
            "handle",
            "state",
            "path",
            "resolved_path",
            "parts",
            "action",
        ],
        path,
    )?;
    let handle = req_object(row, "handle", path)?;
    let handle_path = format!("{path}.handle");
    check_keys(&handle, &["kind", "id"], &handle_path)?;
    let id = req_u64(&handle, "id", &handle_path)?;
    let handle = match req_string(&handle, "kind", &handle_path)?.as_str() {
        "file" => LinksHandle::File(id),
        "anchor" => LinksHandle::Anchor(id),
        other => {
            return Err(format!(
                "{handle_path}.kind: unknown Links handle {other:?}"
            ));
        }
    };
    let state_text = req_string(row, "state", path)?;
    let Some(state) = LinksState::ALL
        .into_iter()
        .find(|state| state.as_str() == state_text)
    else {
        return Err(format!("{path}.state: unknown Links state {state_text:?}"));
    };
    let underlying = req_string(row, "path", path)?;
    let resolved_path = opt_string(row, "resolved_path", path)?;
    let items = req_array(row, "parts", path)?;
    let mut parts = Vec::with_capacity(items.len());
    for (index, value) in items.iter().enumerate() {
        let part_path = format!("{path}.parts[{index}]");
        let part = object(value, &part_path)?;
        check_keys(&part, &["code", "text"], &part_path)?;
        parts.push(LinksPart {
            code: req_u64(&part, "code", &part_path)?,
            text: req_string(&part, "text", &part_path)?,
        });
    }
    let action_path = format!("{path}.action");
    let action = row
        .get("action")
        .filter(|value| !value.is_null())
        .map(|value| load_links_action(value, &action_path))
        .transpose()?;
    Ok(LinksRow {
        handle,
        state,
        path: underlying,
        resolved_path,
        parts,
        action,
    })
}

fn load_links_action(value: &Json, path: &str) -> LoadResult<LinksAction> {
    let action = object(value, path)?;
    let kind = req_string(&action, "kind", path)
        .map_err(|_| format!("{path}.kind: expected an action tag"))?;
    match kind.as_str() {
        "evidence" => {
            check_keys(&action, &["kind"], path)?;
            Ok(LinksAction::Evidence)
        }
        "sync" => {
            check_keys(&action, &["kind"], path)?;
            Ok(LinksAction::Sync)
        }
        "confirm-file" => {
            check_keys(&action, &["kind", "id"], path)?;
            let id = req_u64(&action, "id", path)
                .map_err(|_| format!("{path}.id: expected a non-negative integer"))?;
            Ok(LinksAction::ConfirmFile { id })
        }
        other => Err(format!("{path}.kind: unknown Links action {other:?}")),
    }
}

fn load_row(value: &Json, path: &str) -> LoadResult<Row> {
    let o = object(value, path)?;
    if o.get("node").is_some() {
        check_keys(&o, &["node"], path)?;
        let node = req_object(&o, "node", path)?;
        return Ok(Row::Node(Box::new(load_node_row(node)?)));
    }
    if o.get("cells").is_some() {
        check_keys(&o, &["cells"], path)?;
        let items = req_array(&o, "cells", path)?;
        let mut cells: Vec<Value> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let item_path = format!("{path}.cells[{index}]");
            cells.push(load_value_cell(item, &item_path)?);
        }
        return Ok(Row::Cells(cells));
    }
    if o.get("detail").is_some() {
        check_keys(&o, &["detail"], path)?;
        let detail = req_object(&o, "detail", path)?;
        return Ok(Row::Detail(Box::new(load_detail_row(detail)?)));
    }
    Err(format!(
        "{path}: required field `node`, `cells` or `detail` is missing"
    ))
}

fn load_node_row(o: Fields) -> LoadResult<NodeRow> {
    let path = "input.body.rows[].node";
    check_keys(&o, NODE_KEYS, path)?;
    let id = req_u64(&o, "id", path)?;
    let kind = req_string(&o, "kind", path)?;
    let status = req_string(&o, "status", path)?;
    let priority = opt_u64(&o, "priority", path)?;
    let severity = opt_string(&o, "severity", path)?;
    let f_kind = opt_string(&o, "f_kind", path)?;
    let round = opt_u64(&o, "round", path)?;
    let local_id = opt_string(&o, "local_id", path)?;
    let criticality = opt_string(&o, "criticality", path)?;
    let authority = opt_string(&o, "authority", path)?;
    let title = req_string(&o, "title", path)?;
    let keys = load_pairs(&o, "keys", path)?;
    check_kind_keys(&kind, &keys, path)?;
    let extras = load_named_values(&o, "extras", path)?;
    let flags = load_flags(&o, path)?;
    let tombstone = load_tombstone(&o, path)?;
    let depth = req_u64(&o, "depth", path)?;
    Ok(NodeRow {
        id,
        kind,
        status,
        priority,
        severity,
        f_kind,
        round,
        local_id,
        criticality,
        authority,
        title,
        keys,
        extras,
        flags,
        tombstone,
        depth,
    })
}

/// A detail row: the node row and the fields of §5.6, and the body of §5.16 when the input carries one.
fn load_detail_row(o: Fields) -> LoadResult<DetailRow> {
    let path = "input.body.rows[].detail";
    check_keys(&o, &["node", "fields", "body"], path)?;
    let node = load_node_row(req_object(&o, "node", path)?)?;
    let fields = load_detail_fields(&o, path)?;
    let body = match o.get("body") {
        None | Some(Json::Null) => None,
        Some(value) => {
            let bpath = format!("{path}.body");
            Some(load_detail_body(object(value, &bpath)?, &bpath)?)
        }
    };
    Ok(DetailRow { node, fields, body })
}

/// The body of a detail row: `id`, `actor` and `rev` in both states, and exactly one of `text` and `dropped`.
///
/// §5.16 prints a body in one of two forms, so a body carrying both or neither is refused; the reason is one of
/// `secret`, `private` and `other`; the text ends with LF, because every line of a result ends with LF and the
/// closing fence must start on its own line; and the text is bounded by `BODY_LIMIT`.
fn load_detail_body(o: Fields, path: &str) -> LoadResult<DetailBody> {
    check_keys(&o, &["id", "actor", "rev", "text", "dropped"], path)?;
    let id = req_string(&o, "id", path)?;
    let actor = req_string(&o, "actor", path)?;
    let rev = req_u64(&o, "rev", path)?;
    let text = opt_string(&o, "text", path)?;
    let dropped = match opt_string(&o, "dropped", path)? {
        None => None,
        Some(reason) => Some(match reason.as_str() {
            "secret" => DropReason::Secret,
            "private" => DropReason::Private,
            "other" => DropReason::Other,
            other => return Err(format!("{path}: unknown drop reason `{other}`")),
        }),
    };
    match (&text, &dropped) {
        (Some(_), Some(_)) => {
            let reason = "a body carries a text or a drop reason, not both";
            return Err(format!("{path}: {reason}"));
        }
        (None, None) => {
            let reason = "a body carries a text or a drop reason";
            return Err(format!("{path}: {reason}"));
        }
        _ => {}
    }
    if let Some(text) = &text {
        if !text.ends_with('\n') {
            let reason = "a body text must end with LF";
            return Err(format!("{path}: {reason}"));
        }
        let length = text.len();
        if length > BODY_LIMIT {
            let bound = BODY_LIMIT;
            return Err(format!(
                "{path}: body text {length} bytes over the {bound} bound"
            ));
        }
    }
    Ok(DetailBody {
        id,
        actor,
        rev,
        text,
        dropped,
    })
}

/// The fields of a detail row, each with its [F08 §8.4.2] storage code and its `decl`.
///
/// §5.6 forbids the fields whose storage code is 2 (flags), 5 (the title) or 6 (the body) as detail lines, so
/// they are refused by code and not by name; a code outside the table is refused as unknown. `uid` is refused
/// because the chapter prints it only with `--uid`, which this rung does not model, and `status`, `priority`,
/// `criticality`, `authority` and `parent` because §5.6 says they never print as a detail line (§5.3 items 3, 4, 5
/// and 7 print them on the node line). `owner_quote` is accepted in the one form §5.16's last sentence fixes: a
/// free text of storage code 4, which the field-block group prints at its `decl`, always quoted; `decl` is a fact
/// of the input and is not validated.
fn load_detail_fields(o: &Fields, path: &str) -> LoadResult<Vec<DetailField>> {
    let items = req_array(o, "fields", path)?;
    let mut out: Vec<DetailField> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{path}.fields[{index}]");
        let field = object(item, &item_path)?;
        check_keys(&field, &["name", "code", "decl", "value"], &item_path)?;
        let name = req_string(&field, "name", &item_path)?;
        if name == "uid" {
            let reason = "prints only with --uid, which this rung does not model";
            return Err(format!("{item_path}: field `{name}` {reason}"));
        }
        if name == "authority" {
            let reason = "never prints as a detail line: §5.3 item 5 prints it on the node line";
            return Err(format!("{item_path}: field `{name}` {reason}"));
        }
        if name == "status" {
            let reason = "never prints as a detail line: §5.3 item 3 prints it on the node line";
            return Err(format!("{item_path}: field `{name}` {reason}"));
        }
        if name == "priority" {
            let reason = "never prints as a detail line: §5.3 item 4 prints it on the node line";
            return Err(format!("{item_path}: field `{name}` {reason}"));
        }
        if name == "criticality" {
            let reason = "never prints as a detail line: §5.3 item 5 prints it on the node line";
            return Err(format!("{item_path}: field `{name}` {reason}"));
        }
        if name == "parent" {
            let reason = "never prints as a detail line: §5.3 item 7 prints it on the node line";
            return Err(format!("{item_path}: field `{name}` {reason}"));
        }
        let code = req_u64(&field, "code", &item_path)?;
        if !(1..=6).contains(&code) {
            return Err(format!("{item_path}: unknown storage code `{code}`"));
        }
        if code == 2 || code == 5 || code == 6 {
            let reason = "never prints as a detail line";
            return Err(format!("{item_path}: storage code {code} {reason}"));
        }
        let decl = req_u64(&field, "decl", &item_path)?;
        let value = match field.get("value") {
            Some(value) => load_value_cell(value, &item_path)?,
            None => return Err(format!("{item_path}: required field `value` is missing")),
        };
        if name == "owner_quote" {
            if code != 4 {
                let reason = "prints in the field-block group, storage code 4";
                return Err(format!("{item_path}: field `{name}` {reason}"));
            }
            if !matches!(&value, Value::Text { free: true, .. }) {
                let reason = "is always quoted, so its value must be a free text";
                return Err(format!("{item_path}: field `{name}` {reason}"));
            }
        }
        out.push(DetailField {
            name,
            code: code as u8,
            decl,
            value,
        });
    }
    Ok(out)
}

/// §5.3 item 7 fixes each kind's key set, so a key name the row's kind does not carry is refused.
fn check_kind_keys(kind: &str, keys: &[(String, String)], path: &str) -> LoadResult<()> {
    let allowed = kind_keys(kind);
    for (name, _) in keys {
        if !allowed.contains(&name.as_str()) {
            let reason = "does not carry the key";
            return Err(format!("{path}.keys: kind `{kind}` {reason} `{name}`"));
        }
    }
    Ok(())
}

fn load_pairs(o: &Fields, key: &str, path: &str) -> LoadResult<Vec<(String, String)>> {
    let items = req_array(o, key, path)?;
    let mut out: Vec<(String, String)> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{path}.{key}[{index}]");
        let pair = object(item, &item_path)?;
        check_keys(&pair, &["name", "value"], &item_path)?;
        let name = req_string(&pair, "name", &item_path)?;
        let value = req_string(&pair, "value", &item_path)?;
        out.push((name, value));
    }
    Ok(out)
}

fn load_named_values(o: &Fields, key: &str, path: &str) -> LoadResult<Vec<(String, Value)>> {
    let items = req_array(o, key, path)?;
    let mut out: Vec<(String, Value)> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{path}.{key}[{index}]");
        let pair = object(item, &item_path)?;
        check_keys(&pair, &["name", "value"], &item_path)?;
        let name = req_string(&pair, "name", &item_path)?;
        let value = match pair.get("value") {
            Some(value) => load_value_cell(value, &item_path)?,
            None => return Err(format!("{item_path}: required field `value` is missing")),
        };
        out.push((name, value));
    }
    Ok(out)
}

fn load_flags(o: &Fields, path: &str) -> LoadResult<Vec<Flag>> {
    let items = req_array(o, "flags", path)?;
    let mut out: Vec<Flag> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let flag = match item.as_str() {
            Some("BLOCKED") => Flag::Blocked,
            Some("SUSPECT") => Flag::Suspect,
            Some("CONFLICTED") => Flag::Conflicted,
            Some("DELETED-ELSEWHERE") => Flag::DeletedElsewhere,
            Some("SETTLED-ELSEWHERE") => Flag::SettledElsewhere,
            _ => return Err(format!("{path}.flags[{index}]: unknown flag")),
        };
        out.push(flag);
    }
    Ok(out)
}

fn load_tombstone(o: &Fields, path: &str) -> LoadResult<Option<Tombstone>> {
    match o.get("tombstone") {
        None | Some(Json::Null) => Ok(None),
        Some(value) => {
            let tpath = format!("{path}.tombstone");
            let t = object(value, &tpath)?;
            check_keys(&t, TOMBSTONE_KEYS, &tpath)?;
            let seq = req_u64(&t, "seq", &tpath)?;
            let c8 = req_string(&t, "c8", &tpath)?;
            let actor = req_string(&t, "actor", &tpath)?;
            let reason = req_string(&t, "reason", &tpath)?;
            let replacement = opt_string(&t, "replacement", &tpath)?;
            Ok(Some(Tombstone {
                seq,
                c8,
                actor,
                reason,
                replacement,
            }))
        }
    }
}

fn f64_from_text(text: &str, path: &str) -> LoadResult<f64> {
    let value = text.parse::<f64>();
    match value {
        Ok(number) if number.is_finite() => Ok(number),
        Ok(_) => Err(format!("{path}: the non-finite f64 `{text}` is refused")),
        Err(_) => Err(required(path, "f64", "decimal text")),
    }
}

fn load_value_cell(value: &Json, path: &str) -> LoadResult<Value> {
    let o = object(value, path)?;
    let type_name = req_string(&o, "type", path)?;
    match type_name.as_str() {
        "node" => {
            check_keys(&o, &["type", "node", "deleted"], path)?;
            let id = req_u64(&o, "node", path)?;
            let deleted = req_bool(&o, "deleted", path)?;
            Ok(Value::Node { id, deleted })
        }
        "edge" => {
            check_keys(&o, &["type", "src", "kind", "dst", "flagged"], path)?;
            let src = req_string(&o, "src", path)?;
            let kind = req_string(&o, "kind", path)?;
            let dst = req_string(&o, "dst", path)?;
            let flagged = req_bool(&o, "flagged", path)?;
            Ok(Value::Edge {
                src,
                kind,
                dst,
                flagged,
            })
        }
        "at_edge" => {
            check_keys(&o, &["type", "src", "anchor_id", "anchor_kind"], path)?;
            let src = req_string(&o, "src", path)?;
            let anchor_id = req_string(&o, "anchor_id", path)?;
            let anchor_kind = req_string(&o, "anchor_kind", path)?;
            Ok(Value::AtEdge {
                src,
                anchor_id,
                anchor_kind,
            })
        }
        "int" | "counter" => {
            check_keys(&o, &["type", "int"], path)?;
            Ok(Value::Int(req_i64(&o, "int", path)?))
        }
        "duration" => {
            check_keys(&o, &["type", "duration"], path)?;
            Ok(Value::Duration(req_i64(&o, "duration", path)?))
        }
        "f64" => {
            check_keys(&o, &["type", "f64"], path)?;
            let text = req_string(&o, "f64", path)?;
            Ok(Value::F64(f64_from_text(&text, path)?))
        }
        "bool" => {
            check_keys(&o, &["type", "bool"], path)?;
            Ok(Value::Bool(req_bool(&o, "bool", path)?))
        }
        "absent" => {
            check_keys(&o, &["type"], path)?;
            Ok(Value::Absent)
        }
        "enum" => {
            check_keys(&o, &["type", "enum"], path)?;
            Ok(Value::Enum(req_string(&o, "enum", path)?))
        }
        "priority" => {
            check_keys(&o, &["type", "priority"], path)?;
            Ok(Value::Priority(req_u64(&o, "priority", path)?))
        }
        "revision" => {
            check_keys(&o, &["type", "revision"], path)?;
            Ok(Value::Revision(req_u64(&o, "revision", path)?))
        }
        "commit" => {
            check_keys(&o, &["type", "commit"], path)?;
            Ok(Value::Commit(req_string(&o, "commit", path)?))
        }
        "timestamp" => {
            check_keys(&o, &["type", "timestamp"], path)?;
            Ok(Value::Timestamp(req_string(&o, "timestamp", path)?))
        }
        "text" | "sym" | "path" => {
            check_keys(&o, &["type", "text", "free"], path)?;
            let text = req_string(&o, "text", path)?;
            let free = req_bool(&o, "free", path)?;
            Ok(Value::Text { text, free })
        }
        "list" | "set" => {
            check_keys(&o, &["type", "list"], path)?;
            let items = req_array(&o, "list", path)?;
            let mut out: Vec<Value> = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let item_path = format!("{path}.list[{index}]");
                out.push(load_value_cell(item, &item_path)?);
            }
            Ok(Value::List(out))
        }
        "map" => {
            check_keys(&o, &["type", "map"], path)?;
            let items = req_array(&o, "map", path)?;
            let mut out: Vec<(String, Value)> = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let item_path = format!("{path}.map[{index}]");
                let entry = object(item, &item_path)?;
                check_keys(&entry, &["key", "value"], &item_path)?;
                let key = req_string(&entry, "key", &item_path)?;
                let value = match entry.get("value") {
                    Some(value) => load_value_cell(value, &item_path)?,
                    None => return Err(format!("{item_path}: required field `value` is missing")),
                };
                out.push((key, value));
            }
            Ok(Value::Map(out))
        }
        other => Err(format!("{path}: unknown type `{other}`")),
    }
}

/// §5.16 fences a body only with `--full`, and §6.2's `dropped: bodies (add --full)` line states that a
/// projected body was replaced by its length, so a row that prints a fenced body and a positive
/// `bodies_dropped` contradict each other and are refused (R-332 item 5). A body whose bytes the owner
/// dropped, and a row without a body, are not fenced bodies.
fn check_bodies_dropped(body: &Body, footer: &Footer) -> LoadResult<()> {
    if !footer.bodies_dropped {
        return Ok(());
    }
    for row in &body.rows {
        let Row::Detail(detail) = row else {
            continue;
        };
        let Some(detail_body) = &detail.body else {
            continue;
        };
        if detail_body.text.is_some() {
            let reason = "bodies_dropped is set while a row prints a fenced body";
            return Err(format!("input.footer: {reason}"));
        }
    }
    Ok(())
}

fn load_footer(o: Fields) -> LoadResult<Footer> {
    let path = "input.footer";
    check_keys(
        &o,
        &[
            "live_page",
            "duplicate_rows",
            "bodies_dropped",
            "diagnostics",
        ],
        path,
    )?;
    let live_page = req_bool(&o, "live_page", path)?;
    let duplicate_rows = req_u64(&o, "duplicate_rows", path)?;
    // The key is optional so that every rung-1 case keeps loading; a mistyped value is `mistyped`, like every
    // other optional key of the loader, and no `opt_bool` is added to the crate (R-332 item 6).
    let bodies_dropped = match o.get("bodies_dropped") {
        None | Some(Json::Null) => false,
        Some(Json::Bool(flag)) => *flag,
        _ => return Err(mistyped(path, "bodies_dropped", "a boolean")),
    };
    let items = req_array(&o, "diagnostics", path)?;
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{path}.diagnostics[{index}]");
        let diagnostic = object(item, &item_path)?;
        diagnostics.push(load_diagnostic(diagnostic, &item_path)?);
    }
    check_diagnostics(&diagnostics)?;
    Ok(Footer {
        live_page,
        duplicate_rows,
        bodies_dropped,
        diagnostics,
    })
}

fn load_diagnostic(o: Fields, path: &str) -> LoadResult<Diagnostic> {
    check_keys(&o, &["code", "class", "message", "detail", "count"], path)?;
    let code = req_string(&o, "code", path)?;
    let class_name = req_string(&o, "class", path)?;
    let class = match class_name.as_str() {
        "W" => DiagClass::Warning,
        "N" => DiagClass::Notice,
        "CFG" => DiagClass::Config,
        other => return Err(format!("{path}: unknown class `{other}`")),
    };
    let message = req_string(&o, "message", path)?;
    let detail = req_string_array(&o, "detail", path)?;
    let count = opt_u64(&o, "count", path)?;
    Ok(Diagnostic {
        code,
        class,
        message,
        detail,
        count,
    })
}

fn check_diagnostics(diagnostics: &[Diagnostic]) -> LoadResult<()> {
    for diagnostic in diagnostics {
        let code = &diagnostic.code;
        if code == "W06" || code == "N09" {
            let reason = "the renderer owns W06 and N09";
            return Err(format!("diagnostic {code}: {reason}"));
        }
        if diagnostic.count.is_some() && !is_counted_code(code) {
            let reason = "count refused, the text carries none";
            return Err(format!("diagnostic {code}: {reason}"));
        }
    }
    let printed = printed_diagnostics(diagnostics)?;
    for diagnostic in &printed {
        let text = diagnostic_text(diagnostic);
        if text.len() > DIAGNOSTIC_LIMIT {
            let code = &diagnostic.code;
            let length = text.len();
            let bound = DIAGNOSTIC_LIMIT;
            return Err(format!(
                "diagnostic {code}: {length} bytes over the {bound} bound"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = r#"{
  "header": {
    "branch": "lane/t",
    "rev": { "kind": "seq", "seq": 7 },
    "rows": 2
  },
  "reads": [],
  "body": {
    "shape": "table",
    "columns": ["v"],
    "rows": [ { "cells": [ { "type": "int", "int": 1 } ] } ]
  },
  "footer": { "live_page": false, "duplicate_rows": 0, "diagnostics": [] }
}"#;

    fn diagnostic_json(code: &str, class: &str, message: &str, count: Option<u64>) -> String {
        let mut out = format!("{{ \"code\": \"{code}\", \"class\": \"{class}\", ");
        out.push_str("\"message\": \"");
        out.push_str(message);
        out.push_str("\", \"detail\": []");
        if let Some(count) = count {
            let tail = format!(", \"count\": {count}");
            out.push_str(&tail);
        }
        out.push_str(" }");
        out
    }

    fn with_diagnostic(diagnostic: &str) -> String {
        let entry = format!("\"diagnostics\": [ {diagnostic} ]");
        BASE.replace(r#""diagnostics": []"#, &entry)
    }

    #[test]
    fn an_unknown_key_is_refused() {
        assert!(load(BASE).is_ok(), "the base input loads");
        let text = BASE.replace(r#""rows": 2"#, r#""rows": 2, "bogus": 1"#);
        let error = load(&text).expect_err("an unknown key is refused");
        assert!(error.contains("unknown key"), "{error}");
        assert!(error.contains("bogus"), "{error}");
        let node_input = |kind: &str, key: &str| {
            format!(
                r##"{{
  "header": {{ "branch": "lane/t", "rev": {{ "kind": "seq", "seq": 7 }}, "rows": 1 }},
  "reads": [],
  "body": {{
    "shape": "node",
    "columns": [],
    "rows": [ {{ "node": {{ "id": 5, "kind": "{kind}", "status": "open", "title": "T",
      "keys": [ {{ "name": "{key}", "value": "#9" }} ], "extras": [], "flags": [], "depth": 0 }} }} ]
  }},
  "footer": {{ "live_page": false, "duplicate_rows": 0, "diagnostics": [] }}
}}"##
            )
        };
        let error = load(&node_input("finding", "parent"))
            .expect_err("a kind key the row's kind does not carry is refused");
        assert!(error.contains("parent"), "{error}");
        let error = load(&node_input("note", "about"))
            .expect_err("a kind that carries no kind key refuses every key");
        assert!(error.contains("about"), "{error}");
        assert!(
            load(&node_input("finding", "about")).is_ok(),
            "a kind key the kind carries loads"
        );
        assert!(
            load(&node_input("task", "children")).is_ok(),
            "a kind key the kind carries loads"
        );
    }

    #[test]
    fn a_missing_required_field_is_refused() {
        let text = BASE.replace(r#""branch": "lane/t","#, "");
        let error = load(&text).expect_err("a missing required field is refused");
        assert!(error.contains("branch"), "{error}");
        let mistyped = BASE.replace(r#""rows": 2"#, r#""rows": "two""#);
        let error = load(&mistyped).expect_err("a mistyped required field is refused");
        assert!(error.contains("rows"), "{error}");
    }

    #[test]
    fn a_diagnostic_longer_than_600_bytes_is_refused() {
        let long = "x".repeat(700);
        let text = with_diagnostic(&diagnostic_json("W02", "W", &long, None));
        let error = load(&text).expect_err("a diagnostic over the bound is refused");
        assert!(error.contains("600"), "{error}");
        let short = "y".repeat(590);
        let text = with_diagnostic(&diagnostic_json("W02", "W", &short, None));
        assert!(load(&text).is_ok(), "a diagnostic within the bound loads");
    }

    #[test]
    fn a_non_finite_f64_is_refused() {
        for text_value in ["NaN", "inf", "infinity"] {
            let cell = format!("{{ \"type\": \"f64\", \"f64\": \"{text_value}\" }}");
            let text = BASE.replace(r#"{ "type": "int", "int": 1 }"#, &cell);
            let error = load(&text).expect_err("a non-finite f64 is refused");
            assert!(error.contains("non-finite"), "{error}");
        }
        let cell = r#"{ "type": "f64", "f64": "28.6" }"#;
        let text = BASE.replace(r#"{ "type": "int", "int": 1 }"#, cell);
        assert!(load(&text).is_ok(), "a finite f64 loads");
    }

    #[test]
    fn a_count_on_an_uncounted_code_is_refused() {
        let diagnostic = diagnostic_json("W02", "W", "m", Some(2));
        let text = with_diagnostic(&diagnostic);
        let error = load(&text).expect_err("a count on an uncounted code is refused");
        assert!(error.contains("count"), "{error}");
    }

    #[test]
    fn a_foreign_w06_or_n09_diagnostic_is_refused() {
        for (code, class) in [("W06", "W"), ("N09", "N")] {
            let diagnostic = diagnostic_json(code, class, "m", None);
            let text = with_diagnostic(&diagnostic);
            let error = load(&text).expect_err("a foreign W06 or N09 is refused");
            assert!(error.contains(code), "{error}");
        }
    }

    fn detail_input(fields: &str) -> String {
        format!(
            r##"{{
  "header": {{ "branch": "lane/t", "rev": {{ "kind": "seq", "seq": 7 }}, "rows": 1 }},
  "reads": [],
  "body": {{
    "shape": "detail",
    "columns": [],
    "rows": [ {{ "detail": {{ "node": {{ "id": 204, "kind": "task", "status": "open", "title": "T",
      "keys": [], "extras": [], "flags": [], "depth": 0 }}, "fields": [ {fields} ] }} }} ]
  }},
  "footer": {{ "live_page": false, "duplicate_rows": 0, "diagnostics": [] }}
}}"##
        )
    }

    fn detail_field(name: &str, code: u64, decl: u64) -> String {
        let value = r#"{ "type": "int", "int": 1 }"#;
        format!(r#"{{ "name": "{name}", "code": {code}, "decl": {decl}, "value": {value} }}"#)
    }

    #[test]
    fn a_field_that_never_prints_as_a_detail_line_is_refused() {
        // §5.6: flags (code 2), the title (code 5) and the body (code 6) never print as a detail line, so the
        // refusal is by [F08 §8.4.2] storage code and not by the field's name.
        for (name, code, decl) in [("pinned", 2, 12), ("title", 5, 1), ("body", 6, 18)] {
            let field = detail_field(name, code, decl);
            let error = load(&detail_input(&field))
                .expect_err("a field that never prints as a detail line is refused");
            assert!(error.contains("storage code"), "{error}");
            assert!(error.contains(&code.to_string()), "{error}");
        }
        // A header, a cold and a field-block field all load.
        for (name, code, decl) in [("resolution", 1, 4), ("due", 3, 16), ("estimate", 4, 25)] {
            let field = detail_field(name, code, decl);
            assert!(
                load(&detail_input(&field)).is_ok(),
                "a field of storage code {code} loads"
            );
        }
    }

    fn detail_field_of(name: &str, code: u64, decl: u64, value: &str) -> String {
        format!(r#"{{ "name": "{name}", "code": {code}, "decl": {decl}, "value": {value} }}"#)
    }

    #[test]
    fn an_authority_field_is_refused() {
        // §5.6: `authority` never prints as a detail line, because §5.3 item 5 prints it on the node line.
        let field = detail_field("authority", 1, 8);
        let error = load(&detail_input(&field)).expect_err("an authority field is refused");
        assert!(error.contains("authority"), "{error}");
        assert!(error.contains("node line"), "{error}");
    }

    #[test]
    fn an_owner_quote_field_loads_only_as_a_free_text_of_storage_code_4() {
        // §5.16's last sentence: `owner_quote` prints as a detail field line, always quoted, in the field-block
        // group ([F08 §8.4.2] code 4) at its `decl`. The three spellings of §5.2 load to one variant, so the check
        // is on the variant and the `free` flag; `decl` is a fact of the input and is not validated. An absent
        // value is refused as well: §5.6's `-` is not a quoted line.
        for spelling in ["text", "sym", "path"] {
            let value = format!(
                r#"{{ "type": "{spelling}", "text": "owner-ruling-settled", "free": true }}"#
            );
            let field = detail_field_of("owner_quote", 4, 25, &value);
            let loaded = load(&detail_input(&field)).expect("a free text of storage code 4 loads");
            let row = match &loaded.body.rows[0] {
                Row::Detail(row) => row,
                other => panic!("a detail row is loaded, not {other:?}"),
            };
            assert_eq!(
                row.fields[0],
                DetailField {
                    name: "owner_quote".to_string(),
                    code: 4,
                    decl: 25,
                    value: Value::Text {
                        text: "owner-ruling-settled".to_string(),
                        free: true,
                    },
                }
            );
        }
        for (code, decl) in [(1, 8), (3, 16)] {
            let value = r#"{ "type": "text", "text": "owner-ruling-settled", "free": true }"#;
            let field = detail_field_of("owner_quote", code, decl, value);
            let error = load(&detail_input(&field))
                .expect_err("an owner_quote of another storage code is refused");
            assert!(error.contains("owner_quote"), "{error}");
            assert!(error.contains("storage code 4"), "{error}");
        }
        for value in [
            r#"{ "type": "int", "int": 1 }"#,
            r#"{ "type": "enum", "enum": "settled" }"#,
            r#"{ "type": "text", "text": "owner-ruling-settled", "free": false }"#,
            r#"{ "type": "absent" }"#,
        ] {
            let field = detail_field_of("owner_quote", 4, 25, value);
            let error = load(&detail_input(&field))
                .expect_err("an owner_quote that is not a free text is refused");
            assert!(error.contains("owner_quote"), "{error}");
            assert!(error.contains("free text"), "{error}");
        }
    }

    #[test]
    fn a_uid_field_is_refused() {
        let field = detail_field("uid", 3, 0);
        let error = load(&detail_input(&field)).expect_err("a uid field is refused");
        assert!(error.contains("uid"), "{error}");
    }

    #[test]
    fn a_status_field_is_refused() {
        // §5.6: `status` never prints as a detail line, because §5.3 item 3 prints it on the node line.
        let field = detail_field("status", 1, 8);
        let error = load(&detail_input(&field)).expect_err("a status field is refused");
        assert!(error.contains("status"), "{error}");
        assert!(error.contains("§5.3 item 3"), "{error}");
        assert!(error.contains("node line"), "{error}");
    }

    #[test]
    fn a_priority_field_is_refused() {
        // §5.6: `priority` never prints as a detail line, because §5.3 item 4 prints it on the node line.
        let field = detail_field("priority", 3, 16);
        let error = load(&detail_input(&field)).expect_err("a priority field is refused");
        assert!(error.contains("priority"), "{error}");
        assert!(error.contains("§5.3 item 4"), "{error}");
        assert!(error.contains("node line"), "{error}");
    }

    #[test]
    fn a_criticality_field_is_refused() {
        // §5.6: `criticality` never prints as a detail line, because §5.3 item 5 prints it on the node line.
        let field = detail_field("criticality", 1, 8);
        let error = load(&detail_input(&field)).expect_err("a criticality field is refused");
        assert!(error.contains("criticality"), "{error}");
        assert!(error.contains("§5.3 item 5"), "{error}");
        assert!(error.contains("node line"), "{error}");
    }

    #[test]
    fn a_parent_field_is_refused() {
        // §5.6: `parent` never prints as a detail line, because §5.3 item 7 prints it on the node line.
        let field = detail_field("parent", 3, 16);
        let error = load(&detail_input(&field)).expect_err("a parent field is refused");
        assert!(error.contains("parent"), "{error}");
        assert!(error.contains("§5.3 item 7"), "{error}");
        assert!(error.contains("node line"), "{error}");
    }

    #[test]
    fn an_unknown_storage_code_is_refused() {
        for code in [0, 7] {
            let field = detail_field("estimate", code, 25);
            let error =
                load(&detail_input(&field)).expect_err("an unknown storage code is refused");
            assert!(error.contains("storage code"), "{error}");
        }
    }

    fn detail_body_input(body: &str) -> String {
        format!(
            r##"{{
  "header": {{ "branch": "lane/t", "rev": {{ "kind": "seq", "seq": 7 }}, "rows": 1 }},
  "reads": [],
  "body": {{
    "shape": "detail",
    "columns": [],
    "rows": [ {{ "detail": {{ "node": {{ "id": 318, "kind": "task", "status": "open", "title": "T",
      "keys": [], "extras": [], "flags": [], "depth": 0 }}, "fields": [],
      "body": {body} }} }} ]
  }},
  "footer": {{ "live_page": false, "duplicate_rows": 0, "diagnostics": [] }}
}}"##
        )
    }

    #[test]
    fn a_body_with_both_a_text_and_a_drop_reason_is_refused() {
        let both = r##"{ "id": "#318", "actor": "dev#2", "rev": 1203, "text": "a\n", "dropped": "secret" }"##;
        let error = load(&detail_body_input(both))
            .expect_err("a body with both a text and a drop reason is refused");
        assert!(error.contains("text"), "{error}");
        let neither =
            r##"{ "id": "#318", "actor": "dev#2", "rev": 1203, "text": null, "dropped": null }"##;
        let error = load(&detail_body_input(neither))
            .expect_err("a body with neither a text nor a drop reason is refused");
        assert!(error.contains("text"), "{error}");
        let text =
            r##"{ "id": "#318", "actor": "dev#2", "rev": 1203, "text": "a\n", "dropped": null }"##;
        assert!(
            load(&detail_body_input(text)).is_ok(),
            "a body with a text loads"
        );
        let dropped = r##"{ "id": "#318", "actor": "dev#2", "rev": 1203, "text": null, "dropped": "secret" }"##;
        assert!(
            load(&detail_body_input(dropped)).is_ok(),
            "a body with a drop reason loads"
        );
    }

    #[test]
    fn an_unknown_drop_reason_is_refused() {
        let body = r##"{ "id": "#318", "actor": "dev#2", "rev": 1203, "text": null, "dropped": "classified" }"##;
        let error = load(&detail_body_input(body)).expect_err("an unknown drop reason is refused");
        assert!(error.contains("classified"), "{error}");
    }

    #[test]
    fn a_body_that_does_not_end_with_lf_is_refused() {
        for text in ["", "no trailing lf"] {
            let body = format!(
                r##"{{ "id": "#318", "actor": "dev#2", "rev": 1203, "text": "{text}", "dropped": null }}"##
            );
            let error = load(&detail_body_input(&body))
                .expect_err("a body text that does not end with LF is refused");
            assert!(error.contains("LF"), "{error}");
        }
        let body =
            r##"{ "id": "#318", "actor": "dev#2", "rev": 1203, "text": "a\n", "dropped": null }"##;
        assert!(
            load(&detail_body_input(body)).is_ok(),
            "a body ending with LF loads"
        );
    }

    #[test]
    fn a_body_longer_than_the_stated_bound_is_refused() {
        let long = "x".repeat(65_536);
        let body = format!(
            r##"{{ "id": "#318", "actor": "dev#2", "rev": 1203, "text": "{long}\n", "dropped": null }}"##
        );
        let error =
            load(&detail_body_input(&body)).expect_err("a body over the stated bound is refused");
        assert!(error.contains("65536"), "{error}");
        let whole = "x".repeat(65_535);
        let body = format!(
            r##"{{ "id": "#318", "actor": "dev#2", "rev": 1203, "text": "{whole}\n", "dropped": null }}"##
        );
        assert!(
            load(&detail_body_input(&body)).is_ok(),
            "a body at the bound loads"
        );
    }

    #[test]
    fn a_mistyped_bodies_dropped_is_refused() {
        // R-332 item 6: `bodies_dropped` is optional, and a mistyped value is `mistyped` like every other
        // optional key of the loader; absent and null mean false.
        let mistyped = BASE.replace(
            r#""duplicate_rows": 0"#,
            r#""duplicate_rows": 0, "bodies_dropped": "yes""#,
        );
        let error = load(&mistyped).expect_err("a mistyped bodies_dropped is refused");
        assert!(error.contains("bodies_dropped"), "{error}");
        assert!(load(BASE).is_ok(), "an absent bodies_dropped loads");
        let null = BASE.replace(
            r#""duplicate_rows": 0"#,
            r#""duplicate_rows": 0, "bodies_dropped": null"#,
        );
        assert!(load(&null).is_ok(), "a null bodies_dropped loads");
        let set = BASE.replace(
            r#""duplicate_rows": 0"#,
            r#""duplicate_rows": 0, "bodies_dropped": true"#,
        );
        assert!(load(&set).is_ok(), "a boolean bodies_dropped loads");
    }

    #[test]
    fn a_fenced_body_with_a_positive_bodies_dropped_is_refused() {
        // R-332 item 5: §5.16 fences a body only with `--full`, and §6.2's line states that a projected body
        // was replaced by its length, so a fenced body and a positive `bodies_dropped` contradict each other.
        let fenced =
            r##"{ "id": "#318", "actor": "dev#2", "rev": 1203, "text": "a\n", "dropped": null }"##;
        let fact = r#""duplicate_rows": 0, "bodies_dropped": true"#;
        let text = detail_body_input(fenced).replace(r#""duplicate_rows": 0"#, fact);
        let error =
            load(&text).expect_err("a fenced body with a positive bodies_dropped is refused");
        assert!(error.contains("bodies_dropped"), "{error}");
        let dropped = r##"{ "id": "#318", "actor": "dev#2", "rev": 1203, "text": null, "dropped": "secret" }"##;
        let text = detail_body_input(dropped).replace(r#""duplicate_rows": 0"#, fact);
        assert!(
            load(&text).is_ok(),
            "a dropped body with a positive bodies_dropped loads"
        );
        let row =
            detail_input(&detail_field("estimate", 4, 25)).replace(r#""duplicate_rows": 0"#, fact);
        assert!(
            load(&row).is_ok(),
            "a row without a body with a positive bodies_dropped loads"
        );
    }

    #[test]
    fn two_occurrences_of_one_code_disagreeing_on_count_are_refused() {
        let first = diagnostic_json("W01", "W", "m <n>", Some(1));
        let second = diagnostic_json("W01", "W", "m <n>", None);
        let text = with_diagnostic(&format!("{first}, {second}"));
        let error = load(&text).expect_err("two occurrences disagreeing on count are refused");
        assert!(error.contains("count"), "{error}");
    }
}
