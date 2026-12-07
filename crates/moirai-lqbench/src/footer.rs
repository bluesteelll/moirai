//! §6.1's footer block with the `CFG` placement of [LQ/errors §4.2], the `Wnn: `/`Nnn: `/`CFGnn: ` prefixes,
//! the five- and seven-space continuation indents, the once-per-code rule and the two renderer diagnostics
//! (WP-71a, rung 1). §6.2's two `dropped:` lines and §6.3's budget line left the rung.

use crate::input::{DiagClass, Diagnostic, Footer, diagnostic_text, printed_diagnostics};

/// W06's frozen text without its prefix (`docs/spec/lq/errors.md:484`).
const W06_MESSAGE: &str = "live result: rows may have entered or left since page 1";

/// N09's frozen text without its prefix (`docs/spec/lq/errors.md:497`); `<n>` is the page's duplicate row count.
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
/// then notices, then the `CFG` diagnostics. Every line ends with LF; a result with no diagnostic prints nothing.
///
/// The loader refuses a foreign occurrence of W06 or N09 and two occurrences of one code that disagree on
/// `count`, so `printed_diagnostics` cannot refuse a loaded input; an input built by hand that does prints every
/// occurrence.
pub fn render_footer(footer: &Footer) -> String {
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
    out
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
            diagnostics: Vec::new(),
        });
        let expected = "W06: live result: rows may have entered or left since page 1\nN09: 3 duplicate rows on this page; RETURN DISTINCT removes them\n";
        assert_eq!(text, expected);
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
