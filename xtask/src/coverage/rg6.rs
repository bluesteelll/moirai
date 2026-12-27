//! Class V bindings between the configuration registry and the marked policy tables ([CFG §9.2] RG-6).

use super::{cells, marked_cells};
use crate::diag::Diag;
use std::collections::BTreeMap;
use std::path::Path;

const CONFIG: &str = "docs/spec/config.md";
const POLICY: &str = "docs/spec/rules/policy-keys.md";
const POLICY_HEADER: &[&str] = &[
    "row", "key", "instance", "vis", "function", "values", "checker", "basis", "source", "note",
];
const FUNCTION_HEADER: &[&str] = &["row", "function", "wp", "basis", "source", "definition"];

fn finding(path: &str, message: impl std::fmt::Display) -> Diag {
    Diag::path("coverage", path, format!("RG-6: {message}"))
}

fn at(path: &str, line_index: usize, message: impl std::fmt::Display) -> Diag {
    Diag {
        line: Some(u32::try_from(line_index + 1).unwrap_or(u32::MAX)),
        ..finding(path, message)
    }
}

fn read(repo: &Path, path: &str, diags: &mut Vec<Diag>) -> Option<String> {
    match std::fs::read_to_string(repo.join(path)) {
        Ok(text) => Some(text),
        Err(err) => {
            diags.push(finding(
                path,
                format_args!("cannot read mapping input: {err}"),
            ));
            None
        }
    }
}

pub(super) fn run(repo: &Path) -> Vec<Diag> {
    let mut diags = Vec::new();
    let config = read(repo, CONFIG, &mut diags);
    let policy = read(repo, POLICY, &mut diags);
    if let (Some(config), Some(policy)) = (config, policy) {
        match check(&config, &policy) {
            Ok(findings) => diags.extend(findings),
            Err(structure) => diags.push(structure),
        }
    }
    diags
}

/// Keep physical positions, including fence delimiters, so a hidden line cannot join a marker to a later header.
fn outside_fences(text: &str) -> Vec<Option<&str>> {
    let mut fenced = false;
    text.lines()
        .map(|line| {
            if line.trim_start().starts_with("```") {
                fenced = !fenced;
                None
            } else {
                (!fenced).then_some(line)
            }
        })
        .collect()
}

fn token(cell: &str) -> Option<String> {
    let token = match cell.strip_prefix('`') {
        Some(code) => code.strip_suffix('`')?,
        None => cell,
    };
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic() && b != b'`') {
        return None;
    }
    Some(token.replace("\\|", "|"))
}

fn class_v(cell: &str) -> Option<bool> {
    match token(cell)?.as_str() {
        "V" => Some(true),
        "I" | "Rs" | "B" | "O" | "X" => Some(false),
        _ => None,
    }
}

fn separator(line: &str, width: usize, read_cells: fn(&str) -> Vec<String>) -> bool {
    let columns = read_cells(line);
    line.starts_with('|')
        && line.ends_with('|')
        && columns.len() == width
        && columns.iter().all(|col| {
            let dashes = col.strip_prefix(':').unwrap_or(col);
            let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
            dashes.len() >= 3 && dashes.bytes().all(|ch| ch == b'-')
        })
}

struct Row {
    line: usize,
    cells: Vec<String>,
}

/// Read the rows in a selected, contiguous pipe table with its header already identified.
fn rows(
    path: &str,
    lines: &[Option<&str>],
    header_line: usize,
    table_end: usize,
    width: usize,
    marked: bool,
) -> Result<Vec<Row>, Diag> {
    let read_cells: fn(&str) -> Vec<String> = if marked { marked_cells } else { cells };
    let separator_line = header_line + 1;
    if separator_line >= table_end
        || !lines[separator_line].is_some_and(|line| {
            let style_ok = !marked || !line.bytes().any(|b| b.is_ascii_whitespace());
            let line = if marked { line } else { line.trim() };
            style_ok && separator(line, width, read_cells)
        })
    {
        return Err(at(
            path,
            header_line,
            "missing or malformed table separator",
        ));
    }
    if separator_line + 1 == table_end {
        return Err(at(path, header_line, "table has no data rows"));
    }
    (separator_line + 1..table_end)
        .map(|line| {
            let text = lines[line].expect("contiguous table range has only pipe rows");
            let cells = read_cells(text);
            if cells.len() != width || (marked && !marked_row(text)) {
                return Err(at(path, line, "malformed table data row"));
            }
            Ok(Row { line, cells })
        })
        .collect()
}

