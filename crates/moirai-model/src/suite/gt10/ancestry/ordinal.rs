//! Ordinal admission over complete, already selected and typed case scripts.

use super::{CaseIdentity, Links};
use crate::suite::gt10::record::{Kind, Record};

pub(super) struct Bucket<'source, 'view> {
    pub(super) identity: CaseIdentity<'source>,
    pub(super) records: &'view [&'view Record<'source>],
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Diagnostic<'a> {
    identity: CaseIdentity<'a>,
    line: usize,
    column: usize,
    raw: &'a str,
    issue: Issue,
}

#[derive(Debug, Eq, PartialEq)]
enum Issue {
    SequenceMismatch { expected: usize },
    PaddedOutsideAdmission,
}

/// Check the numbered heads in each case after its exact admitted parent.
///
/// The caller supplies complete case-local records in script order and buckets
/// in Links order. Work is linear in cases, records, ordinal bytes examined, and
/// bytes examined during identity comparisons. Working space is linear in cases.
pub(super) fn admit<'a>(
    links: &Links<'a>,
    buckets: &[Bucket<'a, '_>],
) -> Result<(), Diagnostic<'a>> {
    assert_eq!(links.identities.len(), buckets.len(), "case bucket count");
    for (identity, bucket) in links.identities.iter().zip(buckets) {
        assert_eq!(*identity, bucket.identity, "case bucket identity");
    }

    let mut boundaries = vec![None::<usize>; buckets.len()];
    let mut pending = Vec::new();
    for start in 0..buckets.len() {
        let mut current = start;
        // Ancestry admission already established valid links and no cycles.
        while boundaries[current].is_none() {
            pending.push(current);
            let Some(parent) = links.parents[current] else {
                break;
            };
            current = parent.target;
        }

        while let Some(index) = pending.pop() {
            let mut boundary = links.parents[index].map_or(0, |parent| {
                boundaries[parent.target].expect("the parent prefix is complete")
            });
            let bucket = &buckets[index];
            for record in bucket.records {
                let Kind::Numbered { ordinal, .. } = &record.kind else {
                    continue;
                };
                let expected = boundary
                    .checked_add(1)
                    .expect("addressable ordinal successor");
                let issue = if ordinal.raw.len() > 1 && ordinal.raw.starts_with('0') {
                    Issue::PaddedOutsideAdmission
                } else if ordinal.raw.parse::<usize>() != Ok(expected) {
                    // A digit token larger than usize cannot match this successor.
                    Issue::SequenceMismatch { expected }
                } else {
                    boundary = expected;
                    continue;
                };
                return Err(Diagnostic {
                    identity: bucket.identity,
                    line: record.scanned.line,
                    column: ordinal.token.column(),
                    raw: ordinal.raw,
                    issue,
                });
            }
            boundaries[index] = Some(boundary);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite::gt10::{Kind as DirectiveKind, Payload, lex, parse, record};

    const STEP: &str = "- ImageMergeOurs repo=r ref=b other=c author=a";

    struct FileInput<'a> {
        file: &'a str,
        source: &'a str,
        cases: &'a [ScriptCase<'a>],
    }

    struct ScriptCase<'a> {
        id: &'a str,
        from: &'a str,
        parent: Option<usize>,
        first_head: usize,
        heads: &'a [&'a str],
        policy: Option<&'a str>,
    }

    fn case<'a>(
        id: &'a str,
        from: &'a str,
        parent: Option<usize>,
        first_head: usize,
        heads: &'a [&'a str],
    ) -> ScriptCase<'a> {
        ScriptCase {
            id,
            from,
            parent,
            first_head,
            heads,
            policy: None,
        }
    }

    fn check(inputs: &[FileInput<'_>], expected: Result<(), Diagnostic<'_>>) {
        let framed: Vec<_> = inputs
            .iter()
            .map(|input| (input.file, parse(input.source.as_bytes()).unwrap()))
            .collect();
        let selection: Vec<_> = framed
            .iter()
            .map(|(file, frames)| (*file, frames))
            .collect();
        let links = super::super::admit(&selection).unwrap();

        let mut identities = Vec::new();
        let mut expected_parents = Vec::new();
        let mut scans_by_case = Vec::new();
        let mut expected_cases = Vec::new();
        for (input, (_, frames)) in inputs.iter().zip(&framed) {
            assert_eq!(frames.cases.len(), input.cases.len(), "{}", input.file);
            for (framed_case, script_case) in frames.cases.iter().zip(input.cases) {
                let identity = CaseIdentity {
                    file: input.file,
                    id: framed_case.id,
                };
                assert_eq!(identity.id, script_case.id);
                identities.push(identity);
                let from_line =
                    script_case.first_head - 2 - usize::from(script_case.policy.is_some());
                assert_eq!(framed_case.line, from_line - 1);
                expected_parents.push(
                    script_case
                        .parent
                        .map(|index| (index, from_line, script_case.from)),
                );

                let (from, script) = match (framed_case.directives.as_slice(), script_case.policy) {
                    ([from, script], None) => (from, script),
                    ([from, policy, script], Some(raw)) => {
                        assert_eq!(policy.kind, DirectiveKind::Policy);
                        assert_eq!(policy.line, from_line + 1);
                        assert_eq!(policy.payload, Payload::Inline(raw));
                        (from, script)
                    }
                    (directives, _) => {
                        panic!("unexpected directives for {identity:?}: {directives:?}")
                    }
                };
                assert_eq!(from.kind, DirectiveKind::From);
                assert_eq!(from.line, from_line);
                assert_eq!(from.payload, Payload::Inline(script_case.from));
                assert_eq!(script.kind, DirectiveKind::Script);
                assert_eq!(script.line, script_case.first_head - 1);
                let Payload::Block(rows) = &script.payload else {
                    panic!("expected Script block for {identity:?}");
                };
                assert_eq!(rows.len(), script_case.heads.len());
                let scans = rows
                    .iter()
                    .zip(script_case.heads)
                    .enumerate()
                    .map(|(offset, (row, &head))| {
                        assert_eq!(row.line, script_case.first_head + offset);
                        if head == "-" {
                            assert_eq!(row.text, STEP);
                        } else {
                            assert_eq!(row.text, format!("{head} Opaque"));
                        }
                        lex::scan(row).unwrap()
                    })
                    .collect::<Vec<_>>();
                scans_by_case.push(scans);
                expected_cases.push(script_case);
            }
        }
        assert_eq!(links.identities, identities);
        assert_eq!(
            links
                .parents
                .iter()
                .map(|parent| parent.map(|parent| (parent.target, parent.line, parent.raw)))
                .collect::<Vec<_>>(),
            expected_parents
        );

        let records_by_case: Vec<Vec<_>> = scans_by_case
            .iter()
            .zip(expected_cases)
            .map(|(scans, script_case)| {
                scans
                    .iter()
                    .zip(script_case.heads)
                    .enumerate()
                    .map(|(offset, (scanned, &head))| {
                        let shaped = record::parse(scanned).unwrap();
                        assert!(std::ptr::eq(shaped.scanned, scanned));
                        assert_eq!(shaped.scanned.line, script_case.first_head + offset);
                        check_head(&shaped, head);
                        shaped
                    })
                    .collect()
            })
            .collect();

        let views: Vec<Vec<_>> = records_by_case
            .iter()
            .map(|records| records.iter().collect())
            .collect();
        let buckets: Vec<_> = identities
            .iter()
            .zip(&views)
            .map(|(&identity, records)| Bucket { identity, records })
            .collect();
        assert_eq!(admit(&links, &buckets), expected);
    }

    fn check_head(shaped: &record::Record<'_>, head: &str) {
        use record::{Kind, StepFieldKind};

        match (&shaped.kind, head) {
            (
                Kind::Numbered {
                    ordinal,
                    command,
                    mutation_name,
                    fields,
                    capture,
                },
                digits,
            ) if digits != "-" => {
                let width = digits.len();
                check_cell(*ordinal, digits, 0, None);
                check_cell(*command, "Opaque", width + 1, None);
                assert!(mutation_name.is_none());
                assert!(fields.is_empty());
                assert!(capture.is_none());
            }
            (
                Kind::Step {
                    marker,
                    name,
                    kind,
                    fields,
                },
                "-",
            ) => {
                check_cell(*marker, "-", 0, None);
                check_cell(*name, "ImageMergeOurs", 2, None);
                assert_eq!(*kind, record::StepKind::ImageMergeOurs);
                let expected = [
                    ("repo=r", 17, 4, StepFieldKind::Repo, "r"),
                    ("ref=b", 24, 3, StepFieldKind::Ref, "b"),
                    ("other=c", 30, 5, StepFieldKind::Other, "c"),
                    ("author=a", 38, 6, StepFieldKind::Author, "a"),
                ];
                assert_eq!(fields.len(), expected.len());
                for (field, (raw, start, assignment, kind, value)) in fields.iter().zip(expected) {
                    check_cell(field.cell, raw, start, Some(assignment));
                    assert_eq!(field.kind, kind);
                    assert_eq!(field.value, Some(value));
                }
            }
            (kind, _) => panic!("expected head {head:?}, observed {kind:?}"),
        }
    }

    fn check_cell(cell: record::Cell<'_>, raw: &str, start: usize, assignment: Option<usize>) {
        assert_eq!(cell.raw, raw);
        assert_eq!(cell.token.span, start..start + raw.len());
        assert_eq!(cell.token.column(), start + 1);
        assert_eq!(cell.token.assignment_offset, assignment);
    }

    fn mismatch(expected: usize) -> Issue {
        Issue::SequenceMismatch { expected }
    }

    fn rejection<'a>(
        file: &'a str,
        id: &'a str,
        line: usize,
        raw: &'a str,
        issue: Issue,
    ) -> Result<(), Diagnostic<'a>> {
        Err(Diagnostic {
            identity: CaseIdentity { file, id },
            line,
            column: 1,
            raw,
            issue,
        })
    }

    fn solo(heads: &[&str], expected: Result<(), Diagnostic<'_>>) {
        let mut source = String::from("%% case root\n%% from -\n%% script\n");
        for &head in heads {
            if head == "-" {
                source.push_str(STEP);
            } else {
                source.push_str(head);
                source.push_str(" Opaque");
            }
            source.push('\n');
        }
        source.push_str("%% end\n");
        check(
            &[FileInput {
                file: "solo.g",
                source: &source,
                cases: &[case("root", "-", None, 4, heads)],
            }],
            expected,
        );
    }

    #[test]
    fn rejects_noninitial_root_ordinals() {
        for raw in ["0", "2", "9999999999999999999999999999999999999999"] {
            solo(&[raw], rejection("solo.g", "root", 4, raw, mismatch(1)));
        }
        solo(&["1"], Ok(()));
    }

    #[test]
    fn rejects_noncontiguous_case_ordinals() {
        for (heads, line, raw, expected) in [
            (&["1", "3"][..], 5, "3", 2),
            (&["1", "1"][..], 5, "1", 2),
            (&["1", "2", "1"][..], 6, "1", 3),
            (&["1", "-", "3"][..], 6, "3", 2),
        ] {
            solo(
                heads,
                rejection("solo.g", "root", line, raw, mismatch(expected)),
            );
        }
        solo(&["1", "-", "2"], Ok(()));
    }

    #[test]
    fn admits_completed_prefixes_for_forward_siblings() {
        let archive = format!(
            "%% case bridge\n%% from root\n%% policy opaque\n%% script\n{STEP}\n%% end\n\
             %% case root\n%% from -\n%% script\n1 Opaque\n{STEP}\n2 Opaque\n%% end\n"
        );
        for (raw, expected) in [
            ("3", Ok(())),
            ("4", rejection("work.g", "right", 9, "4", mismatch(3))),
        ] {
            let work = format!(
                "%% case left\n%% from archive.g:bridge\n%% script\n3 Opaque\n%% end\n\
                 %% case right\n%% from archive.g:bridge\n%% script\n{raw} Opaque\n%% end\n\
                 %% case bridge\n%% from -\n%% script\n1 Opaque\n%% end\n"
            );
            check(
                &[
                    FileInput {
                        file: "work.g",
                        source: &work,
                        cases: &[
                            case("left", "archive.g:bridge", Some(3), 4, &["3"]),
                            case("right", "archive.g:bridge", Some(3), 9, &[raw]),
                            case("bridge", "-", None, 14, &["1"]),
                        ],
                    },
                    FileInput {
                        file: "archive.g",
                        source: &archive,
                        cases: &[
                            ScriptCase {
                                policy: Some("opaque"),
                                ..case("bridge", "root", Some(4), 5, &["-"])
                            },
                            case("root", "-", None, 10, &["1", "-", "2"]),
                        ],
                    },
                ],
                expected,
            );
        }
    }

    #[test]
    fn attributes_continuation_errors_to_physical_records() {
        for (child, second_ancestor, expected) in [
            ("1", "2", rejection("work.g", "same", 4, "1", mismatch(3))),
            (
                "3",
                "3",
                rejection("archive.g", "same", 6, "3", mismatch(2)),
            ),
            ("3", "2", Ok(())),
        ] {
            let work = format!(
                "%% case same\n%% from archive.g:same\n%% script\n{child} Opaque\n%% end\n"
            );
            let archive = format!(
                "# synthetic header\n%% case same\n%% from -\n%% script\n\
                 1 Opaque\n{second_ancestor} Opaque\n%% end\n"
            );
            check(
                &[
                    FileInput {
                        file: "work.g",
                        source: &work,
                        cases: &[case("same", "archive.g:same", Some(1), 4, &[child])],
                    },
                    FileInput {
                        file: "archive.g",
                        source: &archive,
                        cases: &[case("same", "-", None, 5, &["1", second_ancestor])],
                    },
                ],
                expected,
            );
        }
    }

    #[test]
    fn reports_padded_ordinal_outside_admission() {
        for raw in ["01", "00"] {
            solo(
                &[raw],
                rejection("solo.g", "root", 4, raw, Issue::PaddedOutsideAdmission),
            );
        }
        solo(&["1"], Ok(()));
        solo(&["0"], rejection("solo.g", "root", 4, "0", mismatch(1)));
    }
}
