//! §2.4's order: the header line, any reader note, the reading echo, the body and the footer block, each line ended
//! by LF.

use std::fmt::Write as _;
use std::num::NonZeroU64;

use crate::echo::render_echo;
use crate::footer::{BudgetUse, HintDisplay, append_budget_use, render_footer_with_hints};
use crate::header::{
    SearchDisplay, render_compact_header, render_header, render_ordinary_header, render_reader_note,
};
use crate::input::{Input, LoadResult, Rev, Row, Shape, View};
use crate::shape::{
    render_body_with_child_counts, render_compact_node_body, render_detail_row_with_uid,
};

/// Renders one input: the result's bytes, LF-ended.
pub fn render(input: &Input) -> String {
    render_result(input, true)
}

/// Renders the ordinary result with the caller's selected budget-use entries.
pub fn render_with_budget_use(input: &Input, budget_use: &[BudgetUse<'_>]) -> String {
    render_ordinary_result_with_footer(input, true, None, &[], budget_use)
}

/// Renders the ordinary result with the caller's selected hints in the supplied order.
/// Each line copies the supplied class name and message verbatim and ends with LF.
/// An empty slice renders the same bytes as [`render`].
pub fn render_with_hints(input: &Input, hints: &[HintDisplay<'_>]) -> String {
    render_ordinary_result_with_footer(input, true, None, hints, &[])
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
    render_compact_node_page(input, suggested_limit, budget_use)
}

/// Renders an already selected compact node page with supplied projected columns (§5.18).
///
/// Present projected values are printed in supplied order. The suggested limit is printed as supplied.
/// A wrong shape, nonnode row, mismatched header count or projected-body loss is refused.
pub fn render_compact_nodes_with_extras(
    input: &Input,
    suggested_limit: NonZeroU64,
) -> LoadResult<String> {
    if !matches!(input.body.shape, Shape::NodeWithExtras) {
        return Err(
            "input.body.shape: compact node text requires the node-with-extras shape".to_owned(),
        );
    }
    render_compact_node_page(input, suggested_limit, &[])
}

/// Renders an already selected compact tree page (§§5.7, 5.18).
///
/// Rows stay in supplied order and use two spaces per supplied depth. The suggested limit
/// is printed as supplied. A wrong shape, nonnode row, mismatched header count or body loss is refused.
pub fn render_compact_tree(input: &Input, suggested_limit: NonZeroU64) -> LoadResult<String> {
    if !matches!(input.body.shape, Shape::Tree) {
        return Err("input.body.shape: compact tree text requires the tree shape".to_owned());
    }
    render_compact_node_page(input, suggested_limit, &[])
}

fn render_compact_node_page(
    input: &Input,
    suggested_limit: NonZeroU64,
    budget_use: &[BudgetUse<'_>],
) -> LoadResult<String> {
    let rows = input.body.rows.len() as u64;
    if input.header.rows != rows {
        return Err(format!(
            "input.header.rows: expected {rows} supplied node rows, got {}",
            input.header.rows,
        ));
    }
    if input.footer.bodies_dropped {
        return Err(
            "input.footer.bodies_dropped: compact node text requires no body loss".to_owned(),
        );
    }
    let body = render_compact_node_body(&input.body)?;
    let compact = NonZeroU64::new(rows).map(|count| (count, suggested_limit));
    Ok(render_envelope(input, &body, compact, budget_use))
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

fn render_ordinary_envelope(
    input: &Input,
    body: &str,
    search: Option<&SearchDisplay>,
    hints: &[HintDisplay<'_>],
    budget_use: &[BudgetUse<'_>],
) -> String {
    let header = render_ordinary_header(&input.header, search);
    render_envelope_tail(header, input, body, None, hints, budget_use)
}

fn render_envelope(
    input: &Input,
    body: &str,
    compact: Option<(NonZeroU64, NonZeroU64)>,
    budget_use: &[BudgetUse<'_>],
) -> String {
    let header = match compact {
        Some((count, _)) => render_compact_header(&input.header, count),
        None => render_header(&input.header),
    };
    render_envelope_tail(header, input, body, compact, &[], budget_use)
}

fn render_envelope_tail(
    mut out: String,
    input: &Input,
    body: &str,
    compact: Option<(NonZeroU64, NonZeroU64)>,
    hints: &[HintDisplay<'_>],
    budget_use: &[BudgetUse<'_>],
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
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Body, DiagClass, Diagnostic, Footer, Header, Row, Shape, Value};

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
