//! The renderings of §5.2 and §5.16's quoting and cut. Durations use signed millisecond inputs.

use crate::input::Value;

/// The bytes a text value may hold and still print bare (§5.2).
const BARE_CHARSET: &[u8] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_./:@#+*?~^%!-";

/// The longest text value that may print bare, in bytes (§5.2).
const BARE_MAX: usize = 64;

/// The byte bound of an escaped quoted value before it is cut (§5.16).
const QUOTED_LIMIT: usize = 120;

/// The escaped title byte limit on a compact node line (§5.18).
const COMPACT_TITLE_LIMIT: usize = 40;

/// Whether a text value prints bare: every byte in the charset and 1 to 64 bytes.
fn is_bare(text: &str) -> bool {
    let bytes = text.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= BARE_MAX
        && bytes.iter().all(|byte| BARE_CHARSET.contains(byte))
}

/// Whether a display slot contains a C0 control or DEL.
pub(crate) fn contains_display_control(text: &str) -> bool {
    text.as_bytes().iter().any(u8::is_ascii_control)
}

fn push_escaped(escaped: &mut String, character: char) {
    match character {
        '"' => escaped.push_str("\\\""),
        '\\' => escaped.push_str("\\\\"),
        '\r' => escaped.push_str("\\r"),
        '\n' => escaped.push_str("\\n"),
        '\t' => escaped.push_str("\\t"),
        character if character.is_ascii_control() => {
            let code = character as u32;
            escaped.push_str(&format!("\\u{{{code:x}}}"));
        }
        character => escaped.push(character),
    }
}

/// Write one marked key or detail slot without truncation (§5.10).
pub(crate) fn write_marked(escaped: &mut String, text: &str) {
    escaped.push('"');
    for character in text.chars() {
        push_escaped(escaped, character);
    }
    escaped.push('"');
}

/// §5.16's quoting: `"` + the value with its escapes + `"`, cut at the last scalar boundary at or before byte
/// 117 that does not split an escape, with `...` inside the quotes, when the escaped value exceeds 120 bytes.
pub fn quote(text: &str) -> String {
    quote_with_limit(text, QUOTED_LIMIT)
}

/// The §5.18 compact node title, using §5.16's escaping.
pub(crate) fn quote_compact_title(text: &str) -> String {
    quote_with_limit(text, COMPACT_TITLE_LIMIT)
}

fn quote_with_limit(text: &str, limit: usize) -> String {
    let mut out = String::from("\"");
    let mut cut = out.len();
    for character in text.chars() {
        push_escaped(&mut out, character);
        let escaped_len = out.len() - 1;
        if escaped_len > limit {
            out.truncate(cut);
            out.push_str("...");
            break;
        }
        if escaped_len <= limit - 3 {
            cut = out.len();
        }
    }
    out.push('"');
    out
}

/// §5.2's text: bare when the charset and the length allow it, quoted otherwise; a free-text field is always
/// quoted.
pub fn render_text(text: &str, free: bool) -> String {
    if !free && is_bare(text) {
        text.to_string()
    } else {
        quote(text)
    }
}

/// §5.2's f64: ECMAScript's `Number::toString`, with `.0` appended when the result has neither `.` nor `e`.
pub fn f64_text(value: f64) -> String {
    let magnitude = value.abs();
    let mut out = String::new();
    if magnitude == 0.0 {
        out.push('0');
    } else {
        let scientific = format!("{magnitude:e}");
        let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
        let exponent: i32 = exponent.parse().unwrap_or(0);
        let digits: String = mantissa
            .chars()
            .filter(|character| *character != '.')
            .collect();
        let k = digits.len() as i32;
        let n = exponent + 1;
        if k <= n && n <= 21 {
            out.push_str(&digits);
            for _ in 0..(n - k) {
                out.push('0');
            }
        } else if n > 0 && n <= 21 {
            let split = n as usize;
            out.push_str(&digits[..split]);
            out.push('.');
            out.push_str(&digits[split..]);
        } else if n > -6 && n <= 0 {
            out.push_str("0.");
            for _ in 0..(-n) {
                out.push('0');
            }
            out.push_str(&digits);
        } else {
            out.push_str(&digits[..1]);
            if k > 1 {
                out.push('.');
                out.push_str(&digits[1..]);
            }
            out.push('e');
            let power = n - 1;
            if power >= 0 {
                out.push('+');
            } else {
                out.push('-');
            }
            out.push_str(&power.abs().to_string());
        }
    }
    if !out.contains('.') && !out.contains('e') {
        out.push_str(".0");
    }
    if value.is_sign_negative() && magnitude != 0.0 {
        format!("-{out}")
    } else {
        out
    }
}

