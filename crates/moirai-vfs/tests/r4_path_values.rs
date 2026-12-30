//! Exercise the public path-value constructors with the indexed R4 cases.

use std::collections::BTreeMap;
use std::str::{self, Lines};

use moirai_vfs::{AbsPath, PathError, RelPath};

const PATH_CASES: &str = include_str!("../../../fixtures/r4/cases/paths.cases");

#[test]
fn r4_relpath_records() {
    for case in read_cases("relpath") {
        let id = case.id;
        let expected = expectation(&case);
        let bytes = if id == "relpath-02" {
            assert!(
                case.hex.is_none(),
                "{id}: arg hex must be omitted for empty input"
            );
            Vec::new()
        } else {
            decode_hex(id, required(id, "arg hex", case.hex))
        };
        let input = str::from_utf8(&bytes);

        if matches!(id, "relpath-18" | "relpath-19") {
            // These byte-only cases exercise the UTF-8 conversion before RelPath::new can take a &str.
            assert!(
                case.text.is_none(),
                "{id}: arg text must be omitted for invalid UTF-8"
            );
            assert!(input.is_err(), "{id}: arg hex must contain invalid UTF-8");
            assert_eq!(
                input.map(|_| ()).map_err(|_| PathError::NotUtf8),
                expected,
                "{id}: expect"
            );
            continue;
        }

        let input = input.unwrap_or_else(|error| panic!("{id}: arg hex is not UTF-8: {error}"));
        let text = decode_text(id, required(id, "arg text", case.text));
        assert_eq!(
            text.as_bytes(),
            input.as_bytes(),
            "{id}: arg text differs from arg hex"
        );
        assert_eq!(
            RelPath::new(input).map(|path| path.as_str().as_bytes()),
            expected.map(|()| input.as_bytes()),
            "{id}: expect"
        );
    }
}

#[test]
fn r4_abspath_records() {
    for case in read_cases("abspath") {
        let id = case.id;
        assert!(case.hex.is_none(), "{id}: unexpected arg hex");
        let text = decode_text(id, required(id, "arg text", case.text));
        let expected = expectation(&case);
        let actual = AbsPath::new(&text).map(|path| {
            assert_eq!(
                path.as_str().as_bytes(),
                text.as_bytes(),
                "{id}: returned path bytes"
            );
        });
        assert_eq!(actual, expected, "{id}: expect");
    }
}

#[derive(Default)]
struct Case {
    id: &'static str,
    rule: Option<&'static str>,
    function: Option<&'static str>,
    hex: Option<&'static str>,
    text: Option<&'static str>,
    expect: Option<&'static str>,
}

fn read_cases(function: &str) -> Vec<Case> {
    let ids = (1..=19).map(|number| format!("{function}-{number:02}"));
    let mut cases: BTreeMap<_, _> = ids.map(|id| (id, None)).collect();
    let mut lines = PATH_CASES.lines();
    while let Some(line) = lines.next() {
        let Some(id) = line.strip_prefix("%% case ") else {
            continue;
        };
        let Some((family, _)) = id.split_once('-') else {
            continue;
        };
        if family != function {
            continue;
        }
        let slot = cases
            .get_mut(id)
            .unwrap_or_else(|| panic!("{id}: unexpected case"));
        assert!(slot.is_none(), "{id}: duplicate case");
        *slot = Some(read_case(id, &mut lines));
    }

    cases
        .into_iter()
        .enumerate()
        .map(|(index, (id, case))| {
            let case = case.unwrap_or_else(|| panic!("{id}: missing case"));
            let rule = match function {
                "relpath" if index < 13 => "P1",
                "relpath" => "P4",
                _ => "P12",
            };
            assert_eq!(required(&id, "rule", case.rule), rule, "{id}: rule");
            assert_eq!(
                required(&id, "function", case.function),
                function,
                "{id}: function"
            );
            case
        })
        .collect()
}

