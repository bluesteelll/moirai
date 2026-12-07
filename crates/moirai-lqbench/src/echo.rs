//! §4.2's reading-echo line and §4.1's once-per-distinct-text order (WP-71a, rung 1).

/// §4.2's prefix.
pub const PREFIX: &str = "reads: ";

/// The reading-echo lines: `reads: ` + the line + LF, each distinct line once, in the order of first appearance.
pub fn render_echo(reads: &[String]) -> String {
    let mut out = String::new();
    let mut seen: Vec<&String> = Vec::new();
    for line in reads {
        if seen.contains(&line) {
            continue;
        }
        seen.push(line);
        out.push_str(PREFIX);
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_printed_once_in_order_of_first_appearance() {
        let reads = vec![
            "a T b | r1".to_string(),
            "c U d | r2".to_string(),
            "a T b | r1".to_string(),
        ];
        let text = render_echo(&reads);
        assert_eq!(text, "reads: a T b | r1\nreads: c U d | r2\n");
    }

    #[test]
    fn an_empty_reads_list_prints_no_line() {
        assert_eq!(render_echo(&[]), "");
    }
}
