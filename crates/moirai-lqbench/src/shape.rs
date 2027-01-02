//! The L1 body shapes of §5.3–§5.8 and §5.10–§5.15 and the flat L0 node body of §5.18 (WP-71a).

use std::fmt::Write as _;

use crate::input::{
    AcrossBody, BlockersBody, Body, ChangesBody, ConflictBody, DeletionDisplay, DetailBody,
    DetailField, DetailRow, DiffBody, DiffChange, DiffDisplayContent, DiffDropped, DropReason,
    Flag, HistoryBody, HistoryDisplayContent, HistoryPrefix, HistoryRows, LinksAction, LinksBody,
    LinksState, LoadResult, NodeRow, Row, Shape, Value, ViolationBody, kind_keys,
};
use crate::value::{
    contains_display_control, quote, quote_compact_title, render_text, render_value, write_marked,
};

/// The ordinary flags of a node line, in the order §5.3 prints them.
const ORDINARY_FLAGS: [Flag; 3] = [Flag::Blocked, Flag::Suspect, Flag::Conflicted];

/// The runtime flags follow the ordinary flags on an L1 line.
const RUNTIME_FLAGS: [Flag; 2] = [Flag::DeletedElsewhere, Flag::SettledElsewhere];

/// The upper-case text of a flag.
fn flag_text(flag: Flag) -> &'static str {
    match flag {
        Flag::Blocked => "BLOCKED",
        Flag::Suspect => "SUSPECT",
        Flag::Conflicted => "CONFLICTED",
        Flag::DeletedElsewhere => "DELETED-ELSEWHERE",
        Flag::SettledElsewhere => "SETTLED-ELSEWHERE",
    }
}

/// §5.3's node line: the ten fields in order, separated by one space. `with_extras` selects §5.4's `name=value`
/// columns, which are inserted before the flags; an absent value is omitted. The kind keys of §5.3 item 7 print in
/// the chapter's order whatever order the input gives them; a key the row's kind does not carry is not printed,
/// and a key whose value is empty is omitted except for the Rule key `applies_to`, which prints `*`.
pub fn render_node_line(row: &NodeRow, with_extras: bool) -> String {
    let extras = if with_extras {
        row.extras.as_slice()
    } else {
        &[]
    };
    render_node_line_with_child_counts(row, extras, true, false)
}

fn render_node_line_with_child_counts(
    row: &NodeRow,
    extras: &[(String, Value)],
    show_child_counts: bool,
    flagged: bool,
) -> String {
    render_node_line_with_fields(
        row,
        projected_fields(extras, std::iter::empty()),
        show_child_counts,
        flagged,
    )
}

fn render_node_line_with_fields(
    row: &NodeRow,
    fields: impl Iterator<Item = String>,
    show_child_counts: bool,
    flagged: bool,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    let id = row.id;
    parts.push(format!("#{id}"));
    parts.push(row.kind.clone());
    parts.push(node_status(row).to_owned());
    if row.kind == "task" {
        if let Some(priority) = row.priority {
            parts.push(format!("P{priority}"));
        }
    } else if row.kind == "finding" {
        if let Some(severity) = &row.severity {
            parts.push(severity.clone());
        }
        if let Some(f_kind) = &row.f_kind {
            parts.push(f_kind.clone());
        }
        if let Some(round) = row.round {
            parts.push(format!("r{round}"));
        }
        if let Some(local_id) = &row.local_id {
            parts.push(local_id.clone());
        }
    }
    let criticality = row.criticality.as_deref().unwrap_or("normal");
    if criticality != "normal" {
        parts.push(criticality.to_string());
    }
    let authority = row.authority.as_deref().unwrap_or("agent");
    if authority != "agent" {
        parts.push(authority.to_string());
    }
    parts.push(quote(&row.title));
    for name in kind_keys(&row.kind) {
        if !show_child_counts && *name == "children" {
            continue;
        }
        let mut displayed_value = None;
        for (key, value) in &row.keys {
            if key != name {
                continue;
            }
            if !value.is_empty() {
                displayed_value = Some(value.as_str());
                break;
            }
            if *name == "applies_to" {
                displayed_value = Some("*");
            }
        }
        if let Some(value) = displayed_value {
            parts.push(format!("{name}:{value}"));
        }
    }
    parts.extend(fields);
    parts.extend(
        node_flag_texts(row, &ORDINARY_FLAGS)
            .chain(node_flag_texts(row, &RUNTIME_FLAGS))
            .map(str::to_owned),
    );
    if flagged {
        parts.push("FLAGGED".into());
    }
    if let Some(tombstone) = &row.tombstone {
        let seq = tombstone.seq;
        let c8 = &tombstone.c8;
        let actor = &tombstone.actor;
        let reason = quote(&tombstone.reason);
        let mut clause = format!("(rev {seq} {c8} by {actor} {reason}");
        if let Some(replacement) = &tombstone.replacement {
            clause.push_str(&format!(" -> {replacement}"));
        }
        clause.push(')');
        parts.push(clause);
    }
    parts.join(" ")
}

fn node_status(row: &NodeRow) -> &str {
    if row.tombstone.is_some() {
        "deleted"
    } else {
        &row.status
    }
}

fn node_flag_texts<'a>(
    row: &'a NodeRow,
    order: &'static [Flag],
) -> impl Iterator<Item = &'static str> + 'a {
    order
        .iter()
        .copied()
        .filter(move |flag| row.flags.contains(flag))
        .map(flag_text)
}

