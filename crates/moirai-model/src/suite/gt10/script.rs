//! Located record, statement and literal LQ grouping for one framed GT10 Script block.

use super::{LocatedLine, lex, record, value};
use std::ops::Range;

const LITERAL_PREFIX: &str = "    ";
const STATEMENT_PREFIX: &str = "  ";
const STATEMENT_COLUMN: usize = STATEMENT_PREFIX.len() + 1;

pub(super) struct PreparedScript<'input> {
    rows: &'input [LocatedLine<'input>],
    scans: Vec<ScannedRow<'input>>,
}

struct ScannedRow<'input> {
    row: usize,
    scan: Result<lex::ScannedLine<'input>, lex::Diagnostic>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct GroupedRecord<'view> {
    pub(super) head: record::Record<'view>,
    pub(super) literal: Option<LiteralBody<'view>>,
    pub(super) statements: Vec<record::Statement<'view>>,
    pub(super) values: Vec<value::LocatedValue<'view>>,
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
    Value(value::Diagnostic),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Issue {
    NoEligibleOwner,

    OutsideAdmission,
    EmptyLiteral,
    CompetingTxBody,
    RepeatedLq,
}

impl<'input> PreparedScript<'input> {
    pub(super) fn new(rows: &'input [LocatedLine<'input>]) -> Self {
        let scans = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| is_head(row) || is_statement(row))
            .map(|(row, line)| ScannedRow {
                row,
                scan: lex::scan(line),
            })
            .collect();
        Self { rows, scans }
    }

    pub(super) fn group<'view>(
        &'view self,
    ) -> Result<Vec<GroupedRecord<'view>>, Diagnostic<'view>> {
        let mut grouped = Vec::new();
        let mut scans = self.scans.iter().peekable();
        let mut row = 0;
        while let Some(line) = self.rows.get(row) {
            if !is_head(line) {
                return Err(unexpected_row(line));
            }
            // Resolve each saved scan only when traversal reaches and admits its row.
            let scan = scans
                .next_if(|saved| saved.row == row)
                .expect("head candidate was scanned")
                .scan
                .as_ref()
                .map_err(Diagnostic::Lex)?;
            let head = record::parse(scan).map_err(Diagnostic::Record)?;
            row += 1;

            let mut statements = Vec::new();
            let literal = match literal_marker(&head)? {
                Some(marker) => Some(self.literal_after(&mut row, head.scanned.line, marker)?),
                None => {
                    let mut children = self.rows[row..]
                        .iter()
                        .take_while(|line| is_statement(line))
                        .peekable();
                    if let Some(first) = children.peek() {
                        check_statement_body(&head, first)?;
                        for _ in children {
                            let scan = scans
                                .next_if(|saved| saved.row == row)
                                .expect("statement candidate was scanned")
                                .scan
                                .as_ref()
                                .map_err(Diagnostic::Lex)?;
                            statements
                                .push(record::parse_statement(scan).map_err(Diagnostic::Record)?);
                            row += 1;
                        }
                    }
                    None
                }
            };
            // Finish the current entry's body checks before admitting its values.
            let values = match &head.kind {
                record::Kind::Numbered { fields, .. } => fields
                    .iter()
                    .map(|field| {
                        let token = field.cell.token;
                        let assignment = token
                            .assignment_offset
                            .expect("numbered field has an assignment");
                        value::parse(
                            field.value,
                            head.scanned.line,
                            token.span.start + assignment + 1,
                        )
                    })
                    .collect::<Result<_, _>>()
                    .map_err(Diagnostic::Value)?,
                record::Kind::Step { .. } => Vec::new(),
            };
            grouped.push(GroupedRecord {
                head,
                literal,
                statements,
                values,
            });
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
        let next = self.rows.get(*row);
        if let Some(line) = next.filter(|line| is_statement(line)) {
            return Err(statement_issue(line, Issue::CompetingTxBody));
        }
        if *row == start {
            if let Some(line) = next.filter(|line| !is_head(line)) {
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

fn is_statement(line: &LocatedLine<'_>) -> bool {
    line.text
        .strip_prefix(STATEMENT_PREFIX)
        .is_some_and(|text| {
            text.as_bytes()
                .first()
                .is_some_and(|byte| !byte.is_ascii_whitespace())
        })
}

fn statement_issue<'view>(line: &LocatedLine<'_>, issue: Issue) -> Diagnostic<'view> {
    Diagnostic::Grouping {
        line: line.line,
        column: STATEMENT_COLUMN,
        issue,
    }
}

fn unexpected_row<'view>(line: &LocatedLine<'view>) -> Diagnostic<'view> {
    if is_statement(line) {
        return statement_issue(line, Issue::NoEligibleOwner);
    }
    let issue = if line.text.starts_with(LITERAL_PREFIX) {
        Issue::NoEligibleOwner
    } else {
        Issue::OutsideAdmission
    };
    Diagnostic::Grouping {
        line: line.line,
        column: 1,
        issue,
    }
}

