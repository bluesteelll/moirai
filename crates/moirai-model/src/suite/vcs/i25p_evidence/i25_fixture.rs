//! Bounded replay of the independently authored ordinary Task I25′ cases.

use super::*;
use crate::dag::{Ref, RefKind, Stage};
use crate::state::Changeset;
use std::fs::File;
use std::io::Read;
use std::path::Path;

const DESTINATION: &str = "lane/x";
const SOURCE: &str = "lane/y";
const STAGE: &str = "merge/lane/x/from/lane/y";
const MAX_BYTES: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum CommitRole {
    L,
    O,
    T,
    X,
    Y,
}

impl CommitRole {
    fn parse(token: &str) -> Self {
        match token {
            "L" => Self::L,
            "O" => Self::O,
            "T" => Self::T,
            "X" => Self::X,
            "Y" => Self::Y,
            _ => panic!("unknown fixture commit role {token:?}"),
        }
    }

    fn lane(self) -> &'static str {
        match self {
            Self::L => "main",
            Self::O => DESTINATION,
            Self::T => SOURCE,
            Self::X => "lane/base-o",
            Self::Y => "lane/base-t",
        }
    }
}

use CommitRole::{L, O, T, X, Y};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recipe {
    NetEquality,
    OursEqual,
    TheirsEqual,
    BothChanged,
    Conserving,
    ConservingStrict,
    Unavoidable,
}

use Recipe::{
    BothChanged, Conserving, ConservingStrict, NetEquality, OursEqual, TheirsEqual, Unavoidable,
};

const CASES: [(&str, Recipe); 7] = [
    ("single-lca-net-equality", NetEquality),
    ("explicit-nonancestor-ours-equal", OursEqual),
    ("explicit-nonancestor-theirs-equal", TheirsEqual),
    ("implicit-lca-both-changed", BothChanged),
    ("hierarchy-conserving", Conserving),
    ("hierarchy-conserving-strict", ConservingStrict),
    ("hierarchy-unavoidable", Unavoidable),
];

impl Recipe {
    fn roles(self) -> &'static [&'static str] {
        match self {
            NetEquality => &["A", "B", "C", "D"],
            OursEqual | TheirsEqual | BothChanged => &["A", "S"],
            Conserving | ConservingStrict => &["A", "B", "C"],
            Unavoidable => &["A", "B"],
        }
    }

    fn has_override_refs(self) -> bool {
        matches!(self, OursEqual | TheirsEqual | BothChanged)
    }

    fn is_hierarchy(self) -> bool {
        matches!(self, Conserving | ConservingStrict | Unavoidable)
    }

    fn has_conserving_choice(self) -> bool {
        matches!(self, Conserving | ConservingStrict)
    }
}

// Role indices are validated against the case's declared Task roles before use.
type TaskRole = usize;
type EstimateDelta = (TaskRole, KState, KState);

#[derive(Debug, PartialEq)]
struct Edit {
    side: CommitRole,
    node: TaskRole,
    value: i64,
}

#[derive(Debug, PartialEq, Eq)]
struct Move {
    side: CommitRole,
    child: TaskRole,
    parent: TaskRole,
    first: bool,
}

#[derive(Debug)]
struct Hierarchy<Order> {
    parent: Option<TaskRole>,
    order: Order,
}

#[derive(Debug)]
enum Observations {
    Scalar {
        seed: Vec<KState>,
        edits: Vec<Edit>,
        inputs: [Vec<KState>; 3],
        result: Vec<KState>,
        delta: Vec<EstimateDelta>,
    },
    Forest {
        moves: Vec<Move>,
        inputs: [Vec<Hierarchy<bool>>; 3],
        result: Vec<Hierarchy<Option<CommitRole>>>,
    },
}

struct Case {
    name: &'static str,
    recipe: Recipe,
    base: CommitRole,
    strict: bool,
    publication: Publication,
    observations: Observations,
    diagnostic: Diagnostic,
}

struct Publication {
    staged: bool,
    exit: u8,
    stage_ref: Option<&'static str>,
}

#[derive(Debug)]
enum Diagnostic {
    None,
    FieldEdit(TaskRole),
    MoveSkipped(TaskRole),
    HierarchyCycle(TaskRole),
}

struct Rows<'a>(std::str::Lines<'a>);