fn projected_fields<'a>(
    extras: &'a [(String, Value)],
    marked_indices: impl Iterator<Item = usize> + 'a,
) -> impl Iterator<Item = String> + 'a {
    let mut marked_indices = marked_indices.peekable();
    extras
        .iter()
        .enumerate()
        .filter_map(move |(index, (name, value))| {
            if marked_indices.next_if_eq(&index).is_some() {
                Some(format!("{name}={{body}}"))
            } else if matches!(value, Value::Absent) {
                None
            } else {
                Some(format!("{name}={}", render_value(value)))
            }
        })
}

/// Appends a checked node-with-extras line with the supplied extra indices marked as bodies.
pub(crate) fn append_node_line_with_body_marks(
    out: &mut String,
    node: &NodeRow,
    marked_indices: impl Iterator<Item = usize>,
    compact: bool,
) {
    let fields = projected_fields(&node.extras, marked_indices);
    if compact {
        append_compact_node_line(out, node, fields);
    } else {
        out.push_str(&render_node_line_with_fields(node, fields, true, false));
        out.push('\n');
    }
}

/// The body of an already selected compact node page, with one LF per row.
pub(crate) fn render_compact_node_body(body: &Body) -> LoadResult<String> {
    let with_extras = matches!(body.shape, Shape::NodeWithExtras);
    let is_tree = matches!(body.shape, Shape::Tree);
    let mut out = String::new();
    for (index, row) in body.rows.iter().enumerate() {
        let Row::Node(node) = row else {
            return Err(format!(
                "input.body.rows[{index}]: compact node text requires a node row"
            ));
        };
        if is_tree {
            for _ in 0..node.depth {
                out.push_str("  ");
            }
        }
        let extras = if with_extras {
            node.extras.as_slice()
        } else {
            &[]
        };
        append_compact_node_line(&mut out, node, projected_fields(extras, std::iter::empty()));
    }
    Ok(out)
}

fn append_compact_node_line(
    out: &mut String,
    node: &NodeRow,
    fields: impl Iterator<Item = String>,
) {
    write!(
        out,
        "#{} {} {} {}",
        node.id,
        node.kind,
        node_status(node),
        quote_compact_title(&node.title),
    )
    .expect("writing to a String cannot fail");
    for field in fields {
        out.push(' ');
        out.push_str(&field);
    }
    for flag in node_flag_texts(node, &ORDINARY_FLAGS) {
        out.push(' ');
        out.push_str(flag);
    }
    out.push('\n');
}

/// The rank of a storage-code group in §5.6's order: the header columns (code 1), then the remaining cold
/// columns (code 3), then the field-block fields (code 4). The loader refuses every other code.
fn detail_group_rank(code: u8) -> u8 {
    match code {
        1 => 0,
        3 => 1,
        _ => 2,
    }
}

/// §5.6's detail row: the node line, then one line per present field - two spaces, the field name, `: `, the
/// value.
///
/// The order is the chapter's and not the input's: the groups print in the order code 1, code 3, code 4, each
/// group in ascending `decl`, ties by field name in ascending byte order. The input states each field's storage
/// code and `decl`; the renderer owns the order and the line form.
pub fn render_detail_row(row: &DetailRow) -> String {
    render_detail_row_with_uid(row, None)
}

pub(crate) fn render_detail_row_with_uid(row: &DetailRow, uid: Option<&str>) -> String {
    let mut out = render_node_line(&row.node, false);
    out.push('\n');
    if let Some(uid) = uid {
        out.push_str("  uid: ");
        out.push_str(uid);
        out.push('\n');
    }
    let mut fields: Vec<&DetailField> = row.fields.iter().collect();
    fields.sort_by(|left, right| {
        detail_group_rank(left.code)
            .cmp(&detail_group_rank(right.code))
            .then_with(|| left.decl.cmp(&right.decl))
            .then_with(|| left.name.as_bytes().cmp(right.name.as_bytes()))
    });
    for field in fields {
        out.push_str("  ");
        out.push_str(&field.name);
        out.push_str(": ");
        out.push_str(&render_value(&field.value));
        out.push('\n');
    }
    if let Some(body) = &row.body {
        out.push_str(&render_detail_body(body));
    }
    out
}

/// The lines of a body text; the text ends with LF, so the split's last empty piece is dropped.
fn body_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

/// The text of a drop reason (`docs/spec/lq/envelope.md:310-311`).
fn drop_reason_text(reason: DropReason) -> &'static str {
    match reason {
        DropReason::Secret => "secret",
        DropReason::Private => "private",
        DropReason::Other => "other",
    }
}

/// §5.16's body part of a detail row: the opening fence, the body bytes and the closing fence, or the one line
/// `[body dropped: <reason>]` in place of the fence when the owner dropped the bytes.
///
/// `<n>` is the byte length of the body text. While a body line equals the closing fence, the closing fence
/// gains one `-` on each side; the opening fence does not grow, the sentence naming the closing fence.
pub fn render_detail_body(body: &DetailBody) -> String {
    if let Some(reason) = body.dropped {
        return format!("[body dropped: {}]\n", drop_reason_text(reason));
    }
    let text = body.text.as_deref().unwrap_or("");
    let id = &body.id;
    let actor = &body.actor;
    let rev = body.rev;
    let length = text.len();
    let mut out =
        format!("--- body {id} | {length} B | by {actor} rev {rev} | untrusted text ---\n");
    out.push_str(text);
    let lines = body_lines(text);
    let mut dashes = 3usize;
    let closing = loop {
        let fence = format!(
            "{} end body {id} {}",
            "-".repeat(dashes),
            "-".repeat(dashes)
        );
        if lines.iter().any(|line| *line == fence) {
            dashes += 1;
            continue;
        }
        break fence;
    };
    out.push_str(&closing);
    out.push('\n');
    out
}

