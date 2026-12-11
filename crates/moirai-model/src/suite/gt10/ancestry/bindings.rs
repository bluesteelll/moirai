//! Declaration-site preflight for selected, framed, and grouped GT10 cases.

use std::collections::{HashMap, hash_map::Entry};

use super::{CaseIdentity, Links};
use crate::suite::gt10::{
    CaseFrame, Kind as DirectiveKind, Payload,
    record::{self, is_canonical_name},
    script::GroupedRecord,
};

const BIND_LABEL_COLUMN: usize = "%% bind ".len() + 1;

pub(super) struct Bucket<'source, 'view> {
    pub(super) file: &'source str,
    pub(super) frame: &'view CaseFrame<'source>,
    pub(super) groups: &'view [GroupedRecord<'view>],
}

impl<'source> Bucket<'source, '_> {
    fn identity(&self) -> CaseIdentity<'source> {
        CaseIdentity {
            file: self.file,
            id: self.frame.id,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind<'a> {
    Bind { expected: &'a str },
    Capture,
    Create,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Declaration<'a> {
    pub(super) name: &'a str,
    pub(super) kind: Kind<'a>,
    pub(super) line: usize,
    pub(super) column: usize,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct CaseDeclarations<'a> {
    pub(super) identity: CaseIdentity<'a>,
    pub(super) declarations: Vec<Declaration<'a>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Site<'a> {
    pub(super) identity: CaseIdentity<'a>,
    pub(super) declaration: Declaration<'a>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Diagnostic<'a> {
    Shape {
        identity: CaseIdentity<'a>,
        line: usize,
        column: usize,
        issue: ShapeIssue<'a>,
    },
    Duplicate {
        repeated: Site<'a>,
        first: Box<Site<'a>>,
    },
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum ShapeIssue<'a> {
    OutsideBindSpelling {
        payload: &'a str,
    },
    InvalidBindAmount {
        amount: &'a str,
    },
    OutsideCreateBindingSpelling {
        value: &'a str,
    },
    InvalidLabel {
        label: &'a str,
    },
    UnsupportedCaptureOwner {
        command: &'a str,
        mutation: Option<&'a str>,
    },
}

/// Preflight syntax and ancestry uniqueness, retaining declaration order in each case.
/// The caller supplies complete grouped views of the framed Scripts in Links order.
pub(super) fn admit<'view>(
    links: &Links<'_>,
    buckets: &[Bucket<'_, 'view>],
) -> Result<Vec<CaseDeclarations<'view>>, Diagnostic<'view>> {
    assert_eq!(links.identities.len(), buckets.len(), "case bucket count");
    for (identity, bucket) in links.identities.iter().zip(buckets) {
        assert_eq!(*identity, bucket.identity(), "case bucket identity");
    }

    let cases: Vec<_> = buckets.iter().map(collect_case).collect::<Result<_, _>>()?;
    check_unique(links, &cases)?;
    Ok(cases)
}

fn collect_case<'view>(
    bucket: &Bucket<'_, 'view>,
) -> Result<CaseDeclarations<'view>, Diagnostic<'view>> {
    let identity = bucket.identity();
    let mut declarations = Vec::new();
    for directive in &bucket.frame.directives {
        match (directive.kind, &directive.payload) {
            (DirectiveKind::Bind, Payload::Inline(payload)) => {
                declarations.push(bind_declaration(identity, directive.line, payload)?);
            }
            (DirectiveKind::Script, Payload::Block(_)) => {
                for group in bucket.groups {
                    collect_group(identity, group, &mut declarations)?;
                }
            }
            _ => {}
        }
    }
    Ok(CaseDeclarations {
        identity,
        declarations,
    })
}

fn bind_declaration<'a>(
    identity: CaseIdentity<'a>,
    line: usize,
    payload: &'a str,
) -> Result<Declaration<'a>, Diagnostic<'a>> {
    let outside = || Diagnostic::Shape {
        identity,
        line,
        column: BIND_LABEL_COLUMN,
        issue: ShapeIssue::OutsideBindSpelling { payload },
    };
    let (name, amount) = payload.split_once(' ').ok_or_else(outside)?;
    if name.is_empty()
        || name.bytes().any(|byte| byte.is_ascii_whitespace())
        || amount
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_whitespace)
    {
        return Err(outside());
    }
    if !is_canonical_name(name) {
        return Err(Diagnostic::Shape {
            identity,
            line,
            column: BIND_LABEL_COLUMN,
            issue: ShapeIssue::InvalidLabel { label: name },
        });
    }
    if !amount.strip_prefix('#').is_some_and(|digits| {
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    }) {
        return Err(Diagnostic::Shape {
            identity,
            line,
            column: BIND_LABEL_COLUMN + name.len() + 1,
            issue: ShapeIssue::InvalidBindAmount { amount },
        });
    }

    Ok(Declaration {
        name,
        kind: Kind::Bind { expected: amount },
        line,
        column: BIND_LABEL_COLUMN,
    })
}

