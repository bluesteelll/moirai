//! Shape and locations for one selected GT10 script record.

use super::lex::{ScannedLine, Token};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Record<'a> {
    pub(super) scanned: &'a ScannedLine<'a>,
    pub(super) kind: Kind<'a>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Statement<'a> {
    pub(super) scanned: &'a ScannedLine<'a>,
    pub(super) operation: Cell<'a>,
    pub(super) fields: Vec<Field<'a>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Kind<'a> {
    Numbered {
        ordinal: Cell<'a>,
        command: Cell<'a>,
        mutation_name: Option<Cell<'a>>,
        fields: Vec<Field<'a>>,
        capture: Option<Capture<'a>>,
    },
    Step {
        marker: Cell<'a>,
        name: Cell<'a>,
        kind: StepKind,
        fields: Vec<StepField<'a>>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cell<'a> {
    pub(super) raw: &'a str,
    pub(super) token: &'a Token,
}

impl<'a> Cell<'a> {
    fn is_word(self) -> bool {
        self.token.assignment_offset.is_none()
            && self.raw != "=>"
            && !self.raw.starts_with(['"', '[', '{'])
    }

    fn assignment(self) -> Option<(&'a str, &'a str)> {
        let offset = self.token.assignment_offset?;
        Some((&self.raw[..offset], &self.raw[offset + 1..]))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Field<'a> {
    pub(super) cell: Cell<'a>,
    pub(super) kind: FieldKind,
    pub(super) key: &'a str,
    pub(super) value: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum FieldKind {
    Argument,
    Context,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Capture<'a> {
    pub(super) arrow: Cell<'a>,
    pub(super) label: Cell<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StepKind {
    ImageEdit,
    ImageMergeOurs,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct StepField<'a> {
    pub(super) cell: Cell<'a>,
    pub(super) kind: StepFieldKind,
    pub(super) value: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StepFieldKind {
    Repo,
    Ref,
    Node,
    Other,
    Author,
    RemoveFile,
    SetTitle,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Diagnostic {
    pub(super) line: usize,
    pub(super) column: usize,
    pub(super) issue: Issue,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Issue {
    OutsideEntryPoint,
    OutsideStatementAdmission,
    InvalidOrdinal,
    MissingCommand,
    InvalidCommand,
    UnexpectedNumberedField,
    EmptyFieldKey,
    EmptyContextName,
    MissingCaptureLabel,
    InvalidCaptureLabel,
    TokenAfterCapture,
    MissingStepName,
    UnsupportedStep,
    UnexpectedStepField,
    MissingRequiredField(StepFieldKind),
    MissingImageEdit,
    ConflictingImageEdits,
}

impl Diagnostic {
    fn at(scanned: &ScannedLine<'_>, cell: Cell<'_>, issue: Issue) -> Self {
        Self {
            line: scanned.line,
            column: cell.token.column(),
            issue,
        }
    }
}

fn cells<'a>(scanned: &'a ScannedLine<'a>) -> impl Iterator<Item = Cell<'a>> {
    scanned.tokens.iter().map(|token| Cell {
        raw: &scanned.text[token.span.clone()],
        token,
    })
}

pub(super) fn parse<'a>(scanned: &'a ScannedLine<'a>) -> Result<Record<'a>, Diagnostic> {
    let mut cells = cells(scanned);
    let head = cells.next().expect("a successful scan contains a token");
    if head.token.column() != 1 {
        return Err(Diagnostic::at(scanned, head, Issue::OutsideEntryPoint));
    }
    let kind = if head.raw == "-" {
        parse_step(scanned, head, cells)?
    } else {
        parse_numbered(scanned, head, cells)?
    };
    Ok(Record { scanned, kind })
}

pub(super) fn parse_statement<'a>(
    scanned: &'a ScannedLine<'a>,
) -> Result<Statement<'a>, Diagnostic> {
    let mut cells = cells(scanned).peekable();
    let operation = cells.next().expect("a successful scan contains a token");
    if operation.token.column() != 3 {
        return Err(Diagnostic::at(scanned, operation, Issue::OutsideEntryPoint));
    }

    let outside = |cell| Diagnostic::at(scanned, cell, Issue::OutsideStatementAdmission);
    if !is_canonical_name(operation.raw) || cells.peek().is_none() {
        return Err(outside(operation));
    }

    let mut fields: Vec<Field<'_>> = Vec::new();
    for cell in cells {
        let (key, value) = cell.assignment().ok_or_else(|| outside(cell))?;
        if !is_canonical_name(key)
            || key == "op"
            || value.is_empty()
            || fields.iter().any(|field| field.key == key)
        {
            return Err(outside(cell));
        }
        fields.push(Field {
            cell,
            kind: FieldKind::Argument,
            key,
            value,
        });
    }
    Ok(Statement {
        scanned,
        operation,
        fields,
    })
}

pub(super) fn is_canonical_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn parse_numbered<'a>(
    scanned: &ScannedLine<'_>,
    ordinal: Cell<'a>,
    mut cells: impl Iterator<Item = Cell<'a>>,
) -> Result<Kind<'a>, Diagnostic> {
    if !ordinal.raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Diagnostic::at(scanned, ordinal, Issue::InvalidOrdinal));
    }
    let command = cells
        .next()
        .ok_or_else(|| Diagnostic::at(scanned, ordinal, Issue::MissingCommand))?;
    if !command.is_word() {
        return Err(Diagnostic::at(scanned, command, Issue::InvalidCommand));
    }
    let mut cells = cells.peekable();
    let mutation_name = if command.raw == "Mutation" {
        cells.next_if(|cell| cell.is_word())
    } else {
        None
    };

    let mut fields = Vec::new();
    let mut capture = None;
    while let Some(cell) = cells.next() {
        if cell.raw == "=>" {
            capture = Some(parse_capture(scanned, cell, cells)?);
            break;
        }
        let (key, value) = cell
            .assignment()
            .ok_or_else(|| Diagnostic::at(scanned, cell, Issue::UnexpectedNumberedField))?;
        let kind = match key {
            "" => return Err(Diagnostic::at(scanned, cell, Issue::EmptyFieldKey)),
            "@" => return Err(Diagnostic::at(scanned, cell, Issue::EmptyContextName)),
            _ if key.starts_with('@') => FieldKind::Context,
            _ => FieldKind::Argument,
        };
        fields.push(Field {
            cell,
            kind,
            key,
            value,
        });
    }

    Ok(Kind::Numbered {
        ordinal,
        command,
        mutation_name,
        fields,
        capture,
    })
}

fn parse_capture<'a>(
    scanned: &ScannedLine<'_>,
    arrow: Cell<'a>,
    mut cells: impl Iterator<Item = Cell<'a>>,
) -> Result<Capture<'a>, Diagnostic> {
    let label = cells
        .next()
        .ok_or_else(|| Diagnostic::at(scanned, arrow, Issue::MissingCaptureLabel))?;
    if !is_canonical_name(label.raw) {
        return Err(Diagnostic::at(scanned, label, Issue::InvalidCaptureLabel));
    }
    if let Some(extra) = cells.next() {
        return Err(Diagnostic::at(scanned, extra, Issue::TokenAfterCapture));
    }
    Ok(Capture { arrow, label })
}

fn parse_step<'a>(
    scanned: &ScannedLine<'_>,
    marker: Cell<'a>,
    mut cells: impl Iterator<Item = Cell<'a>>,
) -> Result<Kind<'a>, Diagnostic> {
    use StepFieldKind::{Author, Node, Other, Ref, RemoveFile, Repo, SetTitle};

    let name = cells
        .next()
        .ok_or_else(|| Diagnostic::at(scanned, marker, Issue::MissingStepName))?;
    let (kind, required) = match name.raw {
        "ImageEdit" => (StepKind::ImageEdit, [Repo, Ref, Node, Author]),
        "ImageMergeOurs" => (StepKind::ImageMergeOurs, [Repo, Ref, Other, Author]),
        _ => return Err(Diagnostic::at(scanned, name, Issue::UnsupportedStep)),
    };

    let mut fields = Vec::new();
    let mut edit = None;
    for cell in cells {
        let (field, value) = match cell.assignment() {
            Some(("repo", value)) => (Repo, Some(value)),
            Some(("ref", value)) => (Ref, Some(value)),
            Some(("node", value)) if kind == StepKind::ImageEdit => (Node, Some(value)),
            Some(("other", value)) if kind == StepKind::ImageMergeOurs => (Other, Some(value)),
            Some(("author", value)) => (Author, Some(value)),
            Some(("set-title", value)) if kind == StepKind::ImageEdit => (SetTitle, Some(value)),
            None if kind == StepKind::ImageEdit && cell.raw == "remove-file" => (RemoveFile, None),
            _ => return Err(Diagnostic::at(scanned, cell, Issue::UnexpectedStepField)),
        };
        if matches!(field, RemoveFile | SetTitle) {
            if edit.is_some_and(|earlier| earlier != field) {
                return Err(Diagnostic::at(scanned, cell, Issue::ConflictingImageEdits));
            }
            edit = Some(field);
        }
        fields.push(StepField {
            cell,
            kind: field,
            value,
        });
    }

    for field in required {
        if !fields.iter().any(|entry| entry.kind == field) {
            return Err(Diagnostic::at(
                scanned,
                name,
                Issue::MissingRequiredField(field),
            ));
        }
    }
    if kind == StepKind::ImageEdit && edit.is_none() {
        return Err(Diagnostic::at(scanned, name, Issue::MissingImageEdit));
    }

    Ok(Kind::Step {
        marker,
        name,
        kind,
        fields,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite::gt10::{self, LocatedLine, Payload, lex};

    const SOURCE_LINE: usize = 37;
    const MERGE: &str = "- ImageMergeOurs repo=r ref=b other=c author=a";
    const REMOVE: &str = "- ImageEdit repo=r ref=b node=$n author=a remove-file";
    const TITLE: &str = r#"- ImageEdit repo=r ref=b node=$n author=a set-title="a b""#;

    fn scan(text: &str) -> ScannedLine<'_> {
        lex::scan(&LocatedLine {
            line: SOURCE_LINE,
            text,
        })
        .unwrap()
    }

    fn assert_rejected(text: &str, column: usize, issue: Issue) {
        let scanned = scan(text);
        // Keep the terminal lexical result visible in the actual-parent comparison.
        let cells: Vec<_> = scanned
            .tokens
            .iter()
            .map(|token| {
                cell_parts(Cell {
                    raw: &scanned.text[token.span.clone()],
                    token,
                })
            })
            .collect();
        println!(
            "terminal=Ok line={} text={:?} cells={cells:?}",
            scanned.line, scanned.text
        );
        let result = parse(&scanned);
        println!("record={result:?}");
        assert_eq!(
            result,
            Err(Diagnostic {
                line: SOURCE_LINE,
                column,
                issue,
            }),
            "{text:?}"
        );
    }

    fn cell_parts(cell: Cell<'_>) -> (&str, std::ops::Range<usize>, usize, Option<usize>) {
        (
            cell.raw,
            cell.token.span.clone(),
            cell.token.column(),
            cell.token.assignment_offset,
        )
    }

    #[test]
    fn preserves_numbered_record_shape_and_locations() {
        let frames =
            gt10::parse(b"%% case synthetic.record\n%% script\n0007 Opaque\n%% end\n").unwrap();
        let Payload::Block(lines) = &frames.cases[0].directives[0].payload else {
            panic!("expected script block");
        };
        let framed = lex::scan(&lines[0]).unwrap();
        let record = parse(&framed).unwrap();
        assert_eq!(record.scanned.line, 3);
        assert_eq!(record.scanned.text, "0007 Opaque");
        let Kind::Numbered {
            ordinal,
            command,
            mutation_name: None,
            fields,
            capture: None,
        } = record.kind
        else {
            panic!("expected a numbered record without fields");
        };
        assert_eq!(cell_parts(ordinal), ("0007", 0..4, 1, None));
        assert_eq!(cell_parts(command), ("Opaque", 5..11, 6, None));
        assert!(fields.is_empty());

        let text = r#"7 Mutation synthetic.name mode=a=b @caller.actor="a b" mode=c => item_1"#;
        let scanned = scan(text);
        let record = parse(&scanned).unwrap();
        assert!(std::ptr::eq(record.scanned, &scanned));
        assert_eq!(
            (record.scanned.line, record.scanned.text),
            (SOURCE_LINE, text)
        );
        let Kind::Numbered {
            ordinal,
            command,
            mutation_name: Some(name),
            fields,
            capture: Some(capture),
        } = record.kind
        else {
            panic!("expected a named Mutation with capture");
        };
        assert_eq!(cell_parts(ordinal), ("7", 0..1, 1, None));
        assert_eq!(cell_parts(command), ("Mutation", 2..10, 3, None));
        assert_eq!(cell_parts(name), ("synthetic.name", 11..25, 12, None));
        assert_eq!(fields.len(), 3);
        assert_eq!(
            fields
                .iter()
                .map(|field| (&field.kind, field.key, field.value))
                .collect::<Vec<_>>(),
            [
                (&FieldKind::Argument, "mode", "a=b"),
                (&FieldKind::Context, "@caller.actor", r#""a b""#),
                (&FieldKind::Argument, "mode", "c"),
            ]
        );
        assert_eq!(
            cell_parts(fields[0].cell),
            ("mode=a=b", 26..34, 27, Some(4))
        );
        assert_eq!(
            cell_parts(fields[1].cell),
            (r#"@caller.actor="a b""#, 35..54, 36, Some(13))
        );
        assert_eq!(cell_parts(fields[2].cell), ("mode=c", 55..61, 56, Some(4)));
        assert_eq!(cell_parts(capture.arrow), ("=>", 62..64, 63, None));
        assert_eq!(cell_parts(capture.label), ("item_1", 65..71, 66, None));

        let unnamed = scan("7 Mutation mode=c");
        assert!(matches!(
            parse(&unnamed).unwrap().kind,
            Kind::Numbered { mutation_name: None, fields, .. }
                if fields.len() == 1 && fields[0].cell.raw == "mode=c"
        ));

        let inline_arrow = scan("7 Synthetic x=>item");
        let Kind::Numbered {
            fields,
            capture: None,
            ..
        } = parse(&inline_arrow).unwrap().kind
        else {
            panic!("expected a single assignment and no capture");
        };
        assert_eq!(fields.len(), 1);
        assert_eq!((fields[0].key, fields[0].value), ("x", ">item"));
        assert_eq!(cell_parts(fields[0].cell), ("x=>item", 12..19, 13, Some(1)));

        let opaque_values = scan(r#"7 Synthetic path.part= list=[a,b] @context.name={a:b}"#);
        let Kind::Numbered { fields, .. } = parse(&opaque_values).unwrap().kind else {
            panic!("expected numbered opaque values");
        };
        assert_eq!(
            fields
                .iter()
                .map(|field| (field.key, field.value))
                .collect::<Vec<_>>(),
            [
                ("path.part", ""),
                ("list", "[a,b]"),
                ("@context.name", "{a:b}")
            ]
        );
    }

    #[test]
    fn rejects_bad_numbered_headers_and_fields() {
        for (text, column, issue) in [
            ("seven Synthetic x=y", 1, Issue::InvalidOrdinal),
            ("7", 1, Issue::MissingCommand),
            (r#"7 "Synthetic" x=y"#, 3, Issue::InvalidCommand),
            ("7 Synthetic stray x=y", 13, Issue::UnexpectedNumberedField),
            (
                "7 Mutation synthetic extra x=y",
                22,
                Issue::UnexpectedNumberedField,
            ),
            ("7 Synthetic =x", 13, Issue::EmptyFieldKey),
            ("7 Synthetic @=x", 13, Issue::EmptyContextName),
            (" 7 Synthetic x=y", 2, Issue::OutsideEntryPoint),
        ] {
            assert_rejected(text, column, issue);
        }
        let scanned = scan("7 Synthetic x=y");
        assert!(parse(&scanned).is_ok());
    }

    #[test]
    fn requires_a_final_valid_capture_label() {
        for (text, column, issue) in [
            ("7 Synthetic x=y =>", 17, Issue::MissingCaptureLabel),
            ("7 Synthetic x=y => Bad", 20, Issue::InvalidCaptureLabel),
            ("7 Synthetic x=y => item x=z", 25, Issue::TokenAfterCapture),
            (
                "7 Synthetic x=y => item => again",
                25,
                Issue::TokenAfterCapture,
            ),
        ] {
            assert_rejected(text, column, issue);
        }
        let scanned = scan("7 Synthetic x=y => item");
        assert!(matches!(
            parse(&scanned).unwrap().kind,
            Kind::Numbered { capture: Some(Capture { label, .. }), .. } if label.raw == "item"
        ));
    }

    #[test]
    fn preserves_the_documented_image_step_shapes() {
        use StepFieldKind::{Author, Node, Other, Ref, RemoveFile, Repo, SetTitle};

        for (text, expected_kind, expected_fields) in [
            (
                REMOVE,
                StepKind::ImageEdit,
                &[
                    (Repo, "repo=r", Some("r")),
                    (Ref, "ref=b", Some("b")),
                    (Node, "node=$n", Some("$n")),
                    (Author, "author=a", Some("a")),
                    (RemoveFile, "remove-file", None),
                ][..],
            ),
            (
                TITLE,
                StepKind::ImageEdit,
                &[
                    (Repo, "repo=r", Some("r")),
                    (Ref, "ref=b", Some("b")),
                    (Node, "node=$n", Some("$n")),
                    (Author, "author=a", Some("a")),
                    (SetTitle, r#"set-title="a b""#, Some(r#""a b""#)),
                ][..],
            ),
            (
                "- ImageMergeOurs repo=r other=c ref=b author=a",
                StepKind::ImageMergeOurs,
                &[
                    (Repo, "repo=r", Some("r")),
                    (Other, "other=c", Some("c")),
                    (Ref, "ref=b", Some("b")),
                    (Author, "author=a", Some("a")),
                ][..],
            ),
        ] {
            let scanned = scan(text);
            let record = parse(&scanned).unwrap();
            assert_eq!(
                (record.scanned.line, record.scanned.text),
                (SOURCE_LINE, text)
            );
            let Kind::Step {
                marker,
                name,
                kind,
                fields,
            } = record.kind
            else {
                panic!("expected an image step");
            };
            assert_eq!(kind, expected_kind);
            assert_eq!(cell_parts(marker), ("-", 0..1, 1, None));
            let raw_name = match kind {
                StepKind::ImageEdit => "ImageEdit",
                StepKind::ImageMergeOurs => "ImageMergeOurs",
            };
            assert_eq!(cell_parts(name), (raw_name, 2..2 + raw_name.len(), 3, None));
            assert_eq!(fields.len(), expected_fields.len());
            let mut start = 3 + raw_name.len();
            for (field, &(role, raw, value)) in fields.iter().zip(expected_fields) {
                assert_eq!((field.kind, field.value), (role, value));
                assert_eq!(
                    cell_parts(field.cell),
                    (raw, start..start + raw.len(), start + 1, raw.find('=')),
                );
                start += raw.len() + 1;
            }
        }

        let repeated =
            scan("- ImageEdit repo=r ref=b repo=s node=$n remove-file author=a remove-file");
        let Kind::Step { fields, .. } = parse(&repeated).unwrap().kind else {
            panic!("expected an image step with repeated fields");
        };
        assert_eq!(
            fields.iter().map(|field| field.kind).collect::<Vec<_>>(),
            [Repo, Ref, Repo, Node, RemoveFile, Author, RemoveFile]
        );
    }

    #[test]
    fn rejects_missing_or_conflicting_image_edits() {
        for (text, column, issue) in [
            (
                "- ImageEdit repo=r ref=b node=$n author=a",
                3,
                Issue::MissingImageEdit,
            ),
            (
                "- ImageEdit repo=r ref=b node=$n author=a remove-file=yes",
                43,
                Issue::UnexpectedStepField,
            ),
            (
                r#"- ImageEdit repo=r ref=b node=$n author=a remove-file set-title="new""#,
                55,
                Issue::ConflictingImageEdits,
            ),
            (
                r#"- ImageEdit repo=r ref=b node=$n author=a set-title="new" remove-file"#,
                59,
                Issue::ConflictingImageEdits,
            ),
        ] {
            assert_rejected(text, column, issue);
        }
        for text in [REMOVE, TITLE] {
            let scanned = scan(text);
            assert!(parse(&scanned).is_ok());
        }
    }

    #[test]
    fn enforces_documented_image_step_signatures() {
        use StepFieldKind::{Author, Node, Other, Ref, Repo};

        for (text, field) in [
            ("- ImageEdit ref=b node=$n author=a remove-file", Repo),
            ("- ImageEdit repo=r node=$n author=a remove-file", Ref),
            ("- ImageEdit repo=r ref=b author=a remove-file", Node),
            ("- ImageEdit repo=r ref=b node=$n remove-file", Author),
            ("- ImageMergeOurs ref=b other=c author=a", Repo),
            ("- ImageMergeOurs repo=r other=c author=a", Ref),
            ("- ImageMergeOurs repo=r ref=b author=a", Other),
            ("- ImageMergeOurs repo=r ref=b other=c", Author),
        ] {
            assert_rejected(text, 3, Issue::MissingRequiredField(field));
        }

        for (text, column, issue) in [
            (
                "- ImageMergeOurs repo=r ref=b other=c author=a remove-file",
                48,
                Issue::UnexpectedStepField,
            ),
            ("- SyntheticStep repo=r", 3, Issue::UnsupportedStep),
            (
                "- ImageMergeOurs repo=r ref=b other=c author=a @ctx.ref=b",
                48,
                Issue::UnexpectedStepField,
            ),
            (
                "- ImageMergeOurs repo=r ref=b other=c author=a => item",
                48,
                Issue::UnexpectedStepField,
            ),
        ] {
            assert_rejected(text, column, issue);
        }

        let complete = scan(MERGE);
        let Kind::Step { kind, fields, .. } = parse(&complete).unwrap().kind else {
            panic!("expected a complete ImageMergeOurs");
        };
        assert_eq!(kind, StepKind::ImageMergeOurs);
        assert_eq!(
            fields.iter().map(|field| field.kind).collect::<Vec<_>>(),
            [Repo, Ref, Other, Author]
        );
    }
}