fn marked_row(line: &str) -> bool {
    line.starts_with("| ") && line.ends_with(" |")
}

fn marked_table(
    lines: &[Option<&str>],
    table: &str,
    registered_header: &[&str],
) -> Result<Vec<Row>, Diag> {
    let marker = format!("<!-- table: {table} -->");
    let mut markers = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| (*line == Some(marker.as_str())).then_some(i));
    let first = markers
        .next()
        .ok_or_else(|| finding(POLICY, format_args!("missing {table} table marker")))?;
    if let Some(repeated) = markers.next() {
        return Err(at(
            POLICY,
            repeated,
            format_args!("repeated {table} table marker"),
        ));
    }
    let header = first + 1;
    if !lines
        .get(header)
        .and_then(|line| *line)
        .is_some_and(|line| {
            marked_row(line)
                && marked_cells(line)
                    .iter()
                    .map(String::as_str)
                    .eq(registered_header.iter().copied())
        })
    {
        return Err(at(
            POLICY,
            first,
            format_args!("invalid {table} table header immediately after the marker"),
        ));
    }
    let end = header
        + lines[header..]
            .iter()
            .take_while(|line| line.is_some_and(|line| line.starts_with('|')))
            .count();
    rows(POLICY, lines, header, end, registered_header.len(), true)
}

struct Key {
    name: String,
    is_v: bool,
    line: usize,
}

fn key_name(cell: &str) -> Option<String> {
    token(cell).filter(|name| name != "-")
}

fn policy_key(row: &Row) -> Result<Key, Diag> {
    let name =
        key_name(&row.cells[1]).ok_or_else(|| at(POLICY, row.line, "invalid key pattern"))?;
    let is_v = class_v(&row.cells[3]).ok_or_else(|| {
        at(
            POLICY,
            row.line,
            format_args!("invalid primary visibility for `{name}`"),
        )
    })?;
    Ok(Key {
        name,
        is_v,
        line: row.line,
    })
}

fn config_key(row: &Row, name_col: usize, visibility_col: usize) -> Result<Option<Key>, Diag> {
    let display = &row.cells[name_col];
    let visibility = &row.cells[visibility_col];
    let primary = visibility
        .split_once(';')
        .map_or(visibility.as_str(), |(primary, _)| primary);
    let is_v = class_v(primary.trim()).ok_or_else(|| {
        at(
            CONFIG,
            row.line,
            format_args!("invalid primary visibility for key cell {display:?}"),
        )
    })?;
    if display.is_empty() {
        return Err(at(CONFIG, row.line, "missing key pattern"));
    }
    match key_name(display) {
        Some(name) => Ok(Some(Key {
            name,
            is_v,
            line: row.line,
        })),
        None if is_v => Err(at(CONFIG, row.line, "invalid class V key pattern")),
        // A non-V group is a documented display row. It supplies no exact key evidence.
        None => Ok(None),
    }
}

fn registry(text: &str) -> Result<Vec<Key>, Diag> {
    let lines = outside_fences(text);
    let start = lines
        .iter()
        .position(|line| {
            line.is_some_and(|heading| heading == "## 10." || heading.starts_with("## 10. "))
        })
        .ok_or_else(|| finding(CONFIG, "missing CFG §10 key registry"))?;
    let mut header = start + 1;
    let end = header
        + lines[header..]
            .iter()
            .take_while(|line| !line.is_some_and(|line| line.starts_with("## ")))
            .count();
    let mut has_registry = false;
    let mut keys = Vec::new();
    while header < end {
        let Some(line) = lines[header].filter(|line| line.trim_start().starts_with('|')) else {
            header += 1;
            continue;
        };
        let table_end = header
            + lines[header..end]
                .iter()
                .take_while(|line| line.is_some_and(|line| line.trim_start().starts_with('|')))
                .count();
        let columns = cells(line);
        let positions = |expected| {
            columns
                .iter()
                .enumerate()
                .filter_map(move |(i, col)| (col == expected).then_some(i))
        };
        let mut names = positions("key");
        let mut visibility = positions("vis");
        if let (Some(name), Some(vis)) = (names.next(), visibility.next()) {
            if names.next().is_some() || visibility.next().is_some() {
                return Err(at(CONFIG, header, "ambiguous key registry header"));
            }
            for row in rows(CONFIG, &lines, header, table_end, columns.len(), false)? {
                keys.extend(config_key(&row, name, vis)?);
            }
            has_registry = true;
        }
        header = table_end;
    }
    if !has_registry {
        return Err(at(CONFIG, start, "no key registry tables in CFG §10"));
    }
    Ok(keys)
}

