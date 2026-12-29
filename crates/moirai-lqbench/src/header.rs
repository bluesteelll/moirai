//! The header line of a text result: the fields of LQ/envelope §3.1-§3.3 with the per-part byte counts of
//! F19 §4.2. The composite rev part, descriptors and trailing extras count toward the extras part.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::num::NonZeroU64;

use crate::input::{
    BoundTree, CanonicalPath, Descriptor, Designation, Dirty, Files, GitCommit, Header, Lca,
    Recompute, ResolvedHead, Rev, RevPart, SetOp, ShortRef, TreeAccess, View,
};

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

/// Supplied search facts for display on an ordinary result header.
pub struct SearchDisplay {
    /// Number of terms to display.
    pub terms: u64,
    /// Search scope to display.
    pub scope: SearchScope,
    /// Search tier to display.
    pub tier: SearchTier,
}

/// The supplied search scope label for display.
pub enum SearchScope {
    TitlesAndAbstracts,
    TitlesAbstractsAndBodies,
}

/// The supplied search tier label for display.
pub enum SearchTier {
    Index,
    Scan,
}

enum HeaderMode<'a> {
    Ordinary {
        search: Option<&'a SearchDisplay>,
        marker: Option<&'a str>,
        moved_commits: Option<u64>,
    },
    Compact {
        dropped: NonZeroU64,
        marker: Option<&'a str>,
    },
}

/// The header line, without its LF.
pub fn render_header(header: &Header) -> String {
    render_ordinary_header(header, None)
}

pub(crate) fn render_ordinary_header(header: &Header, search: Option<&SearchDisplay>) -> String {
    ordinary_header_parts(header, search, None).0
}

pub(crate) fn ordinary_header_parts(
    header: &Header,
    search: Option<&SearchDisplay>,
    marker: Option<&str>,
) -> (String, PartCounts) {
    ordinary_header_parts_with_moved_view(header, search, marker, None)
}

pub(crate) fn ordinary_header_parts_with_moved_view(
    header: &Header,
    search: Option<&SearchDisplay>,
    marker: Option<&str>,
    moved_commits: Option<u64>,
) -> (String, PartCounts) {
    fields(
        header,
        HeaderMode::Ordinary {
            search,
            marker,
            moved_commits,
        },
    )
}

/// The header of a nonempty compact node page, without its LF.
pub(crate) fn render_compact_header(header: &Header, dropped: NonZeroU64) -> String {
    render_compact_header_with_marker(header, dropped, None)
}

/// The header of a nonempty compact node page with a supplied marker, without its LF.
pub(crate) fn render_compact_header_with_marker(
    header: &Header,
    dropped: NonZeroU64,
    marker: Option<&str>,
) -> String {
    fields(header, HeaderMode::Compact { dropped, marker }).0
}

/// The per-part byte counts of the header line.
pub fn part_counts(header: &Header) -> PartCounts {
    ordinary_header_parts(header, None, None).1
}

