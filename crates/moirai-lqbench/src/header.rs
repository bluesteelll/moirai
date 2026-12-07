//! The header line of a text result: the fields of LQ/envelope §3.1-§3.3 with the per-part byte counts of
//! F19 §4.2. The composite rev part, the descriptor and the three extras are counted in the extras part.

use crate::input::{Descriptor, Header, Lca, Recompute, Rev, RevPart, SetOp, View};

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
    match &header.rev {
        Rev::Seq(seq) => push_field(&mut line, &mut counts.base, &format!("rev {seq}")),
        // A composite rev part is an extras field (F19 §4.2), though it keeps the rev part's place.
        Rev::Composite { parts, ops } => {
            let text = composite_text(parts, ops);
            push_field(&mut line, &mut counts.extras, &text);
        }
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
    if let Some(descriptor) = &header.descriptor {
        let text = descriptor_text(descriptor);
        push_field(&mut line, &mut counts.extras, &text);
    }
    let rows = rows_text(header.rows);
    push_field(&mut line, &mut counts.base, &rows);
    if let Some(recompute) = &header.recompute {
        let text = recompute_text(recompute);
        push_field(&mut line, &mut counts.extras, &text);
    }
    if let Some(schema) = header.schema {
        let text = format!("schema v{schema}");
        push_field(&mut line, &mut counts.extras, &text);
    }
    if let Some(behind) = header.behind {
        let text = format!("behind main {behind}");
        push_field(&mut line, &mut counts.extras, &text);
    }
    (line, counts)
}

/// The written form of a set operator.
fn set_op_text(op: SetOp) -> &'static str {
    match op {
        SetOp::Union => "UNION",
        SetOp::UnionAll => "UNION ALL",
        SetOp::Except => "EXCEPT",
        SetOp::Intersect => "INTERSECT",
    }
}

/// One part of a composite rev part: `[<revspec> = ]rev <seq>[ (as-of)]`; a part prints no `<c8>`.
fn rev_part_text(part: &RevPart) -> String {
    let mut out = String::new();
    if let Some(revspec) = &part.revspec {
        out.push_str(revspec);
        out.push_str(" = ");
    }
    let seq = part.seq;
    out.push_str(&format!("rev {seq}"));
    if part.as_of {
        out.push_str(" (as-of)");
    }
    out
}

/// The composite rev part: the parts joined by the written set operators.
///
/// The loader's key sets are fixed at C1 and do not bound the operator list's length, so an input whose `ops` holds
/// fewer operators than the parts it joins prints no operator between the surplus parts. No rung-1 case carries
/// that shape.
fn composite_text(parts: &[RevPart], ops: &[SetOp]) -> String {
    let mut out = String::new();
    for (index, part) in parts.iter().enumerate() {
        let op = index.checked_sub(1).and_then(|position| ops.get(position));
        if let Some(op) = op {
            out.push(' ');
            out.push_str(set_op_text(*op));
            out.push(' ');
        }
        out.push_str(&rev_part_text(part));
    }
    out
}

/// The descriptor field: `across <ref> <c8>, <ref> <c8>...` or `diff <range>[ (LCA rev <seq> <c8>)]`.
fn descriptor_text(descriptor: &Descriptor) -> String {
    match descriptor {
        Descriptor::Across { pairs } => {
            let mut out = String::from("across ");
            for (index, (name, c8)) in pairs.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(name);
                out.push(' ');
                out.push_str(c8);
            }
            out
        }
        Descriptor::Diff { range, lca } => {
            let mut out = format!("diff {range}");
            if let Some(Lca { seq, c8 }) = lca {
                out.push_str(&format!(" (LCA rev {seq} {c8})"));
            }
            out
        }
    }
}

