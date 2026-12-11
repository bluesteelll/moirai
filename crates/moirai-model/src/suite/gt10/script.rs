//! Located record, statement and literal LQ grouping for one framed GT10 Script block.

use super::{LocatedLine, lex, record};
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
            grouped.push(GroupedRecord {
                head,
                literal,
                statements,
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
                        statements: Vec::new(),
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
        assert_eq!(scan.line, line);
        assert_eq!(
            scan.tokens
                .iter()
                .map(|token| token_shape(token, &scan.text[token.span.clone()]))
                .collect::<Vec<_>>(),
            std::iter::once(operation.clone())
                .chain(fields.iter().map(|(cell, ..)| cell.clone()))
                .collect::<Vec<_>>()
        );
    }

    fn assert_statement(
        statement: &record::Statement<'_>,
        located: &LocatedLine<'_>,
        operation: CellShape<'_>,
        fields: &[FieldShape<'_>],
    ) {
        let direct = lex::scan(located).unwrap();
        assert_scan(&direct, located.line, &operation, fields);
        assert_eq!(
            record::parse(&direct).unwrap_err(),
            record::Diagnostic {
                line: located.line,
                column: operation.0.start + 1,
                issue: record::Issue::OutsideEntryPoint,
            }
        );
        assert_eq!(statement.scanned, &direct);
        assert_eq!(
            token_shape(statement.operation.token, statement.operation.raw),
            operation
        );
        assert_eq!(statement.operation.token.column(), operation.0.start + 1);
        assert!(std::ptr::eq(
            statement.operation.token,
            &statement.scanned.tokens[0]
        ));
        assert_eq!(statement.fields.len(), fields.len());
        for ((field, (cell, key, value)), token) in statement
            .fields
            .iter()
            .zip(fields)
            .zip(&statement.scanned.tokens[1..])
        {
            assert_eq!(token_shape(field.cell.token, field.cell.raw), *cell);
            assert_eq!(field.cell.token.column(), cell.0.start + 1);
            assert_eq!(
                (&field.kind, field.key, field.value),
                (&Argument, *key, *value)
            );
            assert!(std::ptr::eq(field.cell.token, token));
        }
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
}
