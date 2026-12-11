//! Located admission and typed comparison for GT10 basic result facts.

use super::LocatedLine;
use crate::api::Reply;

#[derive(Debug)]
enum Fact<'input> {
    Exit(u8),
    Error(&'input str),
}

#[derive(Debug)]
struct LocatedFact<'input> {
    line: usize,
    column: usize,
    fact: Fact<'input>,
}

#[derive(Debug)]
struct Admitted<'input>(Vec<LocatedFact<'input>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OutsideSlice {
    line: usize,
    column: usize,
}

#[derive(Debug, PartialEq, Eq)]
enum ComparisonError<'input, 'reply> {
    ExitMismatch {
        line: usize,
        column: usize,
        expected: u8,
        actual: u8,
    },
    ErrorMismatch {
        line: usize,
        column: usize,
        expected: &'input str,
        actual: Option<&'reply str>,
    },
}

fn admit<'input>(rows: &[LocatedLine<'input>]) -> Result<Admitted<'input>, OutsideSlice> {
    let mut facts = Vec::new();
    let mut seen_exit = false;
    let mut seen_error = false;
    for row in rows {
        let outside = OutsideSlice {
            line: row.line,
            column: 1,
        };
        let (head, operand) = row.text.split_once(' ').ok_or(outside)?;
        let (fact, seen) = match head {
            "exit" => (
                Fact::Exit(exit_value(operand).ok_or(outside)?),
                &mut seen_exit,
            ),
            "error" if is_error_code(operand) => (Fact::Error(operand), &mut seen_error),
            _ => return Err(outside),
        };
        if *seen {
            return Err(outside);
        }
        *seen = true;
        facts.push(LocatedFact {
            line: row.line,
            column: head.len() + 2,
            fact,
        });
    }
    Ok(Admitted(facts))
}

fn exit_value(operand: &str) -> Option<u8> {
    match operand.as_bytes() {
        [b'0'] => Some(0),
        [b'1'..=b'9', digits @ ..] if digits.iter().all(u8::is_ascii_digit) => operand.parse().ok(),
        _ => None,
    }
}

