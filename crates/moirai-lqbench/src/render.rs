//! §2.4's order: the header line, any reader note, the reading echo, the body and the footer block, each line ended
//! by LF.

use crate::echo::render_echo;
use crate::footer::render_footer;
use crate::header::{render_header, render_reader_note};
use crate::input::{Input, Rev, Shape, View};
use crate::shape::render_body_with_child_counts;

/// Renders one input: the result's bytes, LF-ended.
pub fn render(input: &Input) -> String {
    render_result(input, true)
}

/// Renders a typed read invocation. The recomputation request and any header report are independent.
pub fn render_for_read(input: &Input, recompute_requested: bool) -> String {
    render_result(input, shows_child_counts(input, recompute_requested))
}

fn shows_child_counts(input: &Input, recompute_requested: bool) -> bool {
    !(!recompute_requested
        && matches!(input.header.rev, Rev::Seq(_))
        && matches!(input.header.view, Some(View::AsOf { .. }))
        && input.body.shape == Shape::Node)
}

fn render_result(input: &Input, show_child_counts: bool) -> String {
    let mut out = String::new();
    out.push_str(&render_header(&input.header));
    out.push('\n');
    if let Some(note) = render_reader_note(&input.header) {
        out.push_str(&note);
        out.push('\n');
    }
    out.push_str(&render_echo(&input.reads));
    out.push_str(&render_body_with_child_counts(
        &input.body,
        show_child_counts,
    ));
    out.push_str(&render_footer(&input.footer));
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
