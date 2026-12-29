//! §2.4's order: the header line, any reader note, the reading echo, the body and the footer block, each line ended
//! by LF.

use std::fmt::Write as _;
use std::num::NonZeroU64;

use crate::echo::render_echo;
use crate::footer::render_footer;
use crate::header::{
    SearchDisplay, render_compact_header, render_header, render_ordinary_header, render_reader_note,
};
use crate::input::{Input, LoadResult, Rev, Shape, View};
use crate::shape::{render_body_with_child_counts, render_compact_node_body};

/// Renders one input: the result's bytes, LF-ended.
pub fn render(input: &Input) -> String {
    render_result(input, true)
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
    if !matches!(input.body.shape, Shape::Node) {
        return Err("input.body.shape: compact node text requires the plain node shape".to_owned());
    }
    render_compact_node_page(input, suggested_limit)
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
    render_compact_node_page(input, suggested_limit)
}

/// Renders an already selected compact tree page (§§5.7, 5.18).
///
/// Rows stay in supplied order and use two spaces per supplied depth. The suggested limit
/// is printed as supplied. A wrong shape, nonnode row, mismatched header count or body loss is refused.
pub fn render_compact_tree(input: &Input, suggested_limit: NonZeroU64) -> LoadResult<String> {
    if !matches!(input.body.shape, Shape::Tree) {
        return Err("input.body.shape: compact tree text requires the tree shape".to_owned());
    }
    render_compact_node_page(input, suggested_limit)
}

fn render_compact_node_page(input: &Input, suggested_limit: NonZeroU64) -> LoadResult<String> {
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
    Ok(render_envelope(input, &body, compact))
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
    let body = render_body_with_child_counts(&input.body, show_child_counts);
    let header = render_ordinary_header(&input.header, search);
    render_envelope_tail(header, input, &body, None)
}

fn render_envelope(input: &Input, body: &str, compact: Option<(NonZeroU64, NonZeroU64)>) -> String {
    let header = match compact {
        Some((count, _)) => render_compact_header(&input.header, count),
        None => render_header(&input.header),
    };
    render_envelope_tail(header, input, body, compact)
}

fn render_envelope_tail(
    mut out: String,
    input: &Input,
    body: &str,
    compact: Option<(NonZeroU64, NonZeroU64)>,
) -> String {
    out.push('\n');
    if let Some(note) = render_reader_note(&input.header) {
        out.push_str(&note);
        out.push('\n');
    }
    out.push_str(&render_echo(&input.reads));
    out.push_str(body);
    out.push_str(&render_footer(&input.footer));
    if let Some((count, suggested_limit)) = compact {
        writeln!(
            out,
            "dropped: node keys on {count} rows (use --json or --limit {suggested_limit})"
        )
        .expect("writing to a String cannot fail");
    }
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
