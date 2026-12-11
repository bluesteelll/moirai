//! Admission of explicit continuations within an ordered selection of framed files.

mod bindings;
mod ordinal;

use std::collections::{BTreeMap, BTreeSet};

use super::{CaseFrame, Directive, Frames, Kind, Payload, is_case_id};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct CaseIdentity<'a> {
    file: &'a str,
    id: &'a str,
}

#[derive(Debug, Eq, PartialEq)]
struct Reference<'a> {
    source: CaseIdentity<'a>,
    line: usize,
    raw: &'a str,
    target: CaseIdentity<'a>,
}

#[derive(Debug, Eq, PartialEq)]
enum AdmissionIssue<'a> {
    OutsideSubset {
        source: CaseIdentity<'a>,
        line: usize,
        raw: Option<&'a str>,
    },
    MalformedTarget(Reference<'a>),
    DanglingTarget(Reference<'a>),
    Cycle(Reference<'a>),
}

#[derive(Clone, Copy, Debug)]
struct Parent<'a> {
    target: usize,
    line: usize,
    raw: &'a str,
}

#[derive(Debug)]
struct Links<'a> {
    // Each index carries one file/case identity in selection order.
    identities: Vec<CaseIdentity<'a>>,
    parents: Vec<Option<Parent<'a>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Visit {
    Unseen,
    Visiting,
    Resolved,
}

// File keys are distinct caller-supplied identities within one directory scope.
fn admit<'a>(files: &[(&'a str, &Frames<'a>)]) -> Result<Links<'a>, AdmissionIssue<'a>> {
    let file_keys: BTreeSet<_> = files.iter().map(|(key, _)| *key).collect();
    let mut identities = Vec::new();
    let mut case_index = BTreeMap::new();
    for &(file, frames) in files {
        for case in &frames.cases {
            let identity = CaseIdentity { file, id: case.id };
            case_index.insert(identity, identities.len());
            identities.push(identity);
        }
    }

    let mut parents = Vec::with_capacity(identities.len());
    for &(file, frames) in files {
        for case in &frames.cases {
            let source = CaseIdentity { file, id: case.id };
            parents.push(resolve(source, case, &file_keys, &case_index)?);
        }
    }

    let links = Links {
        identities,
        parents,
    };
    links.check_cycles()?;
    Ok(links)
}

fn resolve<'a>(
    source: CaseIdentity<'a>,
    case: &CaseFrame<'a>,
    file_keys: &BTreeSet<&'a str>,
    case_index: &BTreeMap<CaseIdentity<'a>, usize>,
) -> Result<Option<Parent<'a>>, AdmissionIssue<'a>> {
    let Some((line, raw)) = case
        .directives
        .iter()
        .find_map(|directive| match directive {
            Directive {
                kind: Kind::From,
                line,
                payload: Payload::Inline(raw),
            } => Some((*line, *raw)),
            _ => None,
        })
    else {
        return Err(AdmissionIssue::OutsideSubset {
            source,
            line: case.line,
            raw: None,
        });
    };

    let outside = || AdmissionIssue::OutsideSubset {
        source,
        line,
        raw: Some(raw),
    };
    if raw
        .bytes()
        .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
    {
        return Err(outside());
    }
    if raw == "-" {
        return Ok(None);
    }

    let target = match raw.split_once(':') {
        Some((file, id))
            if !file.is_empty()
                && !id.is_empty()
                && !id.contains(':')
                && file != source.file
                && file_keys.contains(file) =>
        {
            CaseIdentity { file, id }
        }
        Some(_) => return Err(outside()),
        None => CaseIdentity {
            file: source.file,
            id: raw,
        },
    };
    let reference = Reference {
        source,
        line,
        raw,
        target,
    };
    if !is_case_id(target.id) {
        return Err(AdmissionIssue::MalformedTarget(reference));
    }
    let target = *case_index
        .get(&target)
        .ok_or(AdmissionIssue::DanglingTarget(reference))?;
    Ok(Some(Parent { target, line, raw }))
}

