use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::rc::Rc;

use moirai_model::api::{Cmd, Ctx, Data, Door, Outcome, Reply, RuntimeSnap, Snapshot, Store};
use moirai_model::clock::EnvSlots;
use moirai_model::dag::{Commit, MoveReason, Ref, RefKind, RefMove};
use moirai_model::err::Refusal;
use moirai_model::heads::{HeadKind, Target};
use moirai_model::lease::{AnchorKind, LeaseKind, Live};
use moirai_model::links::{IntentOp, IntentRow, IntentState, TreeCtx, TreeData};
use moirai_model::r4::settle::Designated;
use moirai_model::r4::tree::{SimFile, TreeOp, VolumeCaps};
use moirai_model::state::{Node, State};
use moirai_model::value::{Nid, PathVal, Value};

const MANIFEST: &str = env!("CARGO_MANIFEST_DIR");
const FIXTURE: &str = "../../fixtures/canonical/r4c12-removal-pair-v1.cases";
const MAX_BYTES: usize = 2_048;
const MAIN: &str = "main";
const VOLUME: &str = "r4c12-volume";
const ACTOR: &str = "r4c12-actor";
const SESSION_ID: &str = "r4c12-session";
const SESSION: &str = "claude:r4c12-session";
const ROLE: &str = "orchestrator";
const OLD: &str = "old.txt";
const KEEP: &str = "keep.txt";
const FILES: [(&str, &[u8]); 2] = [(OLD, b"retire me\n"), (KEEP, b"keep me\n")];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Writer,
    Reader,
}

impl Side {
    fn parse(value: &str, column: &str) -> Self {
        match value {
            "W" => Self::Writer,
            "R" => Self::Reader,
            _ => panic!("fixture parse: invalid {column} alias {value:?}"),
        }
    }

    fn root(self) -> &'static str {
        match self {
            Self::Writer => "/r4c12/w",
            Self::Reader => "/r4c12/r",
        }
    }
}

enum ExpectedReply {
    Ok,
    Refused { tree: Side, writer_tree: Side },
}

enum Stored {
    Present,
    Removed(String),
}

impl Stored {
    fn status(&self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Removed(_) => "removed",
        }
    }

    fn reason(&self) -> Option<Value> {
        match self {
            Self::Present => None,
            Self::Removed(reason) => Some(Value::Text(reason.clone())),
        }
    }
}

#[derive(Clone, Copy)]
enum FileDelta {
    Same,
    Absent,
}

impl FileDelta {
    fn parse(value: &str, column: &str) -> Self {
        match value {
            "same" => Self::Same,
            "absent" => Self::Absent,
            _ => panic!("fixture parse: invalid {column} delta {value:?}"),
        }
    }
}

enum IntentDelta {
    Same,
    Done,
}

struct Case {
    invocation: Side,
    reply: ExpectedReply,
    stored: Stored,
    files: [FileDelta; 2],
    commits: usize,
    intents: IntentDelta,
}

impl Case {
    fn parse(line: &str, expected_id: &str) -> Self {
        let tokens: Vec<_> = line.split(' ').collect();
        let [
            id,
            invocation,
            outcome,
            exit,
            code,
            tree,
            writer_tree,
            branch,
            status,
            reason,
            w,
            r,
            commits,
            intents,
        ] = tokens.as_slice()
        else {
            panic!("fixture parse: {expected_id} must have exactly 14 tokens");
        };
        assert_eq!(*id, expected_id, "fixture parse: ordered case identity");

        let reply = match (*outcome, *exit, *code, *tree, *writer_tree, *branch) {
            ("ok", "0", "-", "-", "-", "-") => ExpectedReply::Ok,
            ("refused", "5", "not_writer_tree", tree, writer_tree, MAIN) => {
                ExpectedReply::Refused {
                    tree: Side::parse(tree, "error tree"),
                    writer_tree: Side::parse(writer_tree, "error writer_tree"),
                }
            }
            _ => panic!("fixture parse: invalid reply shape for {id}"),
        };
        let stored = match (*status, *reason) {
            ("present", "-") => Stored::Present,
            ("removed", reason)
                if (1..=32).contains(&reason.len())
                    && reason.bytes().all(|byte| byte.is_ascii_lowercase()) =>
            {
                Stored::Removed(reason.to_owned())
            }
            _ => panic!("fixture parse: invalid stored removal shape for {id}"),
        };
        Self {
            invocation: Side::parse(invocation, "invocation"),
            reply,
            stored,
            files: [
                FileDelta::parse(w, "writer working map"),
                FileDelta::parse(r, "reader working map"),
            ],
            commits: match *commits {
                "0" => 0,
                "1" => 1,
                _ => panic!("fixture parse: invalid ref commit count for {id}"),
            },
            intents: match *intents {
                "same" => IntentDelta::Same,
                "done" => IntentDelta::Done,
                _ => panic!("fixture parse: invalid runtime intent delta for {id}"),
            },
        }
    }
}

