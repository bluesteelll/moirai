//! Located, lossless syntax for a numbered GT10 Script field.

use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct LocatedValue<'a> {
    pub(super) line: usize,
    pub(super) nodes: Vec<Node>,
    pub(super) labels: Vec<Range<usize>>,
    source: &'a str,
}

impl<'a> LocatedValue<'a> {
    pub(super) fn raw(&self, span: Range<usize>) -> &'a str {
        let start = self.nodes[0].span.start;
        &self.source[span.start - start..span.end - start]
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Node {
    pub(super) kind: Kind,
    pub(super) span: Range<usize>,
    /// Index immediately after this node's subtree in the preorder value.
    pub(super) subtree_end: usize,
    /// Indices into the value's source-ordered label spans.
    pub(super) labels: Range<usize>,
}

impl Node {
    pub(super) fn ordinal_digits(&self) -> Option<Range<usize>> {
        (self.kind == Kind::CommandOrdinal).then(|| self.span.start + 2..self.span.end)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Array,
    Map,
    Key,
    Quoted,
    Word,
    Integer,
    Float,
    Boolean(bool),
    Null,
    CommandOrdinal,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Diagnostic {
    pub(super) line: usize,
    pub(super) column: usize,
    pub(super) issue: Issue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Issue {
    MalformedEscape,
    UnescapedControl,
    MissingValue,
    EmptyMapKey,
    MissingMapEquals,
    ExpectedSeparator,
    UnexpectedEnd,
    TrailingBytes,
}

pub(super) fn parse(
    source: &str,
    line: usize,
    base: usize,
) -> Result<LocatedValue<'_>, Diagnostic> {
    Parser {
        source,
        line,
        base,
        cursor: 0,
        nodes: Vec::new(),
        labels: Vec::new(),
        stack: Vec::new(),
    }
    .parse()
}

#[derive(Clone, Copy)]
enum Collection {
    Array,
    Map,
}

impl Collection {
    fn closer(self) -> u8 {
        match self {
            Self::Array => b']',
            Self::Map => b'}',
        }
    }
}

#[derive(Clone, Copy)]
enum Next {
    First,
    AfterComma,
    Separator,
}

#[derive(Clone, Copy)]
struct Frame {
    node: usize,
    collection: Collection,
    next: Next,
}

struct Parser<'a> {
    source: &'a str,
    line: usize,
    base: usize,
    cursor: usize,
    nodes: Vec<Node>,
    labels: Vec<Range<usize>>,
    stack: Vec<Frame>,
}

impl<'a> Parser<'a> {
    fn parse(mut self) -> Result<LocatedValue<'a>, Diagnostic> {
        self.value(false)?;
        while let Some(frame) = self.stack.last().copied() {
            match (frame.next, self.peek()) {
                (_, None) => return Err(self.here(Issue::UnexpectedEnd)),
                (Next::First | Next::Separator, Some(byte))
                    if byte == frame.collection.closer() =>
                {
                    self.cursor += 1;
                    let subtree_end = self.nodes.len();
                    let node = &mut self.nodes[frame.node];
                    node.span.end = self.base + self.cursor;
                    node.subtree_end = subtree_end;
                    self.stack.pop();
                }
                (Next::Separator, Some(b',')) => {
                    self.cursor += 1;
                    self.stack.last_mut().expect("active frame").next = Next::AfterComma;
                }
                (Next::Separator, Some(_)) => return Err(self.here(Issue::ExpectedSeparator)),
                (Next::First | Next::AfterComma, Some(_)) => {
                    if matches!(frame.collection, Collection::Map) {
                        self.key()?;
                    }
                    self.stack.last_mut().expect("active frame").next = Next::Separator;
                    self.value(true)?;
                }
            }
        }
        if self.cursor != self.source.len() {
            return Err(self.here(Issue::TrailingBytes));
        }
        Ok(LocatedValue {
            line: self.line,
            nodes: self.nodes,
            labels: self.labels,
            source: self.source,
        })
    }

    fn peek(&self) -> Option<u8> {
        self.source.as_bytes().get(self.cursor).copied()
    }

    fn at(&self, index: usize, issue: Issue) -> Diagnostic {
        Diagnostic {
            line: self.line,
            column: self.base + index + 1,
            issue,
        }
    }

    fn here(&self, issue: Issue) -> Diagnostic {
        self.at(self.cursor, issue)
    }

