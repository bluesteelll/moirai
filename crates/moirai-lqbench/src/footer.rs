//! Footer diagnostics, supplied hints and the projected-body drop message (§§6.1–2).
//! The shared envelope tail writes the compact node-key drop message and appends the supplied budget use (§6.3).

use std::fmt::Write as _;

use crate::header::SEP;
use crate::input::{DiagClass, Diagnostic, Footer, diagnostic_text, printed_diagnostics};

/// One already selected hint line's display facts.
///
/// The class name is the exact canonical spelling. The message is the final one-line text without
/// the prefix or terminator, with printable ASCII template bytes and UTF-8 substitutions already
/// escaped as required by the output format. The supplied text contains neither CR nor LF and
/// observes the output control-byte rules. Including the prefix and terminating LF, the rendered
/// line must be at most 600 UTF-8 bytes.
pub struct HintDisplay<'a> {
    pub class_name: &'a str,
    pub message: &'a str,
}

/// One budget-use entry selected by the caller when usage is over half the limit and the budget is unexhausted.
/// The key is canonical, and the quantities are already in the units shown.
pub struct BudgetUse<'a> {
    pub key: &'a str,
    pub used: u64,
    pub limit: u64,
}

/// A supplied ordinary budget stop, rendered as the final footer line.
pub enum BudgetStopDisplay<'a> {
    /// A stop with a prepared result anchor and rerun text.
    Resumable {
        /// The canonical budget key. The quantity is already in its display unit.
        key: &'a str,
        exhausted_at: u64,
        /// A nonempty, prepared single-line anchor without CR or LF.
        after_id: &'a str,
        /// Nonempty, prepared single-line rerun text without CR or LF.
        rerun_text: &'a str,
    },
    /// A file-link verification stop.
    Fs {
        units_used: u64,
        links_unverified: u64,
    },
}

/// W06's frozen text without its prefix (`docs/spec/lq/errors.md:491`).
const W06_MESSAGE: &str = "live result: rows may have entered or left since page 1";

/// N09's frozen text without its prefix (`docs/spec/lq/errors.md:504`); `<n>` is the page's duplicate row count.
const N09_MESSAGE: &str = "<n> duplicate rows on this page; RETURN DISTINCT removes them";

/// The rank of a class in the footer: `W` warnings, then `N` notices, then the `CFG` diagnostics.
fn class_rank(class: DiagClass) -> u8 {
    match class {
        DiagClass::Warning => 0,
        DiagClass::Notice => 1,
        DiagClass::Config => 2,
    }
}

/// The footer block: the renderer's own W06 and N09 from the input's facts, then the foreign diagnostics, each
/// code printed once with its counts summed or its first occurrence's values, warnings in ascending code order,
/// then notices, then the `CFG` diagnostics, and §6.2's second `dropped:` form after the whole diagnostics
/// block when the input states that bodies were dropped. Every line ends with LF; a result with no diagnostic
/// and no dropped body prints nothing.
///
/// The loader refuses a foreign occurrence of W06 or N09 and two occurrences of one code that disagree on
/// `count`, so `printed_diagnostics` cannot refuse a loaded input; an input built by hand that does prints every
/// occurrence.
pub fn render_footer(footer: &Footer) -> String {
    render_footer_with_hints(footer, &[])
}