fn is_error_code(operand: &str) -> bool {
    if operand == "none" {
        return false;
    }
    match operand.as_bytes() {
        [b'a'..=b'z', rest @ ..] => rest
            .iter()
            .all(|&byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_')),
        [b'E', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9'] => true,
        _ => false,
    }
}

impl<'input> Admitted<'input> {
    fn compare<'reply>(&self, reply: &'reply Reply) -> Result<(), ComparisonError<'input, 'reply>> {
        for row in &self.0 {
            match row.fact {
                Fact::Exit(expected) => {
                    let actual = reply.exit;
                    if expected != actual {
                        return Err(ComparisonError::ExitMismatch {
                            line: row.line,
                            column: row.column,
                            expected,
                            actual,
                        });
                    }
                }
                Fact::Error(expected) => {
                    let actual = reply.error.as_ref().map(|error| error.code.as_str());
                    if Some(expected) != actual {
                        return Err(ComparisonError::ErrorMismatch {
                            line: row.line,
                            column: row.column,
                            expected,
                            actual,
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Cmd, Ctx, Store};

    use super::super::{Frames, Kind, Payload, env_clock, parse, script::PreparedScript};

    const CLOCK: &str = "# control\n%% case ok\n%% script\n1 EnvClock\n%% result\n";
    const NATIVE: &str = "# control\n%% case refused\n%% note native refusal\n%% result\n";
    const NATIVE_CONTROL: &[(usize, &str)] = &[(5, "exit 2"), (6, "error usage")];

    fn block<'a, 'input>(
        frames: &'a Frames<'input>,
        kind: Kind,
        line: usize,
    ) -> &'a [LocatedLine<'input>] {
        assert_eq!(frames.cases.len(), 1);
        let directive = frames.cases[0]
            .directives
            .iter()
            .find(|directive| directive.kind == kind)
            .expect("framed directive");
        assert_eq!(directive.line, line);
        let Payload::Block(rows) = &directive.payload else {
            panic!("expected framed block");
        };
        rows
    }

    fn pin_rows(rows: &[LocatedLine<'_>], expected: &[(usize, &str)]) {
        let actual: Vec<_> = rows.iter().map(|row| (row.line, row.text)).collect();
        assert_eq!(actual, expected);
    }

    fn clock_reply(frames: &Frames<'_>) -> Reply {
        let rows = block(frames, Kind::Script, 3);
        pin_rows(rows, &[(4, "1 EnvClock")]);
        let prepared = PreparedScript::new(rows);
        let grouped = prepared.group().expect("group the genuine EnvClock script");
        let [record] = grouped.as_slice() else {
            panic!("expected one grouped record");
        };
        assert_eq!(record.head.scanned.line, 4);
        let reply =
            env_clock::execute(record, &mut Store::new()).expect("execute grouped EnvClock");
        assert_eq!(reply.exit, 0);
        assert!(reply.error.is_none());
        reply
    }

    fn native_refusal() -> Reply {
        let mut store = Store::new();
        let init = Cmd::Init {
            seed: 7,
            params: vec![
                "store.log-extent-bytes=64KiB".into(),
                "store.commit.inline-max-bytes=4KiB".into(),
            ],
            default_branch: None,
            tree: None,
        };
        let ctx = Ctx::default();
        let first = store.run(&init, &ctx);
        assert_eq!(first.exit, 0);
        assert!(first.error.is_none());
        let second = store.run(&init, &ctx);
        assert_eq!(second.exit, 2);
        assert_eq!(
            second.error.as_ref().map(|error| error.code.as_str()),
            Some("usage")
        );
        second
    }

    fn native_frame(expected: &[(usize, &str)], observe: impl FnOnce(&[LocatedLine<'_>])) {
        let mut input = NATIVE.to_owned();
        for (_, text) in expected {
            input.push_str(text);
            input.push('\n');
        }
        input.push_str("%% end\n");
        let frames = parse(input.as_bytes()).expect("frame native refusal result");
        let rows = block(&frames, Kind::Result, 4);
        pin_rows(rows, expected);
        observe(rows);
    }

    fn assert_native_compare(
        expected_rows: &[(usize, &str)],
        reply: &Reply,
        expected: Result<(), ComparisonError<'_, '_>>,
    ) {
        native_frame(expected_rows, |rows| {
            assert_eq!(
                admit(rows).expect("admit native result").compare(reply),
                expected
            );
        });
    }

    #[test]
    fn matches_grouped_clock_reply() {
        let input = format!("{CLOCK}exit 0\n%% end\n");
        let frames = parse(input.as_bytes()).expect("frame grouped clock");
        let rows = block(&frames, Kind::Result, 5);
        pin_rows(rows, &[(6, "exit 0")]);
        let admitted = admit(rows).expect("admit grouped clock result");
        let reply = clock_reply(&frames);
        assert_eq!(admitted.compare(&reply), Ok(()));
    }

    #[test]
    fn reports_exit_mismatch_at_operand() {
        let reply = native_refusal();
        assert_native_compare(NATIVE_CONTROL, &reply, Ok(()));
        for (row, expected) in [("exit 0", 0), ("exit 255", 255)] {
            assert_native_compare(
                &[(5, row), (6, "error usage")],
                &reply,
                Err(ComparisonError::ExitMismatch {
                    line: 5,
                    column: 6,
                    expected,
                    actual: 2,
                }),
            );
        }
    }

    #[test]
    fn reports_error_code_mismatch_at_operand() {
        let reply = native_refusal();
        assert_native_compare(NATIVE_CONTROL, &reply, Ok(()));
        for (row, expected) in [("error config_key", "config_key"), ("error E404", "E404")] {
            assert_native_compare(
                &[(5, "exit 2"), (6, row)],
                &reply,
                Err(ComparisonError::ErrorMismatch {
                    line: 6,
                    column: 7,
                    expected,
                    actual: Some("usage"),
                }),
            );
        }
        assert_native_compare(
            &[(5, "error config_key"), (6, "exit 0")],
            &reply,
            Err(ComparisonError::ErrorMismatch {
                line: 5,
                column: 7,
                expected: "config_key",
                actual: Some("usage"),
            }),
        );

        let success_input = format!("{CLOCK}exit 0\n%% end\n");
        let success = parse(success_input.as_bytes()).expect("frame grouped clock control");
        let success_rows = block(&success, Kind::Result, 5);
        pin_rows(success_rows, &[(6, "exit 0")]);
        let success_result = admit(success_rows).expect("admit grouped clock control");

        let missing_input = format!("{CLOCK}error usage\n%% end\n");
        let missing = parse(missing_input.as_bytes()).expect("frame missing-error probe");
        let missing_rows = block(&missing, Kind::Result, 5);
        pin_rows(missing_rows, &[(6, "error usage")]);
        let missing_result = admit(missing_rows).expect("admit spelled error");

        let successful_reply = clock_reply(&success);
        assert_eq!(success_result.compare(&successful_reply), Ok(()));
        assert_eq!(
            missing_result.compare(&successful_reply),
            Err(ComparisonError::ErrorMismatch {
                line: 6,
                column: 7,
                expected: "usage",
                actual: None,
            })
        );
    }

    #[test]
    fn observes_only_spelled_basic_facts() {
        let reply = native_refusal();
        assert_native_compare(&[(5, "exit 2")], &reply, Ok(()));
        assert_native_compare(&[(5, "error usage")], &reply, Ok(()));
        assert_native_compare(&[], &reply, Ok(()));

        let input = format!("{CLOCK}%% end\n");
        let frames = parse(input.as_bytes()).expect("frame empty clock result");
        let rows = block(&frames, Kind::Result, 5);
        pin_rows(rows, &[]);
        let admitted = admit(rows).expect("admit empty result");
        let successful_reply = clock_reply(&frames);
        assert_eq!(admitted.compare(&successful_reply), Ok(()));
    }

    #[test]
    fn reports_ineligible_blocks_at_physical_rows() {
        let reply = native_refusal();
        assert_native_compare(NATIVE_CONTROL, &reply, Ok(()));
        let numeric = [
            "exit 256",
            "exit 00",
            "exit 02",
            "exit 0255",
            "exit +2",
            "exit -2",
            "exit +0",
            "exit -0",
        ];
        for row in numeric {
            native_frame(&[(5, row), (6, "error usage")], |rows| {
                assert_eq!(
                    admit(rows).unwrap_err(),
                    OutsideSlice { line: 5, column: 1 },
                    "{row:?}"
                );
            });
        }

        let shapes: &[(&[(usize, &str)], usize)] = &[
            (&[(5, "outcome refused")], 5),
            (&[(5, "exit 2"), (6, "exit 2")], 6),
            (&[(5, "error usage"), (6, "error config_key")], 6),
            (&[(5, "exit  2")], 5),
            (&[(5, "exit\t2")], 5),
            (&[(5, " exit 2")], 5),
            (&[(5, "exit 2 ")], 5),
            (&[(5, "error \"usage\"")], 5),
            (&[(5, "error none")], 5),
            (&[(5, "exit none")], 5),
            (&[(5, "")], 5),
            (&[(5, "error usage basis final")], 5),
            (&[(5, "exit 0"), (6, "outcome refused")], 6),
        ];
        for &(expected, line) in shapes {
            native_frame(expected, |rows| {
                assert_eq!(admit(rows).unwrap_err(), OutsideSlice { line, column: 1 });
            });
        }
    }
}