    fn value(&mut self, in_collection: bool) -> Result<(), Diagnostic> {
        let start = self.cursor;
        match self.peek() {
            Some(b'[') => self.open(start, Collection::Array, Kind::Array),
            Some(b'{') => self.open(start, Collection::Map, Kind::Map),
            Some(b'"') => {
                self.quote()?;
                self.node(start, Kind::Quoted);
            }
            Some(_) => {
                while let Some(byte) = self.peek() {
                    if in_collection && is_separator(byte) {
                        break;
                    }
                    self.cursor += 1;
                }
                if self.cursor == start {
                    return Err(self.here(Issue::MissingValue));
                }
                self.node(start, atom_kind(&self.source[start..self.cursor]));
            }
            None => return Err(self.here(Issue::MissingValue)),
        }
        Ok(())
    }

    fn open(&mut self, start: usize, collection: Collection, kind: Kind) {
        self.cursor += 1;
        let node = self.nodes.len();
        self.node(start, kind);
        self.stack.push(Frame {
            node,
            collection,
            next: Next::First,
        });
    }

    fn key(&mut self) -> Result<(), Diagnostic> {
        let start = self.cursor;
        while self
            .peek()
            .is_some_and(|byte| byte != b'=' && !is_separator(byte))
        {
            self.cursor += 1;
        }
        if self.cursor == start {
            return Err(self.here(Issue::EmptyMapKey));
        }
        if self.peek() != Some(b'=') {
            return Err(self.here(Issue::MissingMapEquals));
        }
        self.node(start, Kind::Key);
        self.cursor += 1;
        Ok(())
    }

    fn quote(&mut self) -> Result<(), Diagnostic> {
        self.cursor += 1;
        while let Some(byte) = self.peek() {
            match byte {
                b'"' => {
                    self.cursor += 1;
                    return Ok(());
                }
                b'\\' => self.escape()?,
                0..=0x1f => return Err(self.here(Issue::UnescapedControl)),
                _ => self.cursor += 1,
            }
        }
        Err(self.here(Issue::UnexpectedEnd))
    }

    fn escape(&mut self) -> Result<(), Diagnostic> {
        let bytes = self.source.as_bytes();
        let after_slash = self.cursor + 1;
        match bytes.get(after_slash) {
            Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                self.cursor = after_slash + 1;
            }
            Some(b'u')
                if bytes
                    .get(after_slash + 1..after_slash + 5)
                    .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit)) =>
            {
                self.cursor = after_slash + 5;
            }
            _ => return Err(self.here(Issue::MalformedEscape)),
        }
        Ok(())
    }

    fn node(&mut self, start: usize, kind: Kind) {
        let span = self.base + start..self.base + self.cursor;
        let first_label = self.labels.len();
        if matches!(kind, Kind::Key | Kind::Word) {
            collect_labels(
                &self.source.as_bytes()[start..self.cursor],
                span.start,
                &mut self.labels,
            );
        }
        self.nodes.push(Node {
            kind,
            span,
            subtree_end: self.nodes.len() + 1,
            labels: first_label..self.labels.len(),
        });
    }
}

fn is_separator(byte: u8) -> bool {
    matches!(byte, b',' | b']' | b'}')
}

fn atom_kind(raw: &str) -> Kind {
    match raw {
        "true" => Kind::Boolean(true),
        "false" => Kind::Boolean(false),
        "null" => Kind::Null,
        _ if raw.strip_prefix("c@").is_some_and(decimal_digits) => Kind::CommandOrdinal,
        _ => {
            let unsigned = raw.strip_prefix('-').unwrap_or(raw);
            if decimal_digits(unsigned) {
                Kind::Integer
            } else if unsigned
                .split_once('.')
                .is_some_and(|(whole, fraction)| decimal_digits(whole) && decimal_digits(fraction))
            {
                Kind::Float
            } else {
                Kind::Word
            }
        }
    }
}

fn decimal_digits(raw: &str) -> bool {
    !raw.is_empty() && raw.bytes().all(|byte| byte.is_ascii_digit())
}

fn collect_labels(bytes: &[u8], base: usize, labels: &mut Vec<Range<usize>>) {
    let mut cursor = 0;
    while let Some(byte) = bytes.get(cursor) {
        let start = cursor;
        cursor += 1;
        if *byte == b'$' && bytes.get(cursor).is_some_and(u8::is_ascii_lowercase) {
            cursor += 1;
            while bytes.get(cursor).is_some_and(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_'
            }) {
                cursor += 1;
            }
            labels.push(base + start..base + cursor);
        }
    }
}