pub(crate) fn render_footer_with_hints(footer: &Footer, hints: &[HintDisplay<'_>]) -> String {
    let mut printed = match printed_diagnostics(&footer.diagnostics) {
        Ok(list) => list,
        Err(_) => footer.diagnostics.clone(),
    };
    if footer.live_page {
        printed.push(Diagnostic {
            code: "W06".to_string(),
            class: DiagClass::Warning,
            message: W06_MESSAGE.to_string(),
            detail: Vec::new(),
            count: None,
        });
    }
    if footer.duplicate_rows > 0 {
        printed.push(Diagnostic {
            code: "N09".to_string(),
            class: DiagClass::Notice,
            message: N09_MESSAGE.to_string(),
            detail: Vec::new(),
            count: Some(footer.duplicate_rows),
        });
    }
    printed.sort_by(|left, right| {
        class_rank(left.class)
            .cmp(&class_rank(right.class))
            .then_with(|| left.code.cmp(&right.code))
    });
    let mut out = String::new();
    for diagnostic in &printed {
        out.push_str(&diagnostic_text(diagnostic));
    }
    for hint in hints {
        out.push_str("hint[");
        out.push_str(hint.class_name);
        out.push_str("]: ");
        out.push_str(hint.message);
        out.push('\n');
    }
    if footer.bodies_dropped {
        out.push_str("dropped: bodies (add --full)\n");
    }
    out
}

/// Appends the supplied budget-use entries in order, and emits zero bytes for an empty slice.
pub(crate) fn append_budget_use(out: &mut String, budget_use: &[BudgetUse<'_>]) {
    if budget_use.is_empty() {
        return;
    }

    out.push_str("budget: ");
    for (index, entry) in budget_use.iter().enumerate() {
        if index != 0 {
            out.push_str(", ");
        }
        out.push_str(entry.key);
        out.push(' ');
        append_grouped(out, entry.used);
        out.push('/');
        append_grouped(out, entry.limit);
        out.push_str(budget_suffix(entry.key));
    }
    out.push('\n');
}

fn budget_suffix(key: &str) -> &'static str {
    match key {
        "mem" | "wmem" | "bytes" => " B",
        "deadline-cli" | "deadline-mcp" => " ms",
        _ => "",
    }
}

/// Appends the supplied ordinary budget stop as the last line.
pub(crate) fn append_budget_stop(out: &mut String, stop: &BudgetStopDisplay<'_>) {
    match stop {
        BudgetStopDisplay::Resumable {
            key,
            exhausted_at,
            after_id,
            rerun_text,
        } => {
            write!(out, "budget: {key} ").expect("writing to a String cannot fail");
            append_grouped(out, *exhausted_at);
            out.push_str(budget_suffix(key));
            writeln!(
                out,
                " exhausted after {after_id}{SEP}continue: {rerun_text}{SEP}exit 10",
            )
            .expect("writing to a String cannot fail");
        }
        BudgetStopDisplay::Fs {
            units_used,
            links_unverified,
        } => {
            out.push_str("fs: ");
            append_grouped(out, *units_used);
            writeln!(
                out,
                " units used; {links_unverified} links unverified{SEP}--budget fs={units_used}{SEP}exit 10",
            )
            .expect("writing to a String cannot fail");
        }
    }
}

/// Appends the supplied page continuation as the last line.
pub(crate) fn append_page_continuation(
    out: &mut String,
    marker: &str,
    remaining_rows: Option<u64>,
    rerun_text: &str,
) {
    if let Some(count) = remaining_rows {
        write!(out, "{count} ").expect("writing to a String cannot fail");
    }
    out.push_str("more");
    out.push_str(SEP);
    out.push_str("cursor ");
    out.push_str(marker);
    out.push_str(SEP);
    out.push_str(rerun_text);
    out.push('\n');
}

fn append_grouped(out: &mut String, value: u64) {
    let digits = value.to_string();
    for (index, digit) in digits.bytes().enumerate() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(char::from(digit));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{DiagClass, Diagnostic, Footer};

    fn diagnostic(
        code: &str,
        class: DiagClass,
        message: &str,
        detail: &[&str],
        count: Option<u64>,
    ) -> Diagnostic {
        Diagnostic {
            code: code.to_string(),
            class,
            message: message.to_string(),
            detail: detail.iter().map(|line| line.to_string()).collect(),
            count,
        }
    }

    fn footer(diagnostics: Vec<Diagnostic>) -> Footer {
        Footer {
            live_page: false,
            duplicate_rows: 0,
            bodies_dropped: false,
            diagnostics,
        }
    }

    #[test]
    fn warnings_come_before_notices_in_ascending_code_order() {
        let text = render_footer(&footer(vec![
            diagnostic("N01", DiagClass::Notice, "n1", &[], None),
            diagnostic("W04", DiagClass::Warning, "w4", &[], Some(2)),
            diagnostic("W01", DiagClass::Warning, "w1 <n>", &[], Some(1)),
            diagnostic("CFG01", DiagClass::Config, "c1", &[], None),
        ]));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines, vec!["W01: w1 1", "W04: w4", "N01: n1", "CFG01: c1"]);
    }

    #[test]
    fn w06_and_n09_print_the_frozen_texts() {
        let text = render_footer(&Footer {
            live_page: true,
            duplicate_rows: 3,
            bodies_dropped: false,
            diagnostics: Vec::new(),
        });
        let expected = "W06: live result: rows may have entered or left since page 1\nN09: 3 duplicate rows on this page; RETURN DISTINCT removes them\n";
        assert_eq!(text, expected);
    }

    #[test]
    fn the_dropped_bodies_line_comes_after_the_diagnostics() {
        // §6.1: (1) warnings, (2) notices, (3) the `dropped:` line; §6.2's second form is
        // `dropped: bodies (add --full)`.
        let mut with = footer(vec![
            diagnostic(
                "W04",
                DiagClass::Warning,
                "filtering on body scans <n> bodies (charged to the work budget)",
                &[],
                Some(2),
            ),
            diagnostic(
                "N04",
                DiagClass::Notice,
                "lane/u18-a@2026-03-04T05:06Z resolved to rev 1187 c1a2b3c4",
                &[],
                None,
            ),
        ]);
        with.bodies_dropped = true;
        let expected = concat!(
            "W04: filtering on body scans 2 bodies (charged to the work budget)\n",
            "N04: lane/u18-a@2026-03-04T05:06Z resolved to rev 1187 c1a2b3c4\n",
            "dropped: bodies (add --full)\n",
        );
        assert_eq!(render_footer(&with), expected);
        // A footer that does not carry the fact prints no `dropped:` line.
        let without = footer(vec![diagnostic(
            "W04",
            DiagClass::Warning,
            "w4",
            &[],
            Some(1),
        )]);
        assert!(!render_footer(&without).contains("dropped:"), "{without:?}");
    }

    #[test]
    fn a_warning_or_notice_prints_its_code_prefix_and_five_space_continuations() {
        let text = render_footer(&footer(vec![diagnostic(
            "W02",
            DiagClass::Warning,
            "first line",
            &["second line", "third line"],
            None,
        )]));
        let expected = "W02: first line\n     second line\n     third line\n";
        assert_eq!(text, expected);
    }

    #[test]
    fn a_configuration_diagnostic_prints_its_prefix_and_seven_space_continuations() {
        let text = render_footer(&footer(vec![diagnostic(
            "CFG02",
            DiagClass::Config,
            "config line",
            &["detail line"],
            None,
        )]));
        let expected = "CFG02: config line\n       detail line\n";
        assert_eq!(text, expected);
    }

    #[test]
    fn a_counted_code_prints_once_with_its_counts_summed() {
        let text = render_footer(&footer(vec![
            diagnostic("W01", DiagClass::Warning, "<n> rows excluded", &[], Some(2)),
            diagnostic("W01", DiagClass::Warning, "<n> rows excluded", &[], Some(3)),
        ]));
        assert_eq!(text, "W01: 5 rows excluded\n");
    }

    #[test]
    fn a_code_without_a_count_prints_the_first_occurrences_values() {
        let text = render_footer(&footer(vec![
            diagnostic("W02", DiagClass::Warning, "first", &["first detail"], None),
            diagnostic(
                "W02",
                DiagClass::Warning,
                "second",
                &["second detail"],
                None,
            ),
        ]));
        assert_eq!(text, "W02: first\n     first detail\n");
    }
}
