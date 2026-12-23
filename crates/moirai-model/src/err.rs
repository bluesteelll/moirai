//! Refusals: the error code, its exit code and its code-specific keys ([F19 §10.2], §10.3; [LQ/errors §5]). The
//! message, help and detail texts are outside the comparison of model and engine ([API §16.3]); the model keeps one
//! line of detail for its own tests and triage.
//!
//! The code-specific keys are typed values ([`Kv`]) in the order of [LQ/errors §5.7] and [F19 §10.3]; the testkit
//! writes them as JSON (the model has no JSON code, [PLAN §3.2] item 9). A commit is named by its store sequence number
//! until WP-91's canonical encoder gives it its id ([`Kv::Commit`]).

use crate::value::Nid;
use std::fmt;

/// A typed value of a code-specific key ([LQ/errors §5.7]; [F19 §10.3]).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Kv {
    /// `null`.
    Null,
    /// A bool.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A string.
    Str(String),
    /// A commit, by its store sequence number; written as its id ([LQ/envelope §7.3]).
    Commit(u64),
    /// A node, written `"#N"`.
    Node(Nid),
    /// An array.
    List(Vec<Kv>),
    /// An object with its members in order.
    Obj(Vec<(String, Kv)>),
}

impl Kv {
    /// The string of a [`Kv::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Kv::Str(s) => Some(s),
            _ => None,
        }
    }

    /// A member of a [`Kv::Obj`].
    pub fn member(&self, k: &str) -> Option<&Kv> {
        match self {
            Kv::Obj(m) => m.iter().find(|(n, _)| n == k).map(|(_, v)| v),
            _ => None,
        }
    }
}

impl From<&str> for Kv {
    fn from(s: &str) -> Kv {
        Kv::Str(s.to_string())
    }
}

impl From<String> for Kv {
    fn from(s: String) -> Kv {
        Kv::Str(s)
    }
}

impl From<&String> for Kv {
    fn from(s: &String) -> Kv {
        Kv::Str(s.clone())
    }
}

impl From<bool> for Kv {
    fn from(b: bool) -> Kv {
        Kv::Bool(b)
    }
}

impl From<i64> for Kv {
    fn from(i: i64) -> Kv {
        Kv::Int(i)
    }
}

impl From<Nid> for Kv {
    fn from(n: Nid) -> Kv {
        Kv::Node(n)
    }
}

impl<T: Into<Kv>> From<Option<T>> for Kv {
    fn from(v: Option<T>) -> Kv {
        v.map_or(Kv::Null, Into::into)
    }
}

/// One refusal of a command ([API §2.3] `refused`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Refusal {
    /// The code: an LQ code (`E404`) or a named code of [F19 §10.2] (`not_found`).
    pub code: String,
    /// The exit code ([F19 §7.1]).
    pub exit: u8,
    /// The code-specific keys of [F19 §10.3] and [LQ/errors §5.7], in their order.
    pub keys: Vec<(String, Kv)>,
    /// One line naming what refused, for tests and triage; never compared. For an LQ code it is the message, line 1
    /// of [LQ/errors §2.1].
    pub detail: String,
    /// The detail lines and the help that follow the message ([LQ/errors §2.1]), for tests and triage; never compared.
    pub more: Option<Box<More>>,
}

/// The detail lines and the `= help:` text of a refusal ([LQ/errors §2.1]).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct More {
    /// The detail lines, in order.
    pub lines: Vec<String>,
    /// The help text.
    pub help: Option<String>,
}

