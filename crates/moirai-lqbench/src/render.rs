//! §2.4's order: the header line, any reader note, the reading echo, the body and the footer block.
//! Each line ends with LF. A supplied page continuation or budget stop is the final optional footer line (§6.1).

use std::fmt::{Arguments, Write as _};
use std::num::NonZeroU64;

use crate::echo::render_echo;
use crate::footer::{
    BudgetStopDisplay, BudgetUse, HintDisplay, append_budget_stop, append_budget_use,
    append_page_continuation, render_footer_with_hints,
};
use crate::header::{
    SearchDisplay, ordinary_header_parts, ordinary_header_parts_with_moved_view,
    render_compact_header, render_compact_header_with_marker, render_header, render_reader_note,
};
use crate::input::{
    DetailBody, Input, LinksState, LoadResult, NormalizationCollisionMarker, Rev, Row, Shape,
    Value, View,
};
use crate::shape::{
    append_node_line_with_body_marks, render_body_with_child_counts, render_compact_node_body,
    render_detail_body, render_detail_row_with_uid, render_table_grid,
};

/// Renders one input: the result's bytes, LF-ended.
pub fn render(input: &Input) -> String {
    render_result(input, true)
}

/// Renders the F19 §4.6 marker fragment, without a line ending.
pub fn render_normalization_collision_marker(facts: NormalizationCollisionMarker) -> String {
    let state = LinksState::Ambiguous.as_str();
    let handle = facts.handle();
    let qualified = format!("[{state} (normalization collision) | verify {handle}]");
    if qualified.len() > 50 {
        format!("[{state} | verify {handle}]")
    } else {
        qualified
    }
}