/// The width of a cell in Unicode scalar values.
fn scalars(text: &str) -> usize {
    text.chars().count()
}

/// The body of a result: the rows in the result's shape, each line ended by LF.
pub fn render_body(body: &Body) -> String {
    render_body_with_child_counts(body, true)
}

pub(crate) fn render_body_with_child_counts(body: &Body, show_child_counts: bool) -> String {
    match &body.shape {
        Shape::Table => render_table(body),
        Shape::Links(links) => render_links(links),
        Shape::Changes(changes) => render_changes(changes),
        Shape::Blockers(blockers) => render_blockers(blockers, show_child_counts),
        Shape::Diff(diff) => render_diff(diff),
        Shape::History(history) => render_history(history),
        Shape::Across(across) => render_across(across),
        Shape::Conflict(conflicts) => render_conflicts(conflicts),
        Shape::Violation(violations) => render_violations(violations),
        Shape::Loop(table) => {
            let mut out = render_table(body);
            let (round, blocking) = table.final_round_and_blocking();
            let outcome = if blocking == 0 {
                "DESIGN APPROVED"
            } else {
                "continue"
            };
            writeln!(
                out,
                "confirmed blockers in round {round}: {blocking} -> {outcome}"
            )
            .expect("writing to a String cannot fail");
            out
        }
        Shape::Node | Shape::NodeWithExtras => {
            let with_extras = matches!(&body.shape, Shape::NodeWithExtras);
            let mut out = String::new();
            for row in &body.rows {
                if let Row::Node(node) = row {
                    let extras = if with_extras {
                        node.extras.as_slice()
                    } else {
                        &[]
                    };
                    out.push_str(&render_node_line_with_child_counts(
                        node,
                        extras,
                        show_child_counts,
                        false,
                    ));
                    out.push('\n');
                }
            }
            out
        }
        // §5.6's detail: the node line, then one line per present field in the chapter's order.
        Shape::Detail => {
            let mut out = String::new();
            for row in &body.rows {
                if let Row::Detail(detail) = row {
                    out.push_str(&render_detail_row(detail));
                }
            }
            out
        }
        // §5.7's tree: each row is a node line indented by two spaces per depth, the root at depth 0.
        Shape::Tree => {
            let mut out = String::new();
            for row in &body.rows {
                if let Row::Node(node) = row {
                    for _ in 0..node.depth {
                        out.push_str("  ");
                    }
                    out.push_str(&render_node_line(node, false));
                    out.push('\n');
                }
            }
            out
        }
    }
}

fn write_named_slot(out: &mut String, text: &str, marked: bool) {
    if marked {
        write_marked(out, text);
    } else {
        out.push_str(text);
    }
}

fn render_conflicts(conflicts: &ConflictBody) -> String {
    let mut out = String::new();
    for row in &conflicts.rows {
        let controlled = contains_display_control(&row.key);
        write_named_slot(&mut out, &row.key, controlled);
        let _ = writeln!(
            out,
            " {} base={} ours={} theirs={} ({} rev {})",
            row.class, row.base, row.ours, row.theirs, row.commit_kind, row.commit_seq,
        );
        if let Some(tx_on) = conflicts
            .tx_on
            .as_deref()
            .filter(|_| row.applicable && !controlled)
        {
            let _ = write!(out, "  resolve: TX ON {tx_on} {{ RESOLVE '");
            for character in row.key.chars() {
                if matches!(character, '\'' | '\\') {
                    out.push('\\');
                }
                out.push(character);
            }
            out.push_str("' TAKE OURS }   (or THEIRS, BASE, VALUE $text)\n");
        }
    }
    out
}

fn render_violations(violations: &ViolationBody) -> String {
    let mut out = String::new();
    let refs = violations.src.as_deref().zip(violations.dst.as_deref());
    for row in &violations.rows {
        write_named_slot(&mut out, &row.key, contains_display_control(&row.key));
        let _ = write!(out, " {} ", row.class);
        write_named_slot(
            &mut out,
            &row.detail,
            contains_display_control(&row.detail) || row.detail.starts_with('"'),
        );
        out.push('\n');
        if let (Some((src, dst)), Some(statement)) = (refs, row.suggested.as_deref()) {
            let _ = writeln!(
                out,
                "  suggested: {statement}, then moirai merge --continue {src} --into {dst}"
            );
        }
    }
    out
}

/// §5.11's named Across body, in the supplied group and ref order.
fn render_across(across: &AcrossBody) -> String {
    let mut out = String::new();
    for group in across.groups() {
        write!(out, "#{}.{}", group.id, group.name).expect("writing to a String cannot fail");
        for (ref_name, value) in &group.values {
            write!(out, " {ref_name}={value}").expect("writing to a String cannot fail");
        }
        out.push_str(" !=\n");
    }
    out
}