/// Every code of [LQ/errors §5.1] with its name and exit code, transcribed row for row (E008 and E307 are not
/// assigned); a test compares it with the table.
// spec: [LQ/errors §5.1]
pub const LQ_CODES: &[(&str, &str, u8)] = &[
    ("E001", "syntax", 2),
    ("E002", "unterminated", 2),
    ("E003", "bad_literal", 2),
    ("E004", "not_in_lq", 2),
    ("E005", "one_statement", 2),
    ("E006", "read_only", 2),
    ("E007", "expect_required", 2),
    ("E009", "empty_tx", 2),
    ("E101", "unknown_field", 2),
    ("E102", "unknown_value", 2),
    ("E103", "type_mismatch", 2),
    ("E104", "unknown_edge_type", 2),
    ("E105", "unknown_kind", 2),
    ("E106", "edge_direction", 2),
    ("E107", "ambiguous_edge_name", 2),
    ("E108", "unknown_enum_word", 2),
    ("E109", "unknown_function", 2),
    ("E110", "bad_parameter", 2),
    ("E111", "no_such_node", 2),
    ("E112", "aggregate_misuse", 2),
    ("E113", "path_variable", 2),
    ("E114", "bad_quantifier", 2),
    ("E115", "not_writable", 2),
    ("E116", "step_variable_out_of_scope", 2),
    ("E117", "store_local_in_definition", 2),
    ("E118", "null_comparison", 2),
    ("E119", "duplicate_edge_display_name", 2),
    ("E201", "too_broad", 10),
    ("E202", "unbounded_sort", 10),
    ("E301", "unknown_revision", 3),
    ("E302", "not_at_this_view", 2),
    ("E303", "as_of_too_far", 10),
    ("E304", "too_many_refs", 10),
    ("E305", "read_only_view", 6),
    ("E306", "cursor_mismatch", 2),
    ("E308", "use_in_subquery", 2),
    ("E401", "expect_mismatch", 4),
    ("E402", "tip_moved", 4),
    ("E403", "assert_failed", 6),
    ("E404", "transition_refused", 6),
    ("E405", "invariant", 6),
    ("E406", "role_policy", 6),
    ("E407", "lease", 5),
    ("E408", "idempotency_mismatch", 9),
    ("E409", "restricted_delete", 6),
    ("E410", "ambiguous_bind", 6),
    ("E411", "unknown_model_write", 6),
    ("E501", "work_budget", 10),
    ("E502", "memory_budget", 10),
    ("E503", "deadline", 10),
    ("E504", "cancelled", 10),
    ("E505", "fs_budget", 10),
];

/// The exit code of an LQ code ([LQ/errors §5.1]); a code outside the table is a model bug.
pub fn lq_exit(code: &str) -> u8 {
    LQ_CODES
        .iter()
        .find(|(c, _, _)| *c == code)
        .map(|(_, _, e)| *e)
        .unwrap_or_else(|| panic!("{code} is not a code of [LQ/errors §5.1]"))
}

impl Refusal {
    /// A refusal with a code, its exit code and a detail line.
    pub fn new(code: &str, exit: u8, detail: impl Into<String>) -> Refusal {
        Refusal {
            code: code.to_string(),
            exit,
            keys: Vec::new(),
            detail: detail.into(),
            more: None,
        }
    }

    /// Appends a detail line ([LQ/errors §2.1]).
    pub fn line(mut self, l: impl Into<String>) -> Refusal {
        self.more.get_or_insert_default().lines.push(l.into());
        self
    }

    /// Sets the help text ([LQ/errors §2.1]).
    pub fn help(mut self, h: impl Into<String>) -> Refusal {
        self.more.get_or_insert_default().help = Some(h.into());
        self
    }

    /// The detail lines ([LQ/errors §2.1]).
    pub fn lines(&self) -> &[String] {
        self.more.as_ref().map_or(&[], |m| &m.lines)
    }

    /// The help text ([LQ/errors §2.1]).
    pub fn help_text(&self) -> Option<&str> {
        self.more.as_ref().and_then(|m| m.help.as_deref())
    }

    /// Appends a code-specific key.
    pub fn key(mut self, k: &str, v: impl Into<Kv>) -> Refusal {
        self.keys.push((k.to_string(), v.into()));
        self
    }

    /// Sets a code-specific key: replaces its value where it is present, else appends it.
    pub fn set(mut self, k: &str, v: impl Into<Kv>) -> Refusal {
        let v = v.into();
        match self.keys.iter_mut().find(|(n, _)| n == k) {
            Some(slot) => slot.1 = v,
            None => self.keys.push((k.to_string(), v)),
        }
        self
    }

    /// The value of a code-specific key.
    pub fn get(&self, k: &str) -> Option<&Kv> {
        self.keys.iter().find(|(n, _)| n == k).map(|(_, v)| v)
    }