struct Binding {
    key: Key,
    function: String,
}

fn by_name<'a, T>(rows: &'a [T], name: impl Fn(&'a T) -> &'a str) -> BTreeMap<&'a str, Vec<&'a T>> {
    let mut by_name = BTreeMap::<_, Vec<_>>::new();
    for row in rows {
        by_name.entry(name(row)).or_default().push(row);
    }
    by_name
}

fn check(config: &str, policy: &str) -> Result<Vec<Diag>, Diag> {
    let registry = registry(config)?;
    let lines = outside_fences(policy);
    let mappings = marked_table(&lines, "policy-keys", POLICY_HEADER)?;
    let bindings: Vec<_> = mappings
        .into_iter()
        .map(|mut row| {
            Ok(Binding {
                key: policy_key(&row)?,
                function: std::mem::take(&mut row.cells[4]),
            })
        })
        .collect::<Result<_, Diag>>()?;
    let mut declarations = BTreeMap::<_, usize>::new();
    for row in marked_table(&lines, "key-functions", FUNCTION_HEADER)? {
        let name = token(&row.cells[1])
            .ok_or_else(|| at(POLICY, row.line, "invalid function declaration token"))?;
        *declarations.entry(name).or_default() += 1;
    }

    let registry = by_name(&registry, |key| &key.name);
    let bindings = by_name(&bindings, |binding| &binding.key.name);
    let mut diags = Vec::new();
    for (&name, keys) in &registry {
        let Some(which) = keys.iter().find(|key| key.is_v) else {
            continue;
        };
        if keys.len() != 1 {
            diags.push(at(
                CONFIG,
                keys[1].line,
                format_args!("duplicate CFG key `{name}`"),
            ));
            continue;
        }
        let matching = bindings.get(name).map_or(&[][..], Vec::as_slice);
        match matching {
            [] => diags.push(at(
                CONFIG,
                which.line,
                format_args!("missing policy mapping for `{name}`"),
            )),
            [binding] => {
                if let Some(diag) = binding_finding(name, binding, &declarations) {
                    diags.push(diag);
                }
            }
            _ => diags.push(at(
                CONFIG,
                which.line,
                format_args!("ambiguous policy mapping for `{name}`"),
            )),
        }
    }
    for (&name, matching) in &bindings {
        let Some(binding) = matching.iter().find(|binding| binding.key.is_v) else {
            continue;
        };
        match registry.get(name) {
            None => diags.push(at(
                POLICY,
                binding.key.line,
                format_args!("class V policy key `{name}` has no exact CFG key evidence"),
            )),
            Some(keys) if !keys.iter().any(|key| key.is_v) => {
                diags.push(visibility_mismatch(binding))
            }
            _ => {}
        }
    }
    Ok(diags)
}

fn visibility_mismatch(binding: &Binding) -> Diag {
    at(
        POLICY,
        binding.key.line,
        format_args!("class V visibility mismatch for `{}`", binding.key.name),
    )
}

