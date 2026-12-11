//! Located record and literal LQ grouping for one framed GT10 Script block.

use super::{LocatedLine, lex, record};
use std::ops::Range;

const LITERAL_PREFIX: &str = "    ";

pub(super) struct PreparedScript<'input> {
    rows: &'input [LocatedLine<'input>],
    heads: Vec<ScannedHead<'input>>,
}

struct ScannedHead<'input> {
    row: usize,
    scan: Result<lex::ScannedLine<'input>, lex::Diagnostic>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct GroupedRecord<'view> {
    pub(super) head: record::Record<'view>,
    pub(super) literal: Option<LiteralBody<'view>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct LiteralBody<'view> {
    rows: &'view [LocatedLine<'view>],
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Segment<'view> {
    pub(super) line: usize,
    pub(super) column: usize,
    pub(super) span: Range<usize>,
    pub(super) text: &'view str,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Diagnostic<'view> {
    Lex(&'view lex::Diagnostic),
    Record(record::Diagnostic),
    Grouping {
        line: usize,
        column: usize,
        issue: Issue,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Issue {
    NoEligibleOwner,
    DeferredStatement,
    OutsideAdmission,
    EmptyLiteral,
    CompetingTxBody,
    RepeatedLq,
}

impl<'input> PreparedScript<'input> {
    pub(super) fn new(rows: &'input [LocatedLine<'input>]) -> Self {
        let heads = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| is_head(row))
            .map(|(row, line)| ScannedHead {
                row,
                scan: lex::scan(line),
            })
            .collect();
        Self { rows, heads }
    }

    pub(super) fn group<'view>(
        &'view self,
    ) -> Result<Vec<GroupedRecord<'view>>, Diagnostic<'view>> {
        let mut grouped = Vec::new();
        let mut heads = self.heads.iter().peekable();
        let mut row = 0;
        while let Some(line) = self.rows.get(row) {
            // Resolve each saved scan only when traversal reaches its physical row.
            let Some(head) = heads.next_if(|head| head.row == row) else {
                return Err(unexpected_row(line));
            };
            let scan = head.scan.as_ref().map_err(Diagnostic::Lex)?;
            let head = record::parse(scan).map_err(Diagnostic::Record)?;
            row += 1;

            let literal = match literal_marker(&head)? {
                Some(marker) => Some(self.literal_after(&mut row, head.scanned.line, marker)?),
                None => None,
            };
            grouped.push(GroupedRecord { head, literal });
        }
        Ok(grouped)
    }

    fn literal_after<'view>(
        &'view self,
        row: &mut usize,
        head_line: usize,
        marker: &lex::Token,
    ) -> Result<LiteralBody<'view>, Diagnostic<'view>> {
        let start = *row;
        while self
            .rows
            .get(*row)
            .is_some_and(|line| line.text.starts_with(LITERAL_PREFIX))
        {
            *row += 1;
        }
        if *row == start {
            if let Some(line) = self.rows.get(start).filter(|line| !is_head(line)) {
                return Err(unexpected_row(line));
            }
            let assignment = marker
                .assignment_offset
                .expect("an ordinary field has an assignment");
            return Err(Diagnostic::Grouping {
                line: head_line,
                column: marker.column() + assignment + 1,
                issue: Issue::EmptyLiteral,
            });
        }
        Ok(LiteralBody {
            rows: &self.rows[start..*row],
        })
    }
}

impl<'view> LiteralBody<'view> {
    pub(super) fn segments(&self) -> impl Iterator<Item = Segment<'view>> {
        self.rows.iter().map(|row| {
            let span = LITERAL_PREFIX.len()..row.text.len();
            Segment {
                line: row.line,
                column: span.start + 1,
                text: &row.text[span.clone()],
                span,
            }
        })
    }

    pub(super) fn joined_text(&self) -> String {
        let mut text = String::new();
        for (index, segment) in self.segments().enumerate() {
            if index != 0 {
                text.push('\n');
            }
            text.push_str(segment.text);
        }
        text
    }
}