    /// The string value of a code-specific key.
    pub fn get_str(&self, k: &str) -> Option<&str> {
        self.get(k).and_then(Kv::as_str)
    }

    /// The key names in order.
    pub fn key_names(&self) -> Vec<&str> {
        self.keys.iter().map(|(n, _)| n.as_str()).collect()
    }

    /// `usage`, exit 2, with `argument` null ([F19 §10.2], §10.3).
    pub fn usage(detail: impl Into<String>) -> Refusal {
        Refusal::new("usage", 2, detail).key("argument", Kv::Null)
    }

    /// `usage`, exit 2, naming the argument ([F19 §10.3] `argument`).
    pub fn usage_arg(argument: &str, detail: impl Into<String>) -> Refusal {
        Refusal::new("usage", 2, detail).key("argument", argument)
    }

    /// `bad_value`, exit 2.
    pub fn bad_value(case: &str, detail: impl Into<String>) -> Refusal {
        Refusal::new("bad_value", 2, detail).key("case", case)
    }

    /// `not_found`, exit 3, with `what` and `value`.
    pub fn not_found(what: &str, value: impl Into<String>) -> Refusal {
        let v: String = value.into();
        Refusal::new("not_found", 3, format!("{what} {v} does not exist"))
            .key("what", what)
            .key("value", v)
    }

    /// An LQ code with its exit code of [LQ/errors §5.1]; the code-specific keys are set by [`Refusal::finish`] and the
    /// raising site.
    pub fn lq(code: &str, detail: impl Into<String>) -> Refusal {
        let r = Refusal::new(code, lq_exit(code), detail);
        if code == "E301" {
            // The commits a prefix matched ([LQ/errors §5.7]); none for a name that names nothing.
            r.key("candidates", Kv::List(Vec::new()))
        } else {
            r
        }
    }

    /// E407 with its keys `lease`, `holder` and `written` ([LQ/errors §5.7]).
    pub fn e407(
        lease: Option<String>,
        holder: Option<String>,
        detail: impl Into<String>,
    ) -> Refusal {
        Refusal::lq("E407", detail)
            .key("lease", lease)
            .key("holder", holder)
            .key("written", false)
    }

    /// Completes the keys of an E4xx refusal of a write that nothing was written for ([LQ/errors §5.7]): `statement`
    /// first (the 1-based statement index, or null for a refusal of the block as a whole), the raising site's own keys,
    /// then `written: false`. Codes with a fixed key set of their own (E407, E408, E411) and every other code are left
    /// as they are, except that E402 gets `statement: null`.
    // spec: [LQ/errors §5.7]
    pub fn finish(mut self, statement: Option<usize>) -> Refusal {
        let stmt = |s: Option<usize>| s.map_or(Kv::Null, |i| Kv::Int(i as i64));
        match self.code.as_str() {
            "E401" | "E403" | "E404" | "E405" | "E406" | "E409" | "E410" => {
                if self.get("statement").is_none() {
                    self.keys.insert(0, ("statement".into(), stmt(statement)));
                }
                if self.get("written").is_none() {
                    self.keys.push(("written".into(), Kv::Bool(false)));
                }
            }
            "E402" => {
                if self.get("statement").is_none() {
                    self.keys.insert(0, ("statement".into(), Kv::Null));
                }
                if self.get("written").is_none() {
                    self.keys.push(("written".into(), Kv::Bool(false)));
                }
            }
            "E407" => {
                for (k, v) in [("lease", Kv::Null), ("holder", Kv::Null)] {
                    if self.get(k).is_none() {
                        self.keys.push((k.into(), v));
                    }
                }
                if self.get("written").is_none() {
                    self.keys.push(("written".into(), Kv::Bool(false)));
                }
            }
            "E411" => {
                if self.get("mutation").is_none() {
                    self.keys.insert(0, ("mutation".into(), Kv::Null));
                }
                if self.get("written").is_none() {
                    self.keys.push(("written".into(), Kv::Bool(false)));
                }
            }
            _ => {}
        }
        self
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (exit {}): {}", self.code, self.exit, self.detail)
    }
}