fn fields(header: &Header, mode: HeaderMode<'_>) -> (String, PartCounts) {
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
    let marker = match mode {
        HeaderMode::Ordinary { marker, .. } => marker,
        HeaderMode::Compact { dropped, marker } => {
            push_field(
                &mut line,
                &mut counts.continuation,
                &format!("dropped {dropped}"),
            );
            marker
        }
    };
    if let Some(marker) = marker {
        push_field(&mut line, &mut counts.continuation, "more: cursor ");
        line.push_str(marker);
    }
    match &header.files {
        Files::Fileless => {}
        Files::Unbound => push_field(&mut line, &mut counts.files, "files: no tree bound"),
        Files::Bound(tree) => push_field(&mut line, &mut counts.files, &files_text(tree)),
    }
    if let HeaderMode::Ordinary {
        search: Some(search),
        ..
    } = mode
    {
        push_field(
            &mut line,
            &mut counts.extras,
            &format!("search: {} terms", search.terms),
        );
        let scope = match search.scope {
            SearchScope::TitlesAndAbstracts => "titles+abstracts",
            SearchScope::TitlesAbstractsAndBodies => "titles+abstracts+bodies",
        };
        push_field(&mut line, &mut counts.extras, scope);
        let tier = match search.tier {
            SearchTier::Index => "index",
            SearchTier::Scan => "scan",
        };
        push_field(&mut line, &mut counts.extras, tier);
    }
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
    if let HeaderMode::Ordinary {
        moved_commits: Some(moved_commits),
        ..
    } = mode
    {
        let text = format!("view moved +{moved_commits} commits since page 1");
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

/// F19 §4.3's files field for a bound tree.
fn files_text(tree: &BoundTree) -> String {
    let label = tree_label(&tree.selected, tree.main.as_ref(), 20);
    let git = git_text(&tree.head);
    let mut field = format!("files @ {label} ({git}");
    if let Dirty::Changed { count, age } = tree.dirty {
        let age = age_text(age.as_secs());
        write!(field, ", dirty {count} {age} ago").expect("writing to a String succeeds");
    }
    field.push(')');
    field
}

/// F18 §4.8's separate line for a bound reader, without its LF.
pub(crate) fn render_reader_note(header: &Header) -> Option<String> {
    let Files::Bound(tree) = &header.files else {
        return None;
    };
    let TreeAccess::Reader(designation) = &tree.access else {
        return None;
    };
    let here = match &tree.head {
        ResolvedHead::OutsideGit | ResolvedHead::Unreadable => Cow::Borrowed("no git"),
        ResolvedHead::Branch { name, .. } => cut_ref(name, 20),
        ResolvedHead::Detached(commit) => Cow::Owned(format!("detached {}", head7(commit))),
        ResolvedHead::NonBranch(_) => Cow::Borrowed("non-branch HEAD"),
        ResolvedHead::Unprintable(_) => Cow::Borrowed("ref unprintable"),
    };
    let there = match designation {
        Designation::None => Cow::Borrowed("a bound tree"),
        Designation::Other(other) => {
            let label = tree_label(other, tree.main.as_ref(), 15);
            Cow::Owned(format!("tree {label}"))
        }
        Designation::Selected {
            expected: Some(name),
        } => cut_ref(name, 20),
        Designation::Selected { expected: None } => {
            if tree.head == ResolvedHead::OutsideGit {
                Cow::Borrowed("a no-git line")
            } else {
                Cow::Borrowed("a git line")
            }
        }
    };
    Some(format!(
        "reading only: tree on {here}, branch expects {there}"
    ))
}

fn git_text(head: &ResolvedHead) -> Cow<'static, str> {
    match head {
        ResolvedHead::OutsideGit => Cow::Borrowed("no git"),
        ResolvedHead::Unreadable => Cow::Borrowed("HEAD unreadable"),
        ResolvedHead::Branch { name, commit } => {
            let branch = cut_ref(name, 16);
            match commit {
                Some(commit) => Cow::Owned(format!("{branch} {}", head7(commit))),
                None => Cow::Owned(format!("{branch} unborn")),
            }
        }
        ResolvedHead::Detached(commit) | ResolvedHead::NonBranch(Some(commit)) => {
            Cow::Owned(format!("detached {}", head7(commit)))
        }
        ResolvedHead::NonBranch(None) => Cow::Borrowed("non-branch HEAD"),
        ResolvedHead::Unprintable(Some(commit)) => {
            Cow::Owned(format!("ref unprintable {}", head7(commit)))
        }
        ResolvedHead::Unprintable(None) => Cow::Borrowed("ref unprintable"),
    }
}

fn head7(commit: &GitCommit) -> String {
    let bytes: &[u8] = match commit {
        GitCommit::Bytes20(bytes) => bytes,
        GitCommit::Bytes32(bytes) => bytes,
    };
    format!(
        "{:02x}{:02x}{:02x}{:x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3] >> 4
    )
}

fn cut_ref(name: &ShortRef, cap: usize) -> Cow<'_, str> {
    let name = name.as_str();
    if name.len() <= cap {
        Cow::Borrowed(name)
    } else {
        let start = name.ceil_char_boundary(name.len() - (cap - 3));
        Cow::Owned(format!("...{}", &name[start..]))
    }
}