fn duration_text(milliseconds: i64) -> String {
    const UNITS: [(u64, &str); 5] = [
        (604_800_000, "w"),
        (86_400_000, "d"),
        (3_600_000, "h"),
        (60_000, "m"),
        (1_000, "s"),
    ];
    if milliseconds == 0 {
        return "0ms".to_owned();
    }
    let magnitude = milliseconds.unsigned_abs();
    for (unit, suffix) in UNITS {
        if magnitude.is_multiple_of(unit) {
            let sign = if milliseconds < 0 { "-" } else { "" };
            return format!("{sign}{}{suffix}", magnitude / unit);
        }
    }
    format!("{milliseconds}ms")
}

/// §5.2's rendering of one value, as a table cell or an extras column prints it: `priority` is the integer here,
/// and a map prints its entries in the declared key order.
pub fn render_value(value: &Value) -> String {
    match value {
        Value::Node { id, deleted } => {
            if *deleted {
                format!("#{id}(deleted)")
            } else {
                format!("#{id}")
            }
        }
        Value::Edge {
            src,
            kind,
            dst,
            flagged,
        } => {
            let mut out = format!("{src} {kind} {dst}");
            if *flagged {
                out.push_str(" flagged");
            }
            out
        }
        Value::AtEdge {
            src,
            anchor_id,
            anchor_kind,
        } => format!("{src} AT {anchor_id} {anchor_kind}"),
        Value::Int(number) => number.to_string(),
        Value::Duration(milliseconds) => duration_text(*milliseconds),
        Value::F64(number) => f64_text(*number),
        Value::Bool(flag) => {
            if *flag {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        Value::Absent => "-".to_string(),
        Value::Enum(name) => name.clone(),
        Value::Priority(number) => number.to_string(),
        Value::Revision(seq) => seq.to_string(),
        Value::Commit(c8) => c8.clone(),
        Value::Timestamp(text) => text.clone(),
        Value::Text { text, free } => render_text(text, *free),
        Value::List(items) => {
            let parts: Vec<String> = items.iter().map(render_value).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Map(entries) => {
            let parts: Vec<String> = entries
                .iter()
                .map(|(key, entry)| format!("{key}:{}", render_value(entry)))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Value;

    #[test]
    fn f64_prints_the_ecmascript_form() {
        assert_eq!(f64_text(28.6), "28.6");
        assert_eq!(f64_text(0.0), "0.0");
        assert_eq!(f64_text(0.001), "0.001");
        assert_eq!(f64_text(1e21), "1e+21");
        assert_eq!(f64_text(-28.6), "-28.6");
        assert_eq!(f64_text(1e20), "100000000000000000000.0");
        assert_eq!(f64_text(1e-7), "1e-7");
        assert_eq!(f64_text(1200.0), "1200.0");
    }

    #[test]
    fn a_bare_value_needs_the_charset_and_one_to_64_bytes() {
        let bare = "A-z_0.9/:@#+*?~^%!-";
        assert_eq!(render_text(bare, false), bare);
        let sixty_four = "a".repeat(64);
        assert_eq!(render_text(&sixty_four, false), sixty_four);
        let long = "a".repeat(65);
        assert_eq!(render_text(&long, false), format!("\"{long}\""));
        assert_eq!(render_text("", false), "\"\"");
        assert_eq!(render_text("a b", false), "\"a b\"");
        assert_eq!(render_text("a,b", false), "\"a,b\"");
    }

    #[test]
    fn free_text_fields_are_always_quoted() {
        assert_eq!(render_text("open", true), "\"open\"");
        assert_eq!(render_text("crates/ecs/src", true), "\"crates/ecs/src\"");
    }

    #[test]
    fn a_quoted_value_is_cut_at_the_last_scalar_before_byte_117() {
        let plain = "a".repeat(130);
        let cut = quote(&plain);
        assert_eq!(cut.len(), 122);
        assert_eq!(&cut[1..118], &"a".repeat(117));
        assert!(cut.ends_with("...\""), "{cut}");
        let wide = "\u{e9}".repeat(70);
        let cut = quote(&wide);
        assert!(cut.ends_with("...\""), "{cut}");
        assert_eq!(cut.len(), 1 + 116 + 3 + 1);
        let escape = format!("{}\u{1b}", "a".repeat(115));
        let cut = quote(&escape);
        assert_eq!(cut, format!("\"{}...\"", "a".repeat(115)));
        let whole = "a".repeat(120);
        assert_eq!(quote(&whole), format!("\"{whole}\""));
    }

    #[test]
    fn controls_escape_as_u_brace_without_leading_zeros() {
        assert_eq!(quote("\u{1}"), "\"\\u{1}\"");
        assert_eq!(quote("\u{1b}"), "\"\\u{1b}\"");
        assert_eq!(quote("\u{7f}"), "\"\\u{7f}\"");
        assert_eq!(quote("\""), "\"\\\"\"");
        assert_eq!(quote("\\"), "\"\\\\\"");
        assert_eq!(quote("\r\n\t"), "\"\\r\\n\\t\"");
    }

    #[test]
    fn a_list_prints_without_spaces_and_a_map_in_declared_key_order() {
        let list = Value::List(vec![
            Value::Int(1),
            Value::Int(2),
            Value::Text {
                text: "x".to_string(),
                free: false,
            },
        ]);
        assert_eq!(render_value(&list), "[1,2,x]");
        let map = Value::Map(vec![
            ("z".to_string(), Value::Int(1)),
            (
                "a".to_string(),
                Value::Text {
                    text: "v".to_string(),
                    free: false,
                },
            ),
        ]);
        assert_eq!(render_value(&map), "{z:1,a:v}");
    }

    #[test]
    fn every_type_of_5_2_renders_as_the_table_writes_it() {
        let cases: Vec<(Value, &str)> = vec![
            (
                Value::Node {
                    id: 51,
                    deleted: false,
                },
                "#51",
            ),
            (
                Value::Node {
                    id: 52,
                    deleted: true,
                },
                "#52(deleted)",
            ),
            (
                Value::Edge {
                    src: "#12".to_string(),
                    kind: "BLOCKS".to_string(),
                    dst: "#13".to_string(),
                    flagged: false,
                },
                "#12 BLOCKS #13",
            ),
            (
                Value::Edge {
                    src: "#14".to_string(),
                    kind: "GATES".to_string(),
                    dst: "#15".to_string(),
                    flagged: true,
                },
                "#14 GATES #15 flagged",
            ),
            (
                Value::AtEdge {
                    src: "#16".to_string(),
                    anchor_id: "a31".to_string(),
                    anchor_kind: "file".to_string(),
                },
                "#16 AT a31 file",
            ),
            (Value::Int(42), "42"),
            (Value::Int(-7), "-7"),
            (Value::F64(17.5), "17.5"),
            (Value::Bool(true), "true"),
            (Value::Bool(false), "false"),
            (Value::Absent, "-"),
            (Value::Enum("triage".to_string()), "triage"),
            (Value::Priority(2), "2"),
            (Value::Revision(1203), "1203"),
            (Value::Commit("c1a2b3c4".to_string()), "c1a2b3c4"),
            (
                Value::Timestamp("2026-03-04T05:06Z".to_string()),
                "2026-03-04T05:06Z",
            ),
            (
                Value::Text {
                    text: "crates/ecs/src".to_string(),
                    free: false,
                },
                "crates/ecs/src",
            ),
            (
                Value::Text {
                    text: "two words".to_string(),
                    free: false,
                },
                "\"two words\"",
            ),
        ];
        for (value, expected) in cases {
            assert_eq!(render_value(&value), expected, "{value:?}");
        }
    }
}