fn read_cases(case_name: &str) -> [Case; 2] {
    let path = std::path::absolute(Path::new(MANIFEST).join(FIXTURE))
        .expect("fixture path: resolve absolute File::open operand");
    println!(
        "R4C12_OPEN case={case_name} manifest={MANIFEST} file={}",
        path.display()
    );
    let file = File::open(&path).unwrap_or_else(|error| {
        panic!(
            "fixture File::open {:?} on {}: {error}",
            error.kind(),
            path.display()
        )
    });
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .expect("fixture read: read bounded bytes");
    assert!(
        bytes.len() <= MAX_BYTES,
        "fixture parse: expected EOF within 2048 bytes"
    );
    let source = std::str::from_utf8(&bytes).expect("fixture parse: expected ASCII");
    let source = source
        .strip_suffix('\n')
        .expect("fixture parse: missing final LF");
    let lines: Vec<_> = source.split('\n').collect();
    let [header, writer, reader] = lines.as_slice() else {
        panic!("fixture parse: expected exactly three LF-terminated lines");
    };
    for line in &lines {
        assert!(
            (1..=96).contains(&line.len())
                && line.bytes().all(|byte| (b' '..=b'~').contains(&byte))
                && !line.starts_with(' ')
                && !line.ends_with(' ')
                && !line.contains("  "),
            "fixture parse: invalid line {line:?}"
        );
    }
    assert_eq!(*header, "r4c12-removal-pair-v1", "fixture parse: header");
    [
        Case::parse(writer, "rm-confirm"),
        Case::parse(reader, "rm-reader"),
    ]
}

fn ok(reply: Reply, step: &str) -> Reply {
    assert_eq!(reply.outcome, Outcome::Ok, "{step}: {reply:?}");
    assert_eq!(reply.exit, 0, "{step}: exit");
    assert_eq!(reply.error, None, "{step}: error");
    reply
}

fn cli(side: Side) -> Ctx {
    Ctx {
        door: Door::Cli,
        branch: Some(MAIN.into()),
        agent: Some(ACTOR.into()),
        tree: Some(side.root().into()),
        env: BTreeMap::from([
            ("CLAUDECODE".into(), "1".into()),
            ("CLAUDE_CODE_SESSION_ID".into(), SESSION_ID.into()),
        ]),
        no_dedupe: true,
        ..Ctx::default()
    }
}

fn old_path() -> PathVal {
    PathVal {
        root: "project".into(),
        text: OLD.into(),
    }
}

fn live_main(store: &Store) -> &Ref {
    let main = store.dag.live(MAIN).expect("observation: live main");
    assert_eq!(main.name, MAIN);
    assert_eq!(main.kind, RefKind::Work);
    main
}

fn runtime(store: &mut Store, ctx: &Ctx) -> Box<RuntimeSnap> {
    let Data::Runtime(snapshot) = ok(store.run(&Cmd::Runtime, ctx), "observe Runtime").data else {
        panic!("observation: expected typed Runtime");
    };
    snapshot
}

type History = (Vec<Commit>, Vec<(String, RefMove, u64)>);