impl<'a> Rows<'a> {
    fn next(&mut self) -> Vec<&'a str> {
        self.0
            .next()
            .expect("missing fixture record")
            .split(' ')
            .collect()
    }

    fn expect(&mut self, expected: &[&str]) {
        assert_eq!(self.next(), expected, "fixture record");
    }

    fn vector<T>(&mut self, prefix: &[&str], size: usize, cell: impl Fn(&str) -> T) -> Vec<T> {
        let row = self.next();
        assert_eq!(
            row.len(),
            prefix.len() + size,
            "fixture vector arity: {row:?}"
        );
        assert_eq!(&row[..prefix.len()], prefix, "fixture vector tag");
        row[prefix.len()..]
            .iter()
            .map(|value| cell(value))
            .collect()
    }
}

fn role(roles: &[&str], token: &str) -> TaskRole {
    roles
        .iter()
        .position(|&name| name == token)
        .unwrap_or_else(|| panic!("unknown fixture Task role {token:?}"))
}

fn decimal<T: std::str::FromStr>(token: &str) -> T {
    assert!(
        !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit()),
        "invalid fixture decimal {token:?}"
    );
    token
        .parse()
        .unwrap_or_else(|_| panic!("fixture decimal out of range {token:?}"))
}

fn estimate(token: &str) -> i64 {
    i64::from(decimal::<u16>(token))
}

fn integer(value: i64) -> KState {
    KState::Plain(Some(KVal::Value(Value::Int(value))))
}

fn plain_estimate(token: &str) -> KState {
    if token == "absent" {
        KState::ABSENT
    } else {
        integer(estimate(token))
    }
}

fn result_estimate(token: &str) -> KState {
    if let Some(sides) = token
        .strip_prefix("FieldEdit(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<_> = sides.split(',').collect();
        let [b, o, t] = parts.as_slice() else {
            panic!("invalid FieldEdit sides {token:?}")
        };
        field_edit(
            &integer(estimate(b)),
            &integer(estimate(o)),
            &integer(estimate(t)),
        )
    } else {
        plain_estimate(token)
    }
}

fn hierarchy<Order>(
    roles: &[&str],
    token: &str,
    order: impl FnOnce(&str) -> Order,
) -> Hierarchy<Order> {
    let (parent, token_order) = token.split_once(':').expect("fixture parent:order cell");
    Hierarchy {
        parent: (parent != "root").then(|| role(roles, parent)),
        order: order(token_order),
    }
}

fn read_merge(rows: &mut Rows<'_>, recipe: Recipe) -> (CommitRole, bool) {
    let (base, selector) = match recipe {
        OursEqual => (X, "X"),
        TheirsEqual => (Y, "Y"),
        _ => (L, "auto"),
    };
    let strict = recipe == ConservingStrict;
    rows.expect(&["merge", selector, if strict { "true" } else { "false" }]);
    (base, strict)
}

fn read_result<T>(
    rows: &mut Rows<'_>,
    roles: &[&str],
    cell: impl Fn(&str) -> T,
) -> (Publication, Vec<T>) {
    let row = rows.next();
    assert_eq!(row.len(), 4 + roles.len(), "fixture result arity");
    assert_eq!(row[0], "result");
    let publication = Publication {
        staged: match row[1] {
            "landed" => false,
            "staged" => true,
            token => panic!("invalid publication {token:?}"),
        },
        exit: decimal(row[2]),
        stage_ref: match row[3] {
            "-" => None,
            STAGE => Some(STAGE),
            token => panic!("invalid stage ref {token:?}"),
        },
    };
    (
        publication,
        row[4..].iter().map(|value| cell(value)).collect(),
    )
}

fn read_scalar(rows: &mut Rows<'_>, name: &'static str, recipe: Recipe) -> Case {
    let roles = recipe.roles();
    let seed = rows.vector(&["seed"], roles.len(), plain_estimate);
    let edits = (0..if recipe == NetEquality { 7 } else { 6 })
        .map(|_| {
            let row = rows.next();
            let ["edit", side, node, value] = row.as_slice() else {
                panic!("invalid edit {row:?}")
            };
            let side = CommitRole::parse(side);
            assert!(
                matches!(side, O | T) || recipe.has_override_refs() && matches!(side, X | Y),
                "invalid edit side"
            );
            Edit {
                side,
                node: role(roles, node),
                value: estimate(value),
            }
        })
        .collect();
    let (base, strict) = read_merge(rows, recipe);
    let inputs = read_inputs(rows, base, roles, plain_estimate);
    let (publication, result) = read_result(rows, roles, result_estimate);
    let mut row = rows.next();
    let mut delta: Vec<EstimateDelta> = Vec::new();
    if row == ["delta", "-"] {
        row = rows.next();
    } else {
        assert_eq!(row[0], "delta", "fixture scalar delta required");
        while row[0] == "delta" {
            let [_, node, before, after] = row.as_slice() else {
                panic!("invalid scalar delta {row:?}")
            };
            let node = role(roles, node);
            assert!(
                delta.last().is_none_or(|(previous, _, _)| *previous < node),
                "repeated or unordered scalar delta"
            );
            delta.push((node, result_estimate(before), result_estimate(after)));
            row = rows.next();
        }
    }
    let diagnostic = match row.as_slice() {
        ["diagnostic", "-"] => Diagnostic::None,
        ["diagnostic", "conflict", key, "FieldEdit"] => Diagnostic::FieldEdit(role(
            roles,
            key.strip_suffix(".estimate")
                .expect("estimate diagnostic key"),
        )),
        _ => panic!("invalid scalar diagnostic {row:?}"),
    };
    Case {
        name,
        recipe,
        base,
        strict,
        publication,
        observations: Observations::Scalar {
            seed,
            edits,
            inputs,
            result,
            delta,
        },
        diagnostic,
    }
}