/// A result that refuses with a [`Refusal`].
pub type Res<T> = Result<T, Refusal>;

#[cfg(test)]
mod tests {
    use super::*;

    /// The exit column of [LQ/errors §5.1], read from the chapter's own table, equals [`LQ_CODES`] row for row.
    #[test]
    fn the_exit_codes_are_the_tables() {
        let text = include_str!("../../../docs/spec/lq/errors.md");
        let mut seen = Vec::new();
        let mut in_table = false;
        for line in text.lines() {
            if line.starts_with("| Code | Name | Sev. | Exit |") {
                in_table = true;
                continue;
            }
            if in_table {
                if !line.starts_with('|') {
                    break;
                }
                let cells: Vec<&str> = line.split('|').map(str::trim).collect();
                let (code, name, exit) = (cells[1], cells[2].trim_matches('`'), cells[4]);
                if !code.starts_with('E') || name == "—" || exit == "—" {
                    continue;
                }
                seen.push((
                    code.to_string(),
                    name.to_string(),
                    exit.parse::<u8>().unwrap(),
                ));
            }
        }
        let want: Vec<(String, String, u8)> = LQ_CODES
            .iter()
            .map(|(c, n, e)| (c.to_string(), n.to_string(), *e))
            .collect();
        assert_eq!(seen, want);
        assert_eq!(lq_exit("E403"), 6);
        assert_eq!((lq_exit("E304"), lq_exit("E505")), (10, 10));
    }

    /// The code column of the text tables of [LQ/errors §5.4]-§5.7 names only codes the chapter's own summary table
    /// ([LQ/errors §5.1]) defines, and every row of those tables names at least one code.
    #[test]
    fn the_text_tables_name_only_codes_of_the_summary() {
        let text = include_str!("../../../docs/spec/lq/errors.md");
        let lines: Vec<&str> = text.lines().collect();
        // The defined set is the chapter's own summary table: every data row whose Name cell is not the em dash.
        let mut defined: Vec<&str> = Vec::new();
        let mut in_summary = false;
        for line in &lines {
            if line.starts_with("| Code | Name | Sev. | Exit |") {
                in_summary = true;
                continue;
            }
            if !in_summary {
                continue;
            }
            if !line.starts_with('|') {
                break;
            }
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            if cells[2] == "—" || is_separator(line) {
                continue;
            }
            defined.push(cells[1]);
        }
        for prefix in ["5.4.", "5.5.", "5.6.", "5.7."] {
            let found = select_section(&lines, prefix);
            // The assertion states what it selected, per section: exactly one heading, exactly one table, at least
            // one data row, and no stray line inside the table's region.
            assert!(
                found.headings == 1
                    && found.tables.len() == 1
                    && found
                        .tables
                        .first()
                        .is_some_and(|table| !table.rows.is_empty() && table.stray.is_none()),
                "{}",
                describe_section(prefix, &found)
            );
            for table in &found.tables {
                for row in &table.rows {
                    let cell = row.split('|').nth(1).unwrap_or_default();
                    let tokens = code_tokens(cell);
                    assert!(
                        !tokens.is_empty(),
                        "a row of a text table names no code: {row}"
                    );
                    for token in tokens {
                        assert!(
                            defined.contains(&token),
                            "{token} is named by a text table but not defined by [LQ/errors §5.1]: {row}"
                        );
                    }
                }
            }
        }
    }

    /// Every row of a text table of [LQ/errors §5.4]-§5.7 has as many cells as its header: a stray `|` inside a
    /// cell shifts the cells the pins read by position, and a dropped cell loses one (GFM renders both).
    #[test]
    fn the_rows_of_the_text_tables_have_the_headers_cells() {
        let text = include_str!("../../../docs/spec/lq/errors.md");
        let lines: Vec<&str> = text.lines().collect();
        for prefix in ["5.4.", "5.5.", "5.6.", "5.7."] {
            let found = select_section(&lines, prefix);
            // The assertion states what it selected, per section: exactly one heading, exactly one table, at least
            // one data row and no stray line inside the table's region, so the cell counts below are never vacuous.
            assert!(
                found.headings == 1
                    && found.tables.len() == 1
                    && found
                        .tables
                        .first()
                        .is_some_and(|table| !table.rows.is_empty() && table.stray.is_none()),
                "{}",
                describe_section(prefix, &found)
            );
            for table in &found.tables {
                let want = cells(table.header).len();
                for row in &table.rows {
                    let got = cells(row).len();
                    assert_eq!(
                        got, want,
                        "[LQ/errors] section {prefix}: a row has {got} cells, its header has {want}: {row}"
                    );
                }
            }
        }
    }

