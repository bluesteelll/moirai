use std::fmt::Write as _;

use super::carrier::{
    AtEdge, NodeFacts, Projection, ReferenceSuccess, Scope, Standalone, StandaloneKind, ViewContext,
};

pub(super) fn render(input: &ReferenceSuccess) -> String {
    let facts = input.facts();
    let mut out = String::new();
    let mut root = Object::start(&mut out);
    root.number("v", 1);
    root.text("branch", &facts.view.branch);
    root.number("rev", facts.view.seq.get());
    root.text("commit", facts.view.commit.as_str());
    match &facts.view.context {
        ViewContext::Historical { selector, .. } => {
            root.text("view", "as-of");
            root.text("use", selector);
        }
        ViewContext::Tip { selected_path, .. } => {
            root.text("view", "tip");
            root.literal("live", "true");
            root.text("tree", selected_path);
        }
    }
    root.field("cols", |out| {
        list(out, facts.rows.columns(), |out, name| string(out, name));
    });
    let count_keys = super::super::shows_child_counts(input.text(), input.recompute());
    root.field("data", |out| match &facts.rows {
        Projection::Node(row) => list(out, std::slice::from_ref(row), |out, row| {
            node(out, row, count_keys);
        }),
        Projection::Standalone(rows) => list(out, rows, standalone),
        Projection::Named(row) => list(out, std::slice::from_ref(row), |out, row| {
            let mut item = Object::start(out);
            item.text("f", &format!("#{}", row.link.file.0));
            item.field("a", |out| edge(out, &row.edge, row.anchor.kind()));
            item.text("link_state(a)", row.anchor.effective_state.as_str());
            item.finish();
        }),
    });
    root.literal("next", "null");
    root.literal("dropped", "null");
    root.literal("notices", "[]");
    root.literal("warnings", "[]");
    root.field("budget", |out| {
        let facts = &facts.budget;
        let mut budget = Object::start(out);
        budget.number("work", facts.work.get());
        budget.number("work_limit", facts.work_limit.get());
        budget.number("rows", facts.rows.get());
        budget.number("bytes", facts.bytes.get());
        budget.number("mem", facts.mem.get());
        if let Some((fs, fs_limit)) = facts.fs {
            budget.number("fs", fs.get());
            budget.number("fs_limit", fs_limit.get());
        }
        budget.finish();
    });
    root.finish();
    out.push('\n');
    out
}

fn node(out: &mut String, row: &NodeFacts, count_keys: bool) {
    let mut data = Object::start(out);
    data.text("id", &format!("#{}", row.id.0));
    data.text("kind", "task");
    data.text("status", "open");
    data.number("priority", row.priority.get());
    data.text("title", &row.title);
    if count_keys {
        data.number("children_done", row.children_done.get());
        data.number("children_total", row.children_total.get());
    }
    data.number("rev", row.revision.get());
    data.finish();
}

fn standalone(out: &mut String, row: &Standalone) {
    let (source, handle, kind, scope) = match &row.kind {
        StandaloneKind::FileOnly { .. } => (None, None, None, None),
        StandaloneKind::Anchor(anchor) => (
            Some(format!("#{}", anchor.facts.node.0)),
            Some(format!("a{}", anchor.facts.id.0)),
            Some(anchor.facts.kind()),
            anchor.selected.scope.as_ref(),
        ),
    };
    let mut data = Object::start(out);
    data.optional_text("node", source.as_deref());
    data.optional_text("anchor", handle.as_deref());
    data.text("file", &format!("#{}", row.link.file.0));
    data.text("path", &row.link.path);
    data.optional_text("kind", kind);
    data.field("scope", |out| match scope {
        Some(scope) => write_scope(out, scope),
        None => out.push_str("null"),
    });
    data.text("state", row.state().as_str());
    data.optional_text("evidence", row.evidence.map(|evidence| evidence.as_str()));
    data.optional_text("next", row.next.map(|command| command.text()).as_deref());
    data.finish();
}

fn write_scope(out: &mut String, scope: &Scope) {
    let mut value = Object::start(out);
    value.text("language", &scope.language);
    value.field("segments", |out| {
        list(out, &scope.segments, |out, segment| {
            let mut item = Object::start(out);
            item.optional_text("kind", segment.kind.as_deref());
            item.text("name", &segment.name);
            item.finish();
        })
    });
    value.optional_text("trait_qualifier", scope.trait_qualifier.as_deref());
    value.finish();
}