impl<'a> Links<'a> {
    fn check_cycles(&self) -> Result<(), AdmissionIssue<'a>> {
        let mut states = vec![Visit::Unseen; self.parents.len()];
        let mut walk = Vec::new();
        for start in 0..self.parents.len() {
            let mut current = start;
            while states[current] == Visit::Unseen {
                states[current] = Visit::Visiting;
                walk.push(current);

                let Some(parent) = self.parents[current] else {
                    break;
                };
                if states[parent.target] == Visit::Visiting {
                    return Err(AdmissionIssue::Cycle(Reference {
                        source: self.identities[current],
                        line: parent.line,
                        raw: parent.raw,
                        target: self.identities[parent.target],
                    }));
                }
                current = parent.target;
            }
            for index in walk.drain(..) {
                states[index] = Visit::Resolved;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite::gt10::{LocatedLine, parse};

    type ExpectedFrom<'a> = (&'a str, usize, &'a str);
    type Input<'a> = (&'a str, &'a [u8], &'a [ExpectedFrom<'a>]);

    fn checked_frames<'a>(inputs: &[Input<'a>]) -> Vec<(&'a str, Frames<'a>)> {
        inputs
            .iter()
            .map(|&(file, bytes, expected)| {
                let frames = parse(bytes).unwrap();
                assert_eq!(frames.cases.len(), expected.len(), "file {file}");
                for (case, &(id, line, raw)) in frames.cases.iter().zip(expected) {
                    assert_eq!(case.id, id, "file {file}");
                    assert_eq!(
                        case.directives,
                        [Directive {
                            kind: Kind::From,
                            line,
                            payload: Payload::Inline(raw),
                        }],
                        "file {file}, case {id}",
                    );
                }
                (file, frames)
            })
            .collect()
    }

    fn assert_rejected(
        observed: Result<impl std::fmt::Debug, AdmissionIssue<'_>>,
        expected: AdmissionIssue<'_>,
    ) {
        assert!(
            matches!(&observed, Err(issue) if issue == &expected),
            "expected {expected:?}; observed {observed:?}"
        );
    }

    fn selected<'a, 'frames>(
        framed: &'frames [(&'a str, Frames<'a>)],
    ) -> Vec<(&'a str, &'frames Frames<'a>)> {
        framed
            .iter()
            .map(|(file, frames)| (*file, frames))
            .collect()
    }

    fn rejects(inputs: &[Input<'_>], expected: AdmissionIssue<'_>) {
        let framed = checked_frames(inputs);
        assert_rejected(admit(&selected(&framed)), expected);
    }

    fn reference<'a>(
        source_file: &'a str,
        source_id: &'a str,
        line: usize,
        raw: &'a str,
        target_file: &'a str,
        target_id: &'a str,
    ) -> Reference<'a> {
        Reference {
            source: CaseIdentity {
                file: source_file,
                id: source_id,
            },
            line,
            raw,
            target: CaseIdentity {
                file: target_file,
                id: target_id,
            },
        }
    }