/// The `recompute` extra: `derived recomputed for <n> nodes (<m> ops reverse-applied)` or `(<m> ops replayed)`.
fn recompute_text(recompute: &Recompute) -> String {
    let (nodes, ops, spelling) = match recompute {
        Recompute::ReverseApplied { nodes, ops } => (*nodes, *ops, "reverse-applied"),
        Recompute::Replayed { nodes, ops } => (*nodes, *ops, "replayed"),
    };
    format!("derived recomputed for {nodes} nodes ({ops} ops {spelling})")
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
    use crate::input::{Descriptor, Lca, Recompute, RevPart, SetOp};

    fn full(
        rev: Rev,
        view: Option<View>,
        descriptor: Option<Descriptor>,
        rows: u64,
        recompute: Option<Recompute>,
        schema: Option<u64>,
        behind: Option<u64>,
    ) -> Header {
        Header {
            branch: "lane/t".to_string(),
            rev,
            view,
            descriptor,
            rows,
            recompute,
            schema,
            behind,
        }
    }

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

    #[test]
    fn a_composite_part_prints_no_commit_id() {
        let header = full(
            Rev::Composite {
                parts: vec![
                    RevPart {
                        revspec: None,
                        seq: 7,
                        as_of: false,
                    },
                    RevPart {
                        revspec: Some("lane/u".to_string()),
                        seq: 5,
                        as_of: true,
                    },
                ],
                ops: vec![SetOp::Union],
            },
            None,
            None,
            2,
            None,
            None,
            None,
        );
        let part = "rev 7 UNION lane/u = rev 5 (as-of)";
        let line = render_header(&header);
        assert_eq!(line, format!("branch: lane/t | {part} | 2 rows"));
        for word in line.split([' ', '|']) {
            let is_c8 = word.len() == 9
                && word.starts_with('c')
                && word[1..]
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
            assert!(!is_c8, "a composite part prints no `<c8>`: {word}");
        }
        let counts = part_counts(&header);
        assert_eq!(counts.extras, SEP.len() + part.len());
        assert_eq!(counts.base, counted(&["branch: lane/t", "2 rows"]));
    }

    #[test]
    fn the_across_descriptor_prints_ref_c8_pairs() {
        let header = full(
            Rev::Seq(7),
            None,
            Some(Descriptor::Across {
                pairs: vec![
                    ("lane/a".to_string(), "c1a2b3c4".to_string()),
                    ("lane/b".to_string(), "d5e6f708".to_string()),
                ],
            }),
            2,
            None,
            None,
            None,
        );
        let part = "across lane/a c1a2b3c4, lane/b d5e6f708";
        let line = render_header(&header);
        assert_eq!(line, format!("branch: lane/t | rev 7 | {part} | 2 rows"));
        assert_eq!(part_counts(&header).extras, SEP.len() + part.len());
    }

    #[test]
    fn the_diff_descriptor_prints_the_lca_clause_when_the_base_is_an_lca() {
        let with = full(
            Rev::Seq(7),
            None,
            Some(Descriptor::Diff {
                range: "a..b".to_string(),
                lca: Some(Lca {
                    seq: 3,
                    c8: "c1a2b3c4".to_string(),
                }),
            }),
            2,
            None,
            None,
            None,
        );
        let expected = "branch: lane/t | rev 7 | diff a..b (LCA rev 3 c1a2b3c4) | 2 rows";
        assert_eq!(render_header(&with), expected);
        let without = full(
            Rev::Seq(7),
            None,
            Some(Descriptor::Diff {
                range: "a..b".to_string(),
                lca: None,
            }),
            2,
            None,
            None,
            None,
        );
        let expected = "branch: lane/t | rev 7 | diff a..b | 2 rows";
        assert_eq!(render_header(&without), expected);
    }

    #[test]
    fn the_recompute_extra_prints_reverse_applied_or_replayed() {
        let reverse = full(
            Rev::Seq(7),
            None,
            None,
            2,
            Some(Recompute::ReverseApplied { nodes: 2, ops: 2 }),
            None,
            None,
        );
        let expected = "branch: lane/t | rev 7 | 2 rows | derived recomputed for 2 nodes (2 ops reverse-applied)";
        assert_eq!(render_header(&reverse), expected);
        let replayed = full(
            Rev::Seq(7),
            None,
            None,
            2,
            Some(Recompute::Replayed { nodes: 2, ops: 2 }),
            None,
            None,
        );
        let expected =
            "branch: lane/t | rev 7 | 2 rows | derived recomputed for 2 nodes (2 ops replayed)";
        assert_eq!(render_header(&replayed), expected);
    }

    #[test]
    fn the_schema_extra_prints_schema_v_n() {
        let header = full(Rev::Seq(7), None, None, 2, None, Some(3), None);
        let expected = "branch: lane/t | rev 7 | 2 rows | schema v3";
        assert_eq!(render_header(&header), expected);
        assert_eq!(part_counts(&header).extras, SEP.len() + "schema v3".len());
    }

    #[test]
    fn the_behind_extra_prints_behind_main_n() {
        let header = full(Rev::Seq(7), None, None, 2, None, None, Some(12));
        let expected = "branch: lane/t | rev 7 | 2 rows | behind main 12";
        assert_eq!(render_header(&header), expected);
        let counts = part_counts(&header);
        assert_eq!(counts.extras, SEP.len() + "behind main 12".len());
    }
}