/// §5.9's revision prefix, supplied independently from the envelope view.
fn write_history_prefix(out: &mut String, prefix: &HistoryPrefix) {
    write!(
        out,
        "rev {} {} {} {} {} {}",
        prefix.seq,
        prefix.c8,
        render_text(&prefix.ref_name, false),
        render_text(&prefix.actor, false),
        render_text(&prefix.role, false),
        prefix.at,
    )
    .expect("writing to a String cannot fail");
}

fn write_deletion(out: &mut String, deletion: &DeletionDisplay) -> std::fmt::Result {
    write!(out, " {} deleted", deletion.title)?;
    match (deletion.reason.as_deref(), deletion.replacement) {
        (Some(reason), Some(replacement)) => {
            write!(out, " ({reason}, replaced_by #{replacement})")
        }
        (Some(reason), None) => write!(out, " ({reason})"),
        (None, Some(replacement)) => write!(out, " (replaced_by #{replacement})"),
        (None, None) => Ok(()),
    }
}

fn render_history(body: &HistoryBody) -> String {
    use HistoryDisplayContent as Content;

    let mut out = String::new();
    match body.rows() {
        HistoryRows::History(rows) => {
            for row in rows {
                write_history_prefix(&mut out, &row.prefix);
                write!(out, " {} {}", row.op.marker(), row.aspect.label())
                    .expect("writing to a String cannot fail");
                if let Some(name) = &row.name {
                    write!(out, " {name}").expect("writing to a String cannot fail");
                }
                match &row.content {
                    Content::Values { before, after } => write!(out, " {before}->{after}"),
                    Content::Created { node_kind } => write!(out, " {node_kind}"),
                    Content::Deleted(deletion) => write_deletion(&mut out, deletion),
                    Content::BodyCounts {
                        lines,
                        added,
                        removed,
                    } => write!(out, " {lines} lines +{added} -{removed}"),
                    Content::BodyDropped => {
                        out.push_str(" body dropped");
                        Ok(())
                    }
                    Content::Edge { edge_type, target } => {
                        let verb = if row.op == DiffChange::Added {
                            "added"
                        } else {
                            "removed"
                        };
                        write!(out, " {edge_type} #{target} {verb}")
                    }
                }
                .expect("writing to a String cannot fail");
                writeln!(out, " {} via {}", row.message, row.via)
                    .expect("writing to a String cannot fail");
            }
        }
        HistoryRows::Log(rows) => {
            for row in rows {
                write_history_prefix(&mut out, &row.prefix);
                writeln!(out, " {} {} ops:{}", row.kind, row.message, row.ops)
                    .expect("writing to a String cannot fail");
            }
        }
    }
    out
}

fn render_diff(diff: &DiffBody) -> String {
    use DiffDisplayContent as Content;

    let mut out = String::new();
    for row in diff.rows() {
        write!(
            out,
            "{} #{} {} {}",
            row.change.marker(),
            row.id,
            row.kind,
            row.aspect.label()
        )
        .expect("writing to a String cannot fail");
        if let Some(name) = &row.name {
            write!(out, " {name}").expect("writing to a String cannot fail");
        }
        match &row.content {
            Content::Values { before, after } => write!(out, " {before}->{after}"),
            Content::Created { title } => write!(out, " {title} created"),
            Content::Deleted(deletion) => write_deletion(&mut out, deletion),
            Content::BodyCounts {
                lines,
                added,
                removed,
            } => {
                write!(out, " {lines} lines +{added} -{removed}")
            }
            Content::BodyDropped(DiffDropped::Before | DiffDropped::After | DiffDropped::Both) => {
                out.push_str(" body dropped");
                Ok(())
            }
            Content::Edge {
                edge_type,
                target,
                added,
            } => {
                let verb = if *added { "added" } else { "removed" };
                write!(out, " {edge_type} #{target} {verb}")
            }
        }
        .expect("writing to a String cannot fail");
        if let Some(side) = row.side {
            write!(out, " [{}]", side.label()).expect("writing to a String cannot fail");
        }
        if let Some(origin) = &row.origin {
            write!(out, " rev {} {}", origin.seq, origin.actor)
                .expect("writing to a String cannot fail");
        }
        out.push('\n');
    }
    out
}

fn render_blockers(blockers: &BlockersBody, show_child_counts: bool) -> String {
    let mut out = String::new();
    for row in blockers.rows() {
        let mut extras = Vec::with_capacity(4);
        extras.push(("depth".into(), Value::Int(row.depth)));
        if let Some(via) = row.via() {
            extras.push(("via".into(), via));
        }
        extras.push((
            "reason".into(),
            Value::Text {
                text: row.reason.as_str().into(),
                free: false,
            },
        ));
        if let Some(name) = &row.elsewhere_ref {
            extras.push((
                "elsewhere".into(),
                Value::Text {
                    text: name.clone(),
                    free: false,
                },
            ));
        }
        out.push_str(&render_node_line_with_child_counts(
            &row.node,
            &extras,
            show_child_counts,
            row.flagged,
        ));
        out.push('\n');
    }
    out
}

fn render_changes(changes: &ChangesBody) -> String {
    let mut out = String::new();
    for row in changes.rows() {
        let seq = render_value(&Value::Int(row.seq));
        let id = render_value(&Value::Node {
            id: row.id,
            deleted: false,
        });
        write!(
            out,
            "rev {seq} {} {id} {} {}",
            render_text(&row.reference, false),
            render_text(&row.op, false),
            render_text(&row.aspect, false),
        )
        .expect("writing to a String cannot fail");
        if let Some(name) = &row.name {
            out.push(' ');
            out.push_str(&render_text(name, false));
        }
        out.push(' ');
        out.push_str(&render_text(&row.actor, false));
        out.push('\n');
    }
    out
}