fn history(store: &mut Store, ctx: &Ctx) -> History {
    let Data::History(commits, moves) = ok(
        store.run(
            &Cmd::History {
                ref_: Some(MAIN.into()),
                since_seq: 0,
            },
            ctx,
        ),
        "observe History",
    )
    .data
    else {
        panic!("observation: expected typed History");
    };
    (commits, moves)
}

#[derive(Debug, PartialEq)]
struct Committed {
    main: Ref,
    snapshot: Box<Snapshot>,
    folded: Rc<State>,
    history: History,
}

impl Committed {
    fn read(store: &mut Store, ctx: &Ctx) -> Self {
        let main = live_main(store).clone();
        let tip = main
            .tip
            .expect("observation: main has a commit after FileAdd");
        let folded = store.dag.state_at(Some(tip), &store.alloc);
        let reply = ok(
            store.run(
                &Cmd::State {
                    ref_: Some(MAIN.into()),
                    at: None,
                    parts: None,
                },
                ctx,
            ),
            "observe State",
        );
        assert_eq!(reply.branch.as_deref(), Some(MAIN), "State reply ref");
        assert_eq!(reply.rev, Some(tip), "State reply revision");
        let Data::State(snapshot) = reply.data else {
            panic!("observation: expected typed State");
        };
        assert_eq!(snapshot.ref_.as_deref(), Some(MAIN), "State view ref");
        assert_eq!(snapshot.commit, Some(tip), "State view tip");
        assert_eq!(snapshot.parts, [true; 3], "State view parts");
        Self {
            main,
            snapshot,
            folded,
            history: history(store, ctx),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WorkingTree {
    root: String,
    volume: String,
    caps: VolumeCaps,
    files: BTreeMap<String, SimFile>,
}

impl WorkingTree {
    fn read(store: &Store, side: Side) -> Self {
        let root = side.root();
        let tree = &store.files.fs.trees[root];
        assert_eq!(tree.root, root, "working tree root");
        assert_eq!(tree.volume, VOLUME, "working tree volume");
        assert_eq!(tree.caps, VolumeCaps::NTFS, "working tree capabilities");
        Self {
            root: tree.root.clone(),
            volume: tree.volume.clone(),
            caps: tree.caps,
            files: tree.files.clone(),
        }
    }

    fn check_entry(&self) {
        assert_eq!(self.files.len(), FILES.len(), "{} entry files", self.root);
        for (path, bytes) in FILES {
            assert_eq!(self.files[path].bytes, bytes, "{} {path} bytes", self.root);
        }
        assert_ne!(self.files[OLD].id, self.files[KEEP].id);
    }
}

#[derive(Debug, PartialEq)]
struct Observations {
    committed: Committed,
    working: [WorkingTree; 2],
    runtime: Box<RuntimeSnap>,
    designation: Vec<Designated>,
    intents: Vec<IntentRow>,
}

impl Observations {
    fn read(store: &mut Store, ctx: &Ctx) -> Self {
        let runtime = runtime(store, ctx);
        assert_eq!(
            runtime.intents, store.files.intents,
            "Runtime intent projection"
        );
        Self {
            committed: Committed::read(store, ctx),
            working: [
                WorkingTree::read(store, Side::Writer),
                WorkingTree::read(store, Side::Reader),
            ],
            runtime,
            designation: store.designation(),
            intents: store.files.intents.clone(),
        }
    }
}

fn create_trees(store: &mut Store) {
    for side in [Side::Writer, Side::Reader] {
        let root = side.root();
        let result = ok(
            store.run(
                &Cmd::EnvTree {
                    tree: root.into(),
                    volume: Some(VOLUME.into()),
                    caps: Some(VolumeCaps::NTFS),
                    ops: FILES
                        .into_iter()
                        .map(|(path, bytes)| TreeOp::Write {
                            path: path.into(),
                            bytes: bytes.to_vec(),
                            btime_ns: None,
                        })
                        .collect(),
                },
                &Ctx::default(),
            ),
            "setup EnvTree",
        );
        assert_eq!(
            result.data,
            Data::Tree(TreeData {
                tree: root.into(),
                files: 2,
                dirs: 0
            })
        );
    }
}

fn grant_session(store: &mut Store, writer: &Ctx) -> (String, u64) {
    let slots = ok(
        store.run(
            &Cmd::EnvSlots(EnvSlots {
                hold: vec![SESSION.into()],
                ..EnvSlots::default()
            }),
            writer,
        ),
        "setup EnvSlots",
    );
    let Data::Slots(slots) = slots.data else {
        panic!("setup: expected typed EnvSlots result");
    };
    assert_eq!(slots.held, [SESSION], "setup held session");
    assert!(
        slots.unheld.is_empty() && slots.readable,
        "setup slot access"
    );

    let before = live_main(store).clone();
    let history_before = history(store, writer);
    let grant = ok(
        store.run(
            &Cmd::Claim {
                ids: Vec::new(),
                next: false,
                scope: None,
                role: Some(ROLE.into()),
                agent: None,
                ttl: None,
                start: false,
                run: None,
                session: true,
            },
            writer,
        ),
        "setup Claim session role",
    );
    assert_eq!(live_main(store), &before, "session claim main ref");
    assert_eq!(
        history(store, writer),
        history_before,
        "session claim History"
    );
    let [yield_] = grant.yields.as_slice() else {
        panic!("setup Claim: expected one procedure yield");
    };
    assert_eq!(yield_.proc, "tx.claim");
    let [grant] = yield_.rows.as_slice() else {
        panic!("setup Claim: expected one grant");
    };
    let grant_field = |name| {
        grant
            .iter()
            .find_map(|(key, value)| (key == name).then_some(value.as_str()))
            .unwrap_or_else(|| panic!("setup Claim: missing {name}"))
    };
    let lease = grant_field("lease");
    let id = lease
        .strip_prefix("L-")
        .and_then(|id| id.parse::<u64>().ok())
        .expect("setup Claim: lease ID L-<n>");
    assert_eq!(lease, format!("L-{id}"));
    let token: u64 = grant_field("token")
        .parse()
        .expect("setup Claim: fencing token");
    assert_eq!(grant_field("holder"), ACTOR);
    assert_eq!(grant_field("role"), ROLE);
    assert_eq!(grant_field("branch"), MAIN);

    let runtime = runtime(store, writer);
    let [grant] = runtime.leases.as_slice() else {
        panic!("setup Claim: expected one live session lease in Runtime");
    };
    assert_eq!(grant.live, Live::Alive);
    let row = &grant.lease;
    assert_eq!(row.id, id, "Runtime lease id");
    assert_eq!(row.token, token, "Runtime fencing token");
    assert_eq!(row.holder, ACTOR, "Runtime lease holder");
    assert_eq!(row.role, ROLE, "Runtime lease role");
    assert_eq!(row.branch, MAIN, "Runtime lease branch");
    assert_eq!(row.kind, LeaseKind::Role);
    assert_eq!(row.anchor, AnchorKind::Session);
    assert_eq!(row.session.as_deref(), Some(SESSION));
    assert!(row.session_role);
    assert_eq!(row.task, None);
    assert_eq!(row.run, None);
    assert_eq!(row.ended, None);
    assert!(!row.run_scoped);
    (lease.into(), id)
}

fn check_writer_binding(entry: &Observations) {
    let [head] = entry.runtime.heads.as_slice() else {
        panic!("setup: expected only the writer's directory binding");
    };
    assert_eq!(head.kind, HeadKind::Directory);
    assert_eq!(head.key, Side::Writer.root());
    assert_eq!(head.target, Target::Ref(MAIN.into()));
    assert!(head.designated);
    assert_eq!(head.expected_ref, None);
    assert_eq!(head.base, None);
    assert_eq!(
        entry.designation,
        [Designated {
            branch: MAIN.into(),
            tree: Side::Writer.root().into(),
            expected_ref: None,
            base: None
        }]
    );
}

fn check_registered(entry: &Committed, artifact: Nid) {
    let snapshot = &entry.snapshot;
    assert_eq!(
        snapshot.nodes.len(),
        2,
        "setup: only project root and artifact"
    );
    let node = &entry.folded.nodes[&artifact];
    assert!(node.tomb.is_none());
    assert_eq!(node.kind, "artifact");
    assert_eq!(node.status, "present");
    assert_eq!(node.resolution, "none");
    assert_eq!(node.fields.get("path"), Some(&Value::Path(old_path())));
    assert_eq!(
        node.fields.get("root"),
        Some(&Value::Text("project".into()))
    );
    assert_eq!(
        node.fields.get("origin_path"),
        Some(&Value::Path(old_path()))
    );
    assert!(matches!(node.fields.get("oid"), Some(Value::Oid(_))));
    assert_eq!(
        node.fields.get("bytes"),
        Some(&Value::Int(FILES[0].1.len() as i64))
    );
    for field in [
        "reason",
        "replaced_by",
        "observed_git",
        "observed_blob",
        "relink",
    ] {
        assert_eq!(node.fields.get(field), None, "setup artifact {field}");
    }
    let root = snapshot
        .nodes
        .iter()
        .find(|row| row.id != artifact)
        .expect("setup project root node");
    assert!(root.node.tomb.is_none());
    assert_eq!(root.node.kind, "area");
    assert_eq!(
        root.node.fields.get("root"),
        Some(&Value::Text("project".into()))
    );
    assert_eq!(entry.folded.nodes[&root.id], root.node);
    for row in &snapshot.nodes {
        assert!(
            row.node.out.iter().all(|(edge, props)| {
                edge.dst != artifact && edge.disc.is_none() && props.anchor.is_none()
            }),
            "setup: no artifact referrers or file anchors"
        );
    }
    let typed = snapshot
        .nodes
        .iter()
        .find(|row| row.id == artifact)
        .expect("setup typed artifact");
    assert_eq!(
        &typed.node, node,
        "setup: typed artifact agrees with folded state"
    );
}

struct Replay {
    store: Store,
    writer: Ctx,
    reader: Ctx,
    lease_id: u64,
    artifact: Nid,
    entry: Observations,
}

impl Replay {
    fn prepare() -> Self {
        let mut store = Store::new();
        create_trees(&mut store);
        let mut writer = cli(Side::Writer);
        let mut reader = cli(Side::Reader);
        let init = ok(
            store.run(
                &Cmd::Init {
                    seed: 94_412,
                    params: vec!["hooks.session-start.orchestrator-lease=true".into()],
                    default_branch: None,
                    tree: writer.tree.clone(),
                },
                &writer,
            ),
            "setup Init",
        );
        assert!(matches!(init.data, Data::Init(..)));
        assert_eq!(init.branch.as_deref(), Some(MAIN));
        let (lease, lease_id) = grant_session(&mut store, &writer);
        writer.lease = Some(lease.clone());
        reader.lease = Some(lease);
        let add = ok(
            store.run(
                &Cmd::FileAdd {
                    paths: vec![OLD.into()],
                    kind: None,
                    root: None,
                },
                &writer,
            ),
            "setup FileAdd project:old.txt",
        );
        let Data::FileAdd(rows) = add.data else {
            panic!("setup FileAdd: expected typed file data");
        };
        let [(path, artifact, created)] = rows.as_slice() else {
            panic!("setup FileAdd: expected one registration");
        };
        assert_eq!(*path, old_path());
        assert!(*created);
        let artifact = *artifact;

        let entry = Observations::read(&mut store, &writer);
        assert_eq!(entry.committed.main.tip, add.commit, "registration landing");
        check_writer_binding(&entry);
        check_registered(&entry.committed, artifact);
        let [w, r] = &entry.working;
        w.check_entry();
        r.check_entry();
        for writer_file in w.files.values() {
            assert!(
                r.files
                    .values()
                    .all(|reader_file| reader_file.id != writer_file.id)
            );
        }
        assert!(entry.intents.is_empty(), "setup: empty intent ledger");
        assert_eq!(store.env.wall_ms, 1_790_000_000_000);
        assert_eq!(store.env.boot_no, 1);
        assert_eq!(store.env.boot_ns, 1_000_000_000);
        assert!(!store.env.unknown);

        Self {
            store,
            writer,
            reader,
            lease_id,
            artifact,
            entry,
        }
    }

    fn classify(&self, side: Side, ctx: &Ctx) -> TreeCtx {
        let caller = self
            .store
            .resolve(ctx, false)
            .expect("setup resolve caller");
        assert_eq!(caller.branch, MAIN);
        assert_eq!(caller.tree.as_deref(), Some(side.root()));
        assert_eq!(caller.actor, ACTOR);
        assert_eq!(caller.role, ROLE);
        assert_eq!(caller.session.as_deref(), Some(SESSION));
        assert_eq!(caller.lease, Some(self.lease_id));
        assert!(!caller.env_lease);
        assert!(caller.detached.is_none());
        let tree = self
            .store
            .tree_ctx(&caller, ctx)
            .expect("setup resolve tree");
        assert_eq!(tree.root, side.root());
        assert_eq!(tree.cwd, side.root());
        assert!(tree.eligible);
        assert_eq!(tree.writer, side == Side::Writer);
        assert_eq!(tree.writer_tree.as_deref(), Some(Side::Writer.root()));
        tree
    }
}

fn remove() -> Cmd {
    Cmd::FileRm {
        paths: vec![OLD.into()],
        reason: Some("retired".into()),
        replaced_by: None,
        trash: false,
        recursive: false,
        yes: true,
    }
}

fn score_reply(case: &Case, reply: &Reply) {
    match case.reply {
        ExpectedReply::Ok => {
            assert_eq!(reply.outcome, Outcome::Ok, "FileRm outcome: {reply:?}");
            assert_eq!(reply.exit, 0, "FileRm exit");
            assert_eq!(reply.error, None, "FileRm error");
        }
        ExpectedReply::Refused { .. } => {
            assert_eq!(reply.outcome, Outcome::Refused, "FileRm outcome: {reply:?}");
            assert_eq!(reply.exit, 5, "FileRm exit");
            let refusal = reply.error.as_ref().expect("FileRm typed refusal");
            assert_eq!(refusal.exit, 5, "FileRm refusal exit");
            assert_eq!(refusal.code, "not_writer_tree", "FileRm refusal code");
        }
    }
}

fn typed_diagnostic<'a>(refusal: &'a Refusal, name: &str) -> &'a str {
    let mut matching = refusal.keys.iter().filter(|(key, _)| key == name);
    let (_, value) = matching
        .next()
        .unwrap_or_else(|| panic!("FileRm diagnostic {name}: missing key"));
    assert!(
        matching.next().is_none(),
        "FileRm diagnostic {name}: duplicate key"
    );
    value
        .as_str()
        .unwrap_or_else(|| panic!("FileRm diagnostic {name}: expected Kv::Str"))
}

fn score_stored(case: &Case, node: &Node) {
    assert_eq!(node.status, case.stored.status(), "stored artifact status");
    assert_eq!(
        node.fields.get("reason"),
        case.stored.reason().as_ref(),
        "stored removal reason"
    );
}

fn score_working(case: &Case, before: &Observations, after: &Observations) {
    for ((entry, actual), delta) in before.working.iter().zip(&after.working).zip(case.files) {
        let mut expected = entry.clone();
        if let FileDelta::Absent = delta {
            expected.files.remove(OLD).expect("entry old.txt");
        }
        assert_eq!(actual, &expected, "working file map at {}", entry.root);
    }
}

fn score_commit_count(case: &Case, before: &Committed, after: &Committed) {
    let count = after
        .history
        .0
        .len()
        .checked_sub(before.history.0.len())
        .expect("History retained all entry commits");
    assert_eq!(count, case.commits, "added History commits");
    assert_eq!(
        after.main.ref_seq_next,
        before.main.ref_seq_next + count as u64,
        "main next sequence"
    );
    assert_eq!(after.history.1, before.history.1, "History ref moves");
    assert_eq!(
        after.main.tip,
        after.history.0.last().map(|commit| commit.seq),
        "main tip joins typed History"
    );
}

fn score_intents<'a>(
    case: &Case,
    before: &Observations,
    after: &'a Observations,
) -> Option<&'a IntentRow> {
    let appended = after
        .intents
        .strip_prefix(before.intents.as_slice())
        .expect("retained entry intents");
    match case.intents {
        IntentDelta::Same => {
            assert!(appended.is_empty(), "no appended Runtime intents");
            None
        }
        IntentDelta::Done => {
            let [row] = appended else {
                panic!("expected exactly one appended Runtime intent: {appended:?}");
            };
            assert_eq!(row.state, IntentState::Done);
            Some(row)
        }
    }
}