fn collect_group<'a>(
    identity: CaseIdentity<'a>,
    group: &GroupedRecord<'a>,
    declarations: &mut Vec<Declaration<'a>>,
) -> Result<(), Diagnostic<'a>> {
    let record::Kind::Numbered {
        command,
        mutation_name,
        capture,
        ..
    } = &group.head.kind
    else {
        return Ok(());
    };

    if let Some(capture) = capture {
        let mutation = mutation_name.map(|name| name.raw);
        if !matches!(
            (command.raw, mutation),
            ("LaneOpen" | "RunOpen" | "LinkFile", _)
                | ("Mutation", Some("tx.add" | "tx.remember" | "tx.answer"))
        ) {
            return Err(Diagnostic::Shape {
                identity,
                line: group.head.scanned.line,
                column: capture.arrow.token.column(),
                issue: ShapeIssue::UnsupportedCaptureOwner {
                    command: command.raw,
                    mutation,
                },
            });
        }
        declarations.push(Declaration {
            name: capture.label.raw,
            kind: Kind::Capture,
            line: group.head.scanned.line,
            column: capture.label.token.column(),
        });
    }

    // Grouping already admits statement children only under Tx and Apply.
    for statement in &group.statements {
        if statement.operation.raw != "create" {
            continue;
        }
        let Some(field) = statement.fields.iter().find(|field| field.key == "as") else {
            continue;
        };
        let value = field.value;
        let token = field.cell.token;
        let column = token.column() + token.assignment_offset.expect("typed assignment") + 1;
        let line = statement.scanned.line;
        let shape_issue = if value.starts_with(['"', '[', '{']) || value.contains('$') {
            Some(ShapeIssue::OutsideCreateBindingSpelling { value })
        } else if !is_canonical_name(value) {
            Some(ShapeIssue::InvalidLabel { label: value })
        } else {
            None
        };
        if let Some(issue) = shape_issue {
            return Err(Diagnostic::Shape {
                identity,
                line,
                column,
                issue,
            });
        }
        declarations.push(Declaration {
            name: value,
            kind: Kind::Create,
            line,
            column,
        });
    }
    Ok(())
}

enum Visit {
    Enter(usize),
    Exit(usize),
}