fn is_head(line: &LocatedLine<'_>) -> bool {
    line.text
        .as_bytes()
        .first()
        .is_some_and(|byte| !byte.is_ascii_whitespace())
}

fn unexpected_row<'view>(line: &LocatedLine<'view>) -> Diagnostic<'view> {
    let (column, issue) = if line.text.starts_with(LITERAL_PREFIX) {
        (1, Issue::NoEligibleOwner)
    } else if line.text.strip_prefix("  ").is_some_and(|text| {
        text.as_bytes()
            .first()
            .is_some_and(|byte| !byte.is_ascii_whitespace())
    }) {
        (3, Issue::DeferredStatement)
    } else {
        (1, Issue::OutsideAdmission)
    };
    Diagnostic::Grouping {
        line: line.line,
        column,
        issue,
    }
}

fn literal_marker<'view>(
    head: &record::Record<'view>,
) -> Result<Option<&'view lex::Token>, Diagnostic<'view>> {
    let record::Kind::Numbered {
        command, fields, ..
    } = &head.kind
    else {
        return Ok(None);
    };
    if command.raw != "Tx" {
        return Ok(None);
    }

    let mut ordinary = fields
        .iter()
        .filter(|field| field.kind == record::FieldKind::Argument);
    let mut lq = ordinary.clone().filter(|field| field.key == "lq");
    let Some(marker) = lq.clone().find(|field| field.value == "|") else {
        return Ok(None);
    };
    let marker = marker.cell.token;
    let repeated = lq.nth(1).map(|field| field.cell.token.column());
    let competing = ordinary
        .find(|field| matches!(field.key, "stmts" | "ir"))
        .map(|field| marker.column().max(field.cell.token.column()));

    let (column, issue) = match (repeated, competing) {
        (Some(column), competing) if competing.is_none_or(|other| column <= other) => {
            (column, Issue::RepeatedLq)
        }
        (_, Some(column)) => (column, Issue::CompetingTxBody),
        _ => return Ok(Some(marker)),
    };
    Err(Diagnostic::Grouping {
        line: head.scanned.line,
        column,
        issue,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite::gt10::{Kind, Payload, parse};
    use record::FieldKind::{Argument, Context};

    const MARKER: &str = "1 Tx lq=|";
    const PLAIN: &str = "    plain";
    const OPEN_QUOTE: &str = "2 Synthetic x=\"open";
    const STATEMENT: &str = "  create as=n target=$old";

    fn with_script(rows: &[&str], check: impl FnOnce(&[LocatedLine<'_>])) {
        let source = format!(
            "%% case synthetic\n%% script\n{}\n%% end\n",
            rows.join("\n")
        );
        let frames = parse(source.as_bytes()).unwrap();
        let directive = &frames.cases[0].directives[0];
        assert_eq!(directive.kind, Kind::Script);
        let Payload::Block(lines) = &directive.payload else {
            panic!("expected Script block");
        };
        check(lines);
    }

    fn assert_issue(rows: &[&str], issue: Issue, line: usize, column: usize) {
        with_script(rows, |rows| {
            assert_eq!(
                PreparedScript::new(rows).group().unwrap_err(),
                Diagnostic::Grouping {
                    line,
                    column,
                    issue,
                },
                "{rows:?}"
            );
        });
    }

    #[test]
    fn captures_literal_bytes_and_locations() {
        with_script(
            &[
                "1 Tx lq=| mode=a=b @actor.name=\"a b\" => sample",
                "    n[0] = \"open  ",
                "      {literal=: [   ]}\t",
                "    ",
                "    next",
            ],
            |rows| {
                let script = PreparedScript::new(rows);
                let grouped = script.group().unwrap();
                let [entry] = grouped.as_slice() else {
                    panic!("expected one record");
                };
                let record::Kind::Numbered {
                    ordinal,
                    command,
                    mutation_name,
                    fields,
                    capture,
                } = &entry.head.kind
                else {
                    panic!("expected numbered head");
                };
                assert_eq!(entry.head.scanned.line, 3);
                assert_eq!(ordinal.raw, "1");
                assert_eq!(command.raw, "Tx");
                assert!(mutation_name.is_none());
                assert_eq!(
                    fields
                        .iter()
                        .map(|field| (&field.kind, field.key, field.value))
                        .collect::<Vec<_>>(),
                    [
                        (&Argument, "lq", "|"),
                        (&Argument, "mode", "a=b"),
                        (&Context, "@actor.name", "\"a b\""),
                    ]
                );
                let capture = capture.as_ref().unwrap();
                assert_eq!((capture.arrow.raw, capture.label.raw), ("=>", "sample"));
                assert_eq!(
                    entry
                        .head
                        .scanned
                        .tokens
                        .iter()
                        .map(|token| (token.column(), token.assignment_offset))
                        .collect::<Vec<_>>(),
                    [
                        (1, None),
                        (3, None),
                        (6, Some(2)),
                        (11, Some(4)),
                        (20, Some(11)),
                        (38, None),
                        (41, None),
                    ]
                );

                let body = entry.literal.as_ref().unwrap();
                assert_segments(
                    body,
                    &[
                        (4, 5, 4..18, "n[0] = \"open  "),
                        (5, 5, 4..24, "  {literal=: [   ]}\t"),
                        (6, 5, 4..4, ""),
                        (7, 5, 4..8, "next"),
                    ],
                    "n[0] = \"open  \n  {literal=: [   ]}\t\n\nnext",
                );
            },
        );

        with_script(&[MARKER, "    "], |rows| {
            let script = PreparedScript::new(rows);
            let grouped = script.group().unwrap();
            let body = grouped[0].literal.as_ref().unwrap();
            assert_segments(body, &[(4, 5, 4..4, "")], "");
        });
        with_script(&[MARKER, "    next", "    "], |rows| {
            let script = PreparedScript::new(rows);
            let grouped = script.group().unwrap();
            let body = grouped[0].literal.as_ref().unwrap();
            assert_segments(body, &[(4, 5, 4..8, "next"), (5, 5, 4..4, "")], "next\n");
        });
    }

    fn assert_segments(
        body: &LiteralBody<'_>,
        expected: &[(usize, usize, Range<usize>, &str)],
        joined: &str,
    ) {
        assert_eq!(
            body.segments()
                .map(|segment| (segment.line, segment.column, segment.span, segment.text))
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(body.joined_text(), joined);
    }

    #[test]
    fn keeps_literal_ownership_within_its_record() {
        const STEP: &str = "- ImageMergeOurs repo=r ref=b other=c author=a";
        const NUMBERED: &str = "9 Synthetic x=y";
        with_script(&[MARKER, "    first", STEP, NUMBERED], |rows| {
            let script = PreparedScript::new(rows);
            let grouped = script.group().unwrap();
            assert_eq!(
                grouped
                    .iter()
                    .map(|entry| (
                        entry.head.scanned.line,
                        entry.head.scanned.text,
                        entry.literal.is_some()
                    ))
                    .collect::<Vec<_>>(),
                [(3, MARKER, true), (5, STEP, false), (6, NUMBERED, false)]
            );
            assert_eq!(grouped[0].literal.as_ref().unwrap().joined_text(), "first");
        });
        for barrier in [STEP, NUMBERED] {
            assert_issue(
                &[MARKER, "    first", barrier, "    orphan"],
                Issue::NoEligibleOwner,
                6,
                1,
            );
        }
        assert_issue(&["    orphan"], Issue::NoEligibleOwner, 3, 1);
    }

    #[test]
    fn requires_the_exact_tx_literal_marker() {
        for head in [
            "1 Apply lq=|",
            "1 tx lq=|",
            "1 Tx @lq=|",
            "1 Tx lq=\"|\"",
            "1 Tx note=lq=|",
            "1 Tx lq.x=|",
        ] {
            assert_issue(&[head, PLAIN], Issue::NoEligibleOwner, 4, 1);
            with_script(&[head], |rows| {
                let scanned = lex::scan(&rows[0]).unwrap();
                let standalone = record::parse(&scanned).unwrap();
                let script = PreparedScript::new(rows);
                assert_eq!(
                    script.group().unwrap(),
                    [GroupedRecord {
                        head: standalone,
                        literal: None,
                    }]
                );
            });
        }
        with_script(&[MARKER, PLAIN], |rows| {
            let script = PreparedScript::new(rows);
            let grouped = script.group().unwrap();
            assert_eq!(grouped[0].literal.as_ref().unwrap().joined_text(), "plain");
        });
    }

    #[test]
    fn diagnoses_competing_tx_body_forms() {
        for (head, issue, column) in [
            ("1 Tx lq=| ir=x", Issue::CompetingTxBody, 11),
            ("1 Tx stmts=[] lq=|", Issue::CompetingTxBody, 15),
            ("1 Tx lq=| lq=|", Issue::RepeatedLq, 11),
            ("1 Tx lq=\"|\" lq=|", Issue::RepeatedLq, 13),
            ("1 Tx lq=| ir=x lq=|", Issue::CompetingTxBody, 11),
            ("1 Tx lq=| lq=| ir=x", Issue::RepeatedLq, 11),
            ("1 Tx lq=\"|\" ir=x lq=|", Issue::RepeatedLq, 18),
        ] {
            assert_issue(&[head, PLAIN], issue, 3, column);
        }

        with_script(&["1 Tx lq=| @lq=| @ir=x", PLAIN], |rows| {
            let script = PreparedScript::new(rows);
            let grouped = script.group().unwrap();
            let record::Kind::Numbered { fields, .. } = &grouped[0].head.kind else {
                panic!("expected numbered head");
            };
            assert_eq!(
                fields
                    .iter()
                    .map(|field| (&field.kind, field.key, field.value))
                    .collect::<Vec<_>>(),
                [
                    (&Argument, "lq", "|"),
                    (&Context, "@lq", "|"),
                    (&Context, "@ir", "x")
                ]
            );
            assert_eq!(grouped[0].literal.as_ref().unwrap().joined_text(), "plain");
        });
    }

    #[test]
    fn reports_empty_literal_as_outside_admission() {
        assert_issue(&[MARKER], Issue::EmptyLiteral, 3, 9);
        assert_issue(&[MARKER, "2 Synthetic x=y"], Issue::EmptyLiteral, 3, 9);
        assert_issue(&[MARKER, OPEN_QUOTE], Issue::EmptyLiteral, 3, 9);
    }

    #[test]
    fn reports_other_physical_forms_without_claiming_their_grammar() {
        for head in ["1 Tx", "1 Apply results=[]", MARKER] {
            assert_issue(&[head, STATEMENT], Issue::DeferredStatement, 4, 3);
        }
        for row in [" create as=n", "   create as=n", "\tcreate as=n", ""] {
            assert_issue(&["1 Tx", row], Issue::OutsideAdmission, 4, 1);
        }
        assert_issue(
            &[MARKER, STATEMENT, OPEN_QUOTE],
            Issue::DeferredStatement,
            4,
            3,
        );

        with_script(&["1 Tx stray", STATEMENT, OPEN_QUOTE], |rows| {
            assert_eq!(
                PreparedScript::new(rows).group().unwrap_err(),
                Diagnostic::Record(record::Diagnostic {
                    line: 3,
                    column: 6,
                    issue: record::Issue::UnexpectedNumberedField,
                })
            );
        });
        with_script(&["1 Tx", OPEN_QUOTE, "    orphan"], |rows| {
            assert_eq!(
                PreparedScript::new(rows).group().unwrap_err(),
                Diagnostic::Lex(&lex::Diagnostic {
                    line: 4,
                    column: 15,
                    issue: lex::Issue::UnclosedQuote,
                })
            );
        });
    }
}