fn check_writer(mut replay: Replay, tree: &TreeCtx, action: &Cmd, case: &Case) {
    let reply = replay.store.run(action, &replay.writer);
    score_reply(case, &reply);
    let Data::Intent(data) = &reply.data else {
        panic!("writer FileRm: expected typed completed intent");
    };
    let [item] = data.items.as_slice() else {
        panic!("writer FileRm: expected one item, got {:?}", data.items);
    };
    assert_eq!(item.src, old_path());
    assert_eq!(item.dst, None);
    assert_eq!(item.outcome, "done");
    let id = data
        .intent
        .as_deref()
        .expect("writer FileRm: reported intent");
    let intent = id
        .strip_prefix("i-")
        .and_then(|id| id.parse::<u64>().ok())
        .expect("writer FileRm: reported intent i-<n>");
    assert_eq!(id, format!("i-{intent}"));
    assert!(data.impact.is_none());
    assert!(data.globs.is_empty());

    let after = Observations::read(&mut replay.store, &replay.writer);
    let before = &replay.entry;
    let landed = &after.committed;
    let entry = &before.committed;
    score_stored(case, &landed.folded.nodes[&replay.artifact]);
    score_working(case, before, &after);
    score_commit_count(case, entry, landed);

    let (commit, previous) = landed.history.0.split_last().expect("landed History");
    assert_eq!(previous, entry.history.0, "retained History commits");
    let tip = landed.main.tip.expect("writer main tip");
    let parent = entry.main.tip.expect("entry main tip");
    assert_eq!(commit.seq, tip);
    assert_eq!(commit.parents, [parent], "removal commit parent");
    assert_eq!(commit.ref_id, entry.main.id);
    assert_eq!(commit.ref_seq, entry.main.ref_seq_next);
    let mut expected_ref = entry.main.clone();
    expected_ref.tip = Some(tip);
    expected_ref.ref_seq_next += 1;
    expected_ref.moves.push(RefMove {
        old: Some(parent),
        new: Some(tip),
        reason: MoveReason::Commit,
        actor: ACTOR.into(),
        hlc: commit.append_hlc,
    });
    assert_eq!(landed.main, expected_ref, "complete main ref after removal");
    assert_eq!(reply.branch.as_deref(), Some(MAIN));
    assert_eq!(reply.rev, Some(parent));
    assert_eq!(reply.commit, Some(tip));
    assert_eq!(reply.rev_new, Some(tip));

    let row = score_intents(case, before, &after).expect("writer completed removal intent");
    assert_eq!(row.id, intent, "intent join by reported ID");
    assert_eq!(row.commit, Some(tip), "intent join by landed commit");
    assert_eq!(row.op, IntentOp::Rm);
    assert_eq!(row.branch, MAIN);
    assert!(!row.git && !row.recursive && !row.recovered);
    assert_eq!(row.tree, case.invocation.root(), "writer invocation tree");
    assert_eq!(row.tree, tree.root, "writer resolved root");
    let [item] = row.items.as_slice() else {
        panic!("writer intent ledger: expected one completed item");
    };
    assert_eq!(item.src, old_path());
    assert_eq!(item.dst, None);
    assert!(!item.dir);
    assert_eq!(item.outcome, 1, "writer intent ledger item done");

    let mut expected_folded = (*entry.folded).clone();
    let expected_node = expected_folded
        .nodes
        .get_mut(&replay.artifact)
        .expect("entry folded artifact");
    expected_node.status = case.stored.status().into();
    match case.stored.reason() {
        Some(reason) => {
            expected_node.fields.insert("reason".into(), reason);
        }
        None => {
            expected_node.fields.remove("reason");
        }
    }
    let mut expected_snapshot = entry.snapshot.clone();
    expected_snapshot.commit = Some(tip);
    let expected_row = expected_snapshot
        .nodes
        .iter_mut()
        .find(|row| row.id == replay.artifact)
        .expect("entry artifact local row");
    expected_row.node = expected_node.clone();
    expected_row.local.0 = tip;
    expected_row.local.2 = tip;
    assert_eq!(
        landed.folded.as_ref(),
        &expected_folded,
        "complete folded State"
    );
    assert_eq!(landed.snapshot, expected_snapshot, "complete typed State");
}