fn read_inputs<T>(
    rows: &mut Rows<'_>,
    base: CommitRole,
    roles: &[&str],
    cell: impl Fn(&str) -> T,
) -> [Vec<T>; 3] {
    let base = match base {
        L => "L",
        X => "X",
        Y => "Y",
        O | T => unreachable!("invalid fixture base"),
    };
    [base, "O", "T"].map(|role| rows.vector(&["input", role], roles.len(), &cell))
}

fn read_forest(rows: &mut Rows<'_>, name: &'static str, recipe: Recipe) -> Case {
    let roles = recipe.roles();
    let moves = (0..if recipe.has_conserving_choice() { 3 } else { 2 })
        .map(|_| {
            let row = rows.next();
            let ["move", side, child, parent, position] = row.as_slice() else {
                panic!("invalid move {row:?}")
            };
            let side = CommitRole::parse(side);
            assert!(matches!(side, O | T), "invalid move side");
            Move {
                side,
                child: role(roles, child),
                parent: role(roles, parent),
                first: match *position {
                    "first" => true,
                    "default" => false,
                    _ => panic!("invalid move position {position:?}"),
                },
            }
        })
        .collect();
    let (base, strict) = read_merge(rows, recipe);
    let inputs = read_inputs(rows, base, roles, |token| {
        hierarchy(roles, token, |order| match order {
            "none" => false,
            "ordered" => true,
            _ => panic!("invalid input order {order:?}"),
        })
    });
    let (publication, result) = read_result(rows, roles, |token| {
        hierarchy(roles, token, |order| {
            (order != "none").then(|| {
                let side = CommitRole::parse(order);
                assert!(matches!(side, L | O | T), "invalid result order side");
                side
            })
        })
    });
    rows.expect(&["delta", "-"]);
    let row = rows.next();
    let key_role = |key: &str| {
        role(
            roles,
            key.strip_suffix(".parent")
                .expect("hierarchy diagnostic key"),
        )
    };
    let diagnostic = match row.as_slice() {
        [
            "diagnostic",
            "hint",
            key,
            "MoveSkipped",
            "132",
            "ours",
            "cycle",
        ] => Diagnostic::MoveSkipped(key_role(key)),
        [
            "diagnostic",
            "violation",
            key,
            "HierarchyCycle",
            "64",
            "V01",
        ] => Diagnostic::HierarchyCycle(key_role(key)),
        _ => panic!("invalid hierarchy diagnostic {row:?}"),
    };
    Case {
        name,
        recipe,
        base,
        strict,
        publication,
        observations: Observations::Forest {
            moves,
            inputs,
            result,
        },
        diagnostic,
    }
}