fn check_unique<'a>(
    links: &Links<'_>,
    cases: &[CaseDeclarations<'a>],
) -> Result<(), Diagnostic<'a>> {
    let mut children = vec![Vec::new(); cases.len()];
    let mut roots = Vec::new();
    for (index, parent) in links.parents.iter().enumerate() {
        if let Some(parent) = parent {
            children[parent.target].push(index);
        } else {
            roots.push(index);
        }
    }

    let mut visits: Vec<_> = roots.into_iter().rev().map(Visit::Enter).collect();
    let mut active = HashMap::new();
    while let Some(visit) = visits.pop() {
        match visit {
            Visit::Enter(index) => {
                let case = &cases[index];
                for &declaration in &case.declarations {
                    let site = Site {
                        identity: case.identity,
                        declaration,
                    };
                    match active.entry(declaration.name) {
                        Entry::Occupied(owner) => {
                            return Err(Diagnostic::Duplicate {
                                repeated: site,
                                first: Box::new(*owner.get()),
                            });
                        }
                        Entry::Vacant(slot) => {
                            slot.insert(site);
                        }
                    }
                }
                visits.push(Visit::Exit(index));
                visits.extend(children[index].iter().rev().copied().map(Visit::Enter));
            }
            Visit::Exit(index) => {
                for declaration in &cases[index].declarations {
                    active.remove(declaration.name);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite::gt10::{parse, script::PreparedScript};

    const ONLY: CaseIdentity<'static> = CaseIdentity {
        file: "synthetic.g",
        id: "only",
    };

    // Run each candidate against the published stages before checking bindings.
    fn check(inputs: &[(&str, &str)], verify: impl FnOnce(&Links<'_>, &[Bucket<'_, '_>])) {
        let framed: Vec<_> = inputs
            .iter()
            .map(|&(file, source)| (file, parse(source.as_bytes()).expect("frame")))
            .collect();
        let selection: Vec<_> = framed
            .iter()
            .map(|(file, frames)| (*file, frames))
            .collect();
        let links = super::super::admit(&selection).expect("Links");
        let frames: Vec<_> = selection
            .iter()
            .flat_map(|(file, frames)| frames.cases.iter().map(move |frame| (*file, frame)))
            .collect();
        let prepared: Vec<_> = frames
            .iter()
            .map(|(_, frame)| {
                frame
                    .directives
                    .iter()
                    .find_map(|directive| match directive {
                        crate::suite::gt10::Directive {
                            kind: DirectiveKind::Script,
                            payload: Payload::Block(rows),
                            ..
                        } => Some(PreparedScript::new(rows)),
                        _ => None,
                    })
            })
            .collect();
        let grouped: Vec<_> = prepared
            .iter()
            .map(|script| {
                script
                    .as_ref()
                    .map(|script| script.group().expect("grouped Script"))
                    .unwrap_or_default()
            })
            .collect();
        let buckets: Vec<_> = frames
            .iter()
            .zip(&grouped)
            .map(|(&(file, frame), groups)| Bucket {
                file,
                frame,
                groups,
            })
            .collect();

        let heads: Vec<Vec<_>> = buckets
            .iter()
            .map(|bucket| bucket.groups.iter().map(|group| &group.head).collect())
            .collect();
        let ordinal_buckets: Vec<_> = buckets
            .iter()
            .zip(&heads)
            .map(|(bucket, records)| super::super::ordinal::Bucket {
                identity: bucket.identity(),
                records,
            })
            .collect();
        assert_eq!(
            super::super::ordinal::admit(&links, &ordinal_buckets),
            Ok(())
        );
        verify(&links, &buckets);
    }

    fn solo(body: &str, verify: impl FnOnce(&Links<'_>, &[Bucket<'_, '_>])) {
        let source = format!("%% case only\n%% from -\n{body}%% end\n");
        check(&[(ONLY.file, &source)], verify);
    }

    fn declaration<'a>(
        name: &'a str,
        kind: Kind<'a>,
        line: usize,
        column: usize,
    ) -> Declaration<'a> {
        Declaration {
            name,
            kind,
            line,
            column,
        }
    }

    fn site<'a>(file: &'a str, id: &'a str, declaration: Declaration<'a>) -> Site<'a> {
        Site {
            identity: CaseIdentity { file, id },
            declaration,
        }
    }

    fn shape<'a>(
        identity: CaseIdentity<'a>,
        line: usize,
        column: usize,
        issue: ShapeIssue<'a>,
    ) -> Diagnostic<'a> {
        Diagnostic::Shape {
            identity,
            line,
            column,
            issue,
        }
    }

    #[test]
    fn collects_direct_declaration_sites_in_source_order() {
        let body = concat!(
            "%% bind early #0\n%% bind padded #01\n%% script\n",
            "1 LaneOpen as=ordinary => lane\n2 RunOpen note=[as=inline] => run\n3 LinkFile => file\n",
            "4 Mutation tx.add => added\n5 Mutation tx.remember => remembered\n6 Mutation tx.answer => answered\n",
            "7 Tx\n  create as=tx\n  create title=\"as=fake\"\n  update as=opaque\n",
            "8 Apply results=[as=look]\n  create as=apply\n",
            "9 Tx lq=|\n    1 RunOpen => literal\n",
            "- ImageMergeOurs repo=r ref=b other=c author=\"as=step\"\n",
            "%% bind late #18446744073709551616000000\n",
        );
        solo(body, |links, buckets| {
            assert_eq!(
                admit(links, buckets),
                Ok(vec![CaseDeclarations {
                    identity: ONLY,
                    declarations: vec![
                        declaration("early", Kind::Bind { expected: "#0" }, 3, 9),
                        declaration("padded", Kind::Bind { expected: "#01" }, 4, 9),
                        declaration("lane", Kind::Capture, 6, 27),
                        declaration("run", Kind::Capture, 7, 31),
                        declaration("file", Kind::Capture, 8, 15),
                        declaration("added", Kind::Capture, 9, 22),
                        declaration("remembered", Kind::Capture, 10, 27),
                        declaration("answered", Kind::Capture, 11, 25),
                        declaration("tx", Kind::Create, 13, 13),
                        declaration("apply", Kind::Create, 17, 13),
                        declaration(
                            "late",
                            Kind::Bind {
                                expected: "#18446744073709551616000000"
                            },
                            21,
                            9,
                        ),
                    ],
                }]),
            );
        });
    }

    #[test]
    fn rejects_create_label_spelling_outside_admission() {
        let rows = [
            ("Bad", Some(ShapeIssue::InvalidLabel { label: "Bad" })),
            (
                "\"name\"",
                Some(ShapeIssue::OutsideCreateBindingSpelling { value: "\"name\"" }),
            ),
            (
                "$name",
                Some(ShapeIssue::OutsideCreateBindingSpelling { value: "$name" }),
            ),
            (
                "[name]",
                Some(ShapeIssue::OutsideCreateBindingSpelling { value: "[name]" }),
            ),
            ("name", None),
        ];
        for (value, issue) in rows {
            let body = format!("%% script\n1 Tx\n  create as={value}\n");
            solo(&body, |links, buckets| {
                let [group] = buckets[0].groups else {
                    panic!("one numbered Tx")
                };
                assert_eq!(
                    (group.head.scanned.line, group.head.scanned.text),
                    (4, "1 Tx")
                );
                let [statement] = group.statements.as_slice() else {
                    panic!("one grouped create");
                };
                assert_eq!(statement.scanned.line, 5);
                assert_eq!(statement.operation.raw, "create");
                let [field] = statement.fields.as_slice() else {
                    panic!("one grouped field")
                };
                let end = 12 + value.len();
                assert_eq!((field.key, field.value), ("as", value));
                assert_eq!(field.cell.raw, format!("as={value}"));
                assert_eq!(field.cell.token.span, 9..end);
                assert_eq!(field.cell.token.column(), 10);
                assert_eq!(field.cell.token.assignment_offset, Some(2));
                assert_eq!(&statement.scanned.text[12..end], value);
                assert_eq!(
                    field.value.as_ptr(),
                    statement.scanned.text[12..end].as_ptr()
                );

                let expected = match issue {
                    Some(issue) => Err(shape(ONLY, 5, 13, issue)),
                    None => Ok(vec![CaseDeclarations {
                        identity: ONLY,
                        declarations: vec![declaration("name", Kind::Create, 5, 13)],
                    }]),
                };
                assert_eq!(admit(links, buckets), expected, "{value}");
            });
        }
    }

    #[test]
    fn rejects_bind_payload_outside_admission() {
        let rows = [
            ("Bad #7", 9, ShapeIssue::InvalidLabel { label: "Bad" }),
            (
                "name #x",
                14,
                ShapeIssue::InvalidBindAmount { amount: "#x" },
            ),
            ("name #", 14, ShapeIssue::InvalidBindAmount { amount: "#" }),
            (
                "name #1 tail",
                14,
                ShapeIssue::InvalidBindAmount { amount: "#1 tail" },
            ),
            (
                "name  #1",
                9,
                ShapeIssue::OutsideBindSpelling {
                    payload: "name  #1",
                },
            ),
        ];
        for (raw, column, issue) in rows {
            let body = format!("%% bind first #0\n%% bind {raw}\n");
            solo(&body, |links, buckets| {
                let [_, first, second] = buckets[0].frame.directives.as_slice() else {
                    panic!("From and two Bind directives");
                };
                assert_eq!(
                    (first.kind, first.line, &first.payload),
                    (DirectiveKind::Bind, 3, &Payload::Inline("first #0"))
                );
                assert_eq!(
                    (second.kind, second.line, &second.payload),
                    (DirectiveKind::Bind, 4, &Payload::Inline(raw))
                );
                assert_eq!(
                    admit(links, buckets),
                    Err(shape(ONLY, 4, column, issue)),
                    "{raw}"
                );
            });
        }
    }

    #[test]
    fn rejects_arrows_outside_supported_declaration_owners() {
        let rows = [
            ("1 Tx ir=opaque => x", "Tx", None, 16),
            ("1 Unknown => x", "Unknown", None, 11),
            ("1 Mutation => x", "Mutation", None, 12),
            (
                "1 Mutation tx.remove => x",
                "Mutation",
                Some("tx.remove"),
                22,
            ),
            ("1 laneOpen => x", "laneOpen", None, 12),
            ("1 Mutation Tx.add => x", "Mutation", Some("Tx.add"), 19),
        ];
        for (head, command, mutation, arrow_column) in rows {
            let body = format!("%% script\n{head}\n");
            solo(&body, |links, buckets| {
                let [group] = buckets[0].groups else {
                    panic!("one grouped head")
                };
                let record::Kind::Numbered {
                    command: typed_command,
                    mutation_name,
                    capture: Some(capture),
                    ..
                } = &group.head.kind
                else {
                    panic!("one typed numbered capture");
                };
                assert_eq!(
                    (typed_command.raw, mutation_name.map(|name| name.raw)),
                    (command, mutation)
                );
                assert_eq!(
                    (group.head.scanned.line, capture.arrow.token.column()),
                    (4, arrow_column)
                );
                assert_eq!(
                    (capture.label.raw, capture.label.token.column()),
                    ("x", arrow_column + 3)
                );
                assert_eq!(
                    admit(links, buckets),
                    Err(shape(
                        ONLY,
                        4,
                        arrow_column,
                        ShapeIssue::UnsupportedCaptureOwner { command, mutation }
                    )),
                    "{head}",
                );
            });
        }
    }

    #[test]
    fn rejects_same_case_redeclarations_across_sites() {
        let binds_first = Kind::Bind { expected: "#1" };
        let rows = [
            (
                "%% bind same #1\n%% script\n1 Tx\n  create as=same\n",
                declaration("same", binds_first, 3, 9),
                declaration("same", Kind::Create, 6, 13),
            ),
            (
                "%% script\n1 Tx\n  create as=same\n2 Apply\n  create as=same\n",
                declaration("same", Kind::Create, 5, 13),
                declaration("same", Kind::Create, 7, 13),
            ),
            (
                "%% script\n1 Tx\n  create as=same\n2 RunOpen => same\n",
                declaration("same", Kind::Create, 5, 13),
                declaration("same", Kind::Capture, 6, 14),
            ),
            (
                "%% script\n1 LaneOpen => same\n%% bind same #1\n",
                declaration("same", Kind::Capture, 4, 15),
                declaration("same", binds_first, 5, 9),
            ),
            (
                "%% bind same #1\n%% bind same #2\n",
                declaration("same", binds_first, 3, 9),
                declaration("same", Kind::Bind { expected: "#2" }, 4, 9),
            ),
        ];
        for (body, first, repeated) in rows {
            solo(body, |links, buckets| {
                assert_eq!(
                    admit(links, buckets),
                    Err(Diagnostic::Duplicate {
                        repeated: Site {
                            identity: ONLY,
                            declaration: repeated
                        },
                        first: Box::new(Site {
                            identity: ONLY,
                            declaration: first
                        }),
                    }),
                    "{body}",
                );
            });
        }
    }

    #[test]
    fn rejects_ancestor_redeclarations_across_files_and_empty_cases() {
        let writer =
            "%% case leaf\n%% from archive.g:empty\n%% script\n2 RunOpen => shared\n%% end\n";
        let archive = concat!(
            "%% case empty\n%% from root\n%% end\n",
            "%% case root\n%% from -\n%% script\n1 Tx\n  create as=shared\n%% end\n",
        );
        check(
            &[("writer.g", writer), ("archive.g", archive)],
            |links, buckets| {
                assert_eq!(
                    links
                        .parents
                        .iter()
                        .map(|parent| parent.map(|parent| parent.target))
                        .collect::<Vec<_>>(),
                    [Some(1), Some(2), None],
                );
                assert_eq!(
                    buckets[1].identity(),
                    CaseIdentity {
                        file: "archive.g",
                        id: "empty"
                    }
                );
                assert!(buckets[1].groups.is_empty());
                assert_eq!(
                    admit(links, buckets),
                    Err(Diagnostic::Duplicate {
                        repeated: site(
                            "writer.g",
                            "leaf",
                            declaration("shared", Kind::Capture, 4, 14)
                        ),
                        first: Box::new(site(
                            "archive.g",
                            "root",
                            declaration("shared", Kind::Create, 8, 13)
                        )),
                    }),
                );
            },
        );
    }

    #[test]
    fn admits_reused_names_in_independent_roots_and_siblings() {
        let children = concat!(
            "%% case twin\n%% from archive.g:base\n%% script\n2 RunOpen => reuse\n%% end\n",
            "%% case grand\n%% from twin\n%% script\n3 Tx\n  create as=grand\n%% end\n",
            "%% case sibling\n%% from archive.g:base\n%% script\n2 LinkFile => reuse\n%% end\n",
        );
        let root =
            "%% case base\n%% from -\n%% bind parent #1\n%% script\n1 LaneOpen => anchor\n%% end\n";
        let other = "%% case twin\n%% from -\n%% script\n1 LinkFile => reuse\n%% end\n";
        check(
            &[
                ("child.g", children),
                ("archive.g", root),
                ("other.g", other),
            ],
            |links, buckets| {
                assert_eq!(
                    links
                        .parents
                        .iter()
                        .map(|parent| parent.map(|parent| parent.target))
                        .collect::<Vec<_>>(),
                    [Some(3), Some(0), Some(3), None, None],
                );
                let expected = [
                    (
                        "child.g",
                        "twin",
                        vec![declaration("reuse", Kind::Capture, 4, 14)],
                    ),
                    (
                        "child.g",
                        "grand",
                        vec![declaration("grand", Kind::Create, 10, 13)],
                    ),
                    (
                        "child.g",
                        "sibling",
                        vec![declaration("reuse", Kind::Capture, 15, 15)],
                    ),
                    (
                        "archive.g",
                        "base",
                        vec![
                            declaration("parent", Kind::Bind { expected: "#1" }, 3, 9),
                            declaration("anchor", Kind::Capture, 5, 15),
                        ],
                    ),
                    (
                        "other.g",
                        "twin",
                        vec![declaration("reuse", Kind::Capture, 4, 15)],
                    ),
                ];
                let expected = expected
                    .into_iter()
                    .map(|(file, id, declarations)| CaseDeclarations {
                        identity: CaseIdentity { file, id },
                        declarations,
                    })
                    .collect::<Vec<_>>();
                assert_eq!(admit(links, buckets), Ok(expected));
            },
        );
    }

    #[test]
    fn rejects_misaligned_case_buckets() {
        let invalid = "%% case prior\n%% from -\n%% bind Bad #1\n%% end\n";
        let one = "%% case twin\n%% from -\n%% script\n1 RunOpen => first\n%% end\n";
        let two = "%% case twin\n%% from -\n%% script\n1 LinkFile => second\n%% end\n";
        check(
            &[("prefix.g", invalid), ("one.g", one), ("two.g", two)],
            |links, buckets| {
                // If shape checks ran before complete alignment, the prefix would fail first.
                assert_eq!(
                    admit(links, buckets),
                    Err(shape(
                        CaseIdentity {
                            file: "prefix.g",
                            id: "prior"
                        },
                        3,
                        9,
                        ShapeIssue::InvalidLabel { label: "Bad" }
                    )),
                );
                let displaced = |index: usize| {
                    let Bucket {
                        file,
                        frame,
                        groups,
                    } = buckets[index];
                    Bucket {
                        file,
                        frame,
                        groups,
                    }
                };
                for (packet, expected) in [
                    (vec![displaced(0), displaced(1)], "case bucket count"),
                    (
                        vec![displaced(0), displaced(2), displaced(1)],
                        "case bucket identity",
                    ),
                ] {
                    let panic = std::panic::catch_unwind(|| admit(links, &packet))
                        .expect_err("misaligned input is an internal contract failure");
                    let message = panic.downcast_ref::<String>().expect("assertion panic");
                    assert!(message.contains(expected), "{message}");
                }
            },
        );
    }
}
