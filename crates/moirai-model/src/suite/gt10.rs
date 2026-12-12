//! In-memory framing for GT10 cases. Directive values and block contents stay opaque.

mod ancestry;
mod bootstrap_facts;
mod claim;
mod env_clock;
mod envslots;
mod init;
mod lex;
mod record;
mod result;
mod script;
mod tx_create;
mod value;

use std::collections::BTreeSet;

#[derive(Debug, PartialEq, Eq)]
struct Frames<'a> {
    comments: Vec<LocatedLine<'a>>,
    cases: Vec<CaseFrame<'a>>,
}

#[derive(Debug, PartialEq, Eq)]
struct LocatedLine<'a> {
    line: usize,
    text: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
struct CaseFrame<'a> {
    id: &'a str,
    line: usize,
    directives: Vec<Directive<'a>>,
}

#[derive(Debug, PartialEq, Eq)]
struct Directive<'a> {
    kind: Kind,
    line: usize,
    payload: Payload<'a>,
}

#[derive(Debug, PartialEq, Eq)]
enum Payload<'a> {
    Inline(&'a str),
    Block(Vec<LocatedLine<'a>>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    From,
    Core,
    Requires,
    Source,
    Note,
    Finding,
    Policy,
    Bind,
    Script,
    Result,
    Expect,
}

impl Kind {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "from" => Self::From,
            "core" => Self::Core,
            "requires" => Self::Requires,
            "source" => Self::Source,
            "note" => Self::Note,
            "finding" => Self::Finding,
            "policy" => Self::Policy,
            "bind" => Self::Bind,
            "script" => Self::Script,
            "result" => Self::Result,
            "expect" => Self::Expect,
            _ => return None,
        })
    }

    fn is_block(self) -> bool {
        matches!(self, Self::Script | Self::Result | Self::Expect)
    }

    fn repeats(self) -> bool {
        matches!(
            self,
            Self::Source | Self::Note | Self::Finding | Self::Policy | Self::Bind
        )
    }

    fn allows_unicode(self) -> bool {
        matches!(self, Self::Source | Self::Note | Self::Finding)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Diagnostic {
    InvalidUtf8 { offset: usize },
    AtLine { line: usize, issue: LineIssue },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineIssue {
    UnsupportedSpelling,
    NonAsciiSyntax,
    InvalidCaseId,
    DuplicateCaseId,
    NestedCase,
    OrphanEnd,
    MissingEnd,
    MisplacedDirective,
    MisplacedPayload,
    UnknownDirective,
    WrongShape,
    DuplicateSingleton,
}

fn parse(bytes: &[u8]) -> Result<Frames<'_>, Diagnostic> {
    let text = std::str::from_utf8(bytes).map_err(|error| Diagnostic::InvalidUtf8 {
        offset: error.valid_up_to(),
    })?;
    let records = text.split_inclusive('\n');
    let mut terminated = records
        .clone()
        .map_while(|record| record.strip_suffix('\n'));
    let crlf = terminated.next().is_some_and(|line| line.ends_with('\r'))
        && terminated.all(|line| line.ends_with('\r'));
    if text.starts_with('\u{feff}') || crlf {
        return Err(Diagnostic::AtLine {
            line: 1,
            issue: LineIssue::UnsupportedSpelling,
        });
    }

    let mut parser = Parser {
        frames: Frames {
            comments: Vec::new(),
            cases: Vec::new(),
        },
        open: None,
        ids: BTreeSet::new(),
    };
    for (index, record) in records.enumerate() {
        let line = index + 1;
        let text = record.strip_suffix('\n').ok_or(Diagnostic::AtLine {
            line,
            issue: LineIssue::UnsupportedSpelling,
        })?;
        parser
            .record(LocatedLine { line, text })
            .map_err(|issue| Diagnostic::AtLine { line, issue })?;
    }
    if let Some(case) = parser.open {
        return Err(Diagnostic::AtLine {
            line: case.line,
            issue: LineIssue::MissingEnd,
        });
    }
    Ok(parser.frames)
}

struct Parser<'a> {
    frames: Frames<'a>,
    open: Option<CaseFrame<'a>>,
    ids: BTreeSet<&'a str>,
}