fn edge(out: &mut String, edge: &AtEdge, kind: &str) {
    let mut value = Object::start(out);
    value.text("src", &format!("#{}", edge.source.0));
    value.text("type", "AT");
    value.text("dst", &format!("#{}", edge.file.0));
    value.text("anchor", &format!("a{}", edge.anchor.0));
    value.text("kind", kind);
    value.finish();
}

struct Object<'a> {
    out: &'a mut String,
    first: bool,
}

impl<'a> Object<'a> {
    fn start(out: &'a mut String) -> Self {
        out.push('{');
        Self { out, first: true }
    }

    fn field(&mut self, key: &str, value: impl FnOnce(&mut String)) {
        if !self.first {
            self.out.push(',');
        }
        self.first = false;
        string(self.out, key);
        self.out.push(':');
        value(self.out);
    }

    fn text(&mut self, key: &str, value: &str) {
        self.field(key, |out| string(out, value));
    }

    fn optional_text(&mut self, key: &str, value: Option<&str>) {
        match value {
            Some(value) => self.text(key, value),
            None => self.literal(key, "null"),
        }
    }

    fn literal(&mut self, key: &str, value: &'static str) {
        self.field(key, |out| out.push_str(value));
    }

    fn number(&mut self, key: &str, value: u64) {
        self.field(key, |out| {
            write!(out, "{value}").expect("writing to a String cannot fail")
        });
    }

    fn finish(self) {
        self.out.push('}');
    }
}

fn list<T>(out: &mut String, values: &[T], mut item: impl FnMut(&mut String, &T)) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        item(out, value);
    }
    out.push(']');
}

fn string(out: &mut String, text: &str) {
    out.push('"');
    for scalar in text.chars() {
        match scalar {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0}'..='\u{1f}' => {
                write!(out, "\\u00{:02x}", scalar as u32).expect("writing to a String cannot fail")
            }
            _ => out.push(scalar),
        }
    }
    out.push('"');
}

#[test]
fn reference_success_order_and_json_bytes() {
    use super::super::wp22::carrier::{
        Budget, CallerTip, Commit, Facts, NodeId, SafeInteger, ViewFacts,
    };

    let number = |value| SafeInteger::new(value).expect("literal v1 integer");
    let case = |recompute| {
        ReferenceSuccess::new(Facts {
            view: ViewFacts {
                branch: "qa".into(),
                seq: number(303),
                commit: Commit::new(concat!(
                    "c",
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                ))
                .expect("view commit"),
                context: ViewContext::Historical {
                    selector: "s303".into(),
                    source_label: "synthetic-direct-writer".into(),
                    caller: CallerTip {
                        branch: "qa".into(),
                        seq: number(304),
                        commit: Commit::new(concat!(
                            "c",
                            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                        ))
                        .expect("caller commit"),
                    },
                    recompute,
                },
            },
            rows: Projection::Node(NodeFacts {
                id: NodeId(9),
                title: "Q\u{0008} \"\\\n\r\t café".into(),
                priority: number(2),
                revision: number(287),
                children_done: number(4),
                children_total: number(8),
            }),
            budget: Budget {
                work: number(2),
                work_limit: number(10),
                rows: number(1),
                bytes: number(5),
                mem: number(8),
                fs: None,
            },
        })
        .expect("independent typed writer case")
    };
    let prefix = concat!(
        r#"{"v":1,"branch":"qa","rev":303,"commit":"caaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","#,
        r##""view":"as-of","use":"s303","cols":["t"],"data":[{"id":"#9","kind":"task","status":"open","priority":2,"title":"Q\u0008 \"\\\n\r\t café","##,
    );
    let suffix = concat!(
        r#""rev":287}],"next":null,"dropped":null,"notices":[],"warnings":[],"budget":{"work":2,"work_limit":10,"rows":1,"bytes":5,"mem":8}}"#,
        "\n",
    );
    let populated = render(&case(true));
    let historical_default = render(&case(false));
    assert_eq!(
        populated,
        format!(
            "{prefix}{}{suffix}",
            r#""children_done":4,"children_total":8,"#
        ),
        "recompute-requested ordered wire"
    );
    assert_eq!(
        historical_default,
        format!("{prefix}{suffix}"),
        "default historical ordered wire"
    );
}