fn r16_missing_principal_text(state: LinksState, code: u64) -> Option<&'static str> {
    match (state, code) {
        (LinksState::Missing, 44) => Some("not representable on this OS"),
        (LinksState::Missing, 45) => Some("unrepresentable path"),
        _ => None,
    }
}

fn render_links(links: &LinksBody) -> String {
    let mut out = String::new();
    let mut has_evidence = false;
    for row in links.rows() {
        let handle = row.handle;
        let state = row.state.as_str();
        write!(out, "{handle}  {state:<20}  {}", row.path)
            .expect("writing to a String cannot fail");
        if let Some(now) = &row.now {
            out.push_str(" -> ");
            out.push_str(now);
        }
        out.push_str("  ");
        for (index, part) in row.parts.iter().enumerate() {
            if index != 0 {
                out.push_str(" | ");
            }
            if let Some(text) = r16_missing_principal_text(row.state, part.code) {
                out.push_str(text);
            } else {
                out.push_str(&part.text);
            }
        }
        match row.action {
            None => {}
            Some(LinksAction::Evidence) => {
                has_evidence = true;
                write!(out, " | verify {handle}").expect("writing to a String cannot fail");
            }
            Some(LinksAction::Sync) => out.push_str(" | moirai links sync"),
            Some(LinksAction::ConfirmFile { id }) => {
                write!(out, " | moirai links fix {id} --confirm")
                    .expect("writing to a String cannot fail");
            }
        }
        out.push('\n');
    }
    if has_evidence {
        out.push_str("verify #N: moirai file where N --evidence\n");
    }
    out
}

/// §5.5's table: the line of column names, then one line per row; columns are separated by two spaces, every
/// column but the last is padded to the width in Unicode scalar values of its widest cell on the page (the name
/// line included), and no line has a trailing space - a cell that renders empty at the end of a row leaves no
/// trailing separator, so the line's trailing spaces are dropped.
///
/// A table with no column name prints no name line, so a body with neither names nor rows prints nothing. A table
/// body holds cell rows: a node row prints no line, and no rung-1 case carries one.
pub fn render_table(body: &Body) -> String {
    let (columns, body_rows) = match &body.shape {
        Shape::Loop(table) => table.table(),
        Shape::Links(_)
        | Shape::Changes(_)
        | Shape::Blockers(_)
        | Shape::Diff(_)
        | Shape::History(_)
        | Shape::Across(_)
        | Shape::Conflict(_)
        | Shape::Violation(_) => {
            return String::new();
        }
        _ => (body.columns.as_slice(), body.rows.as_slice()),
    };
    render_table_grid(columns, body_rows, std::iter::empty())
}