fn age_text(seconds: u64) -> String {
    for (unit, seconds_per_unit) in [('d', 86_400), ('h', 3_600), ('m', 60)] {
        let whole = seconds / seconds_per_unit;
        if whole > 0 {
            return format!("{whole}{unit}");
        }
    }
    format!("{seconds}s")
}

fn label_components<'a>(tree: &'a CanonicalPath, main: Option<&CanonicalPath>) -> &'a [Vec<u8>] {
    if let Some(main) = main
        && tree.root == main.root
        && let Some((_, parent)) = main.components.split_last()
        && let Some(rest) = tree.components.strip_prefix(parent)
        && !rest.is_empty()
    {
        return rest;
    }
    &tree.components[tree.components.len().saturating_sub(2)..]
}

fn tree_label(tree: &CanonicalPath, main: Option<&CanonicalPath>, cap: usize) -> String {
    if tree.components.is_empty() {
        return "<root>".to_owned();
    }
    let mut text = String::new();
    let mut starts = Vec::new();
    for (index, component) in label_components(tree, main).iter().enumerate() {
        if index > 0 {
            starts.push(text.len());
            text.push('/');
        }
        for chunk in component.utf8_chunks() {
            for scalar in chunk.valid().chars() {
                starts.push(text.len());
                push_label_scalar(&mut text, scalar);
            }
            for byte in chunk.invalid() {
                starts.push(text.len());
                write!(text, "\\x{byte:02x}").expect("writing to a String succeeds");
            }
        }
    }
    if text.len() <= cap {
        return text;
    }
    let threshold = text.len() - (cap - 3);
    let start = starts
        .into_iter()
        .find(|&start| start >= threshold)
        .unwrap_or(text.len());
    format!("...{}", &text[start..])
}

