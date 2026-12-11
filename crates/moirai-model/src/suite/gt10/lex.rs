//! Located token boundaries for one selected GT10 script syntax line.

use super::LocatedLine;
use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ScannedLine<'a> {
    pub(super) line: usize,
    pub(super) text: &'a str,
    pub(super) tokens: Vec<Token>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Token {
    pub(super) span: Range<usize>,
    /// Byte offset from the start of this token.
    pub(super) assignment_offset: Option<usize>,
}

impl Token {
    pub(super) fn column(&self) -> usize {
        self.span.start + 1
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Diagnostic {
    pub(super) line: usize,
    pub(super) column: usize,
    pub(super) issue: Issue,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Issue {
    UnsupportedSpelling,
    UnclosedQuote,
    DanglingEscape,
    MismatchedCloser,
    UnclosedCollection,
    SpaceInCollection,
}

pub(super) fn scan<'a>(located: &LocatedLine<'a>) -> Result<ScannedLine<'a>, Diagnostic> {
    let mut scanner = Scanner {
        bytes: located.text.as_bytes(),
        line: located.line,
        cursor: 0,
    };
    if scanner.bytes.is_empty() {
        return Err(scanner.at(0, Issue::UnsupportedSpelling));
    }

    let mut tokens = Vec::new();
    while scanner.peek().is_some() {
        let separator = scanner.cursor;
        while scanner.peek() == Some(b' ') {
            scanner.cursor += 1;
        }
        if scanner.peek().is_none() {
            return Err(scanner.at(separator, Issue::UnsupportedSpelling));
        }
        tokens.push(scanner.token()?);
    }
    Ok(ScannedLine {
        line: located.line,
        text: located.text,
        tokens,
    })
}

struct Scanner<'a> {
    bytes: &'a [u8],
    line: usize,
    cursor: usize,
}