fn check_reader(mut replay: Replay, tree: &TreeCtx, action: &Cmd, case: &Case) {
    let reply = replay.store.run(action, &replay.reader);
    score_reply(case, &reply);
    let ExpectedReply::Refused {
        tree: expected_tree,
        writer_tree,
    } = case.reply
    else {
        panic!("reader FileRm: expected a refusal observation");
    };
    let refusal = reply.error.as_ref().expect("reader FileRm typed refusal");
    assert_eq!(refusal.keys.len(), 3, "FileRm diagnostic key count");
    let actual_tree = typed_diagnostic(refusal, "tree");
    assert_eq!(
        actual_tree,
        case.invocation.root(),
        "reader invocation tree"
    );
    assert_eq!(actual_tree, tree.root, "reader resolved root");
    assert_eq!(actual_tree, expected_tree.root(), "FileRm diagnostic tree");
    assert_eq!(
        typed_diagnostic(refusal, "writer_tree"),
        writer_tree.root(),
        "FileRm diagnostic writer_tree"
    );
    assert_eq!(
        typed_diagnostic(refusal, "ref"),
        MAIN,
        "FileRm diagnostic ref"
    );
    assert_eq!(reply.data, Data::None, "reader refusal has no completion");
    assert_eq!(reply.commit, None, "reader refusal has no commit");
    assert_eq!(reply.rev_new, None, "reader refusal has no new revision");

    let after = Observations::read(&mut replay.store, &replay.reader);
    let before = &replay.entry;
    score_stored(case, &after.committed.folded.nodes[&replay.artifact]);
    score_working(case, before, &after);
    score_commit_count(case, &before.committed, &after.committed);
    assert!(score_intents(case, before, &after).is_none());
    assert_eq!(&after, before, "complete entry observations after refusal");
}

#[test]
fn r4c12_rm_confirm() {
    let [writer_case, _] = read_cases("r4c12_rm_confirm");
    let writer = Replay::prepare();
    let tree = writer.classify(Side::Writer, &writer.writer);
    check_writer(writer, &tree, &remove(), &writer_case);
}

#[test]
fn r4c12_rm_reader() {
    let [writer_case, reader_case] = read_cases("r4c12_rm_reader");
    let writer = Replay::prepare();
    let reader = Replay::prepare();
    assert_eq!(writer.artifact, reader.artifact, "matched artifact ID");
    assert_eq!(
        writer.entry, reader.entry,
        "matched pre-action observations"
    );
    assert_eq!(
        Ctx {
            tree: reader.reader.tree.clone(),
            ..writer.writer.clone()
        },
        reader.reader,
        "matched action contexts apart from tree"
    );
    let writer_tree = writer.classify(Side::Writer, &writer.writer);
    let reader_tree = reader.classify(Side::Reader, &reader.reader);
    let action = remove();
    check_writer(writer, &writer_tree, &action, &writer_case);
    check_reader(reader, &reader_tree, &action, &reader_case);
}