fn read_fixture() -> Vec<Case> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/canonical/i25-untouched-merge-v1.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        panic!(
            "fixture open {}: {:?}: {error}",
            path.display(),
            error.kind()
        )
    });
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .expect("read I25 fixture");
    assert!(
        bytes.len() as u64 <= MAX_BYTES && bytes.ends_with(b"\n"),
        "fixture byte bound / final LF"
    );
    assert!(
        bytes
            .iter()
            .all(|b| *b == b'\n' || (b' '..=b'~').contains(b)),
        "fixture must be printable ASCII with LF"
    );
    let text = std::str::from_utf8(&bytes).unwrap();
    assert_eq!(text.lines().count(), 109, "fixture line count");
    for (i, line) in text.lines().enumerate() {
        assert!(
            !line.is_empty()
                && line.len() <= 128
                && !line.starts_with(' ')
                && !line.ends_with(' ')
                && !line.contains("  "),
            "fixture line {} framing",
            i + 1,
        );
    }

    let cases: Vec<_> = {
        let mut rows = Rows(text.lines());
        rows.expect(&["i25-untouched-merge-v1"]);
        let cases = CASES
            .into_iter()
            .map(|(name, recipe)| {
                rows.expect(&["%%", "case", name]);
                let mut header = vec![if recipe.is_hierarchy() {
                    "nodes"
                } else {
                    "fields"
                }];
                header.extend_from_slice(recipe.roles());
                rows.expect(&header);
                let case = if recipe.is_hierarchy() {
                    read_forest(&mut rows, name, recipe)
                } else {
                    read_scalar(&mut rows, name, recipe)
                };
                rows.expect(&["%%", "end"]);
                case
            })
            .collect();
        assert!(rows.0.next().is_none(), "surplus fixture records");
        cases
    };

    let scalar_setup = |case: usize| match &cases[case].observations {
        Observations::Scalar { seed, edits, .. } => (seed, edits),
        _ => unreachable!(),
    };
    assert_eq!(
        scalar_setup(1),
        scalar_setup(2),
        "explicit scalar setup parity"
    );
    assert_eq!(
        scalar_setup(1),
        scalar_setup(3),
        "implicit scalar setup parity"
    );
    let forest_setup = |case: usize| match &cases[case].observations {
        Observations::Forest { moves, .. } => moves,
        _ => unreachable!(),
    };
    assert_eq!(forest_setup(4), forest_setup(5), "conserving setup parity");
    cases
}

struct Replay {
    store: S,
    tasks: Vec<u32>,
    tips: BTreeMap<CommitRole, u64>,
}

impl Replay {
    fn new(case: &Case) -> Self {
        let mut store = S::base();
        let stmts = case
            .recipe
            .roles()
            .iter()
            .enumerate()
            .map(|(i, &name)| {
                let name = name.to_ascii_lowercase();
                let mut fields = vec![("title", P::Text(format!("task {name}")))];
                if let Observations::Scalar { seed, .. } = &case.observations {
                    match &seed[i] {
                        KState::Plain(Some(KVal::Value(Value::Int(value)))) => {
                            fields.push(("estimate", P::Int(*value)))
                        }
                        KState::Plain(None) => {}
                        other => unreachable!("invalid fixture seed {other:?}"),
                    }
                }
                node(&name, "task", &fields)
            })
            .collect();
        let seed = store.ok(tx(stmts), orch());
        let seq = seed.commit.unwrap();
        let tasks: Vec<_> = seed
            .statements
            .iter()
            .map(|statement| {
                let [id] = statement.targets.as_slice() else {
                    panic!("expected one created task")
                };
                id.0
            })
            .collect();
        assert_eq!(tasks.len(), case.recipe.roles().len());
        assert_eq!(tasks.iter().collect::<BTreeSet<_>>().len(), tasks.len());
        let state = at(&store, seq);
        for (i, &task) in tasks.iter().enumerate() {
            let live = state.live(Nid(task)).unwrap();
            assert_eq!(live.kind, "task");
            assert_eq!((&live.parent, &live.order), (&None, &None));
            if let Observations::Scalar { seed, .. } = &case.observations {
                assert_eq!(
                    stored(&store, task, &estimate_key(), seq),
                    seed[i],
                    "seeded estimate for #{task}"
                );
            }
        }

        let mut tips = BTreeMap::from([(L, seq)]);
        let lanes = if case.recipe.has_override_refs() {
            &[O, T, X, Y][..]
        } else {
            &[O, T][..]
        };
        for &side in lanes {
            store.ok(branch(side.lane(), L.lane()), orch());
            let work = store.st.dag.live(side.lane()).unwrap();
            assert_eq!(
                (work.kind, work.tip, work.fork),
                (RefKind::Work, Some(seq), Some(seq))
            );
            tips.insert(side, seq);
        }
        Self { store, tasks, tips }
    }

    fn key(&self, task: TaskRole, aspect: &Aspect) -> Key {
        Key::Node(Nid(self.tasks[task]), aspect.clone())
    }

    fn uid(&self, task: TaskRole) -> Uid {
        self.store.st.alloc.uid(Nid(self.tasks[task]))
    }

    fn project(&self, state: &State) -> i25p::Projection {
        i25p::project(state, &|id| self.store.st.alloc.uid(id))
    }

    fn record_write(&mut self, side: CommitRole, seq: u64) {
        let dag = &self.store.st.dag;
        let work = dag.live(side.lane()).unwrap();
        let commit = &dag.commits[&seq];
        assert_eq!(
            commit.parents,
            [self.tips[&side]],
            "fixture setup first parent"
        );
        assert_eq!((work.tip, commit.ref_id), (Some(seq), work.id));
        self.tips.insert(side, seq);
    }