impl Scanner<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.cursor).copied()
    }

    fn at(&self, offset: usize, issue: Issue) -> Diagnostic {
        Diagnostic {
            line: self.line,
            column: offset + 1,
            issue,
        }
    }

    fn here(&self, issue: Issue) -> Diagnostic {
        self.at(self.cursor, issue)
    }

    fn token(&mut self) -> Result<Token, Diagnostic> {
        let start = self.cursor;
        let mut assignment = None;
        while let Some(byte) = self.peek() {
            match byte {
                b' ' => break,
                b'=' if assignment.is_none() => assignment = Some(self.cursor),
                b'"' | b'[' | b'{' => {
                    let at_value_start = assignment.is_some_and(|offset| offset + 1 == self.cursor);
                    if self.cursor != start && !at_value_start {
                        return Err(self.here(Issue::UnsupportedSpelling));
                    }
                    match byte {
                        b'"' => self.quote()?,
                        _ => self.collection(byte)?,
                    }
                    if !matches!(self.peek(), None | Some(b' ')) {
                        return Err(self.here(Issue::UnsupportedSpelling));
                    }
                    break;
                }
                b']' | b'}' => return Err(self.here(Issue::UnsupportedSpelling)),
                _ if byte.is_ascii_control() => return Err(self.here(Issue::UnsupportedSpelling)),
                _ => {}
            }
            self.cursor += 1;
        }

        let span = start..self.cursor;
        if &self.bytes[span.clone()] == b"=>" {
            assignment = None;
        }
        Ok(Token {
            span,
            assignment_offset: assignment.map(|offset| offset - start),
        })
    }

    fn quote(&mut self) -> Result<(), Diagnostic> {
        let opening = self.cursor;
        self.cursor += 1;
        while let Some(byte) = self.peek() {
            match byte {
                b'"' => {
                    self.cursor += 1;
                    return Ok(());
                }
                b'\\' => {
                    if self.cursor + 1 == self.bytes.len() {
                        return Err(self.here(Issue::DanglingEscape));
                    }
                    self.cursor += 2;
                }
                _ => self.cursor += 1,
            }
        }
        Err(self.at(opening, Issue::UnclosedQuote))
    }

    fn collection(&mut self, opener: u8) -> Result<(), Diagnostic> {
        let outer = Collection::new(self.cursor, opener);
        let mut stack = vec![outer];
        let mut part = outer.item_start();
        self.cursor += 1;
        while let Some(collection) = stack.last().copied() {
            let Some(byte) = self.peek() else {
                return Err(self.at(collection.opening, Issue::UnclosedCollection));
            };
            match byte {
                b' ' => return Err(self.here(Issue::SpaceInCollection)),
                b']' | b'}' => {
                    if byte != collection.closer {
                        return Err(self.here(Issue::MismatchedCloser));
                    }
                    stack.pop();
                    part = ItemPart::DelimitedValue;
                }
                b',' => part = collection.item_start(),
                b'=' if part == ItemPart::Key => part = ItemPart::ValueStart,
                b'"' if part == ItemPart::ValueStart => {
                    self.quote()?;
                    part = ItemPart::DelimitedValue;
                    continue;
                }
                b'[' | b'{' if part == ItemPart::ValueStart => {
                    let nested = Collection::new(self.cursor, byte);
                    stack.push(nested);
                    part = nested.item_start();
                }
                b'"' | b'[' | b'{' => return Err(self.here(Issue::UnsupportedSpelling)),
                _ if byte.is_ascii_control() || part == ItemPart::DelimitedValue => {
                    return Err(self.here(Issue::UnsupportedSpelling));
                }
                _ if part == ItemPart::ValueStart => part = ItemPart::BareValue,
                _ => {}
            }
            self.cursor += 1;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Collection {
    opening: usize,
    closer: u8,
}

impl Collection {
    fn new(opening: usize, opener: u8) -> Self {
        Self {
            opening,
            closer: if opener == b'[' { b']' } else { b'}' },
        }
    }

    fn item_start(self) -> ItemPart {
        if self.closer == b']' {
            ItemPart::ValueStart
        } else {
            ItemPart::Key
        }
    }
}

#[derive(PartialEq, Eq)]
enum ItemPart {
    Key,
    ValueStart,
    BareValue,
    DelimitedValue,
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: usize = 37;

    fn scan_text(text: &str) -> Result<ScannedLine<'_>, Diagnostic> {
        scan(&LocatedLine { line: LINE, text })
    }

    fn assert_issue(text: &str, column: usize, issue: Issue) {
        assert_eq!(
            scan_text(text),
            Err(Diagnostic {
                line: LINE,
                column,
                issue,
            }),
            "{text:?}"
        );
    }

    #[test]
    fn preserves_located_quoted_and_collection_tokens() {
        let text = r#"  put  x="a\" b\\c" items=[{name="x ],[={} y"},$node] rev=c@1:$node"#;
        let scanned = scan_text(text).unwrap();
        assert_eq!((scanned.line, scanned.text), (LINE, text));
        let words: Vec<_> = scanned
            .tokens
            .iter()
            .map(|token| {
                (
                    token.span.clone(),
                    token.column(),
                    &scanned.text[token.span.clone()],
                )
            })
            .collect();
        assert_eq!(
            words,
            [
                (2..5, 3, "put"),
                (7..19, 8, r#"x="a\" b\\c""#),
                (20..53, 21, r#"items=[{name="x ],[={} y"},$node]"#),
                (54..67, 55, "rev=c@1:$node"),
            ]
        );
    }

    #[test]
    fn reports_the_first_outer_assignment_separator() {
        let scanned = scan_text(r#"x=a=b=c @a.b={k="a=b"} => $label "q=r" {x=[a],y=z}"#).unwrap();
        let words: Vec<_> = scanned
            .tokens
            .iter()
            .map(|token| (&scanned.text[token.span.clone()], token.assignment_offset))
            .collect();
        assert_eq!(
            words,
            [
                ("x=a=b=c", Some(1)),
                (r#"@a.b={k="a=b"}"#, Some(4)),
                ("=>", None),
                ("$label", None),
                (r#""q=r""#, None),
                ("{x=[a],y=z}", None),
            ]
        );
    }

    #[test]
    fn rejects_unclosed_quotes_and_dangling_escapes() {
        assert_issue(r#"x="loose word"#, 3, Issue::UnclosedQuote);
        assert_issue("x=\"loose\\", 9, Issue::DanglingEscape);
    }

    #[test]
    fn rejects_mismatched_and_unclosed_collections() {
        let scanned = scan_text("x=[{k=v},tail]").unwrap();
        assert_eq!(scanned.tokens.len(), 1);
        assert_eq!(&scanned.text[scanned.tokens[0].span.clone()], scanned.text);
        assert_issue("x=[{k=v],tail]", 8, Issue::MismatchedCloser);
        assert_issue("x=[{k=v}", 3, Issue::UnclosedCollection);
        assert_issue("x=[a, b]", 6, Issue::SpaceInCollection);
    }

    #[test]
    fn reports_unresolved_horizontal_whitespace() {
        assert_eq!(scan_text("k=v").unwrap().tokens[0].span, 0..3);
        assert_issue("k=v ", 4, Issue::UnsupportedSpelling);
        assert_issue("k=v\t", 4, Issue::UnsupportedSpelling);
        assert_issue("put\tx=v", 4, Issue::UnsupportedSpelling);
        assert_eq!(scan_text(r#"x="a b""#).unwrap().tokens[0].span, 0..7);
    }

    #[test]
    fn distinguishes_opaque_punctuation_from_malformed_nesting() {
        assert_issue("x=word]", 7, Issue::UnsupportedSpelling);
        assert_issue(r#"x=word"tail""#, 7, Issue::UnsupportedSpelling);
        assert_issue(r#"x={"needs space"=v}"#, 4, Issue::UnsupportedSpelling);
        assert_issue("x=[{k=v],tail]", 8, Issue::MismatchedCloser);
        assert_eq!(scan_text(r#"x="word] [""#).unwrap().tokens[0].span, 0..11);
    }
}