fn push_label_scalar(text: &mut String, scalar: char) {
    match scalar {
        '\r' => text.push_str("\\r"),
        '\n' => text.push_str("\\n"),
        '\t' => text.push_str("\\t"),
        '\0'..='\u{1f}' | '\u{7f}' => {
            write!(text, "\\u{{{:x}}}", u32::from(scalar)).expect("writing to a String succeeds");
        }
        _ => text.push(scalar),
    }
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

    const RICH_LEGACY_HEADER: &str = concat!(
        "branch: main | rev 7 | 1 row | files: no tree bound",
        " | derived recomputed for 2 nodes (2 ops replayed) | schema v2 | behind main 9",
    );

    #[test]
    fn compact_page_header_counts_both_continuation_fields() {
        let header = Header {
            files: Files::Unbound,
            schema: Some(3),
            ..Header::base("main", 7, None, 2)
        };
        let dropped = NonZeroU64::new(2).unwrap();
        let tuple = |counts: PartCounts| {
            (
                counts.base,
                counts.files,
                counts.extras,
                counts.continuation,
            )
        };
        let (legacy, counts) = fields(
            &header,
            HeaderMode::Compact {
                dropped,
                marker: None,
            },
        );
        assert_eq!(
            legacy,
            "branch: main | rev 7 | 2 rows | dropped 2 | files: no tree bound | schema v3",
        );
        assert_eq!(legacy.len(), 76);
        assert_eq!(tuple(counts), (29, 23, 12, 12));

        for marker in ["p", "sample-page"] {
            let (line, counts) = fields(
                &header,
                HeaderMode::Compact {
                    dropped,
                    marker: Some(marker),
                },
            );
            assert_eq!(
                line,
                format!(
                    "branch: main | rev 7 | 2 rows | dropped 2 | more: cursor {marker} | files: no tree bound | schema v3"
                ),
            );
            assert_eq!(tuple(counts), (29, 23, 12, 28));
            assert_eq!(line.len(), 92 + marker.len());
        }

        for (rows, expected_base) in [(2, 29), (1, 28)] {
            let fileless = Header::base("main", 7, None, rows);
            let dropped = NonZeroU64::new(rows).unwrap();
            let (_, counts) = fields(
                &fileless,
                HeaderMode::Compact {
                    dropped,
                    marker: Some("p"),
                },
            );
            assert_eq!(tuple(counts), (expected_base, 0, 0, 28));
        }

        let (ordinary, counts) = ordinary_header_parts(&header, None, Some("p"));
        assert_eq!(
            ordinary,
            "branch: main | rev 7 | 2 rows | more: cursor p | files: no tree bound | schema v3",
        );
        assert_eq!(tuple(counts), (29, 23, 12, 16));
        assert_eq!(tuple(part_counts(&header)), (29, 23, 12, 0));
    }

    fn rich_search_header() -> Header {
        Header {
            files: Files::Unbound,
            recompute: Some(Recompute::Replayed { nodes: 2, ops: 2 }),
            schema: Some(2),
            behind: Some(9),
            ..Header::base("main", 7, None, 1)
        }
    }

    #[test]
    fn search_fields_count_each_separator() {
        use SearchScope::{TitlesAbstractsAndBodies, TitlesAndAbstracts};
        use SearchTier::{Index, Scan};

        let fileless = Header::base("main", 7, None, 1);
        let rich = rich_search_header();
        let cases = [
            (&fileless, 2, TitlesAndAbstracts, Index),
            (&fileless, 2, TitlesAndAbstracts, Scan),
            (&fileless, 2, TitlesAbstractsAndBodies, Index),
            (&fileless, 2, TitlesAbstractsAndBodies, Scan),
            (&fileless, 12_345, TitlesAbstractsAndBodies, Scan),
            (&rich, 2, TitlesAndAbstracts, Index),
        ];
        let present = cases.map(|(header, terms, scope, tier)| {
            let search = SearchDisplay { terms, scope, tier };
            ordinary_header_parts(header, Some(&search), None)
        });
        let absent = [&fileless, &rich].map(|header| ordinary_header_parts(header, None, None));
        let split = |(_, counts): &(String, PartCounts)| (counts.base, counts.files, counts.extras);
        eprintln!("counts with facts: {present:#?}\ncounts without facts: {absent:#?}");
        for (line, counts) in present.iter().chain(&absent) {
            assert_eq!(line.len(), counts.base + counts.files + counts.extras);
            assert!(!line.ends_with('\n'));
        }
        assert_eq!(
            present.each_ref().map(split),
            [
                (28, 0, 45),
                (28, 0, 44),
                (28, 0, 52),
                (28, 0, 51),
                (28, 0, 55),
                (28, 23, 123),
            ],
        );
        assert_eq!(absent.each_ref().map(split), [(28, 0, 0), (28, 23, 78)]);
    }

    #[test]
    fn compact_header_omits_search_display() {
        let header = rich_search_header();
        let search = SearchDisplay {
            terms: 2,
            scope: SearchScope::TitlesAndAbstracts,
            tier: SearchTier::Index,
        };
        let ordinary = render_ordinary_header(&header, Some(&search));
        let compact = render_compact_header(&header, NonZeroU64::MIN);
        let compact_expected = RICH_LEGACY_HEADER.replacen("1 row", "1 row | dropped 1", 1);
        let ordinary_expected = concat!(
            "branch: main | rev 7 | 1 row | files: no tree bound | search: 2 terms | titles+abstracts | index",
            " | derived recomputed for 2 nodes (2 ops replayed) | schema v2 | behind main 9",
        );
        eprintln!("compact: {compact:?}\nordinary with facts: {ordinary:?}");
        assert_eq!(compact, compact_expected);
        assert_eq!(ordinary, ordinary_expected);
    }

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
            files: Files::Fileless,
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