    /// A separator row of a table: every cell is dashes.
    fn is_separator(line: &str) -> bool {
        let t = line.trim();
        if !t.starts_with('|') || !t.ends_with('|') || t.len() < 2 {
            return false;
        }
        t[1..t.len() - 1]
            .split('|')
            .all(|cell| !cell.is_empty() && cell.bytes().all(|b| b == b'-'))
    }

    /// The code tokens of a Code cell: `E` and three ASCII digits, `W` or `N` and two, the byte before and the
    /// byte after not ASCII-alphanumeric.
    fn code_tokens(cell: &str) -> Vec<&str> {
        let bytes = cell.as_bytes();
        let mut tokens = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let digits: usize = match bytes[i] {
                b'E' => 3,
                b'W' | b'N' => 2,
                _ => {
                    i += 1;
                    continue;
                }
            };
            let end = i + 1 + digits;
            if end <= bytes.len()
                && bytes[i + 1..end].iter().all(|b| b.is_ascii_digit())
                && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
                && (end == bytes.len() || !bytes[end].is_ascii_alphanumeric())
            {
                tokens.push(&cell[i..end]);
                i = end;
            } else {
                i += 1;
            }
        }
        tokens
    }

    /// The cells of a row of a text table of [LQ/errors]: a leading `|` and a trailing `|` that is not escaped are
    /// dropped, then the row is split on every `|` that is not preceded by `\`. Index 0 is the code cell. Trailing
    /// whitespace is dropped first, so that a space after the closing `|` is not read as a cell.
    fn cells(line: &str) -> Vec<&str> {
        let t = line.trim_end();
        let t = t.strip_prefix('|').unwrap_or(t);
        let t = match t.strip_suffix('|') {
            Some(rest) if !rest.ends_with('\\') => rest,
            _ => t,
        };
        let bytes = t.as_bytes();
        let mut out = Vec::new();
        let mut start = 0;
        for (i, b) in bytes.iter().enumerate() {
            if *b == b'|' && (i == 0 || bytes[i - 1] != b'\\') {
                out.push(&t[start..i]);
                start = i + 1;
            }
        }
        out.push(&t[start..]);
        out
    }

    /// A table of a section of [LQ/errors]: its header line, its data rows, and the first line of its region that is
    /// neither a row nor a five-space continuation.
    struct Table<'a> {
        header: &'a str,
        rows: Vec<&'a str>,
        stray: Option<&'a str>,
        /// The first line below the blank line that ended the region, when it is a row of this table: the table is
        /// broken in two and the rows below it were neither read nor asserted.
        cut: Option<&'a str>,
    }

    /// What the selection found in one section of [LQ/errors]: the lines that start with its prefix, and every table
    /// of the span.
    struct Found<'a> {
        headings: usize,
        tables: Vec<Table<'a>>,
    }

    /// A heading of [LQ/errors]: a line that starts with `## `, or whose first whitespace-delimited token has the
    /// shape `N.N.` or `N.Na.`.
    fn is_heading(line: &str) -> bool {
        if line.starts_with("## ") {
            return true;
        }
        let Some(token) = line.split_whitespace().next() else {
            return false;
        };
        let Some(stem) = token.strip_suffix('.') else {
            return false;
        };
        let Some((major, minor)) = stem.split_once('.') else {
            return false;
        };
        let minor = minor
            .strip_suffix(|c: char| c.is_ascii_lowercase())
            .unwrap_or(minor);
        !major.is_empty()
            && major.bytes().all(|b| b.is_ascii_digit())
            && !minor.is_empty()
            && minor.bytes().all(|b| b.is_ascii_digit())
    }

    /// The tables of the section of [LQ/errors] whose heading starts with `prefix`. The span runs from the line
    /// after the heading to the line before the next heading; a table is a line that starts with `|` whose next
    /// line is a separator row, and its region is every line after that separator up to the first blank line or the
    /// end of the span. A line of the region is a row when it starts with `|` (separator rows excluded), a
    /// continuation when it is indented exactly five spaces, and a defect otherwise.
    fn select_section<'a>(lines: &[&'a str], prefix: &str) -> Found<'a> {
        let mut headings = 0;
        let mut start = 0;
        for (i, line) in lines.iter().enumerate() {
            if line.starts_with(prefix) {
                headings += 1;
                if headings == 1 {
                    start = i + 1;
                }
            }
        }
        if headings == 0 {
            return Found {
                headings,
                tables: Vec::new(),
            };
        }
        let end = lines[start..]
            .iter()
            .position(|line| is_heading(line))
            .map_or(lines.len(), |offset| start + offset);
        let mut tables = Vec::new();
        let mut i = start;
        while i + 1 < end {
            if !(lines[i].starts_with('|') && is_separator(lines[i + 1])) {
                i += 1;
                continue;
            }
            let header = lines[i];
            let mut rows = Vec::new();
            let mut stray = None;
            let mut j = i + 2;
            while j < end && !lines[j].trim().is_empty() {
                let line = lines[j];
                if line.starts_with('|') {
                    if !is_separator(line) {
                        rows.push(line);
                    }
                } else if !(line.starts_with("     ") && !line[5..].starts_with(' '))
                    && stray.is_none()
                {
                    stray = Some(line);
                }
                j += 1;
            }
            // The region ended at a blank line inside the span: when the first line below the blank lines is a row
            // of this table, the table is broken in two and the rows below it were neither read nor asserted.
            let mut cut = None;
            let mut k = j;
            while k < end && lines[k].trim().is_empty() {
                k += 1;
            }
            if k < end && lines[k].starts_with('|') && !is_separator(lines[k]) {
                let is_header = k + 1 < end && is_separator(lines[k + 1]);
                if !is_header {
                    cut = Some(lines[k]);
                }
            }
            tables.push(Table {
                header,
                rows,
                stray,
                cut,
            });
            i = j;
        }
        Found { headings, tables }
    }

    /// What the selection found in a section, for the failure message: the section, how many headings and tables
    /// were found and, for each table, its header line, its row count and the offending line when there is one.
    fn describe_section(prefix: &str, found: &Found<'_>) -> String {
        let mut out = format!(
            "[LQ/errors] section {prefix}: found {} headings and {} tables",
            found.headings,
            found.tables.len()
        );
        for table in &found.tables {
            out.push_str(&format!(
                "; the table {:?} holds {} rows",
                table.header,
                table.rows.len()
            ));
            if let Some(line) = table.stray {
                out.push_str(&format!(
                    ", and its region holds a line that is neither a row nor a five-space continuation: {line}"
                ));
            }
        }
        out
    }

    /// The code column of [LQ/errors §5.6]'s table, row for row: the 23 warning and notice codes the chapter's
    /// own summary table ([LQ/errors §5.1]) defines.
    #[test]
    fn the_warning_and_notice_codes_are_the_rows_of_5_6() {
        const WANT: [&str; 23] = [
            "W01", "W02", "W03", "W04", "W05", "W06", "W07", "W08", "W09", "W10", "N01", "N02",
            "N03", "N04", "N05", "N06", "N07", "N08", "N09", "N10", "N11", "N12", "N13",
        ];
        let text = include_str!("../../../docs/spec/lq/errors.md");
        let lines: Vec<&str> = text.lines().collect();
        let found = select_section(&lines, "5.6.");
        let rows: &[&str] = match found.tables.first() {
            Some(table) => table.rows.as_slice(),
            None => &[] as &[&str],
        };
        let got: Vec<Vec<&str>> = rows
            .iter()
            .map(|row| code_tokens(row.split('|').nth(1).unwrap_or_default()))
            .collect();
        let want: Vec<Vec<&str>> = WANT.iter().map(|code| vec![*code]).collect();
        assert_eq!(
            got, want,
            "the code column of [LQ/errors §5.6] is not the chapter's 23 warning and notice codes, row for row"
        );
    }

    /// The rows of [LQ/errors §5.5]'s table name every E4xx code of [`LQ_CODES`] and no other code: the set of the
    /// code tokens of their code cells equals the set of the `LQ_CODES` entries whose code starts with `E4`
    /// (E401-E411). Derived, not transcribed: `the_exit_codes_are_the_tables` pins `LQ_CODES` against the chapter's
    /// own summary table row for row. A future E4xx code added to `LQ_CODES` and to §5.1 whose row is not in §5.5
    /// turns this red and needs an edit here (the narrower coupling SS10 item 1 declares for a transcription).
    #[test]
    fn the_rows_of_5_5_name_every_e4xx_code_of_lq_codes() {
        let text = include_str!("../../../docs/spec/lq/errors.md");
        let lines: Vec<&str> = text.lines().collect();
        let found = select_section(&lines, "5.5.");
        // The assertion states what it selected, as the cell-count pin does, so the set below is never vacuous.
        assert!(
            found.headings == 1
                && found.tables.len() == 1
                && found
                    .tables
                    .first()
                    .is_some_and(|table| !table.rows.is_empty() && table.stray.is_none()),
            "{}",
            describe_section("5.5.", &found)
        );
        let mut got: Vec<&str> = Vec::new();
        for table in &found.tables {
            for row in &table.rows {
                let code_cell = cells(row).first().copied().unwrap_or_default();
                got.extend(code_tokens(code_cell));
            }
        }
        got.sort_unstable();
        got.dedup();
        let mut want: Vec<&str> = LQ_CODES
            .iter()
            .map(|(code, _, _)| *code)
            .filter(|code| code.starts_with("E4"))
            .collect();
        want.sort_unstable();
        want.dedup();
        let missing: Vec<&str> = want
            .iter()
            .copied()
            .filter(|code| !got.contains(code))
            .collect();
        let extra: Vec<&str> = got
            .iter()
            .copied()
            .filter(|code| !want.contains(code))
            .collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "the rows of [LQ/errors §5.5] do not name exactly the E4xx codes of LQ_CODES: named by no row {missing:?}; named by a row but not an E4xx code of LQ_CODES {extra:?}"
        );
    }

    /// No text table of [LQ/errors §5.4]-§5.7 is broken by a blank line: the region of a table ends at the first
    /// blank line, so a blank line inside it leaves the rows below it neither read nor asserted.
    #[test]
    fn the_text_tables_are_not_broken_by_a_blank_line() {
        let text = include_str!("../../../docs/spec/lq/errors.md");
        let lines: Vec<&str> = text.lines().collect();
        for prefix in ["5.4.", "5.5.", "5.6.", "5.7."] {
            let found = select_section(&lines, prefix);
            for table in &found.tables {
                assert!(
                    table.cut.is_none(),
                    "[LQ/errors] section {prefix}: a blank line breaks its table, so the rows below it are neither read nor asserted; the first of them: {}",
                    table.cut.unwrap_or_default()
                );
            }
        }
    }

    #[test]
    fn finish_orders_the_keys() {
        let e = Refusal::lq("E404", "x").finish(Some(2));
        assert_eq!(e.key_names(), vec!["statement", "written"]);
        assert_eq!(e.get("statement"), Some(&Kv::Int(2)));
        let e = Refusal::lq("E401", "x")
            .key("expect", "1")
            .key("matched", 0i64)
            .finish(Some(1));
        assert_eq!(
            e.key_names(),
            vec!["statement", "expect", "matched", "written"]
        );
        let e = Refusal::e407(Some("L-2".into()), None, "lost").finish(None);
        assert_eq!(e.key_names(), vec!["lease", "holder", "written"]);
        assert_eq!(Refusal::usage("x").get("argument"), Some(&Kv::Null));
        assert_eq!(
            Refusal::lq("E301", "no ref x").get("candidates"),
            Some(&Kv::List(Vec::new()))
        );
    }
}