impl<'a> Parser<'a> {
    fn record(&mut self, record: LocatedLine<'a>) -> Result<(), LineIssue> {
        if let Some(delimiter) = record.text.strip_prefix("%% ") {
            return self.delimiter(record.line, delimiter);
        }
        if let Some(case) = &mut self.open {
            // A block remains open while it is the case's last directive.
            if let Some(Directive {
                payload: Payload::Block(lines),
                ..
            }) = case.directives.last_mut()
            {
                if !record.text.is_ascii() {
                    return Err(LineIssue::NonAsciiSyntax);
                }
                lines.push(record);
                return Ok(());
            }
            if record.text.bytes().all(|byte| byte.is_ascii_whitespace()) {
                return Err(LineIssue::UnsupportedSpelling);
            }
        } else if record.text.starts_with('#') {
            self.frames.comments.push(record);
            return Ok(());
        }
        if record.text.starts_with("%%\t") {
            return Err(LineIssue::UnsupportedSpelling);
        }
        Err(LineIssue::MisplacedPayload)
    }

    fn delimiter(&mut self, line: usize, delimiter: &'a str) -> Result<(), LineIssue> {
        let (name, value) = match delimiter.split_once(' ') {
            Some((name, value)) => (name, Some(value)),
            None => (delimiter, None),
        };
        if !name.is_ascii() {
            return Err(LineIssue::NonAsciiSyntax);
        }
        if name.contains('\t')
            || name.ends_with('\r')
            || value.is_some_and(|value| {
                name.is_empty() || value.bytes().all(|byte| matches!(byte, b' ' | b'\t'))
            })
        {
            return Err(LineIssue::UnsupportedSpelling);
        }

        match name {
            "case" => self.open_case(line, value),
            "end" => {
                if value.is_some() {
                    return Err(LineIssue::WrongShape);
                }
                let case = self.open.take().ok_or(LineIssue::OrphanEnd)?;
                self.frames.cases.push(case);
                Ok(())
            }
            _ => {
                let case = self.open.as_mut().ok_or(LineIssue::MisplacedDirective)?;
                let kind = Kind::from_name(name).ok_or(LineIssue::UnknownDirective)?;
                case.push_directive(line, kind, value)
            }
        }
    }

    fn open_case(&mut self, line: usize, id: Option<&'a str>) -> Result<(), LineIssue> {
        if self.open.is_some() {
            return Err(LineIssue::NestedCase);
        }
        let id = id.ok_or(LineIssue::InvalidCaseId)?;
        if !id.is_ascii() {
            return Err(LineIssue::NonAsciiSyntax);
        }
        if id.starts_with([' ', '\t']) || id.ends_with([' ', '\t', '\r']) {
            return Err(LineIssue::UnsupportedSpelling);
        }
        if !is_case_id(id) {
            return Err(LineIssue::InvalidCaseId);
        }
        if !self.ids.insert(id) {
            return Err(LineIssue::DuplicateCaseId);
        }
        self.open = Some(CaseFrame {
            id,
            line,
            directives: Vec::new(),
        });
        Ok(())
    }
}

fn is_case_id(id: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let mut bytes = id.bytes();
    bytes.next().is_some_and(word) && bytes.all(|byte| word(byte) || matches!(byte, b'.' | b'-'))
}