    fn edit(&mut self, edits: &[Edit]) -> Vec<u64> {
        edits
            .iter()
            .map(|edit| {
                let n = self.tasks[edit.node];
                let seq = set_fields(
                    &mut self.store,
                    edit.side.lane(),
                    &[(n, "estimate", edit.value)],
                );
                self.record_write(edit.side, seq);
                assert_eq!(
                    stored(&self.store, n, &estimate_key(), seq),
                    integer(edit.value),
                    "setup estimate after Set"
                );
                seq
            })
            .collect()
    }

    fn check_returns(&self, edits: &[Edit], writes: &[u64]) {
        let dag = &self.store.st.dag;
        for (side, task) in [(O, 0), (T, 1)] {
            let written: Vec<_> = edits
                .iter()
                .zip(writes)
                .filter(|(edit, _)| edit.side == side && edit.node == task)
                .map(|(_, &seq)| seq)
                .collect();
            let [away, restore] = written.as_slice() else {
                panic!("expected two estimate writes for {side:?} role {task}")
            };
            assert_ne!(dag.commits[away].id, dag.commits[restore].id);
            assert!(
                parents_only(dag, self.tips[&side]).is_superset(&BTreeSet::from([*away, *restore]))
            );
            assert_eq!(
                dag.commits[restore].parents,
                [*away],
                "restore follows the away commit"
            );
            let value = |seq| stored(&self.store, self.tasks[task], &estimate_key(), seq);
            assert_eq!(value(*away), integer(6), "intermediate estimate");
            assert_eq!(
                value(*restore),
                value(self.tips[&L]),
                "estimate restored to L"
            );
            assert_eq!(
                value(*restore),
                value(self.tips[&side]),
                "restored estimate at the actual tip"
            );
        }
    }

    fn move_tasks(&mut self, moves: &[Move]) -> BTreeMap<(CommitRole, TaskRole), u64> {
        let mut writes = BTreeMap::new();
        for movement in moves {
            let n = self.tasks[movement.child];
            let parent = Nid(self.tasks[movement.parent]);
            let command = tx(vec![Stmt::Move {
                target: Target::Id(Nid(n)),
                under: Some(Target::Id(parent)),
                position: movement.first.then_some(Position::First),
            }]);
            let seq = self
                .store
                .ok(command, fresh_on(movement.side.lane()))
                .commit
                .unwrap();
            self.record_write(movement.side, seq);
            let first_parent = self.store.st.dag.commits[&seq].parents[0];
            let before = at(&self.store, first_parent);
            let after = at(&self.store, seq);
            let old = before.live(Nid(n)).unwrap();
            let moved = after.live(Nid(n)).unwrap();
            assert_eq!(
                (old.parent, &old.order),
                (None, &None),
                "setup Move starts at the live root"
            );
            assert!(
                moved.order.as_deref().is_none_or(|order| !order.is_empty()),
                "setup Move order bytes"
            );
            assert_eq!(
                (moved.parent, moved.order.is_some()),
                (Some(parent), movement.first),
                "setup Move publishes its parent and order"
            );
            assert!(
                writes
                    .insert((movement.side, movement.child), seq)
                    .is_none()
            );
        }
        for (&(side, task), &seq) in &writes {
            let tip = self.tips[&side];
            assert!(parents_only(&self.store.st.dag, tip).contains(&seq));
            let value = |seq| stored(&self.store, self.tasks[task], &Aspect::Hierarchy, seq);
            assert_eq!(
                value(seq),
                value(tip),
                "producing Move's full value at the actual tip"
            );
        }
        writes
    }

    fn merge(&mut self, case: &Case) -> (Reply, i25p::Frame) {
        let [l, o, t] = [L, O, T].map(|role| self.tips[&role]);
        let dag = &self.store.st.dag;
        assert_eq!(lcas(dag, o, t), [l], "{}: natural LCA", case.name);
        if case.recipe.has_override_refs() {
            let [x, y] = [X, Y].map(|role| self.tips[&role]);
            assert_eq!(BTreeSet::from([l, o, t, x, y]).len(), 5);
            for (ref_name, seq) in [(X.lane(), x), (Y.lane(), y)] {
                assert_eq!(tip(&self.store, ref_name), Some(seq));
                assert!(!parents_only(dag, o).contains(&seq));
                assert!(!parents_only(dag, t).contains(&seq));
            }
        }
        let refs: Vec<_> = dag.live_refs().cloned().collect();
        let base_seq = self.tips[&case.base];
        let forced = (case.base != L).then_some(base_seq);
        let selected = at(&self.store, base_seq);
        let natural_display = [l];
        let cmd = if case.strict {
            strict_merge(SOURCE, DESTINATION)
        } else {
            based(SOURCE, DESTINATION, forced)
        };
        let (reply, mut frames) = Attempt {
            label: case.name,
            dst: DESTINATION,
            src: SOURCE,
            op: Op::Merge,
            strict: case.strict,
            policy: None,
            staged: case.publication.staged,
            lcas: if forced.is_none() {
                &natural_display
            } else {
                &[]
            },
            base: &selected,
        }
        .run(&mut self.store, cmd);
        let frame = frames.pop().unwrap();
        check_protection(&frame, &self.project(&selected), &[], case.name);
        self.check_publication(case, &refs, &reply);
        (reply, frame)
    }