fn binding_finding(
    name: &str,
    binding: &Binding,
    declarations: &BTreeMap<String, usize>,
) -> Option<Diag> {
    if !binding.key.is_v {
        return Some(visibility_mismatch(binding));
    }
    let message = match token(&binding.function) {
        _ if binding.function.is_empty() => format!("missing function binding for `{name}`"),
        None => format!("invalid function token `{}` for `{name}`", binding.function),
        Some(function) if function == "-" => format!("missing function binding for `{name}`"),
        Some(function) => match declarations.get(&function) {
            Some(1) => return None,
            None => format!("undeclared function `{function}` for `{name}`"),
            Some(_) => format!("ambiguous function declaration `{function}` for `{name}`"),
        },
    };
    Some(at(POLICY, binding.key.line, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFG_KEY: &str = "| `roots.<name>` | V | flag \\| value | `not::the_binding` |\n";
    const NON_V_DISPLAY: &str = "\
        | `query.budget.default.<b>` (ten keys) | B | - | - |\n\
        | `query.caps.<role>.<b>` (ten per role) | B | - | - |\n\
        | `hooks.start`, `hooks.launch` (one harness only), `hooks.stop` | X | - | - |\n\
        | `pack.quota.c2`, `.c3`, `.c4` | O | - | - |\n";
    const POLICY_ROW: &str = "| KY-001 | `roots.<name>` | `roots.docs` | `V` | `late::binding` | - | - | design | - | - |\n";
    const FUNCTION_ROW: &str = "| KF-001 | `late::binding` | M5 | design | - | - |\n";
    const FUNCTION_MARKER: &str = "<!-- table: key-functions -->\n";
    const POLICY_MARKER: &str = "<!-- table: policy-keys -->\n";
    const FUNCTION_TABLE: &str = "| row | function | wp | basis | source | definition |\n|---|---|---|---|---|---|\n\
        | KF-002 | `unused::function` | WP-90 | design | - | - |\n";
    const POLICY_TABLE: &str = "| row | key | instance | vis | function | values | checker | basis | source | note |\n\
        |---|---|---|---|---|---|---|---|---|---|\n\
        | KY-002 | `ordinary` | `ordinary` | I | `not::declared` | - | - | design | - | - |\n";

    fn config() -> String {
        format!(
            "## 9. Outside the registry\n| key | vis |\n|---|---|\n| `prelude` | V |\n\n\
            ## 10. The registry\n### 10.1 General\n| key | type | reload | vis |\n|---|---|---|---|\n\
            | `ordinary` | `int` | hot | I; Rs for agent verbs |\n\n\
            ### 10.2 Store parameters\n| key | vis | effect point | read by |\n|---|---|---|---|\n\
            {NON_V_DISPLAY}{CFG_KEY}\n## 11. Outside the registry\n| key | vis |\n|---|---|\n| `appendix` | V |\n"
        )
    }

    fn policy() -> String {
        format!(
            "{FUNCTION_TABLE}\n{FUNCTION_MARKER}{FUNCTION_TABLE}{FUNCTION_ROW}\n\
            {POLICY_MARKER}{POLICY_TABLE}{POLICY_ROW}"
        )
    }

    fn only_finding(config: &str, policy: &str, path: &str, message: &str) {
        let diags = check(config, policy).unwrap();
        let [diag] = diags.as_slice() else {
            panic!("expected one finding, got {diags:?}")
        };
        assert_eq!(diag.path.as_deref(), Some(path));
        assert!(diag.line.is_some());
        assert!(diag.message.contains(message), "{diag}");
    }

    #[test]
    fn matches_exact_patterns_in_the_registry_tables() {
        let config = config();
        let policy = policy();
        let policy_bare = policy
            .replace("`roots.<name>`", "roots.<name>")
            .replace("`late::binding`", "late::binding")
            .replace("`V`", "V");
        let policy_mixed = policy.replace("`roots.<name>`", "roots.<name>").replace(
            FUNCTION_ROW,
            &FUNCTION_ROW.replace("`late::binding`", "late::binding"),
        );
        let padded = policy.replace("| `late::binding` |", "|   `late::binding`   |");
        let bare_config = config.replace("`roots.<name>`", "roots.<name>");
        for (cfg, rules) in [
            (&config, &policy),
            (&bare_config, &policy_bare),
            (&config, &policy_mixed),
            (&config, &padded),
        ] {
            assert_eq!(check(cfg, rules).unwrap(), Vec::<Diag>::new());
        }
    }

    #[test]
    fn requires_one_policy_mapping_for_each_class_v_key() {
        let config = config();
        let policy = policy();
        only_finding(
            &config,
            &policy.replace(POLICY_ROW, ""),
            CONFIG,
            "missing policy mapping for `roots.<name>`",
        );
        let instance = check(&config, &policy.replace("`roots.<name>`", "`roots.docs`")).unwrap();
        let [missing, extra] = instance.as_slice() else {
            panic!("expected both pattern findings, got {instance:?}")
        };
        assert!(
            missing
                .message
                .contains("missing policy mapping for `roots.<name>`")
        );
        assert!(
            extra
                .message
                .contains("class V policy key `roots.docs` has no exact CFG key evidence")
        );
        only_finding(
            &config,
            &format!("{policy}{POLICY_ROW}"),
            CONFIG,
            "ambiguous policy mapping",
        );
        only_finding(
            &config.replace(CFG_KEY, &format!("{CFG_KEY}{CFG_KEY}")),
            &policy,
            CONFIG,
            "duplicate CFG key",
        );
        for (original, malformed, message) in [
            (
                "| `roots.<name>` |",
                "| \t`roots.<name>` |",
                "invalid key pattern",
            ),
            ("| `V` |", "| `V`\u{a0} |", "invalid primary visibility"),
        ] {
            let policy = policy.replace(POLICY_ROW, &POLICY_ROW.replace(original, malformed));
            let diag = check(&config, &policy).unwrap_err();
            assert_eq!(diag.path.as_deref(), Some(POLICY));
            assert!(diag.message.contains(message), "{diag}");
        }
    }

    #[test]
    fn requires_one_declared_function_for_each_class_v_binding() {
        let config = config();
        let policy = policy();
        let binding = |function: &str| {
            policy.replace(POLICY_ROW, &POLICY_ROW.replace("`late::binding`", function))
        };
        only_finding(&config, &binding("-"), POLICY, "missing function binding");
        only_finding(&config, &binding(""), POLICY, "missing function binding");
        only_finding(
            &config,
            &binding("not::declared"),
            POLICY,
            "undeclared function",
        );
        for malformed in ["`late::binding", "``late::binding``", "use `late::binding`"] {
            only_finding(
                &config,
                &binding(malformed),
                POLICY,
                "invalid function token",
            );
        }
        let declaration_line = policy
            .lines()
            .position(|line| line == FUNCTION_ROW.trim_end())
            .unwrap();
        for malformed in ["\t`late::binding`", "`late::binding`\u{a0}"] {
            let changed = policy.replace(
                FUNCTION_ROW,
                &FUNCTION_ROW.replace("`late::binding`", malformed),
            );
            let diag = check(&config, &changed).unwrap_err();
            assert_eq!(diag.path.as_deref(), Some(POLICY));
            assert_eq!(diag.line, u32::try_from(declaration_line + 1).ok());
            assert!(
                diag.message.contains("invalid function declaration token"),
                "{diag}"
            );
        }
        only_finding(
            &config,
            &policy.replace(FUNCTION_ROW, &format!("{FUNCTION_ROW}{FUNCTION_ROW}")),
            POLICY,
            "ambiguous function declaration",
        );
        let unmarked = format!(
            "{FUNCTION_TABLE}{FUNCTION_ROW}\n{}",
            policy.replace(FUNCTION_ROW, "")
        );
        only_finding(&config, &unmarked, POLICY, "undeclared function");
    }

    #[test]
    fn checks_class_v_visibility_in_both_directions() {
        let config = config();
        let policy = policy();
        let config_non_v = config.replace("| `roots.<name>` | V |", "| `roots.<name>` | I |");
        let policy_non_v = policy.replace("| `V` |", "| I |");
        only_finding(&config, &policy_non_v, POLICY, "visibility mismatch");
        only_finding(&config_non_v, &policy, POLICY, "visibility mismatch");
        only_finding(
            &config.replace(
                CFG_KEY,
                "| `another` | I | flag \\| value | `not::the_binding` |\n",
            ),
            &policy,
            POLICY,
            "class V policy key `roots.<name>` has no exact CFG key evidence",
        );
        assert!(check(&config_non_v, &policy_non_v).unwrap().is_empty());
        for name in ["query.budget.default.<b>", "hooks.launch", "pack.quota.c3"] {
            let extra = POLICY_ROW
                .replace("KY-001", "KY-003")
                .replace("roots.<name>", name);
            only_finding(
                &config,
                &format!("{policy}{extra}"),
                POLICY,
                &format!("class V policy key `{name}` has no exact CFG key evidence"),
            );
        }
    }

    #[test]
    fn reports_missing_or_malformed_registry_tables() {
        let config = config();
        let policy = policy();
        let missing = check("## 9. No registry\n", &policy).unwrap_err();
        assert_eq!(missing.path.as_deref(), Some(CONFIG));
        let only_displays = format!(
            "## 10. The registry\n| key | vis | effect point | read by |\n|---|---|---|---|\n{NON_V_DISPLAY}"
        );
        assert!(
            check(&only_displays, &policy.replace("| `V` |", "| I |"))
                .unwrap()
                .is_empty()
        );
        let grouped_v = only_displays.replace("| B |", "| V |");
        let diag = check(&grouped_v, &policy).unwrap_err();
        assert_eq!(diag.path.as_deref(), Some(CONFIG));
        assert_eq!(diag.line, Some(4));
        assert!(diag.message.contains("invalid class V key pattern"));
        assert!(
            check(
                &config.replace("| V | flag", "| I | flag"),
                &policy.replace("| `V` |", "| I |")
            )
            .unwrap()
            .is_empty()
        );
        let structure = |rules: &str, message: &str| {
            let diag = check(&config, rules).unwrap_err();
            assert_eq!(diag.path.as_deref(), Some(POLICY));
            assert!(diag.message.contains(message), "{diag}");
            diag
        };
        for marker in [FUNCTION_MARKER, POLICY_MARKER] {
            assert!(
                structure(&policy.replace(marker, ""), "missing")
                    .line
                    .is_none()
            );
            assert!(
                structure(&format!("{policy}\n{marker}"), "repeated")
                    .line
                    .is_some()
            );
            assert!(
                structure(
                    &policy.replace(marker, &format!("{marker}\n")),
                    "table header"
                )
                .line
                .is_some()
            );
            structure(&policy.replace(marker, &format!("  {marker}")), "missing");
        }
        structure(
            &policy.replace("| row | function |", "| row | renamed |"),
            "table header",
        );
        structure(
            &policy.replace("| row | function |", "| row | \tfunction |"),
            "table header",
        );
        structure(
            &policy.replace("|---|---|---|---|---|---|\n", "|---|---|---|---|--|---|\n"),
            "table separator",
        );
        structure(
            &policy.replace(
                "|---|---|---|---|---|---|\n",
                "|---|\u{a0}---|---|---|---|---|\n",
            ),
            "table separator",
        );
        structure(
            &policy.replace(FUNCTION_ROW, "| KF-001 | `late::binding` |\n"),
            "data row",
        );
        let decoy = format!("   ```text\n{FUNCTION_MARKER}{FUNCTION_TABLE}{FUNCTION_ROW}```\n\n");
        assert!(
            check(&config, &format!("{decoy}{policy}"))
                .unwrap()
                .is_empty()
        );
        structure(
            &format!("{decoy}{}", policy.replace(FUNCTION_MARKER, "")),
            "missing key-functions",
        );
        let wrong_cfg = config.replace("| `roots.<name>` | V |", "| `roots.<name>` | other |");
        let diag = check(&wrong_cfg, &policy).unwrap_err();
        assert_eq!(diag.path.as_deref(), Some(CONFIG));
        assert!(diag.line.is_some() && diag.message.contains("invalid primary visibility"));
    }

    #[test]
    fn run_preserves_bootstrap_and_checks_present_registry_inputs() {
        let directory = crate::testdir::TestDir::new("coverage-rg6");
        let root = directory.path();
        let bootstrap = super::super::run(root, false).unwrap();
        assert!(bootstrap.diags.is_empty());
        assert!(bootstrap.notice.unwrap().contains("WP-10"));

        directory.write(
            "docs/spec/COVERAGE.md",
            "| item | chapter § | fixture | model function |\n\
            |---|---|---|---|\n| CFG | [CFG §9.2] | | |\n",
        );
        directory.write(CONFIG, config());
        let absent = super::super::run(root, false).unwrap();
        assert_eq!(
            (absent.rows, absent.blank_fixture, absent.blank_model),
            (1, 1, 1)
        );
        assert_eq!(absent.diags.len(), 1);
        assert_eq!(absent.diags[0].path.as_deref(), Some(POLICY));
        assert!(absent.diags[0].message.contains("RG-6"));

        directory.write(POLICY, policy());
        let valid = super::super::run(root, false).unwrap();
        assert_eq!(
            (valid.rows, valid.blank_fixture, valid.blank_model),
            (1, 1, 1)
        );
        assert_eq!((valid.unmapped, valid.conflicting), (0, 0));
        assert!(valid.diags.is_empty(), "{:?}", valid.diags);
        let strict = super::super::run(root, true).unwrap();
        assert_eq!(strict.diags.len(), 2);
        assert!(
            strict
                .diags
                .iter()
                .all(|diag| !diag.message.contains("RG-6"))
        );
    }
}