fn check_statement_body<'view>(
    head: &record::Record<'view>,
    first: &LocatedLine<'_>,
) -> Result<(), Diagnostic<'view>> {
    let record::Kind::Numbered {
        command, fields, ..
    } = &head.kind
    else {
        return Err(statement_issue(first, Issue::NoEligibleOwner));
    };
    if !matches!(command.raw, "Tx" | "Apply") {
        return Err(statement_issue(first, Issue::NoEligibleOwner));
    }

    let mut ordinary = fields
        .iter()
        .filter(|field| field.kind == record::FieldKind::Argument);
    if command.raw == "Tx"
        && ordinary
            .clone()
            .any(|field| matches!(field.key, "lq" | "ir"))
    {
        return Err(statement_issue(first, Issue::CompetingTxBody));
    }
    if ordinary.any(|field| field.key == "stmts") {
        return Err(statement_issue(first, Issue::OutsideAdmission));
    }
    Ok(())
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
        assert_eq!(
            lines
                .iter()
                .map(|line| (line.line, line.text))
                .collect::<Vec<_>>(),
            rows.iter()
                .enumerate()
                .map(|(index, text)| (index + 3, *text))
                .collect::<Vec<_>>()
        );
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

    fn compare_eq<T: std::fmt::Debug + PartialEq>(
        property: &str,
        actual: T,
        expected: T,
    ) -> Result<(), String> {
        if actual == expected {
            Ok(())
        } else {
            Err(format!(
                "{property}: expected {expected:?}; observed {actual:?}"
            ))
        }
    }

    fn assert_segments(
        body: &LiteralBody<'_>,
        expected: &[(usize, usize, Range<usize>, &str)],
        joined: &str,
    ) {
        compare_segments(body, expected, joined).unwrap();
    }

    fn compare_segments(
        body: &LiteralBody<'_>,
        expected: &[(usize, usize, Range<usize>, &str)],
        joined: &str,
    ) -> Result<(), String> {
        compare_eq(
            "literal segments",
            body.segments()
                .map(|segment| (segment.line, segment.column, segment.span, segment.text))
                .collect::<Vec<_>>()
                .as_slice(),
            expected,
        )?;
        compare_eq("joined literal", body.joined_text().as_str(), joined)
    }

    #[test]
    fn keeps_literal_ownership_within_its_record() {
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
                let grouped = script.group().unwrap();
                let [entry] = grouped.as_slice() else {
                    panic!("expected one grouped head");
                };
                assert_eq!(entry.head, standalone);
                assert!(entry.literal.is_none());
                assert!(entry.statements.is_empty());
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
        for row in [" create as=n", "   create as=n", "\tcreate as=n", ""] {
            assert_issue(&["1 Tx", row], Issue::OutsideAdmission, 4, 1);
        }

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

    const STEP: &str = "- ImageMergeOurs repo=r ref=b other=c author=a";
    const STMT: &str = "  create as=n kind=note";
    const BAD_CHILD: &str = "  set target=\"open";

    type CellShape<'a> = (Range<usize>, Option<usize>, &'a str);
    type FieldShape<'a> = (CellShape<'a>, &'a str, &'a str);

    fn token_shape<'a>(token: &lex::Token, raw: &'a str) -> CellShape<'a> {
        (token.span.clone(), token.assignment_offset, raw)
    }

    fn assert_scan(
        scan: &lex::ScannedLine<'_>,
        line: usize,
        operation: &CellShape<'_>,
        fields: &[FieldShape<'_>],
    ) {
        compare_scan(scan, line, operation, fields).unwrap();
    }

    fn compare_scan(
        scan: &lex::ScannedLine<'_>,
        line: usize,
        operation: &CellShape<'_>,
        fields: &[FieldShape<'_>],
    ) -> Result<(), String> {
        compare_eq("scan line", scan.line, line)?;
        compare_eq(
            "scan tokens",
            scan.tokens
                .iter()
                .map(|token| {
                    (
                        token.span.clone(),
                        token.assignment_offset,
                        scan.text.get(token.span.clone()),
                    )
                })
                .collect::<Vec<_>>(),
            std::iter::once(operation.clone())
                .chain(fields.iter().map(|(cell, ..)| cell.clone()))
                .map(|(span, assignment, text)| (span, assignment, Some(text)))
                .collect::<Vec<_>>(),
        )
    }

    fn assert_statement(
        statement: &record::Statement<'_>,
        located: &LocatedLine<'_>,
        operation: CellShape<'_>,
        fields: &[FieldShape<'_>],
    ) {
        compare_statement(statement, located, operation, fields).unwrap();
    }

    fn compare_statement(
        statement: &record::Statement<'_>,
        located: &LocatedLine<'_>,
        operation: CellShape<'_>,
        fields: &[FieldShape<'_>],
    ) -> Result<(), String> {
        let direct = lex::scan(located).map_err(|error| format!("statement scan: {error:?}"))?;
        compare_scan(&direct, located.line, &operation, fields)?;
        compare_eq(
            "statement parsed as a head",
            record::parse(&direct),
            Err(record::Diagnostic {
                line: located.line,
                column: operation.0.start + 1,
                issue: record::Issue::OutsideEntryPoint,
            }),
        )?;
        compare_eq("statement scan", statement.scanned, &direct)?;
        compare_eq(
            "statement operation",
            token_shape(statement.operation.token, statement.operation.raw),
            operation.clone(),
        )?;
        compare_eq(
            "operation column",
            statement.operation.token.column(),
            operation.0.start + 1,
        )?;
        let (operation_token, field_tokens) = statement
            .scanned
            .tokens
            .split_first()
            .ok_or("statement scan has no operation token")?;
        compare_eq(
            "operation token identity",
            std::ptr::eq(statement.operation.token, operation_token),
            true,
        )?;
        compare_eq(
            "statement field count",
            statement.fields.len(),
            fields.len(),
        )?;
        for ((field, (cell, key, value)), token) in
            statement.fields.iter().zip(fields).zip(field_tokens)
        {
            compare_eq(
                "statement field token",
                token_shape(field.cell.token, field.cell.raw),
                cell.clone(),
            )?;
            compare_eq(
                "statement field column",
                field.cell.token.column(),
                cell.0.start + 1,
            )?;
            compare_eq(
                "statement field",
                (&field.kind, field.key, field.value),
                (&Argument, *key, *value),
            )?;
            compare_eq(
                "statement field token identity",
                std::ptr::eq(field.cell.token, token),
                true,
            )?;
        }
        Ok(())
    }

    fn assert_head_only(rows: &[&str]) {
        with_script(rows, |rows| {
            let script = PreparedScript::new(rows);
            let grouped = script.group().unwrap();
            assert_eq!(grouped.len(), rows.len());
            for (entry, row) in grouped.iter().zip(rows) {
                let direct = lex::scan(row).unwrap();
                assert_eq!(entry.head, record::parse(&direct).unwrap());
                assert!(entry.literal.is_none());
                assert!(entry.statements.is_empty());
            }
        });
    }

    #[test]
    fn attaches_located_statement_runs() {
        const TX: &str = "1 Tx @ir=x => sample";
        const CREATE: &str =
            r#"  create as=first fields={title="a b",tags=["x y",{raw=a=b}]} body="x\"y\\z""#;
        const SET: &str = "  set target=$first fields={count=007}";
        const APPLY: &str = "2 Apply results=[]";
        const LINK: &str = r##"  link src=$unbound kind=blocks dst="#2""##;
        const RAW_TX: &str = "3 Tx";
        const DELETE: &str = "  delete target=$unbound reason=\"keep raw\"";
        const OTHER: &str = "4 Synthetic x=y";
        let link_fields = [
            ((7..19, Some(3), "src=$unbound"), "src", "$unbound"),
            ((20..31, Some(4), "kind=blocks"), "kind", "blocks"),
            ((32..40, Some(3), "dst=\"#2\""), "dst", "\"#2\""),
        ];
        with_script(
            &[TX, CREATE, SET, STEP, APPLY, LINK, RAW_TX, DELETE, OTHER],
            |rows| {
                let script = PreparedScript::new(rows);
                let grouped = script.group().unwrap();
                assert_eq!(
                    grouped
                        .iter()
                        .map(|entry| (
                            entry.head.scanned.line,
                            entry.head.scanned.text,
                            entry.statements.len(),
                        ))
                        .collect::<Vec<_>>(),
                    [
                        (3, TX, 2),
                        (6, STEP, 0),
                        (7, APPLY, 1),
                        (9, RAW_TX, 1),
                        (11, OTHER, 0)
                    ]
                );
                for (entry, row_index) in grouped.iter().zip([0, 3, 4, 6, 8]) {
                    let direct = lex::scan(&rows[row_index]).unwrap();
                    assert_eq!(entry.head, record::parse(&direct).unwrap());
                    assert!(entry.literal.is_none());
                }
                let record::Kind::Numbered {
                    fields, capture, ..
                } = &grouped[0].head.kind
                else {
                    panic!("expected numbered Tx");
                };
                assert_eq!(fields.len(), 1);
                assert_eq!(
                    (
                        fields[0].cell.raw,
                        &fields[0].kind,
                        fields[0].key,
                        fields[0].value
                    ),
                    ("@ir=x", &Context, "@ir", "x")
                );
                let capture = capture.as_ref().unwrap();
                assert_eq!((capture.arrow.raw, capture.label.raw), ("=>", "sample"));
                let record::Kind::Numbered { fields, .. } = &grouped[2].head.kind else {
                    panic!("expected numbered Apply");
                };
                assert_eq!(fields.len(), 1);
                assert_eq!(
                    (
                        fields[0].cell.raw,
                        &fields[0].kind,
                        fields[0].key,
                        fields[0].value
                    ),
                    ("results=[]", &Argument, "results", "[]")
                );

                assert_statement(
                    &grouped[0].statements[0],
                    &rows[1],
                    (2..8, None, "create"),
                    &[
                        ((9..17, Some(2), "as=first"), "as", "first"),
                        (
                            (
                                18..61,
                                Some(6),
                                r#"fields={title="a b",tags=["x y",{raw=a=b}]}"#,
                            ),
                            "fields",
                            r#"{title="a b",tags=["x y",{raw=a=b}]}"#,
                        ),
                        (
                            (62..76, Some(4), r#"body="x\"y\\z""#),
                            "body",
                            r#""x\"y\\z""#,
                        ),
                    ],
                );
                assert_statement(
                    &grouped[0].statements[1],
                    &rows[2],
                    (2..5, None, "set"),
                    &[
                        ((6..19, Some(6), "target=$first"), "target", "$first"),
                        (
                            (20..38, Some(6), "fields={count=007}"),
                            "fields",
                            "{count=007}",
                        ),
                    ],
                );
                assert_statement(
                    &grouped[2].statements[0],
                    &rows[5],
                    (2..6, None, "link"),
                    &link_fields,
                );
                assert_statement(
                    &grouped[3].statements[0],
                    &rows[7],
                    (2..8, None, "delete"),
                    &[
                        ((9..24, Some(6), "target=$unbound"), "target", "$unbound"),
                        (
                            (25..42, Some(6), "reason=\"keep raw\""),
                            "reason",
                            "\"keep raw\"",
                        ),
                    ],
                );
            },
        );
        with_script(&[APPLY, LINK], |rows| {
            let script = PreparedScript::new(rows);
            let grouped = script.group().unwrap();
            let [entry] = grouped.as_slice() else {
                panic!("expected one Apply");
            };
            let [child] = entry.statements.as_slice() else {
                panic!("expected one child");
            };
            assert_eq!(
                (entry.head.scanned.line, entry.head.scanned.text),
                (3, APPLY)
            );
            assert_statement(child, &rows[1], (2..6, None, "link"), &link_fields);
        });
        assert_head_only(&[TX, STEP, APPLY, RAW_TX, OTHER]);

        // Each spelling varies only one of the operation and member names.
        for (row, operation, field) in [
            (
                "  synthetic_op target=$n",
                (2..14, None, "synthetic_op"),
                ((15..24, Some(6), "target=$n"), "target", "$n"),
            ),
            (
                "  set synthetic_member=a=b",
                (2..5, None, "set"),
                (
                    (6..26, Some(16), "synthetic_member=a=b"),
                    "synthetic_member",
                    "a=b",
                ),
            ),
        ] {
            with_script(&["1 Tx", row], |rows| {
                let script = PreparedScript::new(rows);
                let grouped = script.group().unwrap();
                let [entry] = grouped.as_slice() else {
                    panic!("expected one Tx");
                };
                let [child] = entry.statements.as_slice() else {
                    panic!("expected one child");
                };
                assert_statement(child, &rows[1], operation, &[field]);
            });
        }
    }

    fn assert_lex_at(row: &LocatedLine<'_>, column: usize, issue: lex::Issue) {
        assert_eq!(
            lex::scan(row).unwrap_err(),
            lex::Diagnostic {
                line: row.line,
                column,
                issue
            }
        );
    }

    #[test]
    fn refuses_statement_without_an_eligible_head() {
        assert_issue(&[STMT], Issue::NoEligibleOwner, 3, 3);
        for head in ["1 Synthetic x=y", "1 tx", "1 apply"] {
            assert_issue(&[head, STMT], Issue::NoEligibleOwner, 4, 3);
        }
        for barrier in [STEP, "2 Synthetic x=y"] {
            assert_issue(&["1 Tx", STMT, barrier, STMT], Issue::NoEligibleOwner, 6, 3);
        }
        let nonowner = ["1 Synthetic x=y", BAD_CHILD, OPEN_QUOTE];
        assert_issue(&nonowner, Issue::NoEligibleOwner, 4, 3);
        with_script(&nonowner, |rows| {
            assert_lex_at(&rows[1], 14, lex::Issue::UnclosedQuote);
            assert_lex_at(&rows[2], 15, lex::Issue::UnclosedQuote);
        });
        with_script(&["1 Tx", STMT], |rows| {
            let script = PreparedScript::new(rows);
            let admitted = script.group().unwrap();
            assert_eq!(admitted[0].statements[0].scanned.line, 4);
            assert_issue(&[STMT], Issue::NoEligibleOwner, 3, 3);
            assert_eq!(script.group().unwrap(), admitted);
        });
    }

    #[test]
    fn distinguishes_statement_and_other_tx_bodies() {
        for (head, issue) in [
            ("1 Tx lq=\"|\"", Issue::CompetingTxBody),
            ("1 Tx ir=x", Issue::CompetingTxBody),
            ("1 Tx stmts=[] ir=x", Issue::CompetingTxBody),
            ("1 Tx stmts=[]", Issue::OutsideAdmission),
            ("1 Apply results=[] stmts=[]", Issue::OutsideAdmission),
        ] {
            assert_issue(&[head, STMT], issue, 4, 3);
            assert_head_only(&[head]);
        }
        for head in ["1 Tx @lq=| lq.x=| @ir=x @stmts=[]", "1 Apply results=[]"] {
            with_script(&[head, STMT], |rows| {
                let script = PreparedScript::new(rows);
                let grouped = script.group().unwrap();
                let [entry] = grouped.as_slice() else {
                    panic!("expected one head");
                };
                let [child] = entry.statements.as_slice() else {
                    panic!("expected one child");
                };
                let direct = lex::scan(&rows[0]).unwrap();
                assert_eq!(entry.head, record::parse(&direct).unwrap());
                assert!(entry.literal.is_none());
                assert_eq!(child.scanned.text, STMT);
            });
        }
        for statement in [STMT, BAD_CHILD] {
            let input = [MARKER, statement, OPEN_QUOTE];
            assert_issue(&input, Issue::CompetingTxBody, 4, 3);
            with_script(&input, |rows| {
                if statement == BAD_CHILD {
                    assert_lex_at(&rows[1], 14, lex::Issue::UnclosedQuote);
                }
                assert_lex_at(&rows[2], 15, lex::Issue::UnclosedQuote);
            });
        }
        assert_issue(&[MARKER, PLAIN, STMT], Issue::CompetingTxBody, 5, 3);
        assert_issue(
            &["1 Tx lq=| ir=x", BAD_CHILD],
            Issue::CompetingTxBody,
            3,
            11,
        );
        assert_issue(&["1 Tx lq=| lq=|", BAD_CHILD], Issue::RepeatedLq, 3, 11);
        assert_issue(&[MARKER, OPEN_QUOTE], Issue::EmptyLiteral, 3, 9);
    }

    fn assert_statement_issue(row: &LocatedLine<'_>, column: usize) -> record::Diagnostic {
        let scan = lex::scan(row).unwrap();
        let actual = record::parse_statement(&scan).unwrap_err();
        assert_eq!(
            actual,
            record::Diagnostic {
                line: row.line,
                column,
                issue: record::Issue::OutsideStatementAdmission,
            }
        );
        actual
    }

    #[test]
    fn diagnoses_statement_cells_at_physical_offsets() {
        for (statement, column, issue) in [
            (BAD_CHILD, 14, lex::Issue::UnclosedQuote),
            ("  set fields={a=1, b=2}", 19, lex::Issue::SpaceInCollection),
            ("  set target=$n ", 16, lex::Issue::UnsupportedSpelling),
        ] {
            with_script(&["1 Tx", statement, OPEN_QUOTE], |rows| {
                let expected = lex::Diagnostic {
                    line: 4,
                    column,
                    issue,
                };
                assert_eq!(lex::scan(&rows[1]).unwrap_err(), expected);
                let script = PreparedScript::new(rows);
                assert_eq!(script.group().unwrap_err(), Diagnostic::Lex(&expected));
            });
        }
        for (statement, column) in [
            ("  \"set\" target=$n", 3),
            ("  set", 3),
            ("  set @target=$n", 7),
            ("  set target=", 7),
            ("  set =x", 7),
            ("  set op=x", 7),
            ("  set target=$n stray", 17),
            ("  set target=$n => sample", 17),
            ("  set target=$n target=$m", 17),
        ] {
            with_script(&["1 Tx", statement, OPEN_QUOTE], |rows| {
                let expected = assert_statement_issue(&rows[1], column);
                assert_eq!(
                    PreparedScript::new(rows).group().unwrap_err(),
                    Diagnostic::Record(expected)
                );
            });
        }
        with_script(&["1 Tx", "  set target=$n body=\"\""], |rows| {
            let script = PreparedScript::new(rows);
            let grouped = script.group().unwrap();
            assert_statement(
                &grouped[0].statements[0],
                &rows[1],
                (2..5, None, "set"),
                &[
                    ((6..15, Some(6), "target=$n"), "target", "$n"),
                    ((16..23, Some(4), "body=\"\""), "body", "\"\""),
                ],
            );
        });
        with_script(&["1 Tx stray", BAD_CHILD, OPEN_QUOTE], |rows| {
            let expected = record::Diagnostic {
                line: 3,
                column: 6,
                issue: record::Issue::UnexpectedNumberedField,
            };
            let scan = lex::scan(&rows[0]).unwrap();
            assert_eq!(record::parse(&scan).unwrap_err(), expected);
            assert_eq!(
                PreparedScript::new(rows).group().unwrap_err(),
                Diagnostic::Record(expected)
            );
        });
        with_script(&["1 Tx", OPEN_QUOTE, BAD_CHILD], |rows| {
            let expected = lex::Diagnostic {
                line: 4,
                column: 15,
                issue: lex::Issue::UnclosedQuote,
            };
            assert_eq!(lex::scan(&rows[1]).unwrap_err(), expected);
            assert_eq!(
                PreparedScript::new(rows).group().unwrap_err(),
                Diagnostic::Lex(&expected)
            );
        });
        assert_issue(
            &["1 Tx", "  \tcreate as=n", OPEN_QUOTE],
            Issue::OutsideAdmission,
            4,
            1,
        );
        assert_issue(&["1 Tx", PLAIN, OPEN_QUOTE], Issue::NoEligibleOwner, 4, 1);

        for (child, op_span, as_span, kind_span) in [
            (" create as=n kind=note", 1..7, 8..12, 13..22),
            (STMT, 2..8, 9..13, 14..23),
            ("   create as=n kind=note", 3..9, 10..14, 15..24),
        ] {
            with_script(&["1 Tx", child], |rows| {
                let scan = lex::scan(&rows[1]).unwrap();
                let column = op_span.start + 1;
                let operation = (op_span, None, "create");
                let fields = [
                    ((as_span, Some(2), "as=n"), "as", "n"),
                    ((kind_span, Some(4), "kind=note"), "kind", "note"),
                ];
                assert_scan(&scan, 4, &operation, &fields);
                let outside = record::Diagnostic {
                    line: 4,
                    column,
                    issue: record::Issue::OutsideEntryPoint,
                };
                assert_eq!(record::parse(&scan).unwrap_err(), outside);
                let script = PreparedScript::new(rows);
                if child == STMT {
                    let direct = record::parse_statement(&scan).unwrap();
                    assert!(std::ptr::eq(direct.scanned, &scan));
                    assert_statement(&direct, &rows[1], operation, &fields);
                    assert_eq!(script.group().unwrap()[0].statements, [direct]);
                } else {
                    assert_eq!(record::parse_statement(&scan).unwrap_err(), outside);
                    assert_eq!(
                        script.group().unwrap_err(),
                        Diagnostic::Grouping {
                            line: 4,
                            column: 1,
                            issue: Issue::OutsideAdmission,
                        }
                    );
                }
            });
        }

        const STRAY: &str = "  set target=$n stray";
        for (first, second) in [(STRAY, BAD_CHILD), (BAD_CHILD, STRAY), (STMT, BAD_CHILD)] {
            with_script(&["1 Tx", first, second], |rows| {
                let mut shape = None;
                let mut bad_quote = None;
                for child in &rows[1..] {
                    match child.text {
                        STRAY => {
                            let scan = lex::scan(child).unwrap();
                            assert_eq!(
                                token_shape(&scan.tokens[2], &scan.text[16..21]),
                                (16..21, None, "stray")
                            );
                            assert_eq!(scan.tokens[2].column(), 17);
                            shape = Some(assert_statement_issue(child, 17));
                        }
                        BAD_CHILD => {
                            let expected = lex::Diagnostic {
                                line: child.line,
                                column: 14,
                                issue: lex::Issue::UnclosedQuote,
                            };
                            assert_eq!(lex::scan(child).unwrap_err(), expected);
                            bad_quote = Some(expected);
                        }
                        STMT => {
                            let scan = lex::scan(child).unwrap();
                            assert_scan(
                                &scan,
                                4,
                                &(2..8, None, "create"),
                                &[
                                    ((9..13, Some(2), "as=n"), "as", "n"),
                                    ((14..23, Some(4), "kind=note"), "kind", "note"),
                                ],
                            );
                        }
                        _ => unreachable!(),
                    }
                }
                let quote = bad_quote.unwrap();
                let expected = if first == STRAY {
                    Diagnostic::Record(shape.unwrap())
                } else {
                    Diagnostic::Lex(&quote)
                };
                assert_eq!(PreparedScript::new(rows).group().unwrap_err(), expected);
            });
        }
    }

    #[test]
    fn keeps_statement_and_literal_order() {
        const LITERAL: &str = "    n[0] = \"open  ";
        const APPLY: &str = "2 Apply results=[]";
        let input = [MARKER, LITERAL, "    ", APPLY, STMT];
        for source in [&input[..], &input[..3]] {
            with_script(source, |rows| {
                assert_eq!(rows.iter().map(|row| row.text).collect::<Vec<_>>(), source);
                let script = PreparedScript::new(rows);
                let grouped = script.group().unwrap();
                assert_eq!(grouped.len(), if source.len() == 5 { 2 } else { 1 });
                assert_eq!(
                    (grouped[0].head.scanned.line, grouped[0].head.scanned.text),
                    (3, MARKER)
                );
                assert!(grouped[0].statements.is_empty());
                assert_segments(
                    grouped[0].literal.as_ref().unwrap(),
                    &[(4, 5, 4..18, "n[0] = \"open  "), (5, 5, 4..4, "")],
                    "n[0] = \"open  \n",
                );
                assert_lex_at(&rows[1], 6, lex::Issue::UnsupportedSpelling);
                if let Some(apply) = grouped.get(1) {
                    assert_eq!(
                        (apply.head.scanned.line, apply.head.scanned.text),
                        (6, APPLY)
                    );
                    assert!(apply.literal.is_none());
                    let [child] = apply.statements.as_slice() else {
                        panic!("expected one child");
                    };
                    assert_statement(
                        child,
                        &rows[4],
                        (2..8, None, "create"),
                        &[
                            ((9..13, Some(2), "as=n"), "as", "n"),
                            ((14..23, Some(4), "kind=note"), "kind", "note"),
                        ],
                    );
                }
            });
        }
    }

    fn assert_bad_values(cases: &[(&str, &str, value::Issue, usize)]) {
        let mut mismatches = Vec::new();
        for &(bad, good, issue, column) in cases {
            with_script(&[bad], |rows| {
                let script = PreparedScript::new(rows);
                let actual = script.group();
                let expected = Diagnostic::Value(value::Diagnostic {
                    line: 3,
                    column,
                    issue,
                });
                if actual.as_ref().err() != Some(&expected) {
                    mismatches.push(format!(
                        "{bad:?}\n  expected {expected:?}\n  observed {actual:?}"
                    ));
                }
            });
            with_script(&[good], |rows| {
                let script = PreparedScript::new(rows);
                match script.group() {
                    Ok(grouped) if grouped.len() == 1 && grouped[0].values.len() == 1 => {}
                    actual => {
                        mismatches.push(format!("matched control {good:?} observed {actual:?}"))
                    }
                }
            });
        }
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }

    #[test]
    fn rejects_malformed_quoted_numbered_values() {
        use value::Issue::{MalformedEscape, UnescapedControl};

        assert_bad_values(&[
            (
                r#"1 Synthetic x="\q""#,
                r#"1 Synthetic x="\n""#,
                MalformedEscape,
                16,
            ),
            (
                r#"1 Synthetic @actor.name=["\u12g4"]"#,
                r#"1 Synthetic @actor.name=["\u12a4"]"#,
                MalformedEscape,
                27,
            ),
            (
                r#"1 Synthetic x="\u12""#,
                r#"1 Synthetic x="\u1234""#,
                MalformedEscape,
                16,
            ),
            (
                "1 Synthetic x=\"a\tb\"",
                r#"1 Synthetic x="a\tb""#,
                UnescapedControl,
                17,
            ),
        ]);
    }

    #[test]
    fn rejects_malformed_numbered_collections() {
        use value::Issue::{EmptyMapKey, MissingMapEquals, MissingValue};

        assert_bad_values(&[
            ("1 Synthetic x=", r#"1 Synthetic x="""#, MissingValue, 15),
            (
                "1 Synthetic x=[a,,b]",
                "1 Synthetic x=[a,c,b]",
                MissingValue,
                18,
            ),
            ("1 Synthetic x=[a,]", "1 Synthetic x=[a]", MissingValue, 18),
            (
                "1 Synthetic x={k:v}",
                "1 Synthetic x={k=v}",
                MissingMapEquals,
                19,
            ),
            ("1 Synthetic x={=v}", "1 Synthetic x={k=v}", EmptyMapKey, 16),
            (
                "1 Synthetic x={k=}",
                "1 Synthetic x={k=v}",
                MissingValue,
                18,
            ),
        ]);
    }

    type NumberedFieldShape<'a> = (
        &'a str,
        record::FieldKind,
        &'a str,
        Range<usize>,
        Range<usize>,
    );
    type ValueNodeShape<'a> = (
        value::Kind,
        Range<usize>,
        usize,
        &'a str,
        &'a [Range<usize>],
    );

    fn assert_numbered_fields(
        entry: &GroupedRecord<'_>,
        line: usize,
        ordinal: &str,
        command: &str,
        expected: &[NumberedFieldShape<'_>],
    ) {
        compare_numbered_fields(entry, line, ordinal, command, expected).unwrap();
    }

    fn compare_numbered_fields(
        entry: &GroupedRecord<'_>,
        line: usize,
        ordinal: &str,
        command: &str,
        expected: &[NumberedFieldShape<'_>],
    ) -> Result<(), String> {
        let record::Kind::Numbered {
            ordinal: actual_ordinal,
            command: actual_command,
            fields,
            ..
        } = &entry.head.kind
        else {
            return Err(format!(
                "expected numbered head; observed {:?}",
                entry.head.kind
            ));
        };
        compare_eq(
            "numbered head",
            (
                entry.head.scanned.line,
                actual_ordinal.raw,
                actual_command.raw,
            ),
            (line, ordinal, command),
        )?;
        compare_eq("numbered field count", fields.len(), expected.len())?;
        compare_eq("admitted value count", entry.values.len(), fields.len())?;
        for ((field, value), (key, kind, raw, token, span)) in
            fields.iter().zip(&entry.values).zip(expected)
        {
            compare_eq(
                "numbered field",
                (field.key, &field.kind, field.value),
                (*key, kind, *raw),
            )?;
            compare_eq("numbered field token", &field.cell.token.span, token)?;
            compare_eq(
                "numbered assignment offset",
                field.cell.token.assignment_offset,
                Some(key.len()),
            )?;
            compare_eq("value line", value.line, line)?;
            let root = value
                .nodes
                .first()
                .ok_or("admitted value has no root node")?;
            compare_eq("value root span", &root.span, span)?;
            compare_eq("raw value spelling", value.raw(span.clone()), *raw)?;
            compare_eq(
                "head spelling at value span",
                entry.head.scanned.text.get(span.clone()),
                Some(*raw),
            )?;
        }
        Ok(())
    }

    fn assert_value_nodes(value: &value::LocatedValue<'_>, expected: &[ValueNodeShape<'_>]) {
        compare_value_nodes(value, expected).unwrap();
    }

    fn compare_value_nodes(
        value: &value::LocatedValue<'_>,
        expected: &[ValueNodeShape<'_>],
    ) -> Result<(), String> {
        compare_eq("value node count", value.nodes.len(), expected.len())?;
        let mut next_label = 0;
        for (node, (kind, span, subtree_end, raw, labels)) in value.nodes.iter().zip(expected) {
            compare_eq(
                "value node kind, span and subtree end",
                (&node.kind, &node.span, node.subtree_end),
                (kind, span, *subtree_end),
            )?;
            compare_eq("value node spelling", value.raw(node.span.clone()), *raw)?;
            compare_eq(
                "value node label indices",
                &node.labels,
                &(next_label..next_label + labels.len()),
            )?;
            compare_eq(
                "value node label spans",
                value.labels.get(node.labels.clone()),
                Some(*labels),
            )?;
            next_label += labels.len();
        }
        compare_eq("value label count", value.labels.len(), next_label)
    }

    fn assert_one_value(row: &str, check: impl FnOnce(&value::LocatedValue<'_>, &LocatedLine<'_>)) {
        with_script(&[row], |rows| {
            let script = PreparedScript::new(rows);
            let grouped = script.group().unwrap();
            let [entry] = grouped.as_slice() else {
                panic!("expected one grouped head");
            };
            assert!(entry.literal.is_none() && entry.statements.is_empty());
            let raw = &row[14..];
            assert_numbered_fields(
                entry,
                3,
                "1",
                "Synthetic",
                &[("x", Argument, raw, 12..row.len(), 14..row.len())],
            );
            check(&entry.values[0], &rows[0]);
        });
    }

    #[test]
    fn classifies_numbered_atoms_without_lowering() {
        use value::Kind::{Array, Boolean, CommandOrdinal, Float, Integer, Null, Quoted, Word};

        let long = "-0001234567890123456789012345678901234567890123456789012345678901234567890";
        let atoms: &[(&str, value::Kind, &[Range<usize>])] = &[
            ("-000", Integer, &[]),
            ("0008", Integer, &[]),
            ("-000.1200", Float, &[]),
            (long, Integer, &[]),
            ("true", Boolean(true), &[]),
            ("false", Boolean(false), &[]),
            ("null", Null, &[]),
            ("c@00042", CommandOrdinal, &[]),
            ("truex", Word, &[]),
            ("-1.", Word, &[]),
            (".1", Word, &[]),
            ("+1", Word, &[]),
            ("1e3", Word, &[]),
            ("1.2.3", Word, &[]),
            ("c@42x", Word, &[]),
            ("pre-c@42", Word, &[]),
            ("a=b", Word, &[]),
            (r#""$old""#, Quoted, &[]),
            (r#""c@42""#, Quoted, &[]),
            ("foo:$left.$left!$9$UP", Word, &[18..23, 24..29]),
        ];
        for &(raw, kind, labels) in atoms {
            assert_one_value(&format!("1 Synthetic x={raw}"), |value, _| {
                assert_value_nodes(value, &[(kind, 14..14 + raw.len(), 1, raw, labels)]);
                let digits = value.nodes[0].ordinal_digits();
                if kind == CommandOrdinal {
                    assert_eq!(digits, Some(16..21));
                    assert_eq!(value.raw(digits.unwrap()), "00042");
                } else {
                    assert!(digits.is_none());
                }
                for label in &value.labels {
                    assert_eq!(value.raw(label.clone()), "$left");
                }
            });
        }
        assert_one_value("1 Synthetic x=$left,$right", |value, row| {
            assert_value_nodes(
                value,
                &[(Word, 14..26, 1, "$left,$right", &[14..19, 20..26])],
            );
            assert_eq!(value.raw(14..19), "$left");
            assert_eq!(value.raw(20..26), "$right");
            assert_eq!(&row.text[19..20], ",");
            assert_eq!(value.raw(19..20), ",");
        });
        assert_one_value("1 Synthetic x=[$left,$right]", |value, row| {
            assert_value_nodes(
                value,
                &[
                    (Array, 14..28, 3, "[$left,$right]", &[]),
                    (Word, 15..20, 2, "$left", std::slice::from_ref(&(15..20))),
                    (Word, 21..27, 3, "$right", std::slice::from_ref(&(21..27))),
                ],
            );
            assert_eq!(&row.text[20..21], ",");
        });
    }

    #[test]
    fn preserves_numbered_collection_order_and_spans() {
        use value::Kind::{Array, Boolean, Float, Integer, Key, Map, Quoted, Word};

        assert_one_value(r#"1 Synthetic x={k=["a,b\"c",$left],j=z}"#, |value, row| {
            assert_value_nodes(
                value,
                &[
                    (Map, 14..38, 7, r#"{k=["a,b\"c",$left],j=z}"#, &[]),
                    (Key, 15..16, 2, "k", &[]),
                    (Array, 17..33, 5, r#"["a,b\"c",$left]"#, &[]),
                    (Quoted, 18..26, 4, r#""a,b\"c""#, &[]),
                    (Word, 27..32, 5, "$left", std::slice::from_ref(&(27..32))),
                    (Key, 34..35, 6, "j", &[]),
                    (Word, 36..37, 7, "z", &[]),
                ],
            );
            let quoted = &value.nodes[3];
            assert_eq!(
                value.raw(quoted.span.clone()).as_bytes(),
                [0x22, 0x61, 0x2c, 0x62, 0x5c, 0x22, 0x63, 0x22]
            );
            assert_eq!(value.raw(22..24), r#"\""#);
            assert_eq!(value.raw(25..26), "\"");
            // The quote owns its comma. The other commas lie between complete sibling subtrees.
            assert!(quoted.span.contains(&20));
            assert_eq!(quoted.span.end..value.nodes[4].span.start, 26..27);
            assert_eq!(value.nodes[2].span.end..value.nodes[5].span.start, 33..34);
            for comma in [20..21, 26..27, 33..34] {
                assert_eq!(&row.text[comma], ",");
            }
        });

        with_script(&["1 Synthetic x=1 x=2 @actor.name=3 x=4"], |rows| {
            let script = PreparedScript::new(rows);
            let grouped = script.group().unwrap();
            let [entry] = grouped.as_slice() else {
                panic!("expected one grouped head");
            };
            let fields = [
                ("x", Argument, "1", 12..15, 14..15),
                ("x", Argument, "2", 16..19, 18..19),
                ("@actor.name", Context, "3", 20..33, 32..33),
                ("x", Argument, "4", 34..37, 36..37),
            ];
            assert_numbered_fields(entry, 3, "1", "Synthetic", &fields);
            for (value, (_, _, raw, _, span)) in entry.values.iter().zip(fields) {
                assert_value_nodes(value, &[(Integer, span, 1, raw, &[])]);
            }
        });

        let context = "{k=[],k={},pre$ref=[{x=true},-000.120]}";
        with_script(
            &[&format!("1 Synthetic @ctx={context}"), "2 Synthetic x={}"],
            |rows| {
                let script = PreparedScript::new(rows);
                let grouped = script.group().unwrap();
                let [first, second] = grouped.as_slice() else {
                    panic!("expected two grouped heads");
                };
                assert_numbered_fields(
                    first,
                    3,
                    "1",
                    "Synthetic",
                    &[("@ctx", Context, context, 12..56, 17..56)],
                );
                assert_numbered_fields(
                    second,
                    4,
                    "2",
                    "Synthetic",
                    &[("x", Argument, "{}", 12..16, 14..16)],
                );
                let value = &first.values[0];
                assert_value_nodes(
                    value,
                    &[
                        (Map, 17..56, 11, context, &[]),
                        (Key, 18..19, 2, "k", &[]),
                        (Array, 20..22, 3, "[]", &[]),
                        (Key, 23..24, 4, "k", &[]),
                        (Map, 25..27, 5, "{}", &[]),
                        (Key, 28..35, 6, "pre$ref", std::slice::from_ref(&(31..35))),
                        (Array, 36..55, 11, "[{x=true},-000.120]", &[]),
                        (Map, 37..45, 10, "{x=true}", &[]),
                        (Key, 38..39, 9, "x", &[]),
                        (Boolean(true), 40..44, 10, "true", &[]),
                        (Float, 46..54, 11, "-000.120", &[]),
                    ],
                );
                assert_eq!(value.raw(value.labels[0].clone()), "$ref");
                assert_value_nodes(&second.values[0], &[(Map, 14..16, 1, "{}", &[])]);
            },
        );

        let depth = 1024;
        let row = format!("1 Synthetic x={}z{}", "[".repeat(depth), "]".repeat(depth));
        assert_one_value(&row, |value, _| {
            assert_eq!(value.nodes.len(), depth + 1);
            for (index, node) in value.nodes[..depth].iter().enumerate() {
                assert_eq!(node.kind, Array);
                assert_eq!(node.span, 14 + index..row.len() - index);
                assert_eq!(node.subtree_end, depth + 1);
                assert!(node.labels.is_empty());
            }
            let leaf = &value.nodes[depth];
            assert_eq!(leaf.kind, Word);
            assert_eq!(leaf.span, 14 + depth..15 + depth);
            assert_eq!(leaf.subtree_end, depth + 1);
            assert_eq!(value.raw(leaf.span.clone()), "z");
        });
    }

    #[derive(Debug)]
    enum PrecedenceGroup {
        Literal,
        TwoHeads,
        Statement,
    }

    fn compare_precedence_group(
        entries: &[GroupedRecord<'_>],
        rows: &[LocatedLine<'_>],
        expected: &PrecedenceGroup,
    ) -> Result<(), String> {
        use value::Kind::{Quoted, Word};

        match expected {
            PrecedenceGroup::Literal => {
                let [entry] = entries else {
                    return Err(format!("expected one Tx, observed {} heads", entries.len()));
                };
                compare_numbered_fields(
                    entry,
                    3,
                    "1",
                    "Tx",
                    &[
                        ("lq", Argument, "|", 5..9, 8..9),
                        ("x", Argument, "good", 10..16, 12..16),
                    ],
                )?;
                compare_value_nodes(&entry.values[0], &[(Word, 8..9, 1, "|", &[])])?;
                compare_value_nodes(&entry.values[1], &[(Word, 12..16, 1, "good", &[])])?;
                compare_eq("literal Tx statement count", entry.statements.len(), 0)?;
                compare_segments(
                    entry
                        .literal
                        .as_ref()
                        .ok_or("literal Tx is missing its body")?,
                    &[(4, 5, 4..9, "plain")],
                    "plain",
                )
            }
            PrecedenceGroup::TwoHeads => {
                let [first, second] = entries else {
                    return Err(format!(
                        "expected two numbered heads, observed {}",
                        entries.len()
                    ));
                };
                for entry in entries {
                    compare_eq("numbered head literal body", &entry.literal, &None)?;
                    compare_eq("numbered head statement count", entry.statements.len(), 0)?;
                }
                compare_numbered_fields(
                    first,
                    3,
                    "1",
                    "Tx",
                    &[("x", Argument, "good", 5..11, 7..11)],
                )?;
                compare_numbered_fields(
                    second,
                    4,
                    "2",
                    "Synthetic",
                    &[("x", Argument, r#""closed""#, 12..22, 14..22)],
                )?;
                compare_value_nodes(&first.values[0], &[(Word, 7..11, 1, "good", &[])])?;
                compare_value_nodes(
                    &second.values[0],
                    &[(Quoted, 14..22, 1, r#""closed""#, &[])],
                )
            }
            PrecedenceGroup::Statement => {
                let [entry] = entries else {
                    return Err(format!("expected one Tx, observed {} heads", entries.len()));
                };
                compare_numbered_fields(
                    entry,
                    3,
                    "1",
                    "Tx",
                    &[("x", Argument, "good", 5..11, 7..11)],
                )?;
                compare_value_nodes(&entry.values[0], &[(Word, 7..11, 1, "good", &[])])?;
                compare_eq("statement Tx literal body", &entry.literal, &None)?;
                let [child] = entry.statements.as_slice() else {
                    return Err(format!(
                        "expected one typed create child, observed {}",
                        entry.statements.len()
                    ));
                };
                compare_eq(
                    "statement location",
                    (child.scanned.line, child.scanned.text),
                    (4, STATEMENT),
                )?;
                compare_statement(
                    child,
                    &rows[1],
                    (2..8, None, "create"),
                    &[
                        ((9..13, Some(2), "as=n"), "as", "n"),
                        ((14..25, Some(6), "target=$old"), "target", "$old"),
                    ],
                )
            }
        }
    }

    #[test]
    fn preserves_numbered_value_diagnostic_precedence() {
        use PrecedenceGroup::{Literal, Statement, TwoHeads};

        const CLOSED: &str = r#"2 Synthetic x="closed""#;
        const UNCLOSED: lex::Diagnostic = lex::Diagnostic {
            line: 4,
            column: 15,
            issue: lex::Issue::UnclosedQuote,
        };
        let competing = |line, column| {
            Err(Diagnostic::Grouping {
                line,
                column,
                issue: Issue::CompetingTxBody,
            })
        };
        let bad_escape = |column| {
            Err(Diagnostic::Value(value::Diagnostic {
                line: 3,
                column,
                issue: value::Issue::MalformedEscape,
            }))
        };
        let cases = [
            (r#"1 Tx lq=| x="\q" ir=x"#, PLAIN, competing(3, 18)),
            ("1 Tx lq=| x=good ir=x", PLAIN, competing(3, 18)),
            (r#"1 Tx lq=| x="\q""#, PLAIN, bad_escape(14)),
            ("1 Tx lq=| x=good", PLAIN, Ok(Literal)),
            (r#"1 Tx x="\q""#, OPEN_QUOTE, bad_escape(9)),
            ("1 Tx x=good", OPEN_QUOTE, Err(Diagnostic::Lex(&UNCLOSED))),
            (r#"1 Tx x="\q""#, CLOSED, bad_escape(9)),
            ("1 Tx x=good", CLOSED, Ok(TwoHeads)),
            (r#"1 Tx lq=| x="\q""#, STATEMENT, competing(4, 3)),
            ("1 Tx lq=| x=good", STATEMENT, competing(4, 3)),
            (r#"1 Tx x="\q""#, STATEMENT, bad_escape(9)),
            ("1 Tx x=good", STATEMENT, Ok(Statement)),
        ];
        let mut mismatches = Vec::new();
        for (index, (first, second, expected)) in cases.into_iter().enumerate() {
            with_script(&[first, second], |rows| {
                let script = PreparedScript::new(rows);
                let comparison = match (script.group(), expected) {
                    (Ok(grouped), Ok(group)) => compare_precedence_group(&grouped, rows, &group)
                        .map_err(|detail| format!("expected {group:?}\n  {detail}")),
                    (Err(actual), Err(expected)) => compare_eq("diagnostic", actual, expected),
                    (actual, expected) => {
                        Err(format!("expected {expected:?}\n  observed {actual:?}"))
                    }
                };
                if let Err(detail) = comparison {
                    mismatches.push(format!(
                        "case {}: {first:?}, {second:?}\n  {detail}",
                        index + 1
                    ));
                }
            });
        }
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    }
}