    fn check_publication(&self, case: &Case, before: &[Ref], reply: &Reply) {
        let commit = &self.store.st.dag.commits[&reply.commit.unwrap()];
        let dag = &self.store.st.dag;
        let staged = case.publication.staged;
        assert_eq!(
            reply.exit, case.publication.exit,
            "{}: fixture exit code",
            case.name
        );
        assert_eq!(reply.branch.as_deref(), Some(DESTINATION));
        assert_eq!(reply.rev, Some(self.tips[&O]));
        assert_eq!(
            data(reply).staging_ref.as_deref(),
            case.publication.stage_ref
        );
        assert_eq!(dag.live_refs().count(), before.len() + usize::from(staged));
        for old in before {
            let new = dag.live(&old.name).unwrap();
            if !staged && old.name == DESTINATION {
                assert_eq!((new.id, new.kind, new.fork), (old.id, old.kind, old.fork));
                assert_eq!(
                    (new.tip, new.ref_seq_next),
                    (Some(commit.seq), old.ref_seq_next + 1)
                );
                assert_eq!((commit.ref_id, commit.ref_seq), (old.id, old.ref_seq_next));
            } else {
                assert_eq!(new, old, "untouched ref {}", old.name);
            }
        }
        let stages: Vec<_> = dag
            .live_refs()
            .filter(|r| r.kind == RefKind::Merge)
            .collect();
        if staged {
            let [stage] = stages.as_slice() else {
                panic!("expected one live staging ref")
            };
            assert_eq!(stage.name, STAGE);
            assert_eq!(
                (stage.tip, stage.fork),
                (Some(commit.seq), Some(self.tips[&O]))
            );
            assert_eq!(
                (commit.ref_id, commit.ref_seq, stage.ref_seq_next),
                (stage.id, 1, 2)
            );
        } else {
            assert!(stages.is_empty(), "ordinary landing leaves no live stage");
        }
        let stage_args = (staged && case.strict).then_some(Stage {
            base: None,
            policy: None,
            strict: true,
        });
        assert_eq!(
            commit.stage, stage_args,
            "{}: stored stage arguments",
            case.name
        );
    }

    fn check_candidate(
        &self,
        frame: &i25p::Frame,
        reply: &Reply,
        aspect: &Aspect,
        values: &[KState],
    ) {
        let mut expected = (*at(&self.store, self.tips[&O])).clone();
        for (&node, value) in self.tasks.iter().zip(values) {
            put_value(&mut expected, node, aspect, value.clone());
        }
        let expected = self.project(&expected);
        for (phase, candidate) in [
            ("typed candidate", frame.typed.as_ref().unwrap()),
            ("validation entry", frame.validation_entry.as_ref().unwrap()),
            ("validated candidate", frame.validated.as_ref().unwrap()),
        ] {
            assert_eq!(
                candidate.state, expected,
                "{phase} independently authored full projection"
            );
        }
        check_state_preserved(frame, "ordinary I25 fixture");
        assert_eq!(
            self.project(&at(&self.store, reply.commit.unwrap())),
            expected,
            "materialized full candidate projection"
        );
    }

    fn check_delta(&self, reply: &Reply, delta: &Changeset) {
        let commit = &self.store.st.dag.commits[&reply.commit.unwrap()];
        assert_eq!(
            &commit.changeset, delta,
            "exact first-parent typed changeset"
        );
    }
}

fn estimate_key() -> Aspect {
    Aspect::Field("estimate".into())
}

