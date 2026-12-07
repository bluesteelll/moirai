//! The header line of a text result: the base fields of LQ/envelope §3.1-§3.3 with the per-part byte counts of
//! F19 §4.2. Rung 1 renders the base fields; the composite rev part, the descriptor and the extras join them in a
//! later commit.

use crate::input::{Header, Rev, View};

/// The separator between two header fields.
pub const SEP: &str = " | ";

/// The base part's limit.
pub const BASE_LIMIT: usize = 60;

/// The base part's limit when the view is a staging ref.
pub const STAGING_BASE_LIMIT: usize = 80;

/// The files part's limit.
pub const FILES_LIMIT: usize = 80;

/// The extras part's limit, for all the extras of the line together.
pub const EXTRAS_LIMIT: usize = 60;

/// The continuation part's limit.
pub const CONTINUATION_LIMIT: usize = 30;

/// The byte counts of the header's four parts, each field counted with the ` | ` that precedes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PartCounts {
    pub base: usize,
    pub files: usize,
    pub extras: usize,
    pub continuation: usize,
}

/// The `rows` field: `<n> row` when the count is one, `<n> rows` otherwise.
pub fn rows_text(rows: u64) -> String {
    if rows == 1 {
        format!("{rows} row")
    } else {
        format!("{rows} rows")
    }
}

/// The base part's limit for this header: 80 B when the view is a staging ref, else 60 B.
pub fn base_limit(header: &Header) -> usize {
    match &header.view {
        Some(View::Staged) => STAGING_BASE_LIMIT,
        _ => BASE_LIMIT,
    }
}

/// The header line, without its LF.
pub fn render_header(header: &Header) -> String {
    fields(header).0
}

/// The per-part byte counts of the header line.
pub fn part_counts(header: &Header) -> PartCounts {
    fields(header).1
}

fn fields(header: &Header) -> (String, PartCounts) {
    let mut counts = PartCounts::default();
    let mut line = String::new();
    let branch = &header.branch;
    let branch_text = format!("branch: {branch}");
    push_field(&mut line, &mut counts.base, &branch_text);
    // The composite rev part is rendered by a later commit.
    if let Rev::Seq(seq) = &header.rev {
        push_field(&mut line, &mut counts.base, &format!("rev {seq}"));
    }
    match &header.view {
        Some(View::AsOf { revspec }) => {
            let view_text = format!("as-of (USE {revspec})");
            push_field(&mut line, &mut counts.base, &view_text);
        }
        Some(View::Staged) => push_field(&mut line, &mut counts.base, "staged (read-only)"),
        Some(View::Live) => push_field(&mut line, &mut counts.base, "live"),
        None => {}
    }
    let rows = rows_text(header.rows);
    push_field(&mut line, &mut counts.base, &rows);
    (line, counts)
}

fn push_field(line: &mut String, part: &mut usize, text: &str) {
    if line.is_empty() {
        line.push_str(text);
        *part += text.len();
    } else {
        line.push_str(SEP);
        line.push_str(text);
        *part += SEP.len() + text.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counted(fields: &[&str]) -> usize {
        let mut total = 0;
        for (index, field) in fields.iter().enumerate() {
            total += field.len();
            if index > 0 {
                total += SEP.len();
            }
        }
        total
    }

    #[test]
    fn rows_is_singular_for_one_row() {
        assert_eq!(rows_text(1), "1 row");
        assert_eq!(rows_text(2), "2 rows");
        assert_eq!(rows_text(0), "0 rows");
    }

    #[test]
    fn the_base_part_counts_every_separator_but_the_first() {
        let header = Header::base("lane/t", 7, Some(View::Live), 3);
        let line = render_header(&header);
        assert_eq!(line, "branch: lane/t | rev 7 | live | 3 rows");
        let expected = counted(&["branch: lane/t", "rev 7", "live", "3 rows"]);
        assert_eq!(part_counts(&header).base, expected);
        assert_eq!(part_counts(&header).base, line.len());
    }

    #[test]
    fn a_staging_view_raises_the_base_limit_to_80_bytes() {
        let plain = Header::base("lane/t", 7, None, 1);
        assert_eq!(base_limit(&plain), BASE_LIMIT);
        let staged = Header::base("lane/t", 7, Some(View::Staged), 1);
        assert_eq!(base_limit(&staged), STAGING_BASE_LIMIT);
    }

    #[test]
    fn the_three_view_flags_print_as_the_grammar_writes_them() {
        let revspec = "x".to_string();
        let as_of = Header::base("lane/t", 7, Some(View::AsOf { revspec }), 1);
        let expected = "branch: lane/t | rev 7 | as-of (USE x) | 1 row";
        assert_eq!(render_header(&as_of), expected);
        let staged = Header::base("lane/t", 7, Some(View::Staged), 1);
        let expected = "branch: lane/t | rev 7 | staged (read-only) | 1 row";
        assert_eq!(render_header(&staged), expected);
        let live = Header::base("lane/t", 7, Some(View::Live), 1);
        let expected = "branch: lane/t | rev 7 | live | 1 row";
        assert_eq!(render_header(&live), expected);
        let none = Header::base("lane/t", 7, None, 1);
        let expected = "branch: lane/t | rev 7 | 1 row";
        assert_eq!(render_header(&none), expected);
    }
}
