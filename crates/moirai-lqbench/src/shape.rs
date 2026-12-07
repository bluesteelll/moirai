//! The body shapes of §5.3, §5.4, §5.5 and §5.7, at L1 only (WP-71a, rung 1).

use crate::input::{Body, Row, Shape};
use crate::value::render_value;

/// The width of a cell in Unicode scalar values.
fn scalars(text: &str) -> usize {
    text.chars().count()
}

/// The body of a result: the rows in the result's shape, each line ended by LF.
pub fn render_body(body: &Body) -> String {
    match body.shape {
        Shape::Table => render_table(body),
        // The node line, the node with extras and the tree join in later commits.
        Shape::Node | Shape::NodeWithExtras | Shape::Tree => String::new(),
    }
}

/// §5.5's table: the line of column names, then one line per row; columns are separated by two spaces, every
/// column but the last is padded to the width in Unicode scalar values of its widest cell on the page (the name
/// line included), and no line has a trailing space.
///
/// A table with no column name prints no name line, so a body with neither names nor rows prints nothing. A table
/// body holds cell rows: a node row prints no line, and no rung-1 case carries one.
pub fn render_table(body: &Body) -> String {
    let mut rows: Vec<Vec<String>> = Vec::new();
    if !body.columns.is_empty() {
        rows.push(body.columns.clone());
    }
    for row in &body.rows {
        if let Row::Cells(cells) = row {
            rows.push(cells.iter().map(render_value).collect());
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
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Body, Row, Shape, Value};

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
    }
}