fn check_diagnostics(replay: &Replay, case: &Case, reply: &Reply, frame: &i25p::Frame) {
    let store = &replay.store;
    let typed = frame.typed.as_ref().unwrap();
    let validated = frame.validated.as_ref().unwrap();
    let commit = &store.st.dag.commits[&reply.commit.unwrap()];
    let text = |key| merge::key_text(key, &|n| store.st.alloc.uid(n));
    let conflicts: Vec<_> = match case.diagnostic {
        Diagnostic::FieldEdit(task) => {
            let aspect = estimate_key();
            vec![(
                ck(store, replay.tasks[task], aspect.clone()),
                replay.key(task, &aspect),
                "FieldEdit".into(),
            )]
        }
        _ => vec![],
    };
    assert_eq!(
        typed.conflicts, conflicts,
        "exact typed conflict keys and classes"
    );
    assert_eq!(
        validated.conflicts, conflicts,
        "exact validated conflict keys and classes"
    );
    assert_eq!(
        data(reply).conflicts,
        conflicts
            .iter()
            .map(|(_, key, class)| (text(key), class.clone()))
            .collect::<Vec<_>>(),
        "exact reply conflicts"
    );

    let mut skipped = BTreeSet::new();
    let mut keyed_hints = Vec::new();
    let mut violations = Vec::new();
    match case.diagnostic {
        Diagnostic::MoveSkipped(task) => {
            let key = replay.key(task, &Aspect::Hierarchy);
            keyed_hints.push((
                ck(store, replay.tasks[task], Aspect::Hierarchy),
                merge::Hint {
                    class: "MoveSkipped",
                    text: format!("{} took ours; theirs skipped (cycle)", text(&key)),
                },
            ));
        }
        Diagnostic::HierarchyCycle(task) => {
            skipped.insert(replay.uid(task));
            violations.push((
                Some(ck(store, replay.tasks[task], Aspect::Hierarchy)),
                Some(replay.key(task, &Aspect::Hierarchy)),
                "HierarchyCycle",
                64,
            ));
        }
        Diagnostic::None | Diagnostic::FieldEdit(_) => {}
    }
    assert!(typed.violations.is_empty(), "EP-MG structural violations");
    assert!(typed.hints.is_empty(), "EP-MG unkeyed hints");
    assert_eq!(typed.skipped, skipped, "exact EP-MG skipped owners");
    assert_eq!(validated.skipped, skipped, "exact EP-WD skipped owners");
    assert_eq!(
        typed.keyed_hints, keyed_hints,
        "exact EP-MG keyed cycle hints"
    );
    assert!(
        validated.keyed_hints.is_empty(),
        "EP-WD consumes keyed hints"
    );
    assert_eq!(
        validated.hints,
        keyed_hints
            .into_iter()
            .map(|(_, hint)| hint)
            .collect::<Vec<_>>(),
        "exact EP-WD hints"
    );
    assert_eq!(
        validated
            .violations
            .iter()
            .map(|(key, v)| (key.clone(), v.key.clone(), v.class, v.code))
            .collect::<Vec<_>>(),
        violations,
        "exact V01 violations on the repaired forest"
    );
    let saved: Vec<_> = validated
        .violations
        .iter()
        .map(|(_, violation)| violation.clone())
        .collect();
    assert_eq!(commit.violations, saved, "saved structural operations");
    // Attempt has already compared the full validated diagnostics with the reply, including details and suggestions.
}

fn check_scalar(replay: &mut Replay, case: &Case) {
    let Observations::Scalar {
        edits,
        inputs,
        result,
        delta,
        ..
    } = &case.observations
    else {
        unreachable!()
    };
    let written = replay.edit(edits);
    if case.recipe == NetEquality {
        replay.check_returns(edits, &written);
    }
    let field = estimate_key();
    if case.recipe.has_override_refs() {
        let witness = |side| stored(&replay.store, replay.tasks[1], &field, replay.tips[&side]);
        let [x, y] = [X, Y].map(witness);
        assert!(matches!(x, KState::Plain(Some(KVal::Value(Value::Int(_))))));
        assert!(matches!(y, KState::Plain(Some(KVal::Value(Value::Int(_))))));
        assert_ne!(x, y);
        assert_eq!(
            [L, O, T].map(witness),
            [KState::ABSENT, KState::ABSENT, KState::ABSENT]
        );
    }
    let (reply, frame) = replay.merge(case);
    for ((side, input), projected) in [case.base, O, T].into_iter().zip(inputs).zip(&frame.raw) {
        for (&node, expected) in replay.tasks.iter().zip(input) {
            let fact = &projected.nodes[&replay.store.st.alloc.uid(Nid(node))];
            assert!(
                fact.live && fact.kind == "task",
                "{side:?}: live Task #{node}"
            );
            assert_eq!(
                stored(&replay.store, node, &field, replay.tips[&side]),
                *expected,
                "{side:?}: authored estimate at #{node}"
            );
            assert_eq!(
                projected
                    .values
                    .get(&ck(&replay.store, node, field.clone())),
                enc(&replay.store, &field, expected).as_ref(),
                "{side:?}: raw typed estimate at #{node}"
            );
        }
    }
    replay.check_candidate(&frame, &reply, &field, result);
    let delta = delta
        .iter()
        .map(|(node, before, after)| (replay.key(*node, &field), (before.clone(), after.clone())))
        .collect();
    replay.check_delta(&reply, &delta);
    check_diagnostics(replay, case, &reply, &frame);
}