/// Renders the ordinary result with the caller's selected budget-use entries.
pub fn render_with_budget_use(input: &Input, budget_use: &[BudgetUse<'_>]) -> String {
    render_ordinary_result_with_footer(input, true, None, &[], budget_use)
}

/// Renders an ordinary result with a supplied budget stop as its final line.
pub fn render_with_budget_stop_display(
    input: &Input,
    budget_use: &[BudgetUse<'_>],
    stop: &BudgetStopDisplay<'_>,
) -> String {
    let body = render_body_with_child_counts(&input.body, true);
    render_ordinary_envelope_with_end(
        input,
        &body,
        None,
        &[],
        budget_use,
        FooterEnd::BudgetStop(stop),
        None,
    )
}

/// Renders the ordinary result with the caller's selected hints in the supplied order.
/// Each line copies the supplied class name and message verbatim and ends with LF.
/// An empty slice renders the same bytes as [`render`].
pub fn render_with_hints(input: &Input, hints: &[HintDisplay<'_>]) -> String {
    render_ordinary_result_with_footer(input, true, None, hints, &[])
}

/// The supplied continuation display for one ordinary page.
pub struct PageDisplay<'a> {
    /// Nonempty, prepared single-line marker without CR or LF.
    pub marker: &'a str,
    /// The remaining row count, when known.
    pub remaining_rows: Option<u64>,
    /// Nonempty, prepared single-line rerun text without CR or LF.
    pub rerun_text: &'a str,
}

/// Renders an ordinary result with a supplied continuation at both ends.
///
/// The marker and rerun text must be nonempty, prepared single-line fields for the same page,
/// with neither CR nor LF. Both are copied verbatim.
pub fn render_with_page_display(input: &Input, page: &PageDisplay<'_>) -> String {
    let body = render_body_with_child_counts(&input.body, true);
    render_ordinary_envelope_with_page(input, &body, None, &[], &[], Some(page))
}

/// Renders an ordinary result with a supplied moved-view commit count in the header.
///
/// An optional outbound page uses the same prepared fields as [`render_with_page_display`].
pub fn render_with_moved_view_count(
    input: &Input,
    moved_commits: u64,
    page: Option<&PageDisplay<'_>>,
) -> String {
    let body = render_body_with_child_counts(&input.body, true);
    render_ordinary_envelope_with_end(
        input,
        &body,
        None,
        &[],
        &[],
        page.map_or(FooterEnd::None, FooterEnd::Page),
        Some(moved_commits),
    )
}

/// One supplied projected body position in an ordinary Table.
#[derive(Clone, Copy)]
pub struct TableBodyDisplay<'a> {
    /// Zero-based displayed row.
    pub row_index: usize,
    /// Zero-based projected column.
    pub column_index: usize,
    /// The record or a position withheld by the projection.
    pub body: ProjectedBody<'a>,
}

/// The supplied display state at a projected body position.
#[derive(Clone, Copy)]
pub enum ProjectedBody<'a> {
    /// A complete supplied body or an owner-dropped replacement.
    Record(&'a DetailBody),
    /// The projection withheld this body.
    Withheld,
}

/// Renders the ordinary Table with supplied projected bodies and an optional prepared page.
///
/// A populated facts slice requires rectangular Table cell rows. Facts are in displayed row and
/// projected column order, with one fact per supplied position and an absent scalar at each
/// position. A withheld position requires the result's supplied bodies-dropped footer fact.
/// Each record supplies either LF-ended text or an owner-drop reason.
/// Page fields follow the preconditions of [`render_with_page_display`].
pub fn render_with_table_bodies(
    input: &Input,
    facts: &[TableBodyDisplay<'_>],
    page: Option<&PageDisplay<'_>>,
) -> LoadResult<String> {
    if input.body.shape != Shape::Table {
        return Err("input.body.shape: body display requires the Table shape".to_owned());
    }
    if facts.is_empty() {
        return Ok(page.map_or_else(
            || render(input),
            |page| render_with_page_display(input, page),
        ));
    }
    validate_table_bodies(input, facts)?;

    let marked_positions = facts.iter().filter_map(|fact| match fact.body {
        ProjectedBody::Record(_) => Some((fact.row_index, fact.column_index)),
        ProjectedBody::Withheld => None,
    });
    let mut body = render_table_grid(&input.body.columns, &input.body.rows, marked_positions);
    for fact in facts {
        if let ProjectedBody::Record(record) = fact.body {
            body.push_str(&render_detail_body(record));
        }
    }
    Ok(render_ordinary_envelope_with_page(
        input,
        &body,
        None,
        &[],
        &[],
        page,
    ))
}

fn validate_table_bodies(input: &Input, facts: &[TableBodyDisplay<'_>]) -> LoadResult<()> {
    let rows = &input.body.rows;
    let columns = input.body.columns.len();
    for (row, value) in rows.iter().enumerate() {
        let Row::Cells(cells) = value else {
            return Err(format!("input.body.rows[{row}]: expected a Table cell row"));
        };
        if cells.len() != columns {
            return Err(format!(
                "input.body.rows[{row}]: expected {columns} cells, got {}",
                cells.len()
            ));
        }
    }

    let mut previous = None;
    for (index, fact) in facts.iter().enumerate() {
        let row = fact.row_index;
        let column = fact.column_index;
        let Some(Row::Cells(cells)) = rows.get(row) else {
            return Err(format!(
                "table_bodies[{index}].row_index: displayed row {row} is out of range"
            ));
        };
        let Some(cell) = cells.get(column) else {
            return Err(format!(
                "table_bodies[{index}].column_index: projected column {column} is out of range"
            ));
        };
        let position = (row, column);
        if let Some((previous_row, previous_column)) = previous {
            if position == (previous_row, previous_column) {
                return Err(format!(
                    "table_bodies[{index}].column_index: duplicate displayed position ({row}, {column})"
                ));
            }
            if position < (previous_row, previous_column) {
                return Err(format!(
                    "table_bodies[{index}]: displayed position ({row}, {column}) must follow ({previous_row}, {previous_column})"
                ));
            }
        }
        previous = Some(position);
        if !matches!(cell, Value::Absent) {
            return Err(format!(
                "table_bodies[{index}]: displayed position ({row}, {column}) requires an absent cell"
            ));
        }
        match fact.body {
            ProjectedBody::Record(record) => {
                validate_projected_record(record, format_args!("table_bodies[{index}].body"))?
            }
            ProjectedBody::Withheld if !input.footer.bodies_dropped => {
                return Err(format!(
                    "table_bodies[{index}]: a withheld body requires input.footer.bodies_dropped"
                ));
            }
            ProjectedBody::Withheld => {}
        }
    }
    Ok(())
}

fn validate_projected_record(record: &DetailBody, field: Arguments<'_>) -> LoadResult<()> {
    match (record.text.as_deref(), record.dropped) {
        (Some(_), Some(_)) => Err(format!(
            "{field}: a body carries a text or a drop reason, not both"
        )),
        (None, None) => Err(format!("{field}: a body carries a text or a drop reason")),
        (Some(text), None) if !text.ends_with('\n') => {
            Err(format!("{field}.text: a body text must end with LF"))
        }
        _ => Ok(()),
    }
}

/// One supplied projected body position in an ordinary node-with-extras row.
#[derive(Clone, Copy)]
pub struct NodeExtraBodyDisplay<'a> {
    /// Zero-based displayed row.
    pub row_index: usize,
    /// Zero-based position in the row's supplied extras before omission, excluding the node.
    pub extra_index: usize,
    /// The record or a position withheld by the projection.
    pub body: ProjectedBody<'a>,
}

/// Renders the ordinary node-with-extras result with projected bodies and an optional prepared page.
///
/// A populated facts slice requires node rows. Facts address absent placeholders in each row's
/// extras in strictly ascending row and extra order. Each record supplies LF-ended text or an
/// owner-drop reason. A withheld position is omitted and requires the supplied bodies-dropped footer
/// fact. Page fields follow the preconditions of [`render_with_page_display`].
pub fn render_with_node_extra_bodies(
    input: &Input,
    facts: &[NodeExtraBodyDisplay<'_>],
    page: Option<&PageDisplay<'_>>,
) -> LoadResult<String> {
    if input.body.shape != Shape::NodeWithExtras {
        return Err(
            "input.body.shape: body display requires the node-with-extras shape".to_owned(),
        );
    }
    if facts.is_empty() {
        return Ok(page.map_or_else(
            || render(input),
            |page| render_with_page_display(input, page),
        ));
    }
    validate_node_extra_bodies(input, facts)?;
    let body = render_node_extra_body(input, facts, false);
    Ok(render_ordinary_envelope_with_page(
        input,
        &body,
        None,
        &[],
        &[],
        page,
    ))
}

fn validate_node_extra_bodies(input: &Input, facts: &[NodeExtraBodyDisplay<'_>]) -> LoadResult<()> {
    let rows = &input.body.rows;
    for (row_index, row) in rows.iter().enumerate() {
        if !matches!(row, Row::Node(_)) {
            return Err(format!("input.body.rows[{row_index}]: expected a node row"));
        }
    }

    let mut previous = None;
    for (index, fact) in facts.iter().enumerate() {
        let row = fact.row_index;
        let extra = fact.extra_index;
        let Some(Row::Node(node)) = rows.get(row) else {
            return Err(format!(
                "node_extra_bodies[{index}].row_index: displayed row {row} is out of range"
            ));
        };
        let Some((_, value)) = node.extras.get(extra) else {
            return Err(format!(
                "node_extra_bodies[{index}].extra_index: projected extra {extra} is out of range"
            ));
        };
        let position = (row, extra);
        if let Some((previous_row, previous_extra)) = previous {
            if position == (previous_row, previous_extra) {
                return Err(format!(
                    "node_extra_bodies[{index}].extra_index: duplicate displayed position ({row}, {extra})"
                ));
            }
            if position < (previous_row, previous_extra) {
                return Err(format!(
                    "node_extra_bodies[{index}]: displayed position ({row}, {extra}) must follow ({previous_row}, {previous_extra})"
                ));
            }
        }
        previous = Some(position);
        if !matches!(value, Value::Absent) {
            return Err(format!(
                "node_extra_bodies[{index}]: displayed position ({row}, {extra}) requires an absent extra"
            ));
        }
        match fact.body {
            ProjectedBody::Record(record) => {
                validate_projected_record(record, format_args!("node_extra_bodies[{index}].body"))?
            }
            ProjectedBody::Withheld if !input.footer.bodies_dropped => {
                return Err(format!(
                    "node_extra_bodies[{index}]: a withheld body requires input.footer.bodies_dropped"
                ));
            }
            ProjectedBody::Withheld => {}
        }
    }
    Ok(())
}

fn render_node_extra_body(
    input: &Input,
    mut facts: &[NodeExtraBodyDisplay<'_>],
    compact: bool,
) -> String {
    let mut out = String::new();
    for (row_index, row) in input.body.rows.iter().enumerate() {
        let Row::Node(node) = row else {
            unreachable!("validated node-with-extras display contains only node rows");
        };
        let count = facts
            .iter()
            .take_while(|fact| fact.row_index == row_index)
            .count();
        let (row_facts, remaining) = facts.split_at(count);
        facts = remaining;

        let marked_indices = row_facts.iter().filter_map(|fact| match fact.body {
            ProjectedBody::Record(_) => Some(fact.extra_index),
            ProjectedBody::Withheld => None,
        });
        append_node_line_with_body_marks(&mut out, node, marked_indices, compact);
        for fact in row_facts {
            if let ProjectedBody::Record(record) = fact.body {
                out.push_str(&render_detail_body(record));
            }
        }
    }
    out
}

/// The supplied display text and the row it belongs to in an ordinary Detail result.
#[derive(Clone, Copy)]
pub struct DetailUidDisplay<'a> {
    pub row_index: usize,
    pub node_id: u64,
    pub text: &'a str,
}

/// Renders an ordinary Detail result with one supplied UID for each row in body order.
///
/// Each fact must match the zero-based row slot and that row's node number. The caller supplies
/// preformatted 32-digit lower-case hexadecimal text and keeps `uid` out of each row's generic fields.
pub fn render_with_detail_uids(input: &Input, uids: &[DetailUidDisplay<'_>]) -> LoadResult<String> {
    if input.body.shape != Shape::Detail {
        return Err("input.body.shape: UID display requires the Detail shape".to_owned());
    }
    let row_count = input.body.rows.len();
    if uids.len() != row_count {
        return Err(format!(
            "uids: expected one fact for each of {row_count} Detail rows, got {}",
            uids.len()
        ));
    }

    let mut body = String::new();
    for (index, (row, uid)) in input.body.rows.iter().zip(uids).enumerate() {
        let Row::Detail(detail) = row else {
            return Err(format!("input.body.rows[{index}]: expected a Detail row"));
        };
        if uid.row_index != index {
            return Err(format!(
                "uids[{index}].row_index: expected {index}, got {}",
                uid.row_index
            ));
        }
        if uid.node_id != detail.node.id {
            return Err(format!(
                "uids[{index}].node_id: expected {}, got {}",
                detail.node.id, uid.node_id
            ));
        }
        body.push_str(&render_detail_row_with_uid(detail, Some(uid.text)));
    }
    Ok(render_ordinary_envelope(input, &body, None, &[], &[]))
}

/// Renders an ordinary result with supplied search facts on its header.
pub fn render_with_search(input: &Input, search: &SearchDisplay) -> String {
    render_ordinary_result(input, true, Some(search))
}

/// Renders a typed read invocation. The recomputation request and any header report are independent.
pub fn render_for_read(input: &Input, recompute_requested: bool) -> String {
    render_result(input, shows_child_counts(input, recompute_requested))
}

/// Renders an already selected flat compact node page as LF-ended text (§5.18).
///
/// The rows supply their display kind, resolved live status, title and ordinary flags. The suggested limit
/// is printed as supplied. A wrong shape, nonnode row, mismatched header count or projected-body loss is refused.
pub fn render_compact_nodes(input: &Input, suggested_limit: NonZeroU64) -> LoadResult<String> {
    render_compact_nodes_with_budget_use(input, suggested_limit, &[])
}

/// Renders the checked flat compact node page with the caller's selected budget-use entries.
pub fn render_compact_nodes_with_budget_use(
    input: &Input,
    suggested_limit: NonZeroU64,
    budget_use: &[BudgetUse<'_>],
) -> LoadResult<String> {
    if !matches!(input.body.shape, Shape::Node) {
        return Err("input.body.shape: compact node text requires the plain node shape".to_owned());
    }
    render_compact_node_page(input, suggested_limit, budget_use, &[], None)
}

/// Renders an already selected compact node page with supplied projected columns (§5.18).
///
/// Present projected values are printed in supplied order. The suggested limit is printed as supplied.
/// A wrong shape, nonnode row, mismatched header count or projected-body loss is refused.
pub fn render_compact_nodes_with_extras(
    input: &Input,
    suggested_limit: NonZeroU64,
) -> LoadResult<String> {
    render_compact_nodes_with_extra_bodies(input, &[], suggested_limit, &[])
}

/// Renders an already selected compact node-with-extras page with supplied projected bodies.
///
/// The supplied rows must match the header count. Body facts follow
/// [`render_with_node_extra_bodies`]. An empty facts slice retains the compact no-body-loss guard.
/// The suggested limit and budget-use entries are printed as supplied.
pub fn render_compact_nodes_with_extra_bodies(
    input: &Input,
    facts: &[NodeExtraBodyDisplay<'_>],
    suggested_limit: NonZeroU64,
    budget_use: &[BudgetUse<'_>],
) -> LoadResult<String> {
    require_compact_node_with_extras(input)?;
    render_compact_node_page(input, suggested_limit, budget_use, facts, None)
}

fn require_compact_node_with_extras(input: &Input) -> LoadResult<()> {
    if input.body.shape != Shape::NodeWithExtras {
        return Err(
            "input.body.shape: compact node text requires the node-with-extras shape".to_owned(),
        );
    }
    Ok(())
}

/// Renders an already selected compact tree page (§§5.7, 5.18).
///
/// Rows stay in supplied order and use two spaces per supplied depth. The suggested limit
/// is printed as supplied. A wrong shape, nonnode row, mismatched header count or body loss is refused.
pub fn render_compact_tree(input: &Input, suggested_limit: NonZeroU64) -> LoadResult<String> {
    if !matches!(input.body.shape, Shape::Tree) {
        return Err("input.body.shape: compact tree text requires the tree shape".to_owned());
    }
    render_compact_node_page(input, suggested_limit, &[], &[], None)
}

/// Renders an already selected compact Node, NodeWithExtras or Tree page with a supplied continuation.
///
/// Page fields follow the preconditions of [`render_with_page_display`]. Body facts are accepted on
/// NodeWithExtras and follow [`render_compact_nodes_with_extra_bodies`]. Empty body facts retain the
/// compact no-body-loss guard. The suggested limit and budget-use entries are printed as supplied.
pub fn render_compact_with_page_display(
    input: &Input,
    suggested_limit: NonZeroU64,
    budget_use: &[BudgetUse<'_>],
    facts: &[NodeExtraBodyDisplay<'_>],
    page: &PageDisplay<'_>,
) -> LoadResult<String> {
    if !facts.is_empty() {
        require_compact_node_with_extras(input)?;
    } else if !matches!(
        input.body.shape,
        Shape::Node | Shape::NodeWithExtras | Shape::Tree
    ) {
        return Err(
            "input.body.shape: compact node text requires the node, node-with-extras, or tree shape"
                .to_owned(),
        );
    }
    render_compact_node_page(input, suggested_limit, budget_use, facts, Some(page))
}

fn render_compact_node_page(
    input: &Input,
    suggested_limit: NonZeroU64,
    budget_use: &[BudgetUse<'_>],
    facts: &[NodeExtraBodyDisplay<'_>],
    page: Option<&PageDisplay<'_>>,
) -> LoadResult<String> {
    let rows = input.body.rows.len() as u64;
    if input.header.rows != rows {
        return Err(format!(
            "input.header.rows: expected {rows} supplied node rows, got {}",
            input.header.rows,
        ));
    }
    let body = if facts.is_empty() {
        if input.footer.bodies_dropped {
            return Err(
                "input.footer.bodies_dropped: compact node text requires no body loss".to_owned(),
            );
        }
        render_compact_node_body(&input.body)?
    } else {
        validate_node_extra_bodies(input, facts)?;
        render_node_extra_body(input, facts, true)
    };
    let compact = NonZeroU64::new(rows).map(|count| (count, suggested_limit));
    Ok(render_compact_envelope(
        input, &body, compact, budget_use, page,
    ))
}

fn shows_child_counts(input: &Input, recompute_requested: bool) -> bool {
    !(!recompute_requested
        && matches!(input.header.rev, Rev::Seq(_))
        && matches!(input.header.view, Some(View::AsOf { .. }))
        && input.body.shape == Shape::Node)
}

fn render_result(input: &Input, show_child_counts: bool) -> String {
    render_ordinary_result(input, show_child_counts, None)
}

fn render_ordinary_result(
    input: &Input,
    show_child_counts: bool,
    search: Option<&SearchDisplay>,
) -> String {
    render_ordinary_result_with_footer(input, show_child_counts, search, &[], &[])
}

fn render_ordinary_result_with_footer(
    input: &Input,
    show_child_counts: bool,
    search: Option<&SearchDisplay>,
    hints: &[HintDisplay<'_>],
    budget_use: &[BudgetUse<'_>],
) -> String {
    let body = render_body_with_child_counts(&input.body, show_child_counts);
    render_ordinary_envelope(input, &body, search, hints, budget_use)
}

enum FooterEnd<'a> {
    None,
    Page(&'a PageDisplay<'a>),
    BudgetStop(&'a BudgetStopDisplay<'a>),
}

fn render_ordinary_envelope(
    input: &Input,
    body: &str,
    search: Option<&SearchDisplay>,
    hints: &[HintDisplay<'_>],
    budget_use: &[BudgetUse<'_>],
) -> String {
    render_ordinary_envelope_with_end(
        input,
        body,
        search,
        hints,
        budget_use,
        FooterEnd::None,
        None,
    )
}

fn render_ordinary_envelope_with_page(
    input: &Input,
    body: &str,
    search: Option<&SearchDisplay>,
    hints: &[HintDisplay<'_>],
    budget_use: &[BudgetUse<'_>],
    page: Option<&PageDisplay<'_>>,
) -> String {
    render_ordinary_envelope_with_end(
        input,
        body,
        search,
        hints,
        budget_use,
        page.map_or(FooterEnd::None, FooterEnd::Page),
        None,
    )
}

fn render_ordinary_envelope_with_end(
    input: &Input,
    body: &str,
    search: Option<&SearchDisplay>,
    hints: &[HintDisplay<'_>],
    budget_use: &[BudgetUse<'_>],
    end: FooterEnd<'_>,
    moved_commits: Option<u64>,
) -> String {
    let marker = match &end {
        FooterEnd::Page(page) => Some(page.marker),
        FooterEnd::None | FooterEnd::BudgetStop(_) => None,
    };
    let (header, _) =
        ordinary_header_parts_with_moved_view(&input.header, search, marker, moved_commits);
    render_envelope_tail(header, input, body, None, hints, budget_use, end)
}

fn render_compact_envelope(
    input: &Input,
    body: &str,
    compact: Option<(NonZeroU64, NonZeroU64)>,
    budget_use: &[BudgetUse<'_>],
    page: Option<&PageDisplay<'_>>,
) -> String {
    let header = match (compact, page.map(|page| page.marker)) {
        (Some((count, _)), Some(marker)) => {
            render_compact_header_with_marker(&input.header, count, Some(marker))
        }
        (Some((count, _)), None) => render_compact_header(&input.header, count),
        (None, Some(marker)) => ordinary_header_parts(&input.header, None, Some(marker)).0,
        (None, None) => render_header(&input.header),
    };
    render_envelope_tail(
        header,
        input,
        body,
        compact,
        &[],
        budget_use,
        page.map_or(FooterEnd::None, FooterEnd::Page),
    )
}

fn render_envelope_tail(
    mut out: String,
    input: &Input,
    body: &str,
    compact: Option<(NonZeroU64, NonZeroU64)>,
    hints: &[HintDisplay<'_>],
    budget_use: &[BudgetUse<'_>],
    end: FooterEnd<'_>,
) -> String {
    out.push('\n');
    if let Some(note) = render_reader_note(&input.header) {
        out.push_str(&note);
        out.push('\n');
    }
    out.push_str(&render_echo(&input.reads));
    out.push_str(body);
    out.push_str(&render_footer_with_hints(&input.footer, hints));
    if let Some((count, suggested_limit)) = compact {
        writeln!(
            out,
            "dropped: node keys on {count} rows (use --json or --limit {suggested_limit})"
        )
        .expect("writing to a String cannot fail");
    }
    append_budget_use(&mut out, budget_use);
    match end {
        FooterEnd::None => {}
        FooterEnd::Page(page) => {
            append_page_continuation(&mut out, page.marker, page.remaining_rows, page.rerun_text);
        }
        FooterEnd::BudgetStop(stop) => append_budget_stop(&mut out, stop),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Body, DiagClass, Diagnostic, Files, Footer, Header, Row, Shape, Value};

    const BUDGET_STOP_WORK: &str = concat!(
        "branch: sample-cut | rev 4 | 0 rows\n",
        "budget: bytes 7,900/8,000 B\n",
        "budget: work 12,400 exhausted after 41 | continue: run the same query with --cursor sample-stop | exit 10\n",
    );
    const BUDGET_STOP_BYTES: &str = concat!(
        "branch: sample-cut | rev 4 | 0 rows\n",
        "budget: bytes 16,000 B exhausted after 42 | continue: run the same query with --cursor sample-stop | exit 10\n",
    );
    const BUDGET_STOP_DURATION: &str = concat!(
        "branch: sample-cut | rev 4 | 0 rows\n",
        "budget: deadline-cli 2,500 ms exhausted after 43 | continue: run the same query with --cursor sample-stop | exit 10\n",
    );
    const BUDGET_STOP_FS: &str = concat!(
        "branch: sample-cut | rev 4 | 0 rows\n",
        "fs: 12,400 units used; 1700 links unverified | --budget fs=12400 | exit 10\n",
    );

    fn budget_stop_input() -> Input {
        Input {
            header: Header::base("sample-cut", 4, None, 0),
            reads: Vec::new(),
            body: Body {
                shape: Shape::Node,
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

    #[test]
    fn supplied_budget_stop_work_renders_exactly() {
        let input = budget_stop_input();
        let byte_use = [BudgetUse {
            key: "bytes",
            used: 7_900,
            limit: 8_000,
        }];
        let cases = [
            ("work", 12_400, "41", byte_use.as_slice(), BUDGET_STOP_WORK),
            ("bytes", 16_000, "42", &[], BUDGET_STOP_BYTES),
            ("deadline-cli", 2_500, "43", &[], BUDGET_STOP_DURATION),
        ];
        let comparisons = cases.map(|(key, exhausted_at, after_id, budget_use, expected)| {
            let stop = BudgetStopDisplay::Resumable {
                key,
                exhausted_at,
                after_id,
                rerun_text: "run the same query with --cursor sample-stop",
            };
            let actual = render_with_budget_stop_display(&input, budget_use, &stop);
            let matches = actual == expected;
            let status = if matches { "PASS" } else { "FAIL" };
            eprintln!("{key}: {status}; actual={actual:?}; expected={expected:?}");
            matches
        });
        assert_eq!(
            comparisons, [true; 3],
            "resumable budget stop byte comparisons"
        );
    }

    #[test]
    fn supplied_budget_stop_fs_renders_exactly() {
        let stop = BudgetStopDisplay::Fs {
            units_used: 12_400,
            links_unverified: 1_700,
        };
        let actual = render_with_budget_stop_display(&budget_stop_input(), &[], &stop);
        assert_eq!(actual, BUDGET_STOP_FS, "fs budget stop byte comparison");
    }

    const SHORT_MARKER: &str = "page-example";
    const LONG_MARKER: &str = "page-extended-0123456789-abcdefghijklmnopqrstuvw";
    const FREE_FORM_RERUN: &str = "run the same query with --cursor page-example";
    const SHORT_TOOL_RERUN: &str = "call query again with cursor=page-example";
    const LONG_TOOL_RERUN: &str =
        "call query again with cursor=page-extended-0123456789-abcdefghijklmnopqrstuvw";

    const ABSENT_HEADER: &str = "branch: main | rev 7 | 1 row | files: no tree bound | schema v3";
    const SHORT_HEADER: &str = "branch: main | rev 7 | 1 row | more: cursor page-example | files: no tree bound | schema v3";
    const LONG_HEADER: &str = concat!(
        "branch: main | rev 7 | 1 row | more: cursor ",
        "page-extended-0123456789-abcdefghijklmnopqrstuvw | files: no tree bound | schema v3",
    );
    const PAGE_BODY: &str = "reads: a T b | r\nc\n1\nW02: m\ndropped: bodies (add --full)\n";
    const PAGE_BUDGET_LINE: &str = "budget: mem 15,200/16,000 B\n";
    const SHORT_TOOL_FOOTER: &str =
        "more | cursor page-example | call query again with cursor=page-example\n";
    const LONG_TOOL_FOOTER: &str = concat!(
        "more | cursor page-extended-0123456789-abcdefghijklmnopqrstuvw | ",
        "call query again with cursor=page-extended-0123456789-abcdefghijklmnopqrstuvw\n",
    );
    const PAGE_BUDGET: [BudgetUse<'static>; 1] = [BudgetUse {
        key: "mem",
        used: 15_200,
        limit: 16_000,
    }];

    fn input(reads: Vec<String>, diagnostics: Vec<Diagnostic>) -> Input {
        Input {
            header: Header::base("lane/t", 7, None, 1),
            reads,
            body: Body {
                shape: Shape::Table,
                columns: vec!["c".to_string()],
                rows: vec![Row::Cells(vec![Value::Int(1)])],
            },
            footer: Footer {
                live_page: false,
                duplicate_rows: 0,
                bodies_dropped: false,
                diagnostics,
            },
        }
    }

    fn page_input() -> Input {
        let diagnostic = Diagnostic {
            code: "W02".to_string(),
            class: DiagClass::Warning,
            message: "m".to_string(),
            detail: Vec::new(),
            count: None,
        };
        let mut input = input(vec!["a T b | r".to_string()], vec![diagnostic]);
        input.header.branch = "main".to_string();
        input.header.files = Files::Unbound;
        input.header.schema = Some(3);
        input.footer.bodies_dropped = true;
        input
    }

    fn render_page_with_budget(input: &Input, page: Option<&PageDisplay<'_>>) -> String {
        let body = render_body_with_child_counts(&input.body, true);
        render_ordinary_envelope_with_page(input, &body, None, &[], &PAGE_BUDGET, page)
    }

    fn assert_page_output(input: &Input, page: &PageDisplay<'_>, header: &str, footer: &str) {
        assert_eq!(
            render_with_page_display(input, page),
            format!("{header}\n{PAGE_BODY}{footer}"),
            "public page",
        );
        assert_eq!(
            render_page_with_budget(input, Some(page)),
            format!("{header}\n{PAGE_BODY}{PAGE_BUDGET_LINE}{footer}"),
            "page with supplied budget use",
        );
    }

    #[test]
    fn supplied_page_known_count_renders_exactly() {
        let input = page_input();
        for (remaining_rows, footer) in [
            (
                32,
                "32 more | cursor page-example | run the same query with --cursor page-example\n",
            ),
            (
                0,
                "0 more | cursor page-example | run the same query with --cursor page-example\n",
            ),
        ] {
            let page = PageDisplay {
                marker: SHORT_MARKER,
                remaining_rows: Some(remaining_rows),
                rerun_text: FREE_FORM_RERUN,
            };
            assert_page_output(&input, &page, SHORT_HEADER, footer);
        }
    }

    #[test]
    fn supplied_page_unknown_count_renders_exactly() {
        let input = page_input();
        for (marker, rerun_text, header, footer) in [
            (
                SHORT_MARKER,
                SHORT_TOOL_RERUN,
                SHORT_HEADER,
                SHORT_TOOL_FOOTER,
            ),
            (
                SHORT_MARKER,
                FREE_FORM_RERUN,
                SHORT_HEADER,
                "more | cursor page-example | run the same query with --cursor page-example\n",
            ),
            (LONG_MARKER, LONG_TOOL_RERUN, LONG_HEADER, LONG_TOOL_FOOTER),
        ] {
            let page = PageDisplay {
                marker,
                remaining_rows: None,
                rerun_text,
            };
            assert_page_output(&input, &page, header, footer);
        }
    }

    #[test]
    fn absent_page_preserves_ordinary_output_bytes() {
        let input = page_input();
        let plain = format!("{ABSENT_HEADER}\n{PAGE_BODY}");
        let budget = format!("{plain}{PAGE_BUDGET_LINE}");
        assert_eq!(render(&input), plain);
        assert_eq!(render_with_budget_use(&input, &PAGE_BUDGET), budget);
        assert_eq!(render_page_with_budget(&input, None), budget);
    }

    fn moved_view_input() -> Input {
        let mut input = page_input();
        input.header = Header::base("lane", 12, None, 1);
        input
    }

    fn header_and_suffix(output: &str) -> (&str, &str) {
        output.split_at(output.find('\n').unwrap() + 1)
    }

    fn moved_view_header(
        header: &Header,
        marker: Option<&str>,
        moved_commits: Option<u64>,
    ) -> (String, (usize, usize, usize, usize)) {
        let (mut line, counts) =
            ordinary_header_parts_with_moved_view(header, None, marker, moved_commits);
        line.push('\n');
        (
            line,
            (
                counts.base,
                counts.files,
                counts.extras,
                counts.continuation,
            ),
        )
    }

    #[test]
    fn supplied_moved_view_renders_without_outbound_page() {
        let input = moved_view_input();
        let plain = render(&input);
        let (plain_header, plain_suffix) = header_and_suffix(&plain);
        assert_eq!(plain_header, "branch: lane | rev 12 | 1 row\n");
        assert_eq!(plain_suffix, PAGE_BODY);
        assert_eq!(
            moved_view_header(&input.header, None, None),
            (plain_header.to_owned(), (29, 0, 0, 0)),
        );

        let moved = render_with_moved_view_count(&input, 2, None);
        let (moved_header, moved_suffix) = header_and_suffix(&moved);
        let widest = render_with_moved_view_count(&input, u64::MAX, None);
        let (widest_header, widest_suffix) = header_and_suffix(&widest);
        assert_eq!(moved_suffix, plain_suffix);
        assert_eq!(widest_suffix, plain_suffix);

        let expected_moved = "branch: lane | rev 12 | 1 row | view moved +2 commits since page 1\n";
        let expected_widest = "branch: lane | rev 12 | 1 row | view moved +18446744073709551615 commits since page 1\n";
        assert_eq!(
            (
                moved_header,
                widest_header,
                widest_header.len(),
                moved_view_header(&input.header, None, Some(2)),
                moved_view_header(&input.header, None, Some(u64::MAX)),
            ),
            (
                expected_moved,
                expected_widest,
                86,
                (expected_moved.to_owned(), (29, 0, 37, 0)),
                (expected_widest.to_owned(), (29, 0, 56, 0)),
            ),
        );
    }

    #[test]
    fn supplied_moved_view_composes_and_counts_as_extra() {
        let mut input = moved_view_input();
        input.header.files = Files::Unbound;
        input.header.behind = Some(3);
        let page = PageDisplay {
            marker: "p3",
            remaining_rows: Some(1),
            rerun_text: "rerun",
        };
        let plain = render_with_page_display(&input, &page);
        let (plain_header, plain_suffix) = header_and_suffix(&plain);
        assert_eq!(
            plain_header,
            "branch: lane | rev 12 | 1 row | more: cursor p3 | files: no tree bound | behind main 3\n",
        );
        assert_eq!(
            plain_suffix,
            format!("{PAGE_BODY}1 more | cursor p3 | rerun\n")
        );
        assert_eq!(
            moved_view_header(&input.header, Some(page.marker), None),
            (plain_header.to_owned(), (29, 23, 16, 16)),
        );

        let moved = render_with_moved_view_count(&input, 2, Some(&page));
        let (moved_header, moved_suffix) = header_and_suffix(&moved);
        assert_eq!(moved_suffix, plain_suffix);

        let mut catalog = moved_view_input().header;
        catalog.schema = Some(7);
        let expected_moved = concat!(
            "branch: lane | rev 12 | 1 row | more: cursor p3 | files: no tree bound | behind main 3",
            " | view moved +2 commits since page 1\n",
        );
        assert_eq!(
            (
                moved_header,
                moved_view_header(&input.header, Some(page.marker), Some(2)),
                moved_view_header(&catalog, None, Some(0)),
            ),
            (
                expected_moved,
                (expected_moved.to_owned(), (29, 23, 53, 16)),
                (
                    "branch: lane | rev 12 | 1 row | schema v7 | view moved +0 commits since page 1\n"
                        .to_owned(),
                    (29, 0, 49, 0),
                ),
            ),
        );
    }

    #[test]
    fn supplied_page_header_placement_and_byte_count() {
        let input = page_input();
        for (marker, first_line, continuation) in [
            (None, ABSENT_HEADER, 0),
            (Some(SHORT_MARKER), SHORT_HEADER, 16),
            (Some(LONG_MARKER), LONG_HEADER, 16),
        ] {
            let (line, counts) = ordinary_header_parts(&input.header, None, marker);
            assert_eq!(
                (
                    line.as_str(),
                    (
                        counts.base,
                        counts.files,
                        counts.extras,
                        counts.continuation
                    )
                ),
                (first_line, (28, 23, 12, continuation)),
            );
        }
    }

    #[test]
    fn supplied_page_footer_is_final() {
        let input = page_input();
        for (marker, rerun_text, footer) in [
            (SHORT_MARKER, SHORT_TOOL_RERUN, SHORT_TOOL_FOOTER),
            (LONG_MARKER, LONG_TOOL_RERUN, LONG_TOOL_FOOTER),
        ] {
            let page = PageDisplay {
                marker,
                remaining_rows: None,
                rerun_text,
            };
            let output = render_page_with_budget(&input, Some(&page));
            let mut lines = output.split_inclusive('\n').rev();
            let final_line = lines.next().unwrap();
            let previous_line = lines.next().unwrap();
            assert_eq!((previous_line, final_line), (PAGE_BUDGET_LINE, footer));
        }
    }

    #[test]
    fn the_parts_come_in_the_order_of_2_4() {
        let diagnostic = Diagnostic {
            code: "W02".to_string(),
            class: DiagClass::Warning,
            message: "m".to_string(),
            detail: Vec::new(),
            count: None,
        };
        let text = render(&input(vec!["a T b | r".to_string()], vec![diagnostic]));
        let lines: Vec<&str> = text.lines().collect();
        let expected = vec![
            "branch: lane/t | rev 7 | 1 row",
            "reads: a T b | r",
            "c",
            "1",
            "W02: m",
        ];
        assert_eq!(lines, expected);
    }

    #[test]
    fn a_result_with_no_footer_part_prints_no_footer_line() {
        let text = render(&input(Vec::new(), Vec::new()));
        let lines: Vec<&str> = text.lines().collect();
        let expected = vec!["branch: lane/t | rev 7 | 1 row", "c", "1"];
        assert_eq!(lines, expected);
    }
}

#[cfg(test)]
mod wp22;