    const ARCHIVE_ROOT: Input<'_> = (
        "archive.g",
        b"%% case anchor-a\n%% from -\n%% end\n",
        &[("anchor-a", 2, "-")],
    );

    #[test]
    fn rejects_malformed_qualified_target_id() {
        rejects(
            &[
                (
                    "writer.g",
                    b"%% case note-a\n%% from archive.g:Bad\n%% end\n",
                    &[("note-a", 2, "archive.g:Bad")],
                ),
                ARCHIVE_ROOT,
            ],
            AdmissionIssue::MalformedTarget(reference(
                "writer.g",
                "note-a",
                2,
                "archive.g:Bad",
                "archive.g",
                "Bad",
            )),
        );
    }

    #[test]
    fn rejects_dangling_local_target() {
        rejects(
            &[(
                "writer.g",
                b"%% case note-a\n%% from absent-a\n%% end\n",
                &[("note-a", 2, "absent-a")],
            )],
            AdmissionIssue::DanglingTarget(reference(
                "writer.g", "note-a", 2, "absent-a", "writer.g", "absent-a",
            )),
        );
    }

    #[test]
    fn rejects_dangling_selected_qualified_target() {
        rejects(
            &[
                (
                    "writer.g",
                    b"%% case note-a\n%% from archive.g:absent-a\n%% end\n",
                    &[("note-a", 2, "archive.g:absent-a")],
                ),
                ARCHIVE_ROOT,
            ],
            AdmissionIssue::DanglingTarget(reference(
                "writer.g",
                "note-a",
                2,
                "archive.g:absent-a",
                "archive.g",
                "absent-a",
            )),
        );
    }

    #[test]
    fn rejects_self_cycle() {
        rejects(
            &[(
                "writer.g",
                b"%% case note-a\n%% from note-a\n%% end\n",
                &[("note-a", 2, "note-a")],
            )],
            AdmissionIssue::Cycle(reference(
                "writer.g", "note-a", 2, "note-a", "writer.g", "note-a",
            )),
        );
    }

    #[test]
    fn rejects_disconnected_cross_file_cycle() {
        rejects(
            &[
                (
                    "cover.g",
                    b"# synthetic header\n%% case cover-a\n%% from -\n%% end\n",
                    &[("cover-a", 3, "-")],
                ),
                (
                    "writer.g",
                    b"%% case note-a\n%% from archive.g:anchor-a\n%% end\n",
                    &[("note-a", 2, "archive.g:anchor-a")],
                ),
                (
                    "archive.g",
                    b"# synthetic header\n%% case anchor-a\n%% from writer.g:note-a\n%% end\n",
                    &[("anchor-a", 3, "writer.g:note-a")],
                ),
            ],
            AdmissionIssue::Cycle(reference(
                "archive.g",
                "anchor-a",
                3,
                "writer.g:note-a",
                "writer.g",
                "note-a",
            )),
        );
    }

    #[test]
    fn admits_explicit_roots_and_siblings_with_exact_target_identity() {
        let framed = checked_frames(&[
            (
                "writer.g",
                b"# synthetic header\n\
                  %% case note-a\n%% from archive.g:anchor-a\n%% end\n\
                  %% case note-b\n%% from archive.g:anchor-a\n%% end\n\
                  %% case note-c\n%% from anchor-a\n%% end\n\
                  %% case anchor-a\n%% from -\n%% end\n",
                &[
                    ("note-a", 3, "archive.g:anchor-a"),
                    ("note-b", 6, "archive.g:anchor-a"),
                    ("note-c", 9, "anchor-a"),
                    ("anchor-a", 12, "-"),
                ],
            ),
            ARCHIVE_ROOT,
        ]);
        assert_eq!(
            framed[0].1.comments,
            [LocatedLine {
                line: 1,
                text: "# synthetic header",
            }],
        );

        let links = admit(&selected(&framed)).unwrap();
        for (index, (id, parent_file)) in [
            ("note-a", "archive.g"),
            ("note-b", "archive.g"),
            ("note-c", "writer.g"),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                links.identities[index],
                CaseIdentity {
                    file: "writer.g",
                    id
                }
            );
            let parent = links.parents[index].unwrap();
            assert_eq!(
                links.identities[parent.target],
                CaseIdentity {
                    file: parent_file,
                    id: "anchor-a"
                },
            );
        }
        assert!(links.parents[3].is_none());
        assert!(links.parents[4].is_none());
    }

    #[test]
    fn preserves_unresolved_explicit_spelling_and_absence() {
        let source = CaseIdentity {
            file: "writer.g",
            id: "note-a",
        };
        let whitespace = checked_frames(&[(
            "writer.g",
            b"%% case note-a\n%% from - \n%% end\n",
            &[("note-a", 2, "- ")],
        )]);
        assert_rejected(
            admit(&selected(&whitespace)),
            AdmissionIssue::OutsideSubset {
                source,
                line: 2,
                raw: Some("- "),
            },
        );

        let ambiguous = checked_frames(&[
            (
                "writer.g",
                b"%% case note-a\n%% from archive.g:anchor-a:tail\n%% end\n",
                &[("note-a", 2, "archive.g:anchor-a:tail")],
            ),
            ARCHIVE_ROOT,
        ]);
        assert_rejected(
            admit(&selected(&ambiguous)),
            AdmissionIssue::OutsideSubset {
                source,
                line: 2,
                raw: Some("archive.g:anchor-a:tail"),
            },
        );

        let absent = parse(b"%% case note-a\n%% end\n").unwrap();
        assert_eq!(
            absent.cases,
            [CaseFrame {
                id: "note-a",
                line: 1,
                directives: Vec::new()
            }],
        );
        assert_rejected(
            admit(&[("writer.g", &absent)]),
            AdmissionIssue::OutsideSubset {
                source,
                line: 1,
                raw: None,
            },
        );
    }
}