fn check_hierarchy(replay: &mut Replay, case: &Case) {
    use super::super::super::rs007eval::Class;
    let Observations::Forest {
        moves,
        inputs,
        result,
    } = &case.observations
    else {
        unreachable!()
    };
    let producing = replay.move_tasks(moves);
    let conserving = case.recipe.has_conserving_choice();
    let origin = |seq| {
        let commit = &replay.store.st.dag.commits[&seq];
        (commit.hlc, commit.id)
    };
    let oa = origin(producing[&(O, 0)]);
    let tb = origin(producing[&(T, 1)]);
    assert!(oa.0 < tb.0, "T/B Move has a strictly later HLC than O/A");
    let ob = conserving.then(|| origin(producing[&(O, 1)]));
    if let Some(ob) = ob {
        assert!(ob.0 < tb.0, "T/B Move has a strictly later HLC than O/B");
    }

    let (reply, frame) = replay.merge(case);
    for (projected, cells) in frame.raw.iter().zip(inputs) {
        assert_forest(projected);
        for (task, expected) in cells.iter().enumerate() {
            let actual = &projected.nodes[&replay.uid(task)];
            assert!(
                actual.live && actual.kind == "task",
                "hierarchy input Task {task}"
            );
            assert_eq!(
                actual.parent,
                expected.parent.map(|parent| replay.uid(parent)),
                "raw parent for role {task}"
            );
            assert_eq!(
                actual.order.is_some(),
                expected.order,
                "raw order presence for role {task}"
            );
        }
    }
    let values: Vec<_> = result
        .iter()
        .enumerate()
        .map(|(task, cell)| {
            let parent = cell.parent.map(|parent| Nid(replay.tasks[parent]));
            let order = cell.order.and_then(|side| {
                let state = at(&replay.store, replay.tips[&side]);
                state.live(Nid(replay.tasks[task])).unwrap().order.clone()
            });
            KState::Plain(
                (parent.is_some() || order.is_some()).then_some(KVal::Hierarchy { parent, order }),
            )
        })
        .collect();
    replay.check_candidate(&frame, &reply, &Aspect::Hierarchy, &values);
    replay.check_delta(&reply, &Changeset::new());
    check_diagnostics(replay, case, &reply, &frame);

    let solved = hierarchy_options(&replay.store, &replay.tasks, &frame);
    let classes = if conserving {
        &[Class::OnlyO, Class::BothDiff, Class::Untouched][..]
    } else {
        &[Class::OnlyO, Class::OnlyT][..]
    };
    assert_eq!(solved.class, classes, "independent parent options");
    assert_eq!(
        solved.forest, conserving,
        "independent conserving forest existence"
    );

    // Setup observes each producing Move. Capture contains only the origins actually requested by EP-MG.
    let a = replay.uid(0);
    let b = replay.uid(1);
    let ours = if let Some(ob) = ob {
        assert!(
            !frame.origins.contains_key(&(1, a)),
            "conserving frame does not query O/A"
        );
        ((1, b), ob)
    } else {
        ((1, a), oa)
    };
    assert_eq!(
        frame.origins,
        BTreeMap::from([ours, ((2, b), tb)]),
        "actual EP-MG origin queries"
    );
}

fn run_case(recipe: Recipe) {
    let cases = read_fixture();
    let case = cases.iter().find(|case| case.recipe == recipe).unwrap();
    let mut replay = Replay::new(case);
    if recipe.is_hierarchy() {
        check_hierarchy(&mut replay, case);
    } else {
        check_scalar(&mut replay, case);
    }
}

#[test]
fn i25p_single_lca_net_equality_independent_fixture() {
    run_case(NetEquality);
}

#[test]
fn i25p_explicit_nonancestor_ours_equal_independent_fixture() {
    run_case(OursEqual);
}

#[test]
fn i25p_explicit_nonancestor_theirs_equal_independent_fixture() {
    run_case(TheirsEqual);
}

#[test]
fn i25p_implicit_lca_both_changed_independent_fixture() {
    run_case(BothChanged);
}

#[test]
fn i25p_hierarchy_conserving_independent_fixture() {
    run_case(Conserving);
}

#[test]
fn i25p_hierarchy_conserving_strict_independent_fixture() {
    run_case(ConservingStrict);
}

#[test]
fn i25p_hierarchy_unavoidable_independent_fixture() {
    run_case(Unavoidable);
}