impl<'a> CaseFrame<'a> {
    fn push_directive(
        &mut self,
        line: usize,
        kind: Kind,
        value: Option<&'a str>,
    ) -> Result<(), LineIssue> {
        let payload = match (kind.is_block(), value) {
            (true, None) => Payload::Block(Vec::new()),
            (false, Some(value)) => {
                if !kind.allows_unicode() && !value.is_ascii() {
                    return Err(LineIssue::NonAsciiSyntax);
                }
                Payload::Inline(value)
            }
            _ => return Err(LineIssue::WrongShape),
        };
        if !kind.repeats() && self.directives.iter().any(|entry| entry.kind == kind) {
            return Err(LineIssue::DuplicateSingleton);
        }
        self.directives.push(Directive {
            kind,
            line,
            payload,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn as_inline(kind: Kind, line: usize, value: &str) -> Directive<'_> {
        Directive {
            kind,
            line,
            payload: Payload::Inline(value),
        }
    }

    fn as_block<'a>(kind: Kind, line: usize, records: &[(usize, &'a str)]) -> Directive<'a> {
        Directive {
            kind,
            line,
            payload: Payload::Block(
                records
                    .iter()
                    .map(|&(line, text)| LocatedLine { line, text })
                    .collect(),
            ),
        }
    }

    fn rejects(input: &str, line: usize, issue: LineIssue) {
        assert_eq!(
            parse(input.as_bytes()),
            Err(Diagnostic::AtLine { line, issue }),
            "input {input:?}"
        );
    }

    #[test]
    fn preserves_ordered_directives_and_block_lines() {
        let input = b"# Header\n%% case c1.a-9\n%% note first\n%% source ref\n%% note again\n%% script\n  %% end\n%%\tend\n# payload\n\n \t\nkeep\r\n%% finding done\n%% end\n# Tail\n";
        let frames = parse(input).unwrap();
        assert_eq!(
            frames.comments,
            [
                LocatedLine {
                    line: 1,
                    text: "# Header"
                },
                LocatedLine {
                    line: 15,
                    text: "# Tail"
                },
            ]
        );
        assert_eq!(
            frames.cases,
            [CaseFrame {
                id: "c1.a-9",
                line: 2,
                directives: vec![
                    as_inline(Kind::Note, 3, "first"),
                    as_inline(Kind::Source, 4, "ref"),
                    as_inline(Kind::Note, 5, "again"),
                    as_block(
                        Kind::Script,
                        6,
                        &[
                            (7, "  %% end"),
                            (8, "%%\tend"),
                            (9, "# payload"),
                            (10, ""),
                            (11, " \t"),
                            (12, "keep\r"),
                        ]
                    ),
                    as_inline(Kind::Finding, 13, "done"),
                ],
            }]
        );
    }

    #[test]
    fn distinguishes_empty_blocks_from_absence() {
        let frames = parse(
            b"%% case empty\n%% script\n%% result\n%% end\n%% case absent\n%% result\n%% end\n",
        )
        .unwrap();
        assert_eq!(frames.cases.len(), 2);
        assert_eq!(frames.cases[0].id, "empty");
        assert_eq!(
            frames.cases[0].directives,
            [
                as_block(Kind::Script, 2, &[]),
                as_block(Kind::Result, 3, &[])
            ]
        );
        assert_eq!(frames.cases[1].id, "absent");
        assert_eq!(frames.cases[1].directives, [as_block(Kind::Result, 6, &[])]);
    }

    #[test]
    fn rejects_bad_case_boundaries_and_duplicate_ids() {
        use LineIssue::*;
        for (input, line, issue) in [
            (
                "%% case outer\n%% script\n%% case nested\n%% end\n",
                3,
                NestedCase,
            ),
            ("%% case ready\n%% end\n%% case unfinished\n", 3, MissingEnd),
            (
                "%% case dup\n%% end\n# boundary\n%% case dup\n%% end\n",
                4,
                DuplicateCaseId,
            ),
            ("# comment\n%% end\n", 2, OrphanEnd),
            ("\n%% case first\n%% end\n", 1, MisplacedPayload),
            (" \t\n%% case first\n%% end\n", 1, MisplacedPayload),
            ("%% case last\n%% end\n\n", 3, MisplacedPayload),
            ("%% case last\n%% end\n \t\n", 3, MisplacedPayload),
            ("%% source ref\n", 1, MisplacedDirective),
            (
                "%% case a\nstandalone payload\n%% end\n",
                2,
                MisplacedPayload,
            ),
        ] {
            rejects(input, line, issue);
        }
        let frames = parse(b"%% case a\n%% end\n# boundary\n%% case b\n%% end\n").unwrap();
        assert_eq!(
            frames.comments,
            [LocatedLine {
                line: 3,
                text: "# boundary"
            }]
        );
        assert_eq!(
            frames
                .cases
                .iter()
                .map(|case| (case.id, case.line))
                .collect::<Vec<_>>(),
            [("a", 1), ("b", 4)]
        );
    }

    #[test]
    fn rejects_unknown_directives_and_bad_shape_or_repetition() {
        use Kind::*;
        use LineIssue::*;
        let input = b"%% case kinds\n%% expect\n%% note n1\n%% source s1\n%% policy p1\n%% bind b1\n%% finding f1\n%% from -\n%% script\n%% requires cap\n%% note n2\n%% bind b2\n%% source s2\n%% finding f2\n%% policy p2\n%% core yes\n%% result\n%% end\n";
        let frames = parse(input).unwrap();
        assert_eq!(
            frames.cases[0].directives,
            [
                as_block(Expect, 2, &[]),
                as_inline(Note, 3, "n1"),
                as_inline(Source, 4, "s1"),
                as_inline(Policy, 5, "p1"),
                as_inline(Bind, 6, "b1"),
                as_inline(Finding, 7, "f1"),
                as_inline(From, 8, "-"),
                as_block(Script, 9, &[]),
                as_inline(Requires, 10, "cap"),
                as_inline(Note, 11, "n2"),
                as_inline(Bind, 12, "b2"),
                as_inline(Source, 13, "s2"),
                as_inline(Finding, 14, "f2"),
                as_inline(Policy, 15, "p2"),
                as_inline(Core, 16, "yes"),
                as_block(Result, 17, &[]),
            ]
        );
        rejects(
            "%% case a\n%% script\n%% mystery value\n%% end\n",
            3,
            UnknownDirective,
        );
        rejects("%% case a\n%% script value\n%% end\n", 2, WrongShape);
        rejects("%% case a\n%% note\n%% end\n", 2, WrongShape);
        for directive in [
            "from -",
            "core yes",
            "requires cap",
            "script",
            "result",
            "expect",
        ] {
            rejects(
                &format!("%% case a\n%% {directive}\n%% {directive}\n%% end\n"),
                3,
                DuplicateSingleton,
            );
        }
    }

    #[test]
    fn enforces_case_ids_and_ascii_syntax() {
        use LineIssue::*;
        rejects("%% case Bad/id\n%% end\n", 1, InvalidCaseId);
        rejects("%% case a\n%% requires café\n%% end\n", 2, NonAsciiSyntax);
        rejects("%% case a\n%% result\ncafé\n%% end\n", 3, NonAsciiSyntax);
        let input = "# étude\n%% case a\n%% source 原典\n%% note café\n%% finding λ\n%% end\n";
        let frames = parse(input.as_bytes()).unwrap();
        assert_eq!(
            frames.comments,
            [LocatedLine {
                line: 1,
                text: "# étude"
            }]
        );
        assert_eq!(
            frames.cases[0].directives,
            [
                as_inline(Kind::Source, 3, "原典"),
                as_inline(Kind::Note, 4, "café"),
                as_inline(Kind::Finding, 5, "λ"),
            ]
        );
        assert_eq!(
            parse(b"# a\n# \xff\n%% case a\n%% end\n"),
            Err(Diagnostic::InvalidUtf8 { offset: 6 })
        );
    }

    #[test]
    fn reports_unresolved_physical_spellings() {
        for (input, line) in [
            ("\u{feff}%% case a\n%% end\n", 1),
            ("%% case a\r\n%% end\r\n", 1),
            ("%% case a\n%% end", 2),
            ("%% case a\n%% note\twords\n%% end\n", 2),
            ("%% case a\n%% end \n", 2),
            ("%% case a\n \t\n%% end\n", 2),
        ] {
            rejects(input, line, LineIssue::UnsupportedSpelling);
        }
        rejects("\n%% case a\n%% end\n", 1, LineIssue::MisplacedPayload);
    }
}