fn read_case(id: &'static str, lines: &mut Lines<'static>) -> Case {
    let mut case = Case {
        id,
        ..Case::default()
    };
    for line in lines {
        if line == "%% end" {
            return case;
        }
        let (directive, value) = line
            .strip_prefix("%% ")
            .and_then(|line| line.split_once(' '))
            .unwrap_or_else(|| panic!("{id}: malformed directive {line:?}"));
        let (field, name, value) = match directive {
            "source" | "note" => continue,
            "rule" => (&mut case.rule, directive, value),
            "function" => (&mut case.function, directive, value),
            "expect" => (&mut case.expect, directive, value),
            "arg" => match value.split_once(' ') {
                Some(("hex", value)) => (&mut case.hex, "arg hex", value),
                Some(("text", value)) => (&mut case.text, "arg text", value),
                _ => panic!("{id}: unknown or malformed arg {value:?}"),
            },
            _ => panic!("{id}: unexpected directive {directive:?}"),
        };
        assert!(!value.is_empty(), "{id}: empty {name}");
        assert!(field.replace(value).is_none(), "{id}: duplicate {name}");
    }
    panic!("{id}: missing end directive");
}

fn required<'a>(id: &str, directive: &str, value: Option<&'a str>) -> &'a str {
    value.unwrap_or_else(|| panic!("{id}: missing {directive}"))
}

fn expectation(case: &Case) -> Result<(), PathError> {
    let value = required(case.id, "expect", case.expect);
    let error = match value {
        "ok" => return Ok(()),
        "error Empty" => PathError::Empty,
        "error BadSegment" => PathError::BadSegment,
        "error DotSegment" => PathError::DotSegment,
        "error Separator" => PathError::Separator,
        "error Control" => PathError::Control,
        "error Backslash" => PathError::Backslash,
        "error NotUtf8" => PathError::NotUtf8,
        "error NotAbsolute" => PathError::NotAbsolute,
        "error DriveRelative" => PathError::DriveRelative,
        "error DevicePath" => PathError::DevicePath,
        "error OutsideRoot" => PathError::OutsideRoot,
        _ => panic!("{}: malformed expect {value:?}", case.id),
    };
    Err(error)
}

fn hex_digit(id: &str, directive: &str, byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => panic!("{id}: invalid hex digit in {directive}"),
    }
}

fn decode_hex(id: &str, value: &str) -> Vec<u8> {
    let (pairs, remainder) = value.as_bytes().as_chunks::<2>();
    assert!(
        remainder.is_empty(),
        "{id}: odd number of digits in arg hex"
    );
    pairs
        .iter()
        .map(|pair| hex_digit(id, "arg hex", pair[0]) << 4 | hex_digit(id, "arg hex", pair[1]))
        .collect()
}

// The fixture's JSON string literals are ASCII. Escapes supply the remaining UTF-16 code units.
fn decode_text(id: &str, value: &str) -> String {
    let content = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or_else(|| panic!("{id}: arg text must be a JSON string"));
    let mut units = Vec::new();
    let mut bytes = content.bytes();
    while let Some(byte) = bytes.next() {
        let unit = match byte {
            b'\\' => match bytes.next() {
                Some(byte @ (b'"' | b'\\' | b'/')) => u16::from(byte),
                Some(b'b') => 0x08,
                Some(b'f') => 0x0c,
                Some(b'n') => 0x0a,
                Some(b'r') => 0x0d,
                Some(b't') => 0x09,
                Some(b'u') => {
                    let mut unit = 0;
                    for _ in 0..4 {
                        let digit = bytes
                            .next()
                            .unwrap_or_else(|| panic!("{id}: incomplete arg text Unicode escape"));
                        unit = (unit << 4)
                            | u16::from(hex_digit(id, "arg text Unicode escape", digit));
                    }
                    unit
                }
                _ => panic!("{id}: invalid arg text JSON escape"),
            },
            b' '..=0x7f if byte != b'"' => u16::from(byte),
            _ => panic!("{id}: invalid byte in arg text JSON string"),
        };
        units.push(unit);
    }
    String::from_utf16(&units)
        .unwrap_or_else(|error| panic!("{id}: invalid arg text Unicode: {error}"))
}
