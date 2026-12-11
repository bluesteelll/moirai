//! Two state observations from the first ordinary write in a GT10 bootstrap case.

use super::{LocatedLine, lex, record};
use crate::api::Store;
use crate::value::Nid;

#[derive(Debug, PartialEq, Eq)]
struct Diagnostic {
    line: usize,
    column: usize,
    issue: Issue,
}

#[derive(Debug, PartialEq, Eq)]
enum Issue {
    Lexical(lex::Issue),
    OutsideSlice,
    MissingMain,
    UnknownLabel,
    MissingNode,
    MissingTitle,
    TitleMismatch { expected: String, actual: String },
    RefSequenceMismatch { expected: u64, actual: u64 },
}

enum Fact<'a> {
    Title { label: &'a str, expected: &'a str },
    RefSequence(u64),
}

fn check(
    located: &LocatedLine<'_>,
    store: &Store,
    lookup: impl FnOnce(&str) -> Option<Nid>,
) -> Result<(), Diagnostic> {
    let scanned = lex::scan(located).map_err(|error| Diagnostic {
        line: error.line,
        column: error.column,
        issue: Issue::Lexical(error.issue),
    })?;
    let at = |column, issue| Diagnostic {
        line: scanned.line,
        column,
        issue,
    };
    let outside = |column| at(column, Issue::OutsideSlice);
    let [view, subject, property, operand] = scanned.tokens.as_slice() else {
        return Err(outside(
            scanned
                .tokens
                .get(4)
                .map_or(scanned.text.len() + 1, lex::Token::column),
        ));
    };
    let spelling = |token: &lex::Token| &scanned.text[token.span.clone()];
    let literal = spelling(operand);
    let fact = match spelling(view) {
        "main" => {
            let label = spelling(subject)
                .strip_prefix('$')
                .filter(|name| record::is_canonical_name(name))
                .ok_or_else(|| outside(subject.column()))?;
            if spelling(property) != "title" {
                return Err(outside(property.column()));
            }
            let expected = literal
                .strip_prefix('"')
                .and_then(|inner| inner.strip_suffix('"'))
                .filter(|inner| {
                    inner.contains(' ')
                        && inner.bytes().all(|byte| {
                            (b' '..=b'~').contains(&byte) && !matches!(byte, b'\\' | b'"')
                        })
                })
                .ok_or_else(|| outside(operand.column()))?;
            Fact::Title { label, expected }
        }
        "*" => {
            if spelling(subject) != "ref:main" {
                return Err(outside(subject.column()));
            }
            if spelling(property) != "ref_seq_next" {
                return Err(outside(property.column()));
            }
            if !literal.bytes().all(|byte| byte.is_ascii_digit())
                || (literal.starts_with('0') && literal.len() != 1)
            {
                return Err(outside(operand.column()));
            }
            Fact::RefSequence(literal.parse().map_err(|_| outside(operand.column()))?)
        }
        _ => return Err(outside(view.column())),
    };

    let main = store.dag.live("main").ok_or_else(|| {
        let column = match fact {
            Fact::Title { .. } => view.column(),
            Fact::RefSequence(_) => subject.column(),
        };
        at(column, Issue::MissingMain)
    })?;
    match fact {
        Fact::Title { label, expected } => {
            let id = lookup(label).ok_or_else(|| at(subject.column(), Issue::UnknownLabel))?;
            let state = store.dag.state_from_scratch(main.tip, &store.alloc);
            let node = state
                .nodes
                .get(&id)
                .ok_or_else(|| at(subject.column(), Issue::MissingNode))?;
            let actual = node
                .text("title")
                .ok_or_else(|| at(operand.column(), Issue::MissingTitle))?;
            if expected != actual {
                return Err(at(
                    operand.column(),
                    Issue::TitleMismatch {
                        expected: expected.to_owned(),
                        actual: actual.to_owned(),
                    },
                ));
            }
        }
        Fact::RefSequence(expected) => {
            let actual = main.ref_seq_next;
            if expected != actual {
                return Err(at(
                    operand.column(),
                    Issue::RefSequenceMismatch { expected, actual },
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Diagnostic, Issue, check};
    use crate::api::{Cmd, Ctx, Data, Outcome, Reply, Store};
    use crate::dag::RefKind;
    use crate::lq::ctx::Value as P;
    use crate::state::{Aspect, KState, KVal, Key};
    use crate::suite::gt10::{Kind, LocatedLine, Payload, lex, parse};
    use crate::tx::Stmt;
    use crate::value::Nid;

    const TITLE: &str = "Model first write note";
    const TITLE_ROW: &str = r#"main $seed_note title "Model first write note""#;
    const SEQ_ROW: &str = "* ref:main ref_seq_next 2";
    const SIDE: &str = "lane/counter-probe";

    fn invoke(store: &mut Store, cmd: &Cmd, ctx: &Ctx) -> Reply {
        let reply = store.run(cmd, ctx);
        assert_eq!(
            reply.outcome,
            Outcome::Ok,
            "native command {cmd:?}: {:?}",
            reply.error
        );
        assert_eq!(reply.exit, 0);
        reply
    }

    fn note(store: &mut Store, branch: &str, title: &str, expected_commit: u64) -> Nid {
        let reply = invoke(
            store,
            &Cmd::Tx {
                stmts: vec![Stmt::Create {
                    name: None,
                    kind: "note".into(),
                    fields: vec![("title".into(), P::Text(title.into()))],
                    body: None,
                    under: None,
                    position: None,
                    edges_out: Vec::new(),
                    edges_in: Vec::new(),
                }],
                message: String::new(),
            },
            &Ctx {
                branch: Some(branch.into()),
                ..Ctx::default()
            },
        );
        assert_eq!(reply.commit, Some(expected_commit));
        assert_eq!(
            store.dag.live(branch).expect("live write ref").tip,
            reply.commit
        );
        let [stmt] = reply.statements.as_slice() else {
            panic!("native Tx must return one statement");
        };
        let [id] = stmt.targets.as_slice() else {
            panic!("native create must return a single target");
        };
        assert_eq!(
            reply.diff.get(&Key::Node(*id, Aspect::Existence)),
            Some(&(
                KState::ABSENT,
                KState::Plain(Some(KVal::Live("note".into())))
            ))
        );
        *id
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Position {
        n: u64,
        commit_seq: u64,
        main: Option<(Option<u64>, u64)>,
        side: Option<(Option<u64>, u64)>,
    }

    fn position(store: &Store) -> Position {
        let ref_fields = |name| store.dag.live(name).map(|r| (r.tip, r.ref_seq_next));
        Position {
            n: store.n,
            commit_seq: store.commit_seq,
            main: ref_fields("main"),
            side: ref_fields(SIDE),
        }
    }

    fn checkpoint(
        store: &Store,
        n: u64,
        commit_seq: u64,
        main: (Option<u64>, u64),
        side: Option<(Option<u64>, u64)>,
    ) {
        assert_eq!(
            position(store),
            Position {
                n,
                commit_seq,
                main: Some(main),
                side,
            }
        );
    }

    fn first_write() -> (Store, Nid) {
        let mut store = Store::new();
        invoke(
            &mut store,
            &Cmd::Init {
                seed: 7,
                params: vec![
                    "store.log-extent-bytes=64KiB".into(),
                    "store.commit.inline-max-bytes=4KiB".into(),
                ],
                default_branch: None,
                tree: None,
            },
            &Ctx::default(),
        );
        checkpoint(&store, 1, 0, (None, 1), None);
        let id = note(&mut store, "main", TITLE, 1);
        checkpoint(&store, 2, 1, (Some(1), 2), None);
        let main = store.dag.live("main").expect("main after first write");
        let state = store.dag.state_from_scratch(main.tip, &store.alloc);
        assert_eq!(
            state.nodes.get(&id).and_then(|node| node.text("title")),
            Some(TITLE)
        );
        (store, id)
    }

    fn bind_note(id: Nid) -> impl Fn(&str) -> Option<Nid> {
        move |label| (label == "seed_note").then_some(id)
    }

    fn unexpected_label(label: &str) -> Option<Nid> {
        panic!("this fact must not look up label {label:?}");
    }

    fn with_rows<T>(
        title_row: &str,
        seq_row: &str,
        check_rows: impl FnOnce(&LocatedLine<'_>, &LocatedLine<'_>) -> T,
    ) -> T {
        let bytes = format!("%% case bootstrap\n%% expect\n{title_row}\n{seq_row}\n%% end\n");
        let frames = parse(bytes.as_bytes()).expect("framed bootstrap case");
        let [frame] = frames.cases.as_slice() else {
            panic!("expected one frame");
        };
        assert_eq!((frame.id, frame.line), ("bootstrap", 1));
        let [expect] = frame.directives.as_slice() else {
            panic!("expected one directive");
        };
        assert_eq!((expect.kind, expect.line), (Kind::Expect, 2));
        let Payload::Block(rows) = &expect.payload else {
            panic!("expected a block");
        };
        let [title, seq] = rows.as_slice() else {
            panic!("expected two rows");
        };
        assert_eq!((title.line, title.text), (3, title_row));
        assert_eq!((seq.line, seq.text), (4, seq_row));
        check_rows(title, seq)
    }

    fn check_pair(
        store: &Store,
        id: Nid,
        title_row: &str,
        seq_row: &str,
    ) -> (Result<(), Diagnostic>, Result<(), Diagnostic>) {
        let before = position(store);
        let results = with_rows(title_row, seq_row, |title, seq| {
            (
                check(title, store, bind_note(id)),
                check(seq, store, unexpected_label),
            )
        });
        assert_eq!(position(store), before);
        results
    }

    fn check_sequence(store: &Store, row: &str) -> Result<(), Diagnostic> {
        let before = position(store);
        let result = with_rows(TITLE_ROW, row, |_, seq| check(seq, store, unexpected_label));
        assert_eq!(position(store), before);
        result
    }

    fn error(line: usize, column: usize, issue: Issue) -> Result<(), Diagnostic> {
        Err(Diagnostic {
            line,
            column,
            issue,
        })
    }

    #[test]
    fn matches_first_write_facts_from_typed_store() {
        let (store, id) = first_write();
        assert_eq!(check_pair(&store, id, TITLE_ROW, SEQ_ROW), (Ok(()), Ok(())));
        checkpoint(&store, 2, 1, (Some(1), 2), None);
    }

    #[test]
    fn rejects_wrong_title_with_matching_ref_sequence() {
        let (store, id) = first_write();
        assert_eq!(check_pair(&store, id, TITLE_ROW, SEQ_ROW), (Ok(()), Ok(())));
        assert_eq!(
            check_pair(
                &store,
                id,
                r#"main $seed_note title "Wrong first write note""#,
                SEQ_ROW,
            ),
            (
                error(
                    3,
                    23,
                    Issue::TitleMismatch {
                        expected: "Wrong first write note".into(),
                        actual: TITLE.into(),
                    }
                ),
                Ok(())
            )
        );
    }

    #[test]
    fn rejects_wrong_ref_sequence_with_matching_title() {
        let (store, id) = first_write();
        assert_eq!(check_pair(&store, id, TITLE_ROW, SEQ_ROW), (Ok(()), Ok(())));
        assert_eq!(
            check_pair(&store, id, TITLE_ROW, "* ref:main ref_seq_next 1"),
            (
                Ok(()),
                error(
                    4,
                    25,
                    Issue::RefSequenceMismatch {
                        expected: 1,
                        actual: 2,
                    }
                )
            )
        );
    }

    #[test]
    fn bounds_operands_and_reports_unavailable_observations() {
        let (store, id) = first_write();
        for row in [
            "main $seed_note title Model",
            r#"main $seed_note title "Model""#,
            r#"main $seed_note title "Model first\ write note""#,
        ] {
            assert_eq!(
                with_rows(row, SEQ_ROW, |title, _| check(
                    title,
                    &store,
                    unexpected_label
                )),
                error(3, 23, Issue::OutsideSlice),
                "{row}"
            );
        }
        for (row, column) in [
            (r#"* ref:main ref_seq_next "2""#, 25),
            ("* ref:main ref_seq_next +2", 25),
            ("* ref:main ref_seq_next -2", 25),
            ("* ref:main ref_seq_next 02", 25),
            ("* ref:main ref_seq_next 2.0", 25),
            ("* ref:main ref_seq_next 2e0", 25),
            ("* ref:main ref_seq_next 18446744073709551616", 25),
            ("* ref:main ref_seq_next 2 EG-007", 27),
            ("* ref:main ref_seq_next", 24),
        ] {
            assert_eq!(
                check_sequence(&store, row),
                error(4, column, Issue::OutsideSlice),
                "{row}"
            );
        }
        for (row, expected) in [
            ("* ref:main ref_seq_next 18446744073709551615", u64::MAX),
            ("* ref:main ref_seq_next 0", 0),
        ] {
            assert_eq!(
                check_sequence(&store, row),
                error(
                    4,
                    25,
                    Issue::RefSequenceMismatch {
                        expected,
                        actual: 2
                    }
                ),
                "{row}"
            );
        }
        assert_eq!(
            with_rows(
                r#"main $unknown_note title "Model first write note""#,
                SEQ_ROW,
                |title, _| check(title, &store, bind_note(id)),
            ),
            error(3, 6, Issue::UnknownLabel)
        );
        let unallocated = Nid(store.next_id);
        assert!(!store.alloc.rows.contains_key(&unallocated));
        assert_eq!(
            with_rows(TITLE_ROW, SEQ_ROW, |title, _| check(
                title,
                &store,
                bind_note(unallocated)
            )),
            error(3, 6, Issue::MissingNode)
        );
        let empty = Store::new();
        assert_eq!(
            check_sequence(&empty, "* ref:main ref_seq_next 0"),
            error(4, 3, Issue::MissingMain)
        );
        assert_eq!(
            with_rows("main $seed_note title \"Model\\", SEQ_ROW, |title, _| {
                check(title, &store, unexpected_label)
            }),
            error(3, 29, Issue::Lexical(lex::Issue::DanglingEscape))
        );
        checkpoint(&store, 2, 1, (Some(1), 2), None);
    }

    #[test]
    fn reads_main_ref_sequence_after_interleaved_writes() {
        let (mut store, _) = first_write();
        let session = Ctx {
            branch: Some("main".into()),
            agent: Some("bootstrap-probe-agent".into()),
            ..Ctx::default()
        };
        let claim = invoke(
            &mut store,
            &Cmd::Claim {
                ids: Vec::new(),
                next: false,
                scope: None,
                role: Some("orchestrator".into()),
                agent: None,
                ttl: None,
                start: false,
                run: None,
                session: true,
            },
            &session,
        );
        let [yielded] = claim.yields.as_slice() else {
            panic!("session claim requires a single yield");
        };
        assert_eq!(yielded.proc, "tx.claim");
        let [row] = yielded.rows.as_slice() else {
            panic!("session claim requires one row");
        };
        let (_, lease) = row
            .iter()
            .find(|(key, _)| key == "lease")
            .expect("yielded lease");
        checkpoint(&store, 3, 1, (Some(1), 2), None);

        let branch = invoke(
            &mut store,
            &Cmd::BranchCreate {
                name: SIDE.into(),
                from: Some("main".into()),
                kind: Some(RefKind::Work),
            },
            &Ctx {
                lease: Some(lease.clone()),
                ..session
            },
        );
        assert!(matches!(
            branch.data,
            Data::BranchCreate(ref name, _, RefKind::Work, Some(1)) if name == SIDE
        ));
        assert_eq!(
            store.dag.live(SIDE).expect("created work ref").fork,
            Some(1)
        );
        checkpoint(&store, 4, 1, (Some(1), 2), Some((Some(1), 1)));

        note(&mut store, SIDE, "Model side write note", 2);
        checkpoint(&store, 5, 2, (Some(1), 2), Some((Some(2), 2)));
        assert_eq!(check_sequence(&store, SEQ_ROW), Ok(()));
        checkpoint(&store, 5, 2, (Some(1), 2), Some((Some(2), 2)));

        note(&mut store, "main", "Model second main note", 3);
        checkpoint(&store, 6, 3, (Some(3), 3), Some((Some(2), 2)));
        assert_eq!(check_sequence(&store, "* ref:main ref_seq_next 3"), Ok(()));
        for (row, expected) in [
            ("* ref:main ref_seq_next 2", 2),
            ("* ref:main ref_seq_next 4", 4),
            ("* ref:main ref_seq_next 6", 6),
        ] {
            assert_eq!(
                check_sequence(&store, row),
                error(
                    4,
                    25,
                    Issue::RefSequenceMismatch {
                        expected,
                        actual: 3
                    }
                ),
                "{row}"
            );
        }
        checkpoint(&store, 6, 3, (Some(3), 3), Some((Some(2), 2)));
    }
}