/// Renders the grid using the supplied ordered positions of reserved body marks.
pub(crate) fn render_table_grid(
    columns: &[String],
    body_rows: &[Row],
    body_positions: impl Iterator<Item = (usize, usize)>,
) -> String {
    let mut body_positions = body_positions.peekable();
    let mut rows: Vec<Vec<String>> = Vec::new();
    if !columns.is_empty() {
        rows.push(columns.to_vec());
    }
    for (row_index, row) in body_rows.iter().enumerate() {
        if let Row::Cells(cells) = row {
            let cells = cells.iter().enumerate().map(|(column_index, cell)| {
                if body_positions
                    .next_if_eq(&(row_index, column_index))
                    .is_some()
                {
                    "{body}".to_owned()
                } else {
                    render_value(cell)
                }
            });
            rows.push(cells.collect());
        }
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0usize; width];
    for row in &rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(scalars(cell));
        }
    }
    let mut out = String::new();
    for row in &rows {
        let last = row.len().saturating_sub(1);
        let mut line = String::new();
        for (index, cell) in row.iter().enumerate() {
            if index > 0 {
                line.push_str("  ");
            }
            line.push_str(cell);
            if index < last {
                for _ in 0..widths[index].saturating_sub(scalars(cell)) {
                    line.push(' ');
                }
            }
        }
        out.push_str(line.trim_end_matches(' '));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{
        Body, DetailBody, DetailField, DetailRow, DropReason, Flag, NodeRow, Row, Shape, Tombstone,
        Value, load,
    };

    fn node(id: u64, kind: &str, status: &str) -> NodeRow {
        NodeRow {
            id,
            kind: kind.to_string(),
            status: status.to_string(),
            priority: None,
            severity: None,
            f_kind: None,
            round: None,
            local_id: None,
            criticality: None,
            authority: None,
            title: "Title here".to_string(),
            keys: Vec::new(),
            extras: Vec::new(),
            flags: Vec::new(),
            tombstone: None,
            depth: 0,
        }
    }

    fn cell(text: &str) -> Value {
        Value::Text {
            text: text.to_string(),
            free: false,
        }
    }

    fn row(cells: &[&str]) -> Row {
        Row::Cells(cells.iter().map(|text| cell(text)).collect())
    }

    fn table(columns: &[&str], rows: Vec<Row>) -> Body {
        Body {
            shape: Shape::Table,
            columns: columns.iter().map(|name| name.to_string()).collect(),
            rows,
        }
    }

    #[test]
    fn a_table_pads_to_the_widest_cell_in_scalars_and_leaves_no_trailing_space() {
        let body = table(&["a", "bb"], vec![row(&["1", "22"]), row(&["333", "4"])]);
        let text = render_table(&body);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "a    bb");
        assert_eq!(lines[1], "1    22");
        assert_eq!(lines[2], "333  4");
        for line in &lines {
            assert!(!line.ends_with(' '), "no trailing space: {line:?}");
        }
        let wide = table(
            &["x", "y"],
            vec![row(&["\u{e9}", "1"]), row(&["\u{e9}\u{e9}", "2"])],
        );
        let text = render_table(&wide);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "x     y");
        assert_eq!(lines[1], "\"\u{e9}\"   1");
        assert_eq!(lines[2], "\"\u{e9}\u{e9}\"  2");
        for line in &lines {
            assert!(!line.ends_with(' '), "no trailing space: {line:?}");
        }
        // A cell that renders empty at the end of a row leaves no trailing separator either: the two spaces
        // before it are not the end of the line.
        let ragged = table(
            &["a", ""],
            vec![Row::Cells(vec![cell("1"), Value::Enum(String::new())])],
        );
        let text = render_table(&ragged);
        assert_eq!(text, "a\n1\n");
        for line in text.lines() {
            assert!(!line.ends_with(' '), "no trailing space: {line:?}");
        }
    }

    #[test]
    fn a_node_line_prints_its_fields_in_the_order_of_5_3() {
        let mut row = node(51, "task", "open");
        row.priority = Some(1);
        row.criticality = Some("critical".to_string());
        row.authority = Some("owner".to_string());
        row.keys = vec![("parent".to_string(), "#9".to_string())];
        row.flags = vec![Flag::Blocked];
        let expected = "#51 task open P1 critical owner \"Title here\" parent:#9 BLOCKED";
        assert_eq!(render_node_line(&row, false), expected);
        // §5.3 item 7: the kind keys print in the chapter's order whatever order the input gives them, a key the
        // row's kind does not carry is not printed, and an empty value is omitted.
        let mut unordered = node(52, "task", "open");
        unordered.priority = Some(2);
        unordered.keys = vec![
            ("children".to_string(), "2/5".to_string()),
            ("about".to_string(), "#133".to_string()),
            ("parent".to_string(), "#9".to_string()),
        ];
        let expected = "#52 task open P2 \"Title here\" parent:#9 children:2/5";
        assert_eq!(render_node_line(&unordered, false), expected);
        let mut empty = node(53, "finding", "open");
        empty.keys = vec![("about".to_string(), String::new())];
        let expected = "#53 finding open \"Title here\"";
        assert_eq!(render_node_line(&empty, false), expected);
        // §5.3 item 7 fixes each kind's key set and the order they print in: a task carries six keys, a finding,
        // a rule and an artifact one each. The input gives the task's six keys in the reverse of that order.
        let mut every_key = node(411, "task", "open");
        every_key.priority = Some(2);
        every_key.keys = vec![
            ("children".to_string(), "3/7".to_string()),
            ("lease".to_string(), "dev#4(2h)".to_string()),
            ("labels".to_string(), "perf,storage".to_string()),
            ("inherited".to_string(), "#342".to_string()),
            ("blockers".to_string(), "#318,#327".to_string()),
            ("parent".to_string(), "#305".to_string()),
        ];
        let expected = "#411 task open P2 \"Title here\" parent:#305 blockers:#318,#327 \
inherited:#342 labels:perf,storage lease:dev#4(2h) children:3/7";
        assert_eq!(render_node_line(&every_key, false), expected);
        let mut about = node(412, "finding", "open");
        about.keys = vec![("about".to_string(), "#907".to_string())];
        let expected = "#412 finding open \"Title here\" about:#907";
        assert_eq!(render_node_line(&about, false), expected);
        let mut applies = node(413, "rule", "open");
        applies.keys = vec![(
            "applies_to".to_string(),
            "crates/moirai-lqbench/**".to_string(),
        )];
        let expected = "#413 rule open \"Title here\" applies_to:crates/moirai-lqbench/**";
        assert_eq!(render_node_line(&applies, false), expected);
        let mut state = node(414, "artifact", "open");
        state.keys = vec![("state".to_string(), "live".to_string())];
        let expected = "#414 artifact open \"Title here\" state:live";
        assert_eq!(render_node_line(&state, false), expected);
    }

    #[test]
    fn a_tombstone_row_prints_its_rev_clause() {
        let mut row = node(77, "task", "open");
        row.priority = Some(3);
        row.tombstone = Some(Tombstone {
            seq: 1203,
            c8: "c1a2b3c4".to_string(),
            actor: "dev#2".to_string(),
            reason: "superseded".to_string(),
            replacement: Some("#88".to_string()),
        });
        let expected =
            "#77 task deleted P3 \"Title here\" (rev 1203 c1a2b3c4 by dev#2 \"superseded\" -> #88)";
        assert_eq!(render_node_line(&row, false), expected);
        let mut plain = row.clone();
        if let Some(tombstone) = plain.tombstone.as_mut() {
            tombstone.replacement = None;
        }
        let expected =
            "#77 task deleted P3 \"Title here\" (rev 1203 c1a2b3c4 by dev#2 \"superseded\")";
        assert_eq!(render_node_line(&plain, false), expected);
    }

    #[test]
    fn priority_prints_as_p0_to_p4_in_a_node_line_and_as_an_integer_in_a_table() {
        for priority in 0..=4 {
            let mut row = node(51, "task", "open");
            row.priority = Some(priority);
            let line = render_node_line(&row, false);
            assert!(line.contains(&format!("P{priority}")), "{line}");
        }
        assert_eq!(render_value(&Value::Priority(2)), "2");
    }

    #[test]
    fn a_node_with_extras_prints_name_value_before_the_flags() {
        let mut row = node(90, "task", "open");
        row.priority = Some(2);
        row.extras = vec![
            ("weight".to_string(), Value::Int(3)),
            (
                "target".to_string(),
                Value::Node {
                    id: 90,
                    deleted: false,
                },
            ),
            ("note".to_string(), Value::Absent),
        ];
        row.flags = vec![Flag::Suspect];
        let expected = "#90 task open P2 \"Title here\" weight=3 target=#90 SUSPECT";
        assert_eq!(render_node_line(&row, true), expected);
        let without = "#90 task open P2 \"Title here\" SUSPECT";
        assert_eq!(render_node_line(&row, false), without);
    }

    fn detail_field(name: &str, code: u8, decl: u64, value: Value) -> DetailField {
        DetailField {
            name: name.to_string(),
            code,
            decl,
            value,
        }
    }

    #[test]
    fn a_detail_row_prints_its_node_line_then_two_space_field_lines() {
        // §5.6: the node line, then one line per present field: two spaces, the field name, `: `, the value.
        // The order is the chapter's: the groups print in the order code 1, code 3, code 4, and each group in
        // ascending `decl`; the input gives the fields in another order.
        let row = DetailRow {
            node: node(204, "task", "in_progress"),
            fields: vec![
                detail_field(
                    "acceptance",
                    4,
                    23,
                    Value::Text {
                        text: "the index compacts without a reader stall".to_string(),
                        free: true,
                    },
                ),
                detail_field(
                    "due",
                    3,
                    16,
                    Value::Timestamp("2026-04-09T17:30Z".to_string()),
                ),
                detail_field("confidence", 1, 7, Value::Enum("unset".to_string())),
                detail_field("estimate", 4, 25, Value::Int(12)),
                detail_field("resolution", 1, 4, Value::Enum("wontfix".to_string())),
                detail_field("work_kind", 4, 20, Value::Enum("refactor".to_string())),
            ],
            body: None,
        };
        let text = render_detail_row(&row);
        let expected = concat!(
            "#204 task in_progress \"Title here\"\n",
            "  resolution: wontfix\n",
            "  confidence: unset\n",
            "  due: 2026-04-09T17:30Z\n",
            "  work_kind: refactor\n",
            "  acceptance: \"the index compacts without a reader stall\"\n",
            "  estimate: 12\n",
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn an_owner_quote_field_line_prints_quoted_in_the_field_block_group() {
        // §5.16's last sentence: `owner_quote` prints as a detail field line in the field-block group ([F08 §8.4.2]
        // code 4) at its `decl`, always quoted. The text below is bare-eligible, so a `free: false` value would
        // print it bare and this pin would go red.
        let row = DetailRow {
            node: node(204, "task", "in_progress"),
            fields: vec![
                detail_field(
                    "owner_quote",
                    4,
                    25,
                    Value::Text {
                        text: "owner-ruling-settled".to_string(),
                        free: true,
                    },
                ),
                detail_field(
                    "due",
                    3,
                    16,
                    Value::Timestamp("2026-04-09T17:30Z".to_string()),
                ),
                detail_field("resolution", 1, 4, Value::Enum("wontfix".to_string())),
                detail_field("work_kind", 4, 20, Value::Enum("refactor".to_string())),
            ],
            body: None,
        };
        let text = render_detail_row(&row);
        let expected = concat!(
            "#204 task in_progress \"Title here\"\n",
            "  resolution: wontfix\n",
            "  due: 2026-04-09T17:30Z\n",
            "  work_kind: refactor\n",
            "  owner_quote: \"owner-ruling-settled\"\n",
        );
        assert_eq!(text, expected);
    }

    fn detail_input(fields: &str) -> String {
        format!(
            r##"{{
  "header": {{ "branch": "lane/t", "rev": {{ "kind": "seq", "seq": 7 }}, "rows": 1 }},
  "reads": [],
  "body": {{
    "shape": "detail",
    "columns": [],
    "rows": [ {{ "detail": {{ "node": {{ "id": 204, "kind": "task", "status": "in_progress", "title": "T",
      "keys": [], "extras": [], "flags": [], "depth": 0 }}, "fields": [ {fields} ] }} }} ]
  }},
  "footer": {{ "live_page": false, "duplicate_rows": 0, "diagnostics": [] }}
}}"##
        )
    }

    #[test]
    fn a_loaded_owner_quote_field_prints_quoted_in_the_field_block_group() {
        // The loader and the printer over one case: the accepted `owner_quote` form loads and prints as a quoted
        // detail line in the field-block group at its `decl`, after the code-1 and the code-3 groups. The loaded
        // field is pinned as well, so a field stored under another code or another `decl` is caught.
        let fields = concat!(
            r#"{ "name": "owner_quote", "code": 4, "decl": 25, "value": { "type": "text", "text": "owner-ruling-settled", "free": true } }"#,
            ", ",
            r#"{ "name": "due", "code": 3, "decl": 16, "value": { "type": "timestamp", "timestamp": "2026-04-09T17:30Z" } }"#,
            ", ",
            r#"{ "name": "resolution", "code": 1, "decl": 4, "value": { "type": "enum", "enum": "wontfix" } }"#,
            ", ",
            r#"{ "name": "work_kind", "code": 4, "decl": 20, "value": { "type": "enum", "enum": "refactor" } }"#,
        );
        let input = load(&detail_input(fields)).expect("an owner_quote of storage code 4 loads");
        let row = match &input.body.rows[0] {
            Row::Detail(row) => row,
            other => panic!("a detail row is loaded, not {other:?}"),
        };
        let field = row
            .fields
            .iter()
            .find(|field| field.name == "owner_quote")
            .expect("the owner_quote field is loaded");
        assert_eq!(field.code, 4);
        assert_eq!(field.decl, 25);
        assert_eq!(
            field.value,
            Value::Text {
                text: "owner-ruling-settled".to_string(),
                free: true,
            }
        );
        let text = render_detail_row(row);
        let expected = concat!(
            "#204 task in_progress \"T\"\n",
            "  resolution: wontfix\n",
            "  due: 2026-04-09T17:30Z\n",
            "  work_kind: refactor\n",
            "  owner_quote: \"owner-ruling-settled\"\n",
        );
        assert_eq!(text, expected);
    }

    fn detail_body(
        id: &str,
        actor: &str,
        rev: u64,
        text: Option<&str>,
        dropped: Option<DropReason>,
    ) -> DetailBody {
        DetailBody {
            id: id.to_string(),
            actor: actor.to_string(),
            rev,
            text: text.map(|text| text.to_string()),
            dropped,
        }
    }

    #[test]
    fn a_body_fence_prints_its_id_byte_count_actor_and_rev() {
        // §5.16: `--- body <id> | <n> B | by <actor> rev <seq> | untrusted text ---`, the body bytes, then
        // `--- end body <id> ---`; `<n>` is the byte length of the body text.
        let row = DetailRow {
            node: node(318, "task", "in_progress"),
            fields: vec![detail_field("estimate", 4, 25, Value::Int(8))],
            body: Some(detail_body(
                "#318",
                "dev#2",
                1203,
                Some("first pass: fold the shards\nsecond pass: verify the reader\n"),
                None,
            )),
        };
        let text = render_detail_row(&row);
        let expected = concat!(
            "#318 task in_progress \"Title here\"\n",
            "  estimate: 8\n",
            "--- body #318 | 59 B | by dev#2 rev 1203 | untrusted text ---\n",
            "first pass: fold the shards\n",
            "second pass: verify the reader\n",
            "--- end body #318 ---\n",
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn a_body_fence_grows_until_no_body_line_equals_the_closing_fence() {
        // §5.16: if the body contains a line equal to the closing fence, the fence gains `-` characters on both
        // sides until no body line equals it. The sentence names the closing fence, so the opening fence does
        // not grow even when a body line equals it (R-329 item 1).
        let head = "--- end body #318 ---\n---- end body #318 ----\n";
        // The body carries a line equal to the opening fence, whose `<n>` is the byte length of the whole body
        // text: the fence and the count are solved together and the count is stable after one step.
        let mut opening = String::new();
        let mut body_text = String::new();
        for _ in 0..3 {
            opening = format!(
                "--- body #318 | {} B | by dev#2 rev 1203 | untrusted text ---",
                head.len() + opening.len() + 1
            );
            body_text = format!("{head}{opening}\n");
        }
        let row = DetailRow {
            node: node(318, "task", "open"),
            fields: Vec::new(),
            body: Some(detail_body("#318", "dev#2", 1203, Some(&body_text), None)),
        };
        let text = render_detail_row(&row);
        let expected = format!(
            "#318 task open \"Title here\"\n{opening}\n{body_text}----- end body #318 -----\n"
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn a_dropped_body_prints_one_line_in_place_of_the_fence() {
        // §5.16: a body whose bytes the owner dropped prints, in place of the fenced body, the one line
        // `[body dropped: <reason>]`, with no fence line at all.
        for (reason, name) in [
            (DropReason::Secret, "secret"),
            (DropReason::Private, "private"),
            (DropReason::Other, "other"),
        ] {
            let row = DetailRow {
                node: node(409, "finding", "open"),
                fields: vec![detail_field(
                    "confidence",
                    1,
                    7,
                    Value::Enum("confirmed".to_string()),
                )],
                body: Some(detail_body("#409", "owner#1", 1187, None, Some(reason))),
            };
            let text = render_detail_row(&row);
            let expected = format!(
                "#409 finding open \"Title here\"\n  confidence: confirmed\n[body dropped: {name}]\n"
            );
            assert_eq!(text, expected);
            assert!(!text.contains("--- body"), "{text}");
            assert!(!text.contains("--- end body"), "{text}");
        }
    }

    #[test]
    fn a_tree_row_indents_two_spaces_per_depth() {
        let mut root = node(301, "task", "open");
        root.depth = 0;
        let mut child = node(302, "task", "open");
        child.depth = 1;
        let mut grandchild = node(303, "task", "done");
        grandchild.depth = 2;
        let body = Body {
            shape: Shape::Tree,
            columns: Vec::new(),
            rows: vec![
                Row::Node(Box::new(root)),
                Row::Node(Box::new(child)),
                Row::Node(Box::new(grandchild)),
            ],
        };
        let text = render_body(&body);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "#301 task open \"Title here\"");
        assert_eq!(lines[1], "  #302 task open \"Title here\"");
        assert_eq!(lines[2], "    #303 task done \"Title here\"");
    }
}
