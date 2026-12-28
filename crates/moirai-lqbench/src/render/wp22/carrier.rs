use crate::input::{
    Body, BoundTree, Files, Footer, Header, Input, LinksAction, LinksHandle, LinksPart, LinksRow,
    LinksSource, LinksState, NodeRow, Row, Shape, View,
};

pub(super) const NUMBER_LIMIT: u64 = 1 << 53;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct SafeInteger(u64);

impl SafeInteger {
    pub(super) fn new(value: u64) -> Option<Self> {
        (value < NUMBER_LIMIT).then_some(Self(value))
    }

    pub(super) fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug)]
pub(super) struct Commit(String);

impl Commit {
    pub(super) fn new(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        (bytes.len() == 65 && bytes[0] == b'c' && bytes[1..].iter().all(|&b| lower_hex(b)))
            .then(|| Self(text.into()))
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

pub(super) fn lower_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NodeId(pub(super) u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AnchorId(pub(super) u64);

#[derive(Debug)]
pub(super) struct ViewFacts {
    pub(super) branch: String,
    pub(super) seq: SafeInteger,
    pub(super) commit: Commit,
    pub(super) context: ViewContext,
}

#[derive(Debug)]
pub(super) enum ViewContext {
    Historical {
        selector: String,
        source_label: String,
        caller: CallerTip,
        recompute: bool,
    },
    Tip {
        selected_path: String,
        tree: Box<BoundTree>,
    },
}

#[derive(Debug)]
pub(super) struct CallerTip {
    pub(super) branch: String,
    pub(super) seq: SafeInteger,
    pub(super) commit: Commit,
}

#[derive(Debug)]
pub(super) struct Budget {
    pub(super) work: SafeInteger,
    pub(super) work_limit: SafeInteger,
    pub(super) rows: SafeInteger,
    pub(super) bytes: SafeInteger,
    pub(super) mem: SafeInteger,
    pub(super) fs: Option<(SafeInteger, SafeInteger)>,
}

pub(super) const NODE_COLUMNS: &[&str] = &["t"];
pub(super) const STANDALONE_COLUMNS: &[&str] = &[
    "node", "anchor", "file", "path", "kind", "scope", "state", "evidence", "next",
];
pub(super) const NAMED_COLUMNS: &[&str] = &["f", "a", "link_state(a)"];

#[derive(Debug)]
pub(super) enum Projection {
    Node(NodeFacts),
    Standalone(Vec<Standalone>),
    Named(Named),
}

impl Projection {
    pub(super) fn columns(&self) -> &'static [&'static str] {
        match self {
            Self::Node(_) => NODE_COLUMNS,
            Self::Standalone(_) => STANDALONE_COLUMNS,
            Self::Named(_) => NAMED_COLUMNS,
        }
    }

    fn count(&self) -> u64 {
        match self {
            Self::Node(_) | Self::Named(_) => 1,
            Self::Standalone(rows) => rows.len() as u64,
        }
    }
}

#[derive(Debug)]
pub(super) struct NodeFacts {
    pub(super) id: NodeId,
    pub(super) title: String,
    pub(super) priority: SafeInteger,
    pub(super) revision: SafeInteger,
    pub(super) children_done: SafeInteger,
    pub(super) children_total: SafeInteger,
}

impl NodeFacts {
    fn ordinary_node(&self) -> NodeRow {
        NodeRow {
            id: self.id.0,
            kind: "task".into(),
            status: "open".into(),
            priority: Some(self.priority.get()),
            severity: None,
            f_kind: None,
            round: None,
            local_id: None,
            criticality: Some("normal".into()),
            authority: Some("agent".into()),
            title: self.title.clone(),
            keys: vec![(
                "children".into(),
                format!("{}/{}", self.children_done.get(), self.children_total.get()),
            )],
            extras: Vec::new(),
            flags: Vec::new(),
            tombstone: None,
            depth: 0,
        }
    }
}

#[derive(Debug)]
pub(super) struct LinkFacts {
    pub(super) file: NodeId,
    pub(super) path: String,
    pub(super) file_state: LinksState,
    pub(super) unrecorded_in_writer_tree: bool,
    pub(super) display: DisplayFacts,
}

impl LinkFacts {
    fn text_row(&self, state: LinksState) -> LinksRow {
        LinksRow {
            handle: self.display.handle,
            state,
            path: self.path.clone(),
            resolved_path: self.display.selected_path.clone(),
            parts: self.display.parts.clone(),
            action: self.display.action,
        }
    }
}

#[derive(Debug)]
pub(super) struct DisplayFacts {
    pub(super) handle: LinksHandle,
    pub(super) selected_path: Option<String>,
    pub(super) parts: Vec<LinksPart>,
    pub(super) action: Option<LinksAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AnchorStatus {
    Fresh,
    EditedWithAvailableText,
}

#[derive(Debug)]
pub(super) struct AnchorFacts {
    pub(super) node: NodeId,
    pub(super) id: AnchorId,
    pub(super) status: AnchorStatus,
    pub(super) effective_state: LinksState,
}

impl AnchorFacts {
    pub(super) fn kind(&self) -> &'static str {
        "range"
    }

    fn handle(&self) -> LinksHandle {
        LinksHandle::Anchor(self.id.0)
    }
}

#[derive(Debug)]
pub(super) struct AnchorSelection {
    pub(super) facts: AnchorFacts,
    pub(super) selected: SelectedScope,
}

#[derive(Debug)]
pub(super) struct SelectedScope {
    pub(super) view_seq: SafeInteger,
    pub(super) scope: Option<Scope>,
    pub(super) alternatives: Option<[ScopeAlternative; 3]>,
}

#[derive(Debug)]
pub(super) struct ScopeAlternative {
    pub(super) id: AnchorId,
    pub(super) earlier_view: Option<SafeInteger>,
    pub(super) scope: Scope,
}

#[derive(Debug)]
pub(super) struct Scope {
    pub(super) language: String,
    pub(super) segments: Vec<Segment>,
    pub(super) trait_qualifier: Option<String>,
}

impl Scope {
    fn is_valid(&self) -> bool {
        !self.language.is_empty() && self.segments.iter().all(|segment| !segment.name.is_empty())
    }
}

#[derive(Debug)]
pub(super) struct Segment {
    pub(super) kind: Option<String>,
    pub(super) name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Evidence {
    FileId,
}

impl Evidence {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::FileId => "file-id",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum NextCommand {
    Evidence(LinksHandle),
    Sync,
}

impl NextCommand {
    pub(super) fn text(self) -> String {
        match self {
            Self::Evidence(LinksHandle::File(id)) => format!("moirai file where {id} --evidence"),
            Self::Evidence(LinksHandle::Anchor(id)) => {
                format!("moirai file where a{id} --evidence")
            }
            Self::Sync => "moirai links sync".into(),
        }
    }
}

#[derive(Debug)]
pub(super) enum StandaloneKind {
    FileOnly { proposal_path: String },
    Anchor(Box<AnchorSelection>),
}

#[derive(Debug)]
pub(super) struct Standalone {
    pub(super) link: LinkFacts,
    pub(super) kind: StandaloneKind,
    pub(super) evidence: Option<Evidence>,
    pub(super) next: Option<NextCommand>,
}

impl Standalone {
    pub(super) fn state(&self) -> LinksState {
        match &self.kind {
            StandaloneKind::FileOnly { .. } => self.link.file_state,
            StandaloneKind::Anchor(anchor) => anchor.facts.effective_state,
        }
    }

    fn check(&self, view_seq: SafeInteger) -> Result<(), &'static str> {
        let handle = match &self.kind {
            StandaloneKind::FileOnly { proposal_path } => {
                if proposal_path.is_empty() || self.link.display.selected_path.is_some() {
                    return Err("invalid separate file-only proposal facts");
                }
                LinksHandle::File(self.link.file.0)
            }
            StandaloneKind::Anchor(anchor) => {
                let selected = &anchor.selected;
                if selected.view_seq != view_seq
                    || selected
                        .scope
                        .as_ref()
                        .is_some_and(|scope| !scope.is_valid())
                    || selected.alternatives.iter().flatten().any(|alt| {
                        alt.id != anchor.facts.id
                            || alt.earlier_view.is_some_and(|seq| seq >= view_seq)
                            || !alt.scope.is_valid()
                    })
                {
                    return Err("invalid selected scope or anchor provenance");
                }
                anchor.facts.handle()
            }
        };
        if handle != self.link.display.handle
            || matches!(self.next, Some(NextCommand::Evidence(target)) if handle != target)
        {
            return Err("display or command handle disagrees with the matched link");
        }
        let part_five = self.link.display.parts.iter().find(|part| part.code == 5);
        let evidence = self
            .evidence
            .is_some_and(|token| part_five.is_some_and(|part| part.text == token.as_str()));
        if (self.state() == LinksState::MovedAuto) != evidence
            || (self.evidence.is_some() && self.state() != LinksState::MovedAuto)
        {
            return Err("part 5 evidence disagrees with the supplied effective state");
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct Named {
    pub(super) link: LinkFacts,
    pub(super) anchor: AnchorFacts,
    pub(super) edge: AtEdge,
}

#[derive(Debug)]
pub(super) struct AtEdge {
    pub(super) source: NodeId,
    pub(super) file: NodeId,
    pub(super) anchor: AnchorId,
}

#[derive(Debug)]
pub(super) struct Facts {
    pub(super) view: ViewFacts,
    pub(super) rows: Projection,
    pub(super) budget: Budget,
}

/// The text and wire inputs are privately owned and borrowed by all requests.
#[derive(Debug)]
pub(super) struct ReferenceSuccess {
    facts: Facts,
    text: Input,
}

impl ReferenceSuccess {
    pub(super) fn new(facts: Facts) -> Result<Self, String> {
        if facts.view.branch.is_empty() || facts.view.commit.as_str().is_empty() {
            return Err("invalid resolved view".into());
        }
        let (view, files, body) = match (&facts.view.context, &facts.rows) {
            (
                ViewContext::Historical {
                    selector,
                    source_label,
                    caller,
                    ..
                },
                Projection::Node(node),
            ) => {
                if selector.is_empty()
                    || source_label.is_empty()
                    || !source_label.is_ascii()
                    || caller.branch != facts.view.branch
                    || caller.seq <= facts.view.seq
                    || caller.commit.as_str() == facts.view.commit.as_str()
                    || node.children_done > node.children_total
                    || facts.budget.fs.is_some()
                {
                    return Err("invalid historical node facts".into());
                }
                (
                    View::AsOf {
                        revspec: selector.clone(),
                    },
                    Files::Fileless,
                    Body {
                        shape: Shape::Node,
                        columns: Vec::new(),
                        rows: vec![Row::Node(Box::new(node.ordinary_node()))],
                    },
                )
            }
            (
                ViewContext::Tip {
                    selected_path,
                    tree,
                },
                Projection::Standalone(rows),
            ) => {
                if selected_path.is_empty() || facts.budget.fs.is_none() {
                    return Err("invalid standalone tree or budget facts".into());
                }
                let mut display = Vec::with_capacity(rows.len());
                for row in rows {
                    row.check(facts.view.seq)?;
                    let part_seven = row.link.display.parts.iter().any(|part| part.code == 7);
                    if part_seven != row.link.unrecorded_in_writer_tree
                        || (part_seven && tree.access != crate::input::TreeAccess::Writer)
                    {
                        return Err("part 7 disagrees with writer-tree recording".into());
                    }
                    display.push(row.link.text_row(row.state()));
                }
                (
                    View::Live,
                    Files::Bound(tree.clone()),
                    Body::links_result(LinksSource::Standalone, display)?,
                )
            }
            (
                ViewContext::Tip {
                    selected_path,
                    tree,
                },
                Projection::Named(row),
            ) => {
                if selected_path.is_empty()
                    || facts.budget.fs.is_none()
                    || row.link.display.handle != row.anchor.handle()
                    || row.edge.source != row.anchor.node
                    || row.edge.file != row.link.file
                    || row.edge.anchor != row.anchor.id
                {
                    return Err("invalid named link facts".into());
                }
                let display = row.link.text_row(row.anchor.effective_state);
                (
                    View::Live,
                    Files::Bound(tree.clone()),
                    Body::links_result(LinksSource::NamedBroken, vec![display])?,
                )
            }
            _ => return Err("view kind and projection disagree".into()),
        };
        let mut header = Header::base(
            &facts.view.branch,
            facts.view.seq.get(),
            Some(view),
            facts.rows.count(),
        );
        header.files = files;
        let text = Input {
            header,
            reads: Vec::new(),
            body,
            footer: Footer {
                live_page: false,
                duplicate_rows: 0,
                bodies_dropped: false,
                diagnostics: Vec::new(),
            },
        };
        Ok(Self { facts, text })
    }

    pub(super) fn facts(&self) -> &Facts {
        &self.facts
    }

    pub(super) fn text(&self) -> &Input {
        &self.text
    }

    pub(super) fn recompute(&self) -> bool {
        matches!(
            &self.facts.view.context,
            ViewContext::Historical {
                recompute: true,
                ..
            }
        )
    }
}
