//! Streams of the file-link group F with its environment commands ([API §12], §6.5, §6.6): [API §19] example 13
//! (`EnvTree`, `EnvGit`, `WorktreeBind`, `LinkFile`, a directory `FileMv`, a raw move and the `LinksSync` that re-binds
//! it) and the commands' rules, refusals and runtime rows, each against the section it cites.

use super::*;
use crate::api::{Data, Door};
use crate::canon::{self, Header};
use crate::dag::{Provenance, Stage};
use crate::err::{Kv, Refusal};
use crate::links::{EnvGitCommit, EnvHead, IntentState};
use crate::r4::strings::State as LinkState;
use crate::r4::tree::{Stat, StatOut, TreeOp};
use crate::r4::uid::FileStatus;
use crate::schema::{Item, ItemKey, PolicyItem};
use crate::state::{
    Aspect, Changeset, Conflict, EdgeKey, EdgeProps, KState, KVal, Key, OBSERVATION, Side, State,
};
use crate::tx::Take;
use crate::value::{Algo, MoveClass, PathVal, Uid, Value};
use std::collections::BTreeMap;

mod r4c25_ordinary_window_cap;

const TREE: &str = "C:/work/moirai";
const HEAD: &str = "sha1:3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c";
const API_TEXT: &str = "# API\n\n## Commands\n\nTx, Mutation and Apply.\n";

fn w(path: &str, text: &str) -> TreeOp {
    TreeOp::Write {
        path: path.into(),
        bytes: text.as_bytes().to_vec(),
        btime_ns: None,
    }
}

fn mkdir(path: &str) -> TreeOp {
    TreeOp::Mkdir {
        path: path.into(),
        case_sensitive: None,
    }
}

fn mv(from: &str, to: &str) -> TreeOp {
    TreeOp::Mv {
        from: from.into(),
        to: to.into(),
    }
}

fn env_tree(ops: Vec<TreeOp>) -> Cmd {
    Cmd::EnvTree {
        tree: TREE.into(),
        volume: Some("C".into()),
        caps: None,
        ops,
    }
}

/// The git history of example 13: one root commit on `refs/heads/main` holding both files, HEAD of the tree.
fn env_git(commit: &str, tree: &[(&str, &str)], parents: &[&str]) -> Cmd {
    Cmd::EnvGit {
        repo: "moirai".into(),
        algo: Some(Algo::Sha1),
        commits: vec![EnvGitCommit {
            id: commit.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            committer_time: 1_789_999_000,
            author_time: 1_789_999_000,
            tree: tree
                .iter()
                .map(|(p, b)| (p.to_string(), b.to_string()))
                .collect(),
        }],
        refs: vec![("refs/heads/main".into(), Some(commit.into()))],
        heads: vec![(TREE.into(), EnvHead::Ref("refs/heads/main".into()))],
    }
}

/// The orchestrator in the tree of example 13.
fn in_tree() -> Ctx {
    Ctx {
        tree: Some(TREE.into()),
        ..orch()
    }
}

/// The stream of example 02 through `n` = 4, then example 13's `EnvTree`, `EnvGit` and `WorktreeBind`.
fn bound() -> S {
    let mut s = S::base();
    let mut ctx = orch();
    ctx.key = Some("plan-api".into());
    s.ok(
        tx(vec![
            node(
                "api",
                "task",
                &[("title", t("Ship the Store API")), ("priority", t("P1"))],
            ),
            child("ch", "Write the chapter", Target::Var("api".into())),
            child("ex", "Write the examples", Target::Var("api".into())),
            Stmt::Link {
                src: Target::Var("ch".into()),
                kind: "blocks".into(),
                dst: Target::Var("ex".into()),
                pinned: None,
            },
        ]),
        ctx,
    );
    let r = s.ok(
        env_tree(vec![
            mkdir("docs"),
            w("docs/api.md", API_TEXT),
            w("docs/notes.md", "notes\n"),
        ]),
        Ctx::default(),
    );
    let Data::Tree(d) = &r.data else {
        panic!("{:?}", r.data)
    };
    assert_eq!((d.tree.as_str(), d.files, d.dirs), (TREE, 2, 1));
    let r = s.ok(
        env_git(
            HEAD,
            &[
                (
                    "docs/api.md",
                    "sha1:4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d",
                ),
                (
                    "docs/notes.md",
                    "sha1:5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e",
                ),
            ],
            &[],
        ),
        Ctx::default(),
    );
    assert_eq!(r.data, Data::Git("moirai".into(), 1));
    s
}

fn bind(s: &mut S) -> Reply {
    s.ok(
        Cmd::WorktreeBind {
            dir: TREE.into(),
            ref_: "main".into(),
            replace: false,
        },
        orch(),
    )
}

fn link(s: &mut S, n: u32, spec: &str) -> Reply {
    s.ok(
        Cmd::LinkFile {
            node: Target::Id(Nid(n)),
            specs: vec![spec.into()],
            watch: None,
            planned: false,
            quote: None,
            end: None,
        },
        in_tree(),
    )
}

fn row<'a>(r: &'a Reply, k: &str) -> &'a str {
    r.yields[0].rows[0]
        .iter()
        .find(|(n, _)| n == k)
        .map(|(_, v)| v.as_str())
        .unwrap_or_else(|| panic!("no {k} in {:?}", r.yields))
}

/// The six values of an observation composite.
type Composite = Option<Vec<Option<Value>>>;

fn obs(r: &Reply, n: u32) -> (Composite, Composite) {
    let get = |k: &KState| match k {
        KState::Plain(Some(KVal::Observation(v))) => Some(v.clone()),
        _ => None,
    };
    let (b, a) = &r.diff[&Key::Node(Nid(n), Aspect::Observation)];
    (get(b), get(a))
}

fn path(text: &str) -> Option<Value> {
    Some(Value::Path(PathVal {
        root: "project".into(),
        text: text.into(),
    }))
}

const HEAD2: &str = "sha1:6f6f6f6f6f6f6f6f6f6f6f6f6f6f6f6f6f6f6f6f";

fn sync(key: Option<&str>) -> (Cmd, Ctx) {
    let mut ctx = in_tree();
    ctx.key = key.map(str::to_string);
    (
        Cmd::LinksSync {
            scope: None,
            budget_ms: None,
            since: None,
            deep: false,
            all: false,
            force: false,
        },
        ctx,
    )
}

/// Example 13 through the directory move and the raw move ([API §19]).
fn moved() -> S {
    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    s.ok(
        Cmd::FileMv {
            srcs: vec!["docs".into()],
            dst: "handbook".into(),
            git: false,
            retry_ms: None,
        },
        in_tree(),
    );
    s.ok(
        env_tree(vec![mv("handbook/api.md", "handbook/reference.md")]),
        Ctx::default(),
    );
    s
}

/// On `main` an automatic re-bind needs the observation committed in the writer tree's HEAD ([F18 §2.6] I-F6 item 5):
/// the raw move of example 13, not yet committed, resolves `moved-auto` by file id and the settle writes no re-bind —
/// example 13's last step, which re-binds it, disagrees with the rule (a spec finding of WP-92), and the rule holds
/// ([API §19]).
#[test]
fn main_rebinds_only_a_committed_move() {
    let mut s = moved();
    let (c, ctx) = sync(None);
    let r = s.ok(c, ctx);
    assert_eq!((r.rev, r.rev_new), (Some(3), None));
    assert_eq!(row(&r, "rebound"), "[]");
    assert_eq!(row(&r, "states"), r#"{"moved-auto":1}"#);
    assert_eq!(row(&r, "commit"), "null");
    // The settle's runtime rows still follow: `FILEOBS` keeps the file's identity for the next settle.
    assert!(s.st.files.rt.fileobs.contains_key(&(5, TREE.to_string())));
}

/// [API §19] example 13, computed values: the tree and history, the designated binding with its expected ref and base,
/// the capture with its root and file nodes, the directory move with its intent, `path_moves` entry and CK-5 `hlc`, a
/// raw move committed in the tree's history, and the settle that re-binds it by file id ([API §12.1]–§12.4, §12.6,
/// §6.2 CK-4, CK-5; [F18 §2.6] I-F6).
#[test]
fn example_13_file_mv() {
    let mut s = bound();
    let b = bind(&mut s);
    let Data::Bind(bd) = &b.data else { panic!() };
    assert!(bd.designated && b.warnings.is_empty());
    assert_eq!(bd.expected_ref.as_deref(), Some("main"));
    assert_eq!(bd.base.as_deref(), Some(HEAD));
    assert_eq!((b.branch.as_deref(), b.rev), (Some("main"), Some(1)));
    let hlc0 = s.st.hlc.seq;
    // LinkFile: the file node #5, the root node #4 and the `at` edge with anchor a1.
    let r = link(&mut s, 2, "docs/api.md:3");
    assert_eq!((r.rev, r.rev_new, r.commit), (Some(1), Some(2), Some(2)));
    assert_eq!(r.other, vec![Nid(4), Nid(5)]);
    assert_eq!(r.yields[0].proc, "tx.link_file");
    assert_eq!(row(&r, "file"), "#5");
    assert_eq!(row(&r, "path"), "project:docs/api.md");
    assert_eq!(row(&r, "anchor"), "a1");
    assert_eq!(row(&r, "kind"), "quote");
    assert_eq!(row(&r, "created"), "true");
    assert_eq!(
        s.st.dag.commits[&2].hlc,
        hlc0 + 1,
        "CK-4: LinkFile's commit follows the binding"
    );
    let st = s.st.dag.state_at(Some(2), &s.st.alloc);
    let area = &st.nodes[&Nid(4)];
    assert_eq!(
        (area.kind.as_str(), area.text("root"), area.text("title")),
        ("area", Some("project"), Some("root:project"))
    );
    let f = &st.nodes[&Nid(5)];
    assert_eq!(f.kind, "artifact");
    assert_eq!(f.fields.get("origin_path"), path("docs/api.md").as_ref());
    let (_, after) = obs(&r, 5);
    let after = after.unwrap();
    assert_eq!(after[0], path("docs/api.md"));
    assert_eq!(after[2], Some(Value::Int(44)));
    assert_eq!(
        after[3],
        crate::links::git_oid(Algo::Sha1, &crate::links::git_hex(HEAD)).map(Value::Oid)
    );
    assert!(
        after[4].is_some() && after[5].is_none(),
        "observed_blob set, relink absent"
    );
    let (k, p) = st.nodes[&Nid(2)]
        .out
        .iter()
        .find(|(k, _)| k.kind == "at")
        .expect("the at edge");
    assert_eq!(k.dst, Nid(5));
    let a = p.anchor.as_deref().unwrap();
    assert_eq!(
        (a.kind.as_str(), a.mode.as_str(), a.watch.as_str()),
        ("quote", "live", "span")
    );
    assert_eq!(a.hint, Some((3, 3)));
    let text = a.text.as_deref().unwrap();
    assert_eq!(text.quote, b"## Commands");
    assert_eq!(text.prefix, b"# API\n\n");
    assert_eq!(s.st.files.anchors.get(&k.disc.unwrap()), Some(&1));
    assert_eq!(s.st.next_anchor, 2);
    // FileMv of the directory: FsIntent (7), the commit (8), FsIntentDone (9).
    let r = s.ok(
        Cmd::FileMv {
            srcs: vec!["docs".into()],
            dst: "handbook".into(),
            git: false,
            retry_ms: None,
        },
        in_tree(),
    );
    assert_eq!(
        (r.rev, r.rev_new, r.commit, r.exit),
        (Some(2), Some(3), Some(3), 0)
    );
    let Data::Intent(d) = &r.data else { panic!() };
    assert_eq!(d.intent.as_deref(), Some("i-1"));
    assert_eq!(d.items.len(), 1);
    assert_eq!(
        crate::links::intent::item_text(&d.items[0]),
        ("project:docs".into(), Some("project:handbook".into()))
    );
    assert_eq!(d.items[0].outcome, "done");
    assert_eq!(d.repointed, vec![Nid(5)]);
    let c3 = &s.st.dag.commits[&3];
    assert_eq!(c3.stmt_origin, "file-verb");
    assert_eq!(c3.stmt_sym.as_deref(), Some("mv"));
    let pm = d.path_move.as_ref().unwrap();
    assert_eq!(
        pm.hlc, c3.hlc,
        "CK-5: the entry's hlc is the command's first commit's"
    );
    assert_eq!(pm.class, MoveClass::Explicit);
    assert_eq!(
        (pm.from.text.as_str(), pm.to.text.as_str()),
        ("docs/", "handbook/")
    );
    let i = &s.st.files.intents[0];
    assert_eq!(i.state, IntentState::Done);
    assert_eq!(
        (i.hlc, c3.hlc, i.closed_hlc),
        (hlc0 + 2, hlc0 + 3, hlc0 + 4)
    );
    assert_eq!(i.commit, Some(3));
    let (_, after) = obs(&r, 5);
    let after = after.unwrap();
    assert_eq!(after[0], path("handbook/api.md"));
    assert_eq!(
        after[4], None,
        "observed_blob empty until the move is committed"
    );
    assert_eq!(after[5], Some(Value::Text("explicit/intent".into())));
    let st = s.st.dag.state_at(Some(3), &s.st.alloc);
    assert_eq!(
        st.nodes[&Nid(5)].fields.get("aliases"),
        Some(&Value::Set(vec![path("docs/api.md").unwrap()]))
    );
    assert!(
        s.st.files.fs.trees[TREE]
            .files
            .contains_key("handbook/api.md")
    );
    // A raw move, committed in the tree's history, then the settle: `lazy/file-id`.
    let r = s.ok(
        env_tree(vec![mv("handbook/api.md", "handbook/reference.md")]),
        Ctx::default(),
    );
    let Data::Tree(d) = &r.data else { panic!() };
    assert_eq!((d.files, d.dirs), (2, 1));
    s.ok(
        env_git(
            HEAD2,
            &[
                (
                    "handbook/notes.md",
                    "sha1:5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e",
                ),
                (
                    "handbook/reference.md",
                    "sha1:4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d",
                ),
            ],
            &[HEAD],
        ),
        Ctx::default(),
    );
    let (c, ctx) = sync(Some("settle-1"));
    let r = s.ok(c.clone(), ctx.clone());
    assert_eq!(
        (r.rev, r.rev_new, r.commit, r.key.as_deref()),
        (Some(3), Some(4), Some(4), Some("settle-1"))
    );
    let (before, after) = obs(&r, 5);
    assert_eq!(before.unwrap()[0], path("handbook/api.md"));
    let after = after.unwrap();
    assert_eq!(after[0], path("handbook/reference.md"));
    assert_eq!(after[2], Some(Value::Int(44)));
    assert_eq!(
        after[3],
        crate::links::git_oid(Algo::Sha1, &crate::links::git_hex(HEAD2)).map(Value::Oid)
    );
    assert_eq!(
        after[4],
        crate::links::git_oid(Algo::Sha1, &"4d".repeat(20)).map(Value::Oid)
    );
    assert_eq!(after[5], Some(Value::Text("lazy/file-id".into())));
    assert_eq!(r.yields[0].proc, "tx.links_sync");
    assert_eq!(
        row(&r, "rebound"),
        r##"[{"file":"#5","from":"project:handbook/api.md","to":"project:handbook/reference.md","evidence":"file-id"}]"##
    );
    assert_eq!(row(&r, "pending"), "0");
    assert_eq!(row(&r, "states"), r#"{"ok":1}"#);
    assert_eq!(row(&r, "commit"), "s4");
    // An explicit key replays the settle; the runtime rows followed the file.
    let again = s.run(c, ctx);
    assert_eq!(again.outcome, Outcome::Replayed);
    assert_eq!(again.yields, r.yields);
    let rt = s.st.runtime();
    assert_eq!(rt.intents.len(), 1);
    assert!(s.st.files.rt.fileobs.contains_key(&(5, TREE.to_string())));
    assert!(s.st.files.rt.trees[TREE].first_settle_done);
}

/// A second orchestrator: the session role lease L-2 of `orch2` on the slot of `claude:s2`.
fn second_orchestrator(s: &mut S) -> Ctx {
    s.ok(
        Cmd::EnvSlots(crate::clock::EnvSlots {
            hold: vec!["claude:s2".into()],
            ..Default::default()
        }),
        Ctx::default(),
    );
    let mut ctx = Ctx {
        agent: Some("orch2".into()),
        ..Default::default()
    };
    ctx.env.insert("CLAUDECODE".into(), "1".into());
    ctx.env.insert("CLAUDE_CODE_SESSION_ID".into(), "s2".into());
    let r = s.ok(
        Cmd::Claim {
            ids: vec![],
            next: false,
            scope: None,
            role: Some("orchestrator".into()),
            agent: None,
            ttl: None,
            start: false,
            run: None,
            session: true,
        },
        ctx,
    );
    let lease = r.yields[0].rows[0]
        .iter()
        .find(|(k, _)| k == "lease")
        .map(|(_, v)| v.clone())
        .unwrap();
    Ctx {
        lease: Some(lease),
        client: Some("claude".into()),
        tree: Some(TREE.into()),
        ..Default::default()
    }
}

fn fix(target: &str, action: &str) -> crate::links::fix::FixArgs {
    crate::links::fix::FixArgs {
        target: target.into(),
        action: action.into(),
        expect: None,
        to: None,
        at: None,
        same_as: None,
        reason: None,
        replaced_by: None,
        from: None,
    }
}

fn links_fix(a: crate::links::fix::FixArgs) -> Cmd {
    Cmd::LinksFix {
        target: a.target,
        action: a.action,
        expect: a.expect,
        to: a.to,
        at: a.at,
        same_as: a.same_as,
        reason: a.reason,
        replaced_by: a.replaced_by,
        from: a.from,
    }
}

fn file_node(s: &S, n: u32) -> crate::r4::cascade::FileNode {
    let tip = s.st.dag.live("main").and_then(|r| r.tip);
    let st = s.st.dag.state_at(tip, &s.st.alloc);
    crate::links::file_node(Nid(n), &st.nodes[&Nid(n)], 0)
}

fn tip_state(s: &S) -> std::rc::Rc<crate::state::State> {
    let tip = s.st.dag.live("main").and_then(|r| r.tip);
    s.st.dag.state_at(tip, &s.st.alloc)
}

/// `FileAdd` ([API §12.2]): a new file node with its derived uid and the root node, in one `file-verb` commit; a live
/// node at the key is reported, not duplicated; a directory registers with `artifact_kind` `dir`; a missing path is
/// `not_found` (`path`); a replay rebuilds the data ([API §7.5]).
#[test]
fn file_add_registers_and_reports_existing_nodes() {
    let mut s = bound();
    bind(&mut s);
    let add = |paths: &[&str]| Cmd::FileAdd {
        paths: paths.iter().map(|p| p.to_string()).collect(),
        kind: None,
        root: None,
    };
    let mut ctx = in_tree();
    ctx.key = Some("add-1".into());
    let r = s.ok(add(&["docs/notes.md"]), ctx.clone());
    let Data::FileAdd(files) = &r.data else {
        panic!()
    };
    assert_eq!(files.len(), 1);
    assert_eq!((files[0].1, files[0].2), (Nid(5), true));
    assert_eq!(
        crate::links::path_text(&files[0].0),
        "project:docs/notes.md"
    );
    let c = &s.st.dag.commits[&r.rev_new.unwrap()];
    assert_eq!(
        (c.stmt_origin, c.stmt_sym.as_deref()),
        ("file-verb", Some("add"))
    );
    let u = s.st.alloc.uids[&Nid(5)];
    assert_eq!(
        u,
        crate::r4::uid::uid_file("project", "docs/notes.md", None),
        "I-F2"
    );
    assert_eq!(
        s.st.alloc.uids[&Nid(4)],
        crate::r4::uid::uid_root("project")
    );
    let again = s.run(add(&["docs/notes.md"]), ctx);
    assert_eq!(again.outcome, Outcome::Replayed);
    assert_eq!(again.data, r.data);
    let r = s.ok(add(&["notes.md", "docs"]), in_tree());
    let Data::FileAdd(files) = &r.data else {
        panic!()
    };
    assert_eq!(
        (files[0].1, files[0].2),
        (Nid(5), false),
        "a basename expands to the unique match"
    );
    assert!(files[1].2);
    assert_eq!(
        file_node(&s, files[1].1.0).artifact_kind.as_deref(),
        Some("dir")
    );
    s.refused(add(&["docs/none.md"]), in_tree(), "not_found");
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum If1Identity {
    A,
    Other,
}

struct If1FileReuseCase<'a> {
    basename: &'a str,
    first_created: bool,
    first_live: &'static [If1Identity],
    second_created: bool,
    second_id: If1Identity,
    second_live: &'static [If1Identity],
}

fn if1_file_reuse_case(bytes: &[u8]) -> Result<If1FileReuseCase<'_>, &'static str> {
    use If1Identity::{A, Other};

    fn reply(record: &str) -> Result<(bool, If1Identity), &'static str> {
        let Some((created, id)) = record
            .strip_prefix("reply ")
            .and_then(|r| r.split_once(' '))
        else {
            return Err("reply record");
        };
        let created = match created {
            "true" => true,
            "false" => false,
            _ => return Err("reply created flag"),
        };
        let id = match id {
            "A" => A,
            "other" => Other,
            _ => return Err("reply identity"),
        };
        Ok((created, id))
    }

    fn live(record: &str) -> Result<&'static [If1Identity], &'static str> {
        match record {
            "live 0" => Ok(&[]),
            "live 1 A" => Ok(&[A]),
            "live 1 other" => Ok(&[Other]),
            "live 2 A other" => Ok(&[A, Other]),
            _ => Err("post-call live record"),
        }
    }

    if bytes.len() > 256 {
        return Err("file byte cap");
    }
    if bytes.last() != Some(&b'\n')
        || bytes
            .iter()
            .any(|b| *b != b'\n' && !(b' '..=b'~').contains(b))
    {
        return Err("printable ASCII with terminal LF");
    }
    let records: Vec<_> = std::str::from_utf8(bytes)
        .expect("ASCII validated")
        .split_terminator('\n')
        .collect();
    if records.len() != 9 || records.iter().any(|r| r.is_empty() || r.len() > 64) {
        return Err("expected nine nonempty records of at most 64 bytes");
    }
    let [
        "if1-file-reuse-v1",
        seed,
        "live 0",
        "add",
        first_reply,
        first_live,
        "add",
        second_reply,
        second_live,
    ] = records.as_slice()
    else {
        return Err("record order or literal");
    };
    let basename = seed.strip_prefix("seed R ").ok_or("seed record")?;
    if !(1..=32).contains(&basename.len())
        || matches!(basename, "." | "..")
        || !basename.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
    {
        return Err("seed basename");
    }
    let (first_created, A) = reply(first_reply)? else {
        return Err("first reply must bind A");
    };
    let (second_created, second_id) = reply(second_reply)?;
    Ok(If1FileReuseCase {
        basename,
        first_created,
        first_live: live(first_live)?,
        second_created,
        second_id,
        second_live: live(second_live)?,
    })
}

/// Two ordinary adds of an exact key leave the same live holder in each committed view ([F18 §2.1], I-F1).
#[test]
fn file_add_reuses_exact_key_in_committed_view() {
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::path::Path;

    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/canonical/if1-file-reuse-v1.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!(
                "IF1_FILE_REUSE_INPUT_ABSENT: File::open {}: {error}",
                path.display()
            );
        }
        panic!("File::open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take(257)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let case = if1_file_reuse_case(&bytes)
        .unwrap_or_else(|reason| panic!("IF1_FILE_REUSE_PARSE: {}: {reason}", path.display()));
    let basename = case.basename;
    let root = "project";

    let mut s = S::base();
    let seed = s.run(tx(vec![task("seed", "Seed file reuse view")]), orch());
    assert_eq!(seed.outcome, Outcome::Ok, "seed Tx outcome");
    let initial_tip = seed.rev_new.expect("seed Tx committed revision");
    assert_eq!(seed.commit, Some(initial_tip), "seed Tx commit");
    s.ok(
        env_tree(vec![w(basename, "synthetic file\n")]),
        Ctx::default(),
    );
    s.ok(
        env_git(
            HEAD,
            &[(basename, "sha1:4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d")],
            &[],
        ),
        Ctx::default(),
    );
    bind(&mut s);

    let observe = |s: &mut S, phase: &str, expected_tip| {
        let reply = s.run(
            Cmd::State {
                ref_: Some("main".into()),
                at: None,
                parts: None,
            },
            orch(),
        );
        assert_eq!(reply.outcome, Outcome::Ok, "{phase} State outcome");
        assert_eq!(
            reply.branch.as_deref(),
            Some("main"),
            "{phase} State branch"
        );
        assert_eq!(reply.rev, Some(expected_tip), "{phase} State revision");
        let Data::State(snapshot) = reply.data else {
            panic!("{phase} State data");
        };
        assert_eq!(snapshot.ref_.as_deref(), Some("main"), "{phase} State ref");
        assert_eq!(snapshot.commit, Some(expected_tip), "{phase} State commit");

        let mut ids = Vec::new();
        for row in &snapshot.nodes {
            let node = &row.node;
            if node.live()
                && node.kind == "artifact"
                && matches!(node.status.as_str(), "present" | "planned")
            {
                let node_root = node.text("root").expect("live artifact root");
                let Some(Value::Path(node_path)) = node.fields.get("path") else {
                    panic!("{phase} live artifact path");
                };
                if node_root.as_bytes() == root.as_bytes()
                    && node_path.text.as_bytes() == basename.as_bytes()
                {
                    ids.push(row.id);
                }
            }
        }
        ids
    };
    let assert_live = |phase: &str, ids: &[Nid], expected: &[If1Identity], bound| {
        assert_eq!(
            ids.len(),
            expected.len(),
            "{phase} committed exact-key count"
        );
        let actual_a = ids.iter().filter(|&&id| id == bound).count();
        let expected_a = expected.iter().filter(|&&id| id == If1Identity::A).count();
        assert_eq!(
            (actual_a, ids.len() - actual_a),
            (expected_a, expected.len() - expected_a),
            "{phase} committed exact-key identities (A, other)"
        );
    };
    assert_eq!(
        observe(&mut s, "initial", initial_tip).len(),
        0,
        "initial committed exact-key count"
    );

    let add = |s: &mut S, phase: &str, key: &str, expected_created| {
        let mut ctx = in_tree();
        ctx.key = Some(key.into());
        let reply = s.run(
            Cmd::FileAdd {
                paths: vec![basename.into()],
                kind: None,
                root: None,
            },
            ctx,
        );
        assert_eq!(reply.outcome, Outcome::Ok, "{phase} FileAdd outcome");
        assert_eq!(
            reply.branch.as_deref(),
            Some("main"),
            "{phase} FileAdd branch"
        );
        let Data::FileAdd(rows) = &reply.data else {
            panic!("{phase} FileAdd data");
        };
        let [(path, id, created)] = rows.as_slice() else {
            panic!("{phase} FileAdd expected one row, got {}", rows.len());
        };
        assert_eq!(
            path.root.as_bytes(),
            root.as_bytes(),
            "{phase} FileAdd root"
        );
        assert_eq!(
            path.text.as_bytes(),
            basename.as_bytes(),
            "{phase} FileAdd path"
        );
        assert_eq!(*created, expected_created, "{phase} FileAdd created flag");
        let id = *id;
        (reply, id)
    };

    let (first, bound) = add(&mut s, "first", "if1-file-reuse-first", case.first_created);
    assert_eq!(first.rev, Some(initial_tip), "first FileAdd prior revision");
    let first_tip = first.rev_new.expect("first FileAdd committed revision");
    assert_eq!(first.commit, Some(first_tip), "first FileAdd commit");
    let first_ids = observe(&mut s, "after first", first_tip);
    assert_live("after first", &first_ids, case.first_live, bound);

    let (second, reused) = add(
        &mut s,
        "second",
        "if1-file-reuse-second",
        case.second_created,
    );
    assert_eq!(
        reused == bound,
        case.second_id == If1Identity::A,
        "second FileAdd reply identity"
    );
    assert_eq!(second.rev, Some(first_tip), "second FileAdd prior revision");
    let second_tip = second.rev_new.unwrap_or(first_tip);
    assert_eq!(second.commit, Some(second_tip), "second FileAdd commit");
    let second_ids = observe(&mut s, "after second", second_tip);
    assert_live("after second", &second_ids, case.second_live, bound);
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum If14Role {
    A,
    B,
}

impl If14Role {
    fn parse(token: &str) -> Option<Self> {
        match token {
            "A" => Some(Self::A),
            "B" => Some(Self::B),
            _ => None,
        }
    }
}

struct If14ExpectedRow<'a> {
    role: If14Role,
    kind: &'a str,
    status: &'a str,
}

struct If14ExpectedAdd {
    role: If14Role,
    created: bool,
}

struct If14Expectations<'a> {
    before: Vec<If14ExpectedRow<'a>>,
    initial_result: If14ExpectedAdd,
    initial: Vec<If14ExpectedRow<'a>>,
    removed: Vec<If14ExpectedRow<'a>>,
    final_result: If14ExpectedAdd,
    final_files: Vec<If14ExpectedRow<'a>>,
}

fn if14_payload<'a>(line: &'a str, record: &str) -> Result<&'a str, String> {
    line.strip_prefix(record)
        .and_then(|suffix| suffix.strip_prefix(' '))
        .ok_or_else(|| format!("{record} / record prefix"))
}

fn if14_expected_add(line: &str, record: &str) -> Result<If14ExpectedAdd, String> {
    let payload = if14_payload(line, record)?;
    let (role, created) = payload
        .split_once(' ')
        .ok_or_else(|| format!("{record} / result grammar"))?;
    let role = If14Role::parse(role).ok_or_else(|| format!("{record} / invalid role"))?;
    let created = match created {
        "true" => true,
        "false" => false,
        _ => return Err(format!("{record} / invalid created flag")),
    };
    Ok(If14ExpectedAdd { role, created })
}

fn if14_expected_rows<'a>(line: &'a str, record: &str) -> Result<Vec<If14ExpectedRow<'a>>, String> {
    let payload = if14_payload(line, record)?;
    let mut rows: Vec<If14ExpectedRow<'a>> = Vec::new();
    if payload == "-" {
        return Ok(rows);
    }
    for token in payload.split(' ') {
        let mut fields = token.split(':');
        let (Some(role), Some(kind @ "artifact"), Some(status @ ("present" | "removed")), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err(format!("{record} / row grammar"));
        };
        let role = If14Role::parse(role).ok_or_else(|| format!("{record} / invalid role"))?;
        if rows.last().is_some_and(|previous| previous.role >= role) {
            return Err(format!("{record} / duplicate or unordered role"));
        }
        rows.push(If14ExpectedRow { role, kind, status });
    }
    Ok(rows)
}

fn if14_expectations(bytes: &[u8]) -> Result<If14Expectations<'_>, String> {
    let body = bytes
        .strip_suffix(b"\n")
        .ok_or("missing final LF terminator")?;
    let records: Vec<_> = body.split(|&byte| byte == b'\n').collect();
    if records.len() != 14 {
        return Err(format!("record count: expected 14, got {}", records.len()));
    }
    let mut lines = [""; 14];
    for (index, record) in records.into_iter().enumerate() {
        let number = index + 1;
        if record.is_empty() || record.len() > 64 {
            return Err(format!("record {number} / expected 1 to 64 bytes"));
        }
        if !record.iter().all(|byte| (0x20..=0x7e).contains(byte)) {
            return Err(format!("record {number} / non-printable record byte"));
        }
        let line = std::str::from_utf8(record).expect("printable ASCII");
        if line.starts_with(' ') || line.ends_with(' ') || line.contains("  ") {
            return Err(format!(
                "record {number} / expected single-space token separators"
            ));
        }
        lines[index] = line;
    }
    for (index, literal) in [
        (0, "if14-registration-v1"),
        (1, "roles A B"),
        (2, "key R notes.txt"),
        (3, "write sample"),
        (5, "add first"),
        (8, "rm confirmed non-trash"),
        (10, "write sample"),
        (11, "add second"),
    ] {
        if lines[index] != literal {
            return Err(format!("record {} / expected {literal:?}", index + 1));
        }
    }
    Ok(If14Expectations {
        before: if14_expected_rows(lines[4], "before files")?,
        initial_result: if14_expected_add(lines[6], "initial result")?,
        initial: if14_expected_rows(lines[7], "initial files")?,
        removed: if14_expected_rows(lines[9], "removed files")?,
        final_result: if14_expected_add(lines[12], "final result")?,
        final_files: if14_expected_rows(lines[13], "final files")?,
    })
}

type If14Pair = (Nid, crate::value::Uid);

struct If14ObservedRow {
    pair: If14Pair,
    kind: String,
    status: String,
}

struct If14Observation {
    revision: u64,
    rows: Vec<If14ObservedRow>,
}

fn if14_state(s: &mut S, key: &PathVal, record: &str) -> If14Observation {
    let reply = s.run(
        Cmd::State {
            ref_: Some("main".into()),
            at: None,
            parts: Some(vec!["content".into()]),
        },
        orch(),
    );
    assert_eq!(reply.outcome, Outcome::Ok, "{record} / State outcome");
    assert_eq!(
        reply.branch.as_deref(),
        Some("main"),
        "{record} / State branch"
    );
    let Data::State(snapshot) = reply.data else {
        panic!("{record} / State data");
    };
    assert_eq!(
        snapshot.ref_.as_deref(),
        Some("main"),
        "{record} / snapshot ref"
    );
    let revision = snapshot
        .commit
        .unwrap_or_else(|| panic!("{record} / expected committed State"));
    assert_eq!(reply.rev, Some(revision), "{record} / State revision");
    let rows = snapshot
        .nodes
        .into_iter()
        .filter_map(|row| {
            let node = row.node;
            let (Some(Value::Text(root)), Some(Value::Path(path))) =
                (node.fields.get("root"), node.fields.get("path"))
            else {
                return None;
            };
            if root.as_bytes() != key.root.as_bytes() || path.text.as_bytes() != key.text.as_bytes()
            {
                return None;
            }
            assert_eq!(
                path.root.as_bytes(),
                key.root.as_bytes(),
                "{record} / stored path root"
            );
            Some(If14ObservedRow {
                pair: (row.id, node.uid),
                kind: node.kind,
                status: node.status,
            })
        })
        .collect();
    If14Observation { revision, rows }
}

fn if14_revision(observed: &If14Observation, reply: &Reply, earlier: &[u64], record: &str) {
    assert_eq!(
        reply.rev_new,
        Some(observed.revision),
        "{record} / committed revision"
    );
    assert!(
        !earlier.contains(&observed.revision),
        "{record} / repeated revision"
    );
}

fn if14_add(s: &mut S, ctx: &Ctx, key: &PathVal, request: &str, record: &str) -> Reply {
    let reply = s.run(
        Cmd::FileAdd {
            paths: vec![key.text.clone()],
            kind: Some("doc".into()),
            root: Some(key.root.clone()),
        },
        Ctx {
            key: Some(request.into()),
            ..ctx.clone()
        },
    );
    assert_eq!(
        reply.outcome,
        Outcome::Ok,
        "{record} / fresh FileAdd outcome"
    );
    reply
}

fn if14_add_row(reply: &Reply, key: &PathVal, record: &str) -> (Nid, bool) {
    let Data::FileAdd(rows) = &reply.data else {
        panic!("{record} / FileAdd data");
    };
    let [(path, id, created)] = rows.as_slice() else {
        panic!(
            "{record} / FileAdd row count: expected 1, got {}",
            rows.len()
        );
    };
    assert_eq!(
        path.root.as_bytes(),
        key.root.as_bytes(),
        "{record} / reply root"
    );
    assert_eq!(
        path.text.as_bytes(),
        key.text.as_bytes(),
        "{record} / reply path"
    );
    (*id, *created)
}

fn if14_bind_roles(initial: &[If14ObservedRow], final_rows: &[If14ObservedRow]) -> [If14Pair; 2] {
    let [first] = initial else {
        panic!(
            "initial files / row count: expected 1 for binding A, got {}",
            initial.len()
        );
    };
    let [left, right] = final_rows else {
        panic!(
            "final files / row count: expected 2 for binding A and B, got {}",
            final_rows.len()
        );
    };
    let a = first.pair;
    let b = match (left.pair == a, right.pair == a) {
        (true, false) => right.pair,
        (false, true) => left.pair,
        (false, false) => panic!("final files / A / identity: missing saved pair"),
        (true, true) => panic!("final files / A / identity: duplicate saved pair"),
    };
    assert_ne!(a.0, b.0, "final files / B / node number distinctness");
    assert_ne!(a.1, b.1, "final files / B / UID distinctness");
    [a, b]
}

fn if14_compare_add(
    actual: (Nid, bool),
    expected: &If14ExpectedAdd,
    [a, b]: [If14Pair; 2],
    record: &str,
) {
    let expected_id = match expected.role {
        If14Role::A => a.0,
        If14Role::B => b.0,
    };
    assert_eq!(actual.0, expected_id, "{record} / role {:?}", expected.role);
    assert_eq!(actual.1, expected.created, "{record} / created flag");
}

fn if14_compare_rows(
    actual: &[If14ObservedRow],
    expected: &[If14ExpectedRow<'_>],
    [a, b]: [If14Pair; 2],
    record: &str,
) {
    assert_eq!(actual.len(), expected.len(), "{record} / row count");
    let mut rows: Vec<_> = actual
        .iter()
        .map(|row| {
            let role = if row.pair == a {
                If14Role::A
            } else if row.pair == b {
                If14Role::B
            } else {
                panic!("{record} / role: unknown identity {:?}", row.pair);
            };
            (role, row)
        })
        .collect();
    // State orders by UID. Compare the observed rows in the fixture's role order.
    rows.sort_by_key(|(role, _)| *role);
    for ((role, row), expected) in rows.into_iter().zip(expected) {
        assert_eq!(role, expected.role, "{record} / role");
        assert_eq!(row.kind, expected.kind, "{record} / {role:?} / kind");
        assert_eq!(row.status, expected.status, "{record} / {role:?} / status");
    }
}

/// Ordinary re-registration keeps the removed row and assigns the successor a distinct identity ([F18 §2.14]).
#[test]
fn if14_ordinary_registration_after_removal() {
    use crate::links::verbs::Found;
    use std::fs::File;
    use std::io::Read;
    use std::path::Path;

    const FIXTURE: &str = "fixtures/canonical/if14-registration-v1.cases";
    const PROBE_LIMIT: u64 = 385;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repository containing the Model crate");
    let fixture = repo.join(FIXTURE);
    let file = File::open(&fixture).unwrap_or_else(|error| {
        panic!(
            "I-F14 fixture open / File::open {} / {:?}: {error}",
            fixture.display(),
            error.kind()
        )
    });
    let mut bytes = Vec::new();
    file.take(PROBE_LIMIT)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("I-F14 fixture read / {}: {error}", fixture.display()));
    assert!(
        bytes.len() < PROBE_LIMIT as usize,
        "I-F14 fixture parse / {} / size exceeds 384 bytes",
        fixture.display()
    );
    let expected = if14_expectations(&bytes)
        .unwrap_or_else(|error| panic!("I-F14 fixture parse / {} / {error}", fixture.display()));

    // The literal key declaration binds R to the adapter's ordinary project root.
    let key = PathVal {
        root: "project".into(),
        text: "notes.txt".into(),
    };
    let mut s = bound();
    bind(&mut s);
    let ctx = in_tree();
    let caller = s.st.resolve(&ctx, false).expect("I-F14 writer caller");
    let tree = s.st.tree_ctx(&caller, &ctx).expect("I-F14 writer tree");
    assert_eq!(caller.branch, "main", "I-F14 caller branch");
    assert_eq!(tree.root, TREE, "I-F14 tree root");
    assert_eq!(tree.cwd, TREE, "I-F14 working directory");
    assert!(
        tree.eligible && tree.writer,
        "I-F14 eligible designated writer"
    );

    let write = |s: &mut S, phase: &str| {
        let reply = s.run(env_tree(vec![w(&key.text, "sample\n")]), Ctx::default());
        assert_eq!(reply.outcome, Outcome::Ok, "{phase} / sample write");
    };
    write(&mut s, "before files");
    let before = if14_state(&mut s, &key, "before files");
    let first = if14_add(&mut s, &ctx, &key, "if14-first", "initial result");
    let initial = if14_state(&mut s, &key, "initial files");
    if14_revision(&initial, &first, &[before.revision], "initial files");

    let removal = s.run(
        Cmd::FileRm {
            paths: vec![key.text.clone()],
            reason: Some("retire synthetic sample".into()),
            replaced_by: None,
            trash: false,
            recursive: false,
            yes: true,
        },
        Ctx {
            key: Some("if14-remove".into()),
            ..ctx.clone()
        },
    );
    assert_eq!(
        removal.outcome,
        Outcome::Ok,
        "removed files / FileRm outcome"
    );
    let removed = if14_state(&mut s, &key, "removed files");
    if14_revision(
        &removed,
        &removal,
        &[before.revision, initial.revision],
        "removed files",
    );
    let Data::Intent(intent) = removal.data else {
        panic!("removed files / FileRm intent data");
    };
    let [item] = intent.items.as_slice() else {
        panic!(
            "removed files / FileRm item count: expected 1, got {}",
            intent.items.len()
        );
    };
    assert_eq!(item.outcome, "done", "removed files / FileRm item outcome");
    assert_eq!(
        s.st.find_path(&tree, &key.text, false)
            .expect("removed files / exact path lookup"),
        Found::Missing {
            rel: key.text.clone()
        },
        "removed files / path must be absent before recreation",
    );

    write(&mut s, "final files");
    let second = if14_add(&mut s, &ctx, &key, "if14-second", "final result");
    let final_state = if14_state(&mut s, &key, "final files");
    if14_revision(
        &final_state,
        &second,
        &[before.revision, initial.revision, removed.revision],
        "final files",
    );
    let roles = if14_bind_roles(&initial.rows, &final_state.rows);
    let first_row = if14_add_row(&first, &key, "initial result");
    let second_row = if14_add_row(&second, &key, "final result");
    if14_compare_rows(&before.rows, &expected.before, roles, "before files");
    if14_compare_add(first_row, &expected.initial_result, roles, "initial result");
    if14_compare_rows(&initial.rows, &expected.initial, roles, "initial files");
    if14_compare_rows(&removed.rows, &expected.removed, roles, "removed files");
    if14_compare_add(second_row, &expected.final_result, roles, "final result");
    if14_compare_rows(
        &final_state.rows,
        &expected.final_files,
        roles,
        "final files",
    );
}

#[derive(Debug, PartialEq, Eq)]
enum If7TreeObservation {
    File,
    Absent,
}

struct If7Expectations {
    written_tree: If7TreeObservation,
    before: FileStatus,
    omitted_tree: If7TreeObservation,
    settled: LinkState,
    count: u64,
    after: FileStatus,
}

fn if7_expectations(bytes: &[u8]) -> Result<If7Expectations, String> {
    if bytes.len() > 384 {
        return Err("input exceeds 384 bytes".into());
    }
    let invalid = |number| format!("invalid record {number}");
    let records = bytes
        .split_inclusive(|&byte| byte == b'\n')
        .enumerate()
        .map(|(index, record)| {
            let line = record
                .strip_suffix(b"\n")
                .ok_or_else(|| invalid(index + 1))?;
            if line.is_empty() || line.len() > 64 || !line.iter().all(|b| (b' '..=b'~').contains(b))
            {
                return Err(invalid(index + 1));
            }
            Ok(std::str::from_utf8(line).expect("printable ASCII"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if records.len() != 11 {
        return Err(invalid((records.len() + 1).min(12)));
    }
    for (number, literal) in [
        (1, "if7-explicit-absence-v1"),
        (2, "key R notes.txt"),
        (3, "write sample"),
        (5, "add A"),
        (7, "omit-path"),
        (9, "links-sync"),
    ] {
        if records[number - 1] != literal {
            return Err(invalid(number));
        }
    }
    let tree = |number: usize| match records[number - 1] {
        "tree file" => Ok(If7TreeObservation::File),
        "tree absent" => Ok(If7TreeObservation::Absent),
        _ => Err(invalid(number)),
    };
    let status = |number: usize, prefix| match records[number - 1].strip_prefix(prefix) {
        Some("present") => Ok(FileStatus::Present),
        Some("removed") => Ok(FileStatus::Removed),
        _ => Err(invalid(number)),
    };
    let (settled, count) = {
        let fields: Vec<_> = records[9].split(' ').collect();
        let ["settled", state, count] = fields.as_slice() else {
            return Err(invalid(10));
        };
        let state = match *state {
            "missing" => LinkState::Missing,
            "ok" => LinkState::Ok,
            _ => return Err(invalid(10)),
        };
        let count = match *count {
            "0" => 0,
            "1" => 1,
            _ => return Err(invalid(10)),
        };
        (state, count)
    };
    Ok(If7Expectations {
        written_tree: tree(4)?,
        before: status(6, "before A ")?,
        omitted_tree: tree(8)?,
        settled,
        count,
        after: status(11, "after A ")?,
    })
}

/// Ordinary absence records a missing observation and retains the versioned artifact ([F18 §2.7], I-F7).
#[test]
fn if7_explicit_absence_keeps_artifact_present() {
    use crate::api::Snapshot;
    use crate::r4::tree::StatOut;
    use crate::registry::{Proc, Source};
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::path::Path;

    const FILE_PATH: &str = "notes.txt";
    const ROOT: &str = "project";
    const PAYLOAD: &str = "ordinary-absence\n";
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/canonical/if7-explicit-absence-v1.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!(
                "IF7_FIXTURE_OPEN_ABSENT: File::open {}: {error}",
                path.display()
            );
        }
        panic!("IF7_FIXTURE_OPEN: File::open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take(385)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("IF7_FIXTURE_READ: {}: {error}", path.display()));
    let expected = if7_expectations(&bytes)
        .unwrap_or_else(|error| panic!("IF7_FIXTURE_GRAMMAR: {}: {error}", path.display()));

    let observe_tree = |s: &S| {
        let tree = &s.st.files.fs.trees[TREE];
        if tree.files.contains_key(FILE_PATH) {
            assert_eq!(tree.read(FILE_PATH), Ok(PAYLOAD.as_bytes()));
            If7TreeObservation::File
        } else {
            assert_eq!(tree.stat(FILE_PATH), StatOut::Absent);
            If7TreeObservation::Absent
        }
    };
    let ctx = in_tree();
    let assert_writer = |s: &S| {
        let caller = s.st.resolve(&ctx, false).expect("resolve writer caller");
        let tree = s.st.tree_ctx(&caller, &ctx).expect("writer tree");
        assert_eq!((caller.branch.as_str(), tree.root.as_str()), ("main", TREE));
        assert_eq!(tree.writer_tree.as_deref(), Some(TREE));
        assert!(tree.eligible && tree.writer);
    };
    let read_state = |s: &mut S| {
        let reply = s.run(
            Cmd::State {
                ref_: Some("main".into()),
                at: None,
                parts: None,
            },
            orch(),
        );
        assert_eq!((reply.outcome, reply.exit), (Outcome::Ok, 0), "State reply");
        assert_eq!(reply.branch.as_deref(), Some("main"), "State branch");
        let Data::State(snapshot) = reply.data else {
            panic!("expected State snapshot, got {:?}", reply.data);
        };
        assert_eq!(snapshot.ref_.as_deref(), Some("main"), "snapshot ref");
        assert_eq!(snapshot.commit, reply.rev, "snapshot revision");
        snapshot
    };
    let artifact = |snapshot: &Snapshot, id| {
        let node = &snapshot
            .nodes
            .iter()
            .find(|row| row.id == id)
            .expect("artifact A")
            .node;
        assert_eq!(node.kind, "artifact");
        assert!(node.tomb.is_none());
        assert_eq!(node.text("root"), Some(ROOT));
        let Some(Value::Path(path)) = node.fields.get("path") else {
            panic!("artifact A path");
        };
        assert_eq!((path.root.as_str(), path.text.as_str()), (ROOT, FILE_PATH));
        (
            node.uid,
            FileStatus::from_name(&node.status).expect("artifact A status"),
        )
    };

    let mut s = S::base();
    s.ok(env_tree(vec![w(FILE_PATH, PAYLOAD)]), Ctx::default());
    assert_eq!(observe_tree(&s), expected.written_tree, "written tree key");
    let Data::Bind(binding) = bind(&mut s).data else {
        panic!("expected WorktreeBind data");
    };
    assert_eq!(
        (binding.dir.as_str(), binding.ref_.as_deref()),
        (TREE, Some("main"))
    );
    assert!(binding.designated);
    assert!(binding.expected_ref.is_none() && binding.base.is_none());
    assert_writer(&s);
    assert_eq!(
        s.st.conf.effective("files.deletion-inference", Proc::Cli),
        Some(("explicit".into(), Source::Default))
    );
    assert!(ctx.key.is_none() && !ctx.dry);

    let added = s.run(
        Cmd::FileAdd {
            paths: vec![FILE_PATH.into()],
            kind: None,
            root: None,
        },
        ctx.clone(),
    );
    assert_eq!(
        (added.outcome, added.exit),
        (Outcome::Ok, 0),
        "FileAdd reply"
    );
    assert_eq!(added.branch.as_deref(), Some("main"), "FileAdd branch");
    let added_tip = added.rev_new.expect("FileAdd made a commit");
    assert_eq!(added.commit, Some(added_tip));
    assert_ne!(added.rev, Some(added_tip));
    let Data::FileAdd(rows) = added.data else {
        panic!("expected FileAdd data, got {:?}", added.data);
    };
    let [(path, id, true)] = rows.as_slice() else {
        panic!("expected one new FileAdd row, got {rows:?}");
    };
    let id = *id;
    assert_eq!((path.root.as_str(), path.text.as_str()), (ROOT, FILE_PATH));
    let before = read_state(&mut s);
    assert_eq!(before.commit, Some(added_tip));
    let (uid, before_status) = artifact(&before, id);
    assert_eq!(before_status, expected.before, "IF7_BEFORE_STATUS");
    let live_artifacts: Vec<_> = before
        .nodes
        .iter()
        .filter(|row| row.node.live() && row.node.kind == "artifact")
        .map(|row| row.id)
        .collect();
    assert_eq!(live_artifacts, [id]);

    s.ok(
        env_tree(vec![TreeOp::Rm {
            path: FILE_PATH.into(),
        }]),
        Ctx::default(),
    );
    assert_eq!(observe_tree(&s), expected.omitted_tree, "omitted tree key");
    let key = (id.0, TREE.to_string());
    assert!(s.st.files.rt.fileobs[&key].recorded.is_none());
    assert_writer(&s);
    let sync = s.run(
        Cmd::LinksSync {
            scope: None,
            budget_ms: None,
            since: None,
            deep: false,
            all: true,
            force: false,
        },
        ctx,
    );
    assert_eq!(
        (sync.outcome, sync.exit),
        (Outcome::Ok, 0),
        "LinksSync reply"
    );
    assert_eq!(sync.branch.as_deref(), Some("main"), "LinksSync branch");
    let [yielded] = sync.yields.as_slice() else {
        panic!("expected one LinksSync yield, got {:?}", sync.yields);
    };
    assert_eq!(yielded.proc, "tx.links_sync");
    assert_eq!(yielded.rows.len(), 1);
    let (recorded, _) = s.st.files.rt.fileobs[&key]
        .recorded
        .as_ref()
        .expect("settled FILEOBS for A");
    assert_eq!(*recorded, expected.settled, "IF7_SETTLED_STATE");
    let states = row(&sync, "states");
    let prefix = format!("{{\"{}\":", recorded.name());
    let count_text = states
        .strip_prefix(&prefix)
        .and_then(|member| member.strip_suffix('}'))
        .unwrap_or_else(|| {
            panic!(
                "IF7_SETTLED_HISTOGRAM: expected only {}, got {states}",
                recorded.name()
            )
        });
    let count: u64 = count_text
        .parse()
        .unwrap_or_else(|_| panic!("IF7_SETTLED_HISTOGRAM: invalid count in {states}"));
    assert_eq!(count_text, count.to_string(), "IF7_SETTLED_HISTOGRAM");
    assert_eq!(
        count, expected.count,
        "IF7_SETTLED_COUNT: expected {}, actual {count}",
        expected.count
    );

    let after = read_state(&mut s);
    let (after_uid, after_status) = artifact(&after, id);
    assert_eq!(after_uid, uid, "artifact A uid");
    assert_eq!(
        after_status,
        expected.after,
        "IF7_AFTER_STATUS: expected {}, actual {}",
        expected.after.name(),
        after_status.name()
    );
    assert_eq!(after.commit, Some(added_tip));
    assert_eq!(sync.rev_new, None);
    assert_eq!(row(&sync, "commit"), "null");
    assert!(sync.diff.is_empty());
}

/// A settle records reused-path ambiguity for the next live read without rebinding the artifact ([F20 §5.4.2]).
#[test]
fn links_sync_records_reused_path_for_live_reads() {
    use crate::r4::cascade::Detail;
    use crate::r4::strings::State as LinkState;
    use crate::r4::text::oid;
    use crate::r4::tree::StatOut;

    const P: &str = "docs/notes.md";
    const Q: &str = "docs/original-notes.md";
    const ORIGINAL: &str = "notes\n";
    const REPLACEMENT: &str = "unrelated fresh text\n";

    // Run the same-ID control in its own store before testing a different ID at P.
    for reused in [false, true] {
        let mut s = bound();
        bind(&mut s);
        let ctx = in_tree();
        let caller = s.st.resolve(&ctx, false).unwrap();
        let tc = s.st.tree_ctx(&caller, &ctx).expect("canonical tree");
        assert_eq!((caller.branch.as_str(), tc.root.as_str()), ("main", TREE));
        assert!(tc.eligible && tc.writer);
        assert!(ctx.key.is_none() && !ctx.dry);

        let added = s.ok(
            Cmd::FileAdd {
                paths: vec![P.into()],
                kind: None,
                root: None,
            },
            ctx.clone(),
        );
        let Data::FileAdd(files) = &added.data else {
            panic!("expected FileAdd, got {:?}", added.data);
        };
        let [(path, artifact, true)] = files.as_slice() else {
            panic!("expected one newly registered artifact, got {files:?}");
        };
        let artifact = *artifact;
        assert_eq!((path.root.as_str(), path.text.as_str()), ("project", P));
        let state = tip_state(&s);
        let live_artifacts: Vec<_> = state
            .nodes
            .iter()
            .filter(|(_, node)| node.live() && node.kind == "artifact")
            .map(|(n, _)| *n)
            .collect();
        assert_eq!(live_artifacts, [artifact]);
        assert!(
            state
                .nodes
                .values()
                .filter(|node| node.live())
                .all(|node| { node.out.keys().all(|edge| edge.kind != "at") })
        );
        let original_uid = state.live(artifact).unwrap().uid;
        let versioned = file_node(&s, artifact.0);
        assert_eq!(
            (versioned.root.as_str(), versioned.path.as_str()),
            ("project", P)
        );
        let tip = s.st.dag.live("main").unwrap().tip;
        assert!(tip.is_some());
        assert_eq!(tip, added.rev_new);

        let key = (artifact.0, tc.root.clone());
        let prior = s.st.files.rt.fileobs[&key].clone();
        let tree = &s.st.files.fs.trees[&tc.root];
        assert_eq!(tree.root, tc.root);
        assert!(tree.caps.id_locate);
        let StatOut::Present(original) = tree.stat(P) else {
            panic!("missing registered path");
        };
        assert_eq!(tree.stat(Q), StatOut::Absent);
        let original_bytes = tree.read(P).unwrap();
        assert_eq!(original_bytes, ORIGINAL.as_bytes());
        let original_oid = oid(Algo::Sha1, original_bytes);
        assert_eq!(prior.last_oid.as_ref(), Some(&original_oid));
        assert_eq!(versioned.oid.as_ref(), Some(&original_oid));
        assert!(prior.file_id.as_ref().unwrap().same(&original.id));
        assert_eq!(
            (prior.size, prior.mtime_ns),
            (original.size, original.mtime_ns)
        );
        assert!(prior.recorded.is_none());

        // Both texts have one line, below the replaced-file gate's minimum.
        i14_clock(&mut s, 2000);
        let ops = if reused {
            vec![mv(P, Q), w(P, REPLACEMENT)]
        } else {
            vec![w(P, REPLACEMENT)]
        };
        s.ok(env_tree(ops), Ctx::default());
        let tree = &s.st.files.fs.trees[&tc.root];
        let StatOut::Present(current) = tree.stat(P) else {
            panic!("missing updated path");
        };
        let current_bytes = tree.read(P).unwrap();
        assert_eq!(current_bytes, REPLACEMENT.as_bytes());
        let current_oid = oid(Algo::Sha1, current_bytes);
        assert_ne!(current_oid, original_oid);
        assert_ne!(current.size, original.size);
        assert!(current.mtime_ns.abs_diff(original.mtime_ns) >= tree.caps.granularity());
        assert_ne!(current.id.kind, 0);
        assert_eq!(current.id.same(&original.id), !reused);
        if reused {
            let StatOut::Present(moved) = tree.stat(Q) else {
                panic!("missing original at move destination");
            };
            assert_eq!(moved.disk_path, Q);
            assert_ne!(moved.disk_path, current.disk_path);
            assert!(moved.id.same(&original.id));
            assert_eq!((moved.size, moved.mtime_ns), (prior.size, prior.mtime_ns));
            assert_eq!(tree.read(Q).unwrap(), ORIGINAL.as_bytes());
        } else {
            assert_eq!(tree.stat(Q), StatOut::Absent);
        }

        let (expected_state, expected_code, histogram) = if reused {
            (LinkState::Ambiguous, 4, r#"{"ambiguous":1}"#)
        } else {
            (LinkState::Ok, 1, r#"{"ok":1}"#)
        };
        let preview = s.run(
            i14_sync(),
            Ctx {
                dry: true,
                ..ctx.clone()
            },
        );
        assert_eq!((preview.outcome, preview.exit), (Outcome::Dry, 0));
        assert_eq!(row(&preview, "states"), histogram);
        assert_eq!(row(&preview, "rebound"), "[]");
        assert_eq!(s.st.files.rt.fileobs[&key], prior);
        assert_eq!(s.st.dag.live("main").unwrap().tip, tip);

        let landed = s.ok(
            Cmd::LinksSync {
                scope: None,
                budget_ms: None,
                since: None,
                deep: false,
                all: true,
                force: false,
            },
            ctx.clone(),
        );
        let observed = &s.st.files.rt.fileobs[&key];
        let detail = Detail {
            paths: vec![Q.into()],
            ..Detail::code(29)
        };
        if reused {
            assert_eq!(
                observed.recorded.as_ref(),
                Some(&(LinkState::Ambiguous, vec![detail.clone()])),
                "R14-REUSE-LANDED-DETAIL"
            );
        }
        let (recorded, details) = observed.recorded.as_ref().expect("recorded settle state");
        assert_eq!(
            (*recorded, recorded.code()),
            (expected_state, expected_code)
        );
        assert_eq!(details.iter().any(|d| d.code == 29), reused);
        assert_eq!((landed.outcome, landed.exit), (Outcome::Ok, 0));
        assert_eq!(row(&landed, "states"), histogram);
        assert_eq!(row(&landed, "rebound"), "[]");
        assert_eq!(row(&landed, "commit"), "null");
        assert_eq!(
            (landed.rev, landed.rev_new, landed.commit),
            (tip, None, tip)
        );
        assert!(landed.diff.is_empty());

        assert!(observed.file_id.as_ref().unwrap().same(&current.id));
        assert_eq!(observed.parent_dir, Some(current.parent));
        assert_eq!(
            (observed.size, observed.mtime_ns),
            (current.size, current.mtime_ns)
        );
        assert_eq!(observed.creation_ns, Some(current.btime_ns));
        assert_eq!(observed.last_oid.as_ref(), Some(&current_oid));
        assert_eq!(observed.path_seen, None);
        assert_eq!(observed.readback.as_ref().unwrap().disk_path, P);
        let landed_observation = observed.clone();

        let read_tip = s.st.dag.live("main").unwrap().tip;
        assert_eq!(read_tip, tip);
        let state = tip_state(&s);
        assert_eq!(state.live(artifact).unwrap().uid, original_uid);
        assert_eq!(file_node(&s, artifact.0), versioned);
        let read_tree = s.st.tree_ctx(&caller, &ctx).expect("live read tree");
        assert_eq!(read_tree, tc);
        assert_eq!(
            s.st.files.fs.trees[&read_tree.root].stat(P),
            StatOut::Present(current)
        );
        let read =
            s.st.resolve_node(&state, read_tip, &read_tree, &caller.branch, artifact);
        assert_eq!(
            (read.state, read.state.code()),
            (expected_state, expected_code)
        );
        assert_eq!(read.at.as_deref(), Some(P));
        if reused {
            assert_eq!(read.details, [detail]);
        } else {
            assert!(read.details.iter().all(|d| d.code != 29));
        }
        assert_eq!(s.st.files.rt.fileobs[&key], landed_observation);
        assert_eq!(s.st.dag.live("main").unwrap().tip, tip);
    }
}

const R14_REUSE_CAP: usize = 512;
const R14_REUSE_HEADER: &str = "r14-path-reuse-v1";
const R14_TRACKED: &str = "p";
const R14_ORIGINAL: &str = "q";
const R14_DECOY: &str = "decoy";
const R14_BASE_TEXT: &str = "notes\n";
const R14_EQUAL_SIZE_TEXT: &str = "other\n";
const R14_CHANGED_TEXT: &str = "unrelated fresh text\n";

#[derive(Clone, Copy, PartialEq, Eq)]
enum R14Case {
    SameId,
    OidOnly,
    StatOnly,
    SizeOnly,
    MtimeOnly,
    WrongId,
}

impl R14Case {
    const ALL: [Self; 6] = [
        Self::SameId,
        Self::OidOnly,
        Self::StatOnly,
        Self::SizeOnly,
        Self::MtimeOnly,
        Self::WrongId,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::SameId => "same-id-changed",
            Self::OidOnly => "oid-only",
            Self::StatOnly => "stat-only",
            Self::SizeOnly => "size-only",
            Self::MtimeOnly => "mtime-only",
            Self::WrongId => "wrong-id-decoy",
        }
    }

    fn arrange(self, s: &mut S) {
        let apply = |s: &mut S, ops| {
            s.ok(env_tree(ops), Ctx::default());
        };
        match self {
            Self::SameId => {
                i14_clock(s, 2000);
                apply(s, vec![w(R14_TRACKED, R14_CHANGED_TEXT)]);
            }
            Self::OidOnly => {
                apply(
                    s,
                    vec![mv(R14_TRACKED, R14_ORIGINAL), w(R14_TRACKED, R14_BASE_TEXT)],
                );
                i14_clock(s, 2000);
                apply(s, vec![w(R14_ORIGINAL, R14_BASE_TEXT)]);
            }
            Self::StatOnly | Self::SizeOnly | Self::MtimeOnly => {
                apply(
                    s,
                    vec![
                        mv(R14_TRACKED, R14_ORIGINAL),
                        w(R14_TRACKED, R14_CHANGED_TEXT),
                    ],
                );
                if self == Self::SizeOnly {
                    i14_clock(s, 2000);
                }
                let text = if self == Self::MtimeOnly {
                    R14_CHANGED_TEXT
                } else {
                    R14_EQUAL_SIZE_TEXT
                };
                apply(s, vec![w(R14_ORIGINAL, text)]);
            }
            Self::WrongId => apply(
                s,
                vec![
                    TreeOp::Cp {
                        from: R14_TRACKED.into(),
                        to: R14_DECOY.into(),
                        keep_btime: true,
                    },
                    TreeOp::Rm {
                        path: R14_TRACKED.into(),
                    },
                    w(R14_TRACKED, R14_CHANGED_TEXT),
                ],
            ),
        }
    }
}

struct R14Expected<'a> {
    state: crate::r4::strings::State,
    code: u8,
    detail: u8,
    tracked: &'a str,
    original: Option<&'a str>,
}

fn r14_expected_path(path: &str) -> bool {
    let mut segments = path.split('/');
    segments.clone().count() <= 3
        && segments.all(|part| {
            let bytes = part.as_bytes();
            (1..=16).contains(&bytes.len())
                && bytes[0].is_ascii_lowercase()
                && bytes[1..]
                    .iter()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        })
}

fn r14_expectations(bytes: &[u8]) -> Result<Vec<[R14Expected<'_>; 2]>, &'static str> {
    use crate::r4::strings::State as LinkState;

    if bytes.len() > R14_REUSE_CAP {
        return Err("file byte cap");
    }
    if bytes.last() != Some(&b'\n')
        || bytes
            .iter()
            .any(|b| *b != b'\n' && !(b' '..=b'~').contains(b))
    {
        return Err("printable ASCII with terminal LF");
    }
    let mut lines = std::str::from_utf8(bytes)
        .expect("ASCII validated")
        .split_terminator('\n');
    if lines.next() != Some(R14_REUSE_HEADER) {
        return Err("version header");
    }

    let observation = |state, detail, tracked, original| {
        if !r14_expected_path(tracked) {
            return Err("tracked path");
        }
        let (state, code, detail, original) = match (state, detail, original) {
            ("1", "1", "-") => (LinkState::Ok, 1, 1, None),
            ("4", "29", path) if r14_expected_path(path) => {
                (LinkState::Ambiguous, 4, 29, Some(path))
            }
            _ => return Err("state, detail or original path"),
        };
        Ok(R14Expected {
            state,
            code,
            detail,
            tracked,
            original,
        })
    };

    let mut rows = Vec::new();
    for case in R14Case::ALL {
        let line = lines.next().ok_or("missing case row")?;
        if line.len() > 128 {
            return Err("line byte cap");
        }
        let fields: Vec<_> = line.split(' ').collect();
        let [id, ws, wd, wp, wq, rs, rd, rp, rq] = fields.as_slice() else {
            return Err("case row framing");
        };
        if *id != case.name() {
            return Err("case ID or order");
        }
        rows.push([observation(ws, wd, wp, wq)?, observation(rs, rd, rp, rq)?]);
    }
    if lines.next().is_some() {
        return Err("extra case row or trailing bytes");
    }
    Ok(rows)
}

fn r14_check_parser() {
    // Synthetic tokens exercise framing and show that the writer and reader fields can differ.
    let mut input = format!("{R14_REUSE_HEADER}\n");
    for case in R14Case::ALL {
        input.push_str(case.name());
        input.push_str(" 4 29 sample/tree sample/tree 1 1 reader -\n");
    }
    let parsed = r14_expectations(input.as_bytes()).expect("synthetic grammar-valid input");
    assert_eq!(parsed[0][0].original, Some("sample/tree"));
    assert_eq!(parsed[0][1].tracked, "reader");
    assert_eq!(parsed[0][1].original, None);
    assert_eq!(
        r14_expectations(&[b'x'; R14_REUSE_CAP + 1]).err(),
        Some("file byte cap")
    );
    assert_eq!(
        r14_expectations(input.replacen("reader", &"x".repeat(129), 1).as_bytes()).err(),
        Some("line byte cap")
    );
    for malformed in [
        input.trim_end().to_string(),
        format!("{input}\n"),
        input.replacen('\n', "\r\n", 1),
        input.replacen(" 4 ", "  4 ", 1),
        input.replacen("sample/tree", "../tree", 1),
        input.replacen("oid-only", "same-id-changed", 1),
    ] {
        assert!(r14_expectations(malformed.as_bytes()).is_err());
    }
}

fn r14_stat(tree: &crate::r4::tree::Tree, path: &str) -> Box<crate::r4::tree::Stat> {
    let crate::r4::tree::StatOut::Present(stat) = tree.stat(path) else {
        panic!("missing R14 case path {path}");
    };
    assert_eq!(stat.disk_path, path);
    assert_ne!(stat.id.kind, 0);
    stat
}

fn r14_check_tuple(
    row: &crate::r4::cascade::FileObs,
    stat: &crate::r4::tree::Stat,
    oid: &crate::value::Oid,
) {
    assert!(row.file_id.as_ref().is_some_and(|id| id.same(&stat.id)));
    assert_eq!(row.parent_dir, Some(stat.parent));
    assert_eq!(
        (row.size, row.mtime_ns, row.creation_ns),
        (stat.size, stat.mtime_ns, Some(stat.btime_ns))
    );
    assert_eq!(row.last_oid.as_ref(), Some(oid));
    assert_eq!(row.readback.as_ref().unwrap().disk_path, stat.disk_path);
    assert_eq!(row.path_seen, None);
}

fn r14_record_difference<T: std::fmt::Debug + PartialEq>(
    failures: &mut Vec<String>,
    case: R14Case,
    mode: &str,
    field: &str,
    expected: T,
    observed: T,
) {
    if expected != observed {
        failures.push(format!(
            "case={} mode={mode} field={field}: expected {expected:?}, observed {observed:?}",
            case.name()
        ));
    }
}

fn r14_compare(
    failures: &mut Vec<String>,
    case: R14Case,
    mode: &str,
    expected: &R14Expected<'_>,
    actual: &crate::r4::cascade::FileResult,
) {
    use crate::r4::cascade::Detail;

    let mut check =
        |field, want, got| r14_record_difference(failures, case, mode, field, want, got);
    check("tracked-path", Some(expected.tracked), actual.at.as_deref());
    let [detail] = actual.details.as_slice() else {
        r14_record_difference(
            failures,
            case,
            mode,
            "detail-count",
            1,
            actual.details.len(),
        );
        r14_record_difference(
            failures,
            case,
            mode,
            "state",
            (expected.state, expected.code),
            (actual.state, actual.state.code()),
        );
        return;
    };
    check(
        "original-path",
        expected.original,
        detail.paths.first().map(String::as_str),
    );
    r14_record_difference(
        failures,
        case,
        mode,
        "state",
        (expected.state, expected.code),
        (actual.state, actual.state.code()),
    );
    r14_record_difference(failures, case, mode, "detail", expected.detail, detail.code);
    r14_record_difference(
        failures,
        case,
        mode,
        "path-count",
        usize::from(expected.original.is_some()),
        detail.paths.len(),
    );
    r14_record_difference(
        failures,
        case,
        mode,
        "other-detail-slots",
        &Detail {
            paths: detail.paths.clone(),
            ..Detail::code(detail.code)
        },
        detail,
    );
}

/// Check effective writer and live reader observations for exact R14 path-reuse evidence ([F20 §5.4.2]).
#[test]
fn r14_reuse_independent_fixture() {
    use std::fs::File;
    use std::io::{ErrorKind, Read};

    r14_check_parser();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/r4/r14-path-reuse-v1.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!(
                "R14_REUSE_INPUT_ABSENT: File::open {}: {error}",
                path.display()
            );
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take((R14_REUSE_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let expectations =
        r14_expectations(&bytes).unwrap_or_else(|reason| panic!("{}: {reason}", path.display()));

    let mut failures = Vec::new();
    for (case, expected) in R14Case::ALL.into_iter().zip(expectations) {
        r14_check_case(case, &expected, &mut failures);
    }
    assert!(
        failures.is_empty(),
        "R14 observation mismatches:\n{}",
        failures.join("\n")
    );
}

fn r14_check_case(case: R14Case, expected: &[R14Expected<'_>; 2], failures: &mut Vec<String>) {
    use crate::r4::cascade::Detail;
    use crate::r4::strings::State as LinkState;
    use crate::r4::text::oid;
    use crate::r4::tree::{Location, StatOut};

    let name = case.name();
    let mut s = S::base();
    i14_clock(&mut s, 0);
    s.ok(
        env_tree(vec![w(R14_TRACKED, R14_BASE_TEXT)]),
        Ctx::default(),
    );
    bind(&mut s);
    let mut ctx = in_tree();
    ctx.key = Some("r14-add".into());
    let added = s.ok(
        Cmd::FileAdd {
            paths: vec![R14_TRACKED.into()],
            kind: None,
            root: None,
        },
        ctx.clone(),
    );
    let Data::FileAdd(files) = &added.data else {
        panic!("{name}: expected FileAdd");
    };
    let [(path, artifact, true)] = files.as_slice() else {
        panic!("{name}: expected one new artifact, got {files:?}");
    };
    assert_eq!(
        (path.root.as_str(), path.text.as_str()),
        ("project", R14_TRACKED)
    );
    let artifact = *artifact;

    ctx.key = Some("r14-baseline".into());
    let baseline = s.ok(i14_sync(), ctx.clone());
    assert_eq!((baseline.outcome, baseline.exit), (Outcome::Ok, 0));
    assert_eq!(row(&baseline, "states"), r#"{"ok":1}"#);
    ctx.key = Some("r14-experimental".into());
    assert!(!ctx.dry);
    let caller = s.st.resolve(&ctx, false).unwrap();
    let tc = s.st.tree_ctx(&caller, &ctx).expect("bound R14 tree");
    assert_eq!((caller.branch.as_str(), tc.root.as_str()), ("main", TREE));
    assert!(tc.eligible && tc.writer);
    assert!(s.st.files.git.of_tree(&tc.root).is_none());
    let main = s.st.dag.live("main").unwrap().clone();
    assert!(main.tip.is_some());
    assert_eq!(main.tip, added.rev_new);
    let commit_count = s.st.dag.commits.len();
    let state = tip_state(&s);
    let live_artifacts: Vec<_> = state
        .nodes
        .iter()
        .filter(|(_, node)| node.live() && node.kind == "artifact")
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(live_artifacts, [artifact]);
    assert!(
        state
            .nodes
            .values()
            .filter(|n| n.live())
            .all(|n| n.out.keys().all(|edge| edge.kind != "at"))
    );
    let original_uid = state.live(artifact).unwrap().uid;
    let versioned = file_node(&s, artifact.0);
    assert_eq!(
        (versioned.root.as_str(), versioned.path.as_str()),
        ("project", R14_TRACKED)
    );

    let row_key = (artifact.0, tc.root.clone());
    let prior = s.st.files.rt.fileobs[&row_key].clone();
    let tree = &s.st.files.fs.trees[&tc.root];
    assert!(tree.caps.id_locate);
    assert_eq!(tree.files.len(), 1);
    let original = r14_stat(tree, R14_TRACKED);
    assert_eq!(tree.stat(R14_ORIGINAL), StatOut::Absent);
    assert_eq!(tree.stat(R14_DECOY), StatOut::Absent);
    let original_bytes = tree.read(R14_TRACKED).unwrap().to_vec();
    assert_eq!(original_bytes, R14_BASE_TEXT.as_bytes());
    let original_oid = oid(Algo::Sha1, &original_bytes);
    assert_eq!(versioned.oid.as_ref(), Some(&original_oid));
    r14_check_tuple(&prior, &original, &original_oid);
    assert_eq!(prior.recorded, Some((LinkState::Ok, Vec::new())));
    let location = |path: &str| Some(Location::Tree(tc.root.clone(), path.into()));
    assert_eq!(s.st.files.fs.locate_id(&original.id), location(R14_TRACKED));

    case.arrange(&mut s);
    assert_eq!(s.st.files.rt.fileobs[&row_key], prior);
    assert_eq!(s.st.dag.live("main"), Some(&main));
    assert_eq!(s.st.dag.commits.len(), commit_count);
    assert_eq!(tip_state(&s), state);
    let fs = &s.st.files.fs;
    let tree = &fs.trees[&tc.root];
    let current = r14_stat(tree, R14_TRACKED);
    let current_oid = oid(Algo::Sha1, tree.read(R14_TRACKED).unwrap());
    let matches_recorded_oid =
        |oid| versioned.oid.as_ref() == Some(oid) || prior.last_oid.as_ref() == Some(oid);
    assert_eq!(
        current.id.same(&original.id),
        case == R14Case::SameId,
        "{name}"
    );
    assert_eq!(
        matches_recorded_oid(&current_oid),
        case == R14Case::OidOnly,
        "{name}"
    );
    let granularity = i64::try_from(tree.caps.granularity()).unwrap();
    let bucket = |mtime: i64| mtime.div_euclid(granularity);
    let original_location = fs.locate_id(&original.id);
    // Derive the positive witness from the actual full-ID lookup and the independently sampled q.
    let reuse_path = match case {
        R14Case::SameId => {
            assert_ne!(current.size, prior.size);
            assert_eq!(original_location, location(R14_TRACKED));
            assert_eq!(tree.stat(R14_ORIGINAL), StatOut::Absent);
            assert_eq!(tree.stat(R14_DECOY), StatOut::Absent);
            None
        }
        R14Case::WrongId => {
            assert_eq!(original_location, None);
            assert_eq!(tree.stat(R14_ORIGINAL), StatOut::Absent);
            let decoy = r14_stat(tree, R14_DECOY);
            assert!(!decoy.id.same(&original.id) && !decoy.id.same(&current.id));
            assert_eq!(fs.locate_id(&decoy.id), location(R14_DECOY));
            assert_eq!(tree.read(R14_DECOY).unwrap(), original_bytes);
            assert_eq!(
                (decoy.size, decoy.mtime_ns, decoy.btime_ns),
                (original.size, original.mtime_ns, original.btime_ns)
            );
            None
        }
        _ => {
            assert_eq!(tree.stat(R14_DECOY), StatOut::Absent);
            assert_eq!(original_location, location(R14_ORIGINAL), "{name}");
            let Some(Location::Tree(_, original_path)) = original_location else {
                panic!("{name}: expected original full ID in the bound tree");
            };
            let moved = r14_stat(tree, R14_ORIGINAL);
            assert!(moved.id.same(&original.id), "{name}");
            assert_ne!(current.disk_path, moved.disk_path, "{name}");
            let moved_oid = oid(Algo::Sha1, tree.read(R14_ORIGINAL).unwrap());
            let actual = (
                moved.size == prior.size,
                bucket(moved.mtime_ns) == bucket(prior.mtime_ns),
                matches_recorded_oid(&moved_oid),
            );
            assert_eq!(
                actual,
                (
                    case != R14Case::MtimeOnly,
                    matches!(case, R14Case::StatOnly | R14Case::MtimeOnly),
                    case == R14Case::OidOnly
                ),
                "{name}: observed (same size, same mtime bucket, recorded OID)"
            );
            if case == R14Case::OidOnly {
                assert_eq!(
                    (
                        current.parent,
                        current.size,
                        current.mtime_ns,
                        current.btime_ns
                    ),
                    (
                        original.parent,
                        original.size,
                        original.mtime_ns,
                        original.btime_ns
                    )
                );
                assert_eq!(tree.read(R14_TRACKED).unwrap(), original_bytes);
            }
            matches!(case, R14Case::OidOnly | R14Case::StatOnly).then_some(original_path)
        }
    };

    // LinksSync's reply exposes the histogram. Sample its typed writer resolver on the same
    // singleton scope and pre-command inputs, then let LinksSync install its own row.
    let before_sample = s.st.clone();
    let candidate = s.st.file_cand(&caller, main.tip);
    let view = s.st.view_of(&candidate.st, main.tip);
    let runtime = s.st.files.runtime();
    let params = s.st.params(&tc, &caller.branch, true, &view);
    assert!(params.settle && params.writer && params.eligible && params.main);
    let sample = crate::r4::settle::settle(
        &[artifact.0],
        &view,
        &s.st.files.fs,
        &s.st.files.git,
        &runtime,
        &tc.root,
        &params,
        s.st.hlc.peek_commit(s.st.env.wall_ms),
    );
    assert_eq!(sample.results.len(), 1);
    let writer = &sample.results[&artifact.0];
    assert!(
        sample.rebinds.is_empty()
            && sample.binds.is_empty()
            && sample.resolved.is_empty()
            && sample.unified.is_empty()
            && sample.anchors.is_empty()
            && sample.moves.is_empty()
            && sample.pending.is_empty()
    );
    let [(sampled_key, sampled_row)] = sample.fileobs.as_slice() else {
        panic!("{name}: writer sample must propose one FILEOBS row");
    };
    assert_eq!(sampled_key, &row_key);
    assert_eq!(s.st.dag.live("main"), Some(&main));
    assert_eq!(s.st.dag.commits.len(), commit_count);
    assert_eq!(tip_state(&s), state);
    assert_eq!(s.st.files.runtime(), runtime);
    assert_eq!(s.st.files.fs, before_sample.files.fs);
    assert_eq!(s.st.files.git, before_sample.files.git);
    assert_eq!(s.st.hlc, before_sample.hlc);
    assert_eq!(
        (s.st.env.wall_ms, s.st.env.boot_no, s.st.env.boot_ns),
        (
            before_sample.env.wall_ms,
            before_sample.env.boot_no,
            before_sample.env.boot_ns
        )
    );
    assert_eq!(
        (s.st.n, s.st.next_id, s.st.next_anchor, s.st.commit_seq),
        (
            before_sample.n,
            before_sample.next_id,
            before_sample.next_anchor,
            before_sample.commit_seq
        )
    );
    assert!(
        s.st.idem
            .entries
            .keys()
            .eq(before_sample.idem.entries.keys())
    );

    let landed = s.ok(i14_sync(), ctx.clone());
    let saved = s.st.files.rt.fileobs[&row_key].clone();
    let read_tree = s.st.tree_ctx(&caller, &ctx).expect("live R14 read tree");
    assert_eq!(read_tree, tc);
    let read_tip = s.st.dag.live("main").unwrap().tip;
    assert_eq!(read_tip, main.tip);
    let reader = s.st.resolve_node(
        &tip_state(&s),
        read_tip,
        &read_tree,
        &caller.branch,
        artifact,
    );
    assert_eq!(s.st.files.rt.fileobs[&row_key], saved);
    assert_eq!(s.st.dag.live("main"), Some(&main));
    assert_eq!(s.st.dag.commits.len(), commit_count);
    assert_eq!(tip_state(&s), state);
    assert_eq!(tip_state(&s).live(artifact).unwrap().uid, original_uid);
    assert_eq!(file_node(&s, artifact.0), versioned);
    assert!(reader.candidates.is_empty() && reader.proposals.is_empty());
    assert_eq!((landed.outcome, landed.exit), (Outcome::Ok, 0));
    assert_eq!(
        row(&landed, "states"),
        format!(r#"{{"{}":1}}"#, writer.state.name())
    );
    assert_eq!(row(&landed, "rebound"), "[]");
    assert_eq!(row(&landed, "pending"), "0");
    assert_eq!(row(&landed, "commit"), "null");
    assert_eq!(
        (landed.rev, landed.rev_new, landed.commit),
        (main.tip, None, main.tip)
    );
    assert!(landed.diff.is_empty());
    assert_eq!(&saved, sampled_row);
    r14_check_tuple(&saved, &current, &current_oid);
    assert_eq!(writer.at.as_deref(), Some(current.disk_path.as_str()));
    assert_eq!(reader.at.as_deref(), Some(current.disk_path.as_str()));

    // Check both effective observations even when one expectation differs. The stored row has
    // its own evidence check; the effective changed detail does not prescribe raw persistence.
    r14_compare(failures, case, "writer", &expected[0], writer);
    r14_compare(failures, case, "reader", &expected[1], &reader);
    let (recorded, details) = saved.recorded.expect("settle recorded the installed state");
    if let Some(q) = reuse_path {
        let detail = Detail {
            paths: vec![q],
            ..Detail::code(29)
        };
        r14_record_difference(
            failures,
            case,
            "saved",
            "state",
            LinkState::Ambiguous,
            recorded,
        );
        r14_record_difference(
            failures,
            case,
            "saved",
            "reuse-detail",
            [detail].as_slice(),
            details.as_slice(),
        );
    } else {
        r14_record_difference(failures, case, "saved", "state", LinkState::Ok, recorded);
        r14_record_difference(
            failures,
            case,
            "saved",
            "has-reuse-detail",
            false,
            details.iter().any(|d| d.code == 29),
        );
    }
}

fn delete_replacement_fixture() -> (S, Nid, Nid, Nid) {
    let mut s = bound();
    bind(&mut s);
    s.ok(
        Cmd::FileAdd {
            paths: vec!["docs/notes.md".into()],
            kind: None,
            root: None,
        },
        in_tree(),
    );
    let root = s.st.alloc.uidx[&crate::r4::uid::uid_root("project")];
    let created = s.ok(
        tx(vec![
            node("target", "note", &[("title", t("Delete target"))]),
            node("replacement", "note", &[("title", t("Replacement"))]),
        ]),
        in_tree(),
    );
    let target = created.statements[0].targets[0];
    let replacement = created.statements[1].targets[0];
    assert!(s.st.alloc.uids.contains_key(&target));
    assert!(s.st.alloc.uids.contains_key(&replacement));
    let state = tip_state(&s);
    let area = state.live(root).unwrap();
    assert_eq!(area.kind, "area");
    assert!(area.fields.contains_key("root"));
    assert!(state.live(target).is_some());
    assert!(state.live(replacement).is_some());
    (s, root, target, replacement)
}

fn delete_node(target: Nid, replacement: Option<Nid>) -> Cmd {
    tx(vec![Stmt::Delete {
        target: Target::Id(target),
        policy: None,
        replaced_by: replacement.map(Target::Id),
        release: false,
        reason: None,
    }])
}

fn tombstone_replacement(s: &mut S, replacement: Nid) {
    let uid = s.st.alloc.uids[&replacement];
    let reply = s.ok(delete_node(replacement, None), in_tree());
    assert_eq!(reply.outcome, Outcome::Ok);
    assert!(reply.commit.is_some());
    assert_eq!(s.st.alloc.uids.get(&replacement), Some(&uid));
    assert_eq!(s.st.alloc.uidx.get(&uid), Some(&replacement));
    assert!(tip_state(s).nodes[&replacement].tomb.is_some());
}

fn refused_delete(s: &mut S, target: Nid, replacement: Nid, code: &str, exit: u8) -> Refusal {
    let before = written(s);
    let graph = tip_state(s);
    let reply = s.run(delete_node(target, Some(replacement)), in_tree());
    assert_eq!(reply.outcome, Outcome::Refused);
    let error = reply.error.unwrap();
    assert_eq!((error.code.as_str(), error.exit), (code, exit), "{error:?}");
    assert_eq!(reply.exit, exit);
    assert_eq!((reply.commit, reply.rev_new), (None, None));
    assert_eq!(written(s), before);
    assert_eq!(tip_state(s), graph);
    error
}

fn assert_delete_e409(error: Refusal, message: &str, help: Option<&str>) {
    assert_eq!(
        error.keys,
        vec![
            ("statement".into(), Kv::Int(1)),
            ("written".into(), Kv::Bool(false)),
        ]
    );
    assert_eq!(error.detail, message);
    let more = error.more.unwrap();
    assert_eq!(more.lines, ["nothing was written"]);
    assert_eq!(more.help.as_deref(), help);
}

#[test]
fn delete_root_refusal_precedes_replacement_liveness() {
    let (mut s, root, _, replacement) = delete_replacement_fixture();
    tombstone_replacement(&mut s, replacement);
    let area = tip_state(&s);
    assert!(area.live(root).unwrap().fields.contains_key("root"));

    let error = refused_delete(&mut s, root, replacement, "E409", 6);
    assert_delete_e409(
        error,
        &format!("statement 1: DELETE {root} refused: {root} is a root node"),
        None,
    );
}

#[test]
fn delete_rejects_non_live_replacement_after_prior_guards() {
    let (mut s, _, target, replacement) = delete_replacement_fixture();
    tombstone_replacement(&mut s, replacement);

    let error = refused_delete(&mut s, target, replacement, "E409", 6);
    assert_delete_e409(
        error,
        &format!("statement 1: DELETE {target} refused: replacement {replacement} is not live"),
        Some("name a live replacement outside the deleted set that every re-pointed edge accepts"),
    );
    let state = tip_state(&s);
    assert!(state.live(target).is_some());
    assert!(state.nodes[&replacement].tomb.is_some());

    let error = refused_delete(&mut s, replacement, target, "not_found", 3);
    assert_eq!(
        error.keys,
        vec![
            ("what".into(), Kv::Str("node".into())),
            ("value".into(), Kv::Str(replacement.to_string())),
        ]
    );
}

#[test]
fn delete_with_live_replacement_records_tombstone() {
    let (mut s, _, target, replacement) = delete_replacement_fixture();
    let before_tip = s.st.dag.live("main").and_then(|r| r.tip);
    let before_seq = s.st.commit_seq;
    let reply = s.ok(delete_node(target, Some(replacement)), in_tree());

    assert_eq!(reply.outcome, Outcome::Ok);
    assert_eq!(reply.rev, before_tip);
    assert_eq!(s.st.commit_seq, before_seq + 1);
    let new_tip = Some(s.st.commit_seq);
    assert_eq!((reply.commit, reply.rev_new), (new_tip, new_tip));
    assert_eq!(s.st.dag.live("main").and_then(|r| r.tip), new_tip);
    let state = tip_state(&s);
    assert!(state.live(replacement).is_some());
    assert_eq!(
        state.nodes[&target].tomb.as_ref().unwrap().replaced_by,
        Some(replacement)
    );
}

// EG-063/064, EF-018/020 ([F08 §9.6], [F13 §6.2]): an `at` edge keeps its anchor when either endpoint is deleted.
#[test]
fn deleting_anchor_endpoints_preserves_file_link_history() {
    fn main_snapshot(s: &mut S) -> Box<crate::api::Snapshot> {
        let reply = s.ok(
            Cmd::State {
                ref_: Some("main".into()),
                at: None,
                parts: None,
            },
            in_tree(),
        );
        let Data::State(snapshot) = reply.data else {
            panic!("expected a State snapshot");
        };
        snapshot
    }

    fn node(snapshot: &crate::api::Snapshot, id: Nid) -> &crate::api::SnapNode {
        snapshot.nodes.iter().find(|node| node.id == id).unwrap()
    }

    let (task, file) = (Nid(2), Nid(5));
    for (target, rule) in [(file, "EG-063"), (task, "EG-064")] {
        let mut s = bound();
        bind(&mut s);
        let linked = link(&mut s, task.0, "docs/api.md:3");
        assert_eq!(row(&linked, "anchor"), "a1");

        let before = main_snapshot(&mut s);
        assert_eq!(before.commit, linked.commit);
        let before_task = node(&before, task);
        let before_file = &node(&before, file).node;
        assert!(before_task.node.live() && before_file.live());
        assert_eq!(before_task.node.kind, "task");
        assert_eq!(
            (before_file.kind.as_str(), before_file.status.as_str()),
            ("artifact", "present")
        );
        assert!(!before_task.derived.as_ref().unwrap().suspect);
        let (edge, props) = before_task
            .node
            .out
            .iter()
            .find(|(edge, _)| edge.kind == "at" && edge.dst == file)
            .expect("LinkFile captured an at edge to the file");
        assert_eq!(s.st.files.anchors.get(&edge.disc.unwrap()), Some(&1));
        let anchor = props.anchor.as_deref().expect("captured quote anchor");
        assert_eq!(
            (
                anchor.kind.as_str(),
                anchor.mode.as_str(),
                anchor.watch.as_str()
            ),
            ("quote", "live", "span")
        );
        assert_eq!(anchor.hint, Some((3, 3)));
        let text = anchor.text.as_deref().expect("captured anchor text");
        assert_eq!(text.quote, b"## Commands");
        assert_eq!(text.prefix, b"# API\n\n");
        assert!(!text.suffix.is_empty());

        let deleted = s.ok(delete_node(target, None), in_tree());
        assert_eq!(deleted.outcome, Outcome::Ok);
        assert_eq!(deleted.rev, before.commit);
        let commit = deleted.commit.expect("Delete committed");
        assert_ne!(Some(commit), before.commit);
        assert_eq!(deleted.rev_new, Some(commit));
        assert!(deleted.statements[0].targets.contains(&target));

        let after = main_snapshot(&mut s);
        assert_eq!(after.commit, Some(commit));
        let original = &node(&before, target).node;
        let tombstone = &node(&after, target).node;
        assert_eq!(
            (&tombstone.kind, tombstone.uid),
            (&original.kind, original.uid)
        );
        assert_eq!(tombstone.tomb, Some(crate::state::Tomb::default()));

        let after_task = node(&after, task);
        assert_eq!(
            after_task.node.out.get(edge),
            Some(props),
            "{rule} keeps the keyed anchor and its complete properties"
        );
        if target == file {
            assert!(after_task.node.live());
            assert!(
                after_task.derived.as_ref().unwrap().suspect,
                "EG-063 makes the live source suspect"
            );
        } else {
            let after_file = &node(&after, file).node;
            assert_eq!(
                after_file, before_file,
                "EG-064 leaves the live file unchanged"
            );
        }
    }
}

/// `LinkFile` ([API §12.3]; [F20 §6.1]): the interim scanner rule refuses the symbol form (`anchor_spec`,
/// `no-scanner`); a basename matching two files is `ambiguous_path` with the matches; a missing path is `not_found`
/// unless planned; a planned link records the planning tree's HEAD; an identical capture reuses its anchor
/// (`created` false) and a new one takes the next `aN`.
#[test]
fn link_file_captures_and_refuses() {
    let mut s = bound();
    s.ok(env_tree(vec![w("src/api.md", "other\n")]), Ctx::default());
    bind(&mut s);
    let lk = |spec: &str, planned: bool| Cmd::LinkFile {
        node: Target::Id(Nid(2)),
        specs: vec![spec.into()],
        watch: None,
        planned,
        quote: None,
        end: None,
    };
    let r = s.refused(lk("docs/api.md::Commands", false), in_tree(), "anchor_spec");
    assert_eq!(r.error.unwrap().get_str("case"), Some("no-scanner"));
    let r = s.refused(lk("api.md:3", false), in_tree(), "ambiguous_path");
    assert_eq!(
        r.error.unwrap().get("matches"),
        Some(&crate::err::Kv::List(vec![
            crate::err::Kv::Str("docs/api.md".into()),
            crate::err::Kv::Str("src/api.md".into())
        ]))
    );
    s.refused(lk("docs/later.md", false), in_tree(), "not_found");
    let r = s.ok(lk("docs/later.md", true), in_tree());
    assert_eq!(row(&r, "kind"), "file");
    let n = row(&r, "file")
        .trim_start_matches('#')
        .parse::<u32>()
        .unwrap();
    let f = file_node(&s, n);
    assert_eq!(f.status, crate::r4::uid::FileStatus::Planned);
    assert_eq!(
        f.observed_git.as_deref(),
        Some(crate::links::git_hex(HEAD).as_str())
    );
    assert!(f.oid.is_none());
    let a = link(&mut s, 2, "docs/api.md:3");
    assert_eq!((row(&a, "anchor"), row(&a, "created")), ("a2", "true"));
    let again = s.run(lk("docs/api.md:3", false), in_tree());
    assert_eq!(
        again.outcome,
        Outcome::Replayed,
        "the default key replays an identical command"
    );
    let b = s.ok(
        lk("docs/api.md:3", false),
        Ctx {
            no_dedupe: true,
            ..in_tree()
        },
    );
    assert_eq!((row(&b, "anchor"), row(&b, "created")), ("a2", "false"));
    assert_eq!(b.rev_new, None, "a de-duplicated capture changes nothing");
    let c = s.ok(
        Cmd::LinkFile {
            node: Target::Id(Nid(3)),
            specs: vec!["docs/api.md".into(), "docs/api.md:5".into()],
            watch: Some("span".into()),
            planned: false,
            quote: None,
            end: None,
        },
        in_tree(),
    );
    let rows = &c.yields[0].rows;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][2].1, "a3");
    assert_eq!(rows[1][2].1, "a4");
    assert_eq!(rows[0][3].1, "file");
    // A quoted text for the path ([LQ/std §7.4] `$quote`), and a quoted range with `$end`.
    let q = s.ok(
        Cmd::LinkFile {
            node: Target::Id(Nid(1)),
            specs: vec!["docs/api.md".into()],
            watch: None,
            planned: false,
            quote: Some("## Commands".into()),
            end: Some("Apply.".into()),
        },
        in_tree(),
    );
    assert_eq!(row(&q, "kind"), "quote");
}

/// `UnlinkFile` ([API §12.3]): one anchor by `aN`, or every anchor into the file at a path; the edge goes with its last
/// anchor; an unknown anchor is `not_found` (`anchor`).
#[test]
fn unlink_file_removes_anchors() {
    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    link(&mut s, 2, "docs/api.md:5");
    let un = |anchor: Option<&str>, path: Option<&str>| Cmd::UnlinkFile {
        node: Target::Id(Nid(2)),
        anchor: anchor.map(str::to_string),
        path: path.map(str::to_string),
    };
    s.refused(un(Some("a9"), None), in_tree(), "not_found");
    s.refused(un(None, None), in_tree(), "usage");
    let r = s.ok(un(Some("a1"), None), in_tree());
    assert_eq!(row(&r, "anchor"), "a1");
    let st = tip_state(&s);
    assert_eq!(
        st.nodes[&Nid(2)]
            .out
            .keys()
            .filter(|k| k.kind == "at")
            .count(),
        1
    );
    let r = s.ok(un(None, Some("docs/api.md")), in_tree());
    assert_eq!(r.yields[0].rows.len(), 1);
    let st = tip_state(&s);
    assert!(!st.nodes[&Nid(2)].out.keys().any(|k| k.kind == "at"));
    assert!(
        st.live(Nid(5)).is_some(),
        "file nodes without referrers are kept"
    );
}

/// `FileRelink` ([API §12.5]; [40 §3.6]): the node re-pointed to an existing path, `agent/manual` for an agent role,
/// the old path in `aliases`; a missing destination is `not_found`.
#[test]
fn file_relink_records_a_manual_move() {
    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    s.ok(
        env_tree(vec![mv("docs/api.md", "docs/moved.md")]),
        Ctx::default(),
    );
    let rl = |to: &str| Cmd::FileRelink {
        from: "docs/api.md".into(),
        to: to.into(),
    };
    s.refused(rl("docs/none.md"), in_tree(), "not_found");
    let r = s.ok(rl("docs/moved.md"), in_tree());
    assert_eq!(row(&r, "relink"), "agent/manual");
    assert_eq!(row(&r, "target"), "#5");
    let f = file_node(&s, 5);
    assert_eq!(
        (f.path.as_str(), f.relink.as_deref()),
        ("docs/moved.md", Some("agent/manual"))
    );
    assert_eq!(f.aliases, vec!["docs/api.md".to_string()]);
}

/// `LinksFix` ([API §12.5]; [40 §3.7]; [F18 §5.4], §5.5): `--to` records `agent/manual`; `--confirm` is refused to the
/// acceptor (`confirm_refused`, `same-actor`) and to a role outside `files.confirm-roles`, and turns `agent/*` into
/// `confirmed/*` for another orchestrator; confirming again finds nothing to confirm; `--accept` whose re-evaluated top
/// proposal differs from `expect` is E404.
#[test]
fn links_fix_to_and_confirm() {
    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    s.ok(
        env_tree(vec![mv("docs/api.md", "docs/moved.md")]),
        Ctx::default(),
    );
    let mut to = fix("#5", "to");
    to.to = Some("docs/moved.md".into());
    let r = s.ok(links_fix(to), in_tree());
    assert_eq!(row(&r, "relink"), "agent/manual");
    assert_eq!(row(&r, "action"), "to");
    let r = s.refused(
        links_fix(fix("#5", "confirm")),
        in_tree(),
        "confirm_refused",
    );
    assert_eq!(r.error.unwrap().get_str("case"), Some("same-actor"));
    let o2 = second_orchestrator(&mut s);
    let r = s.ok(links_fix(fix("#5", "confirm")), o2.clone());
    assert_eq!(row(&r, "relink"), "confirmed/manual");
    assert_eq!(file_node(&s, 5).relink.as_deref(), Some("confirmed/manual"));
    let fresh = Ctx {
        no_dedupe: true,
        ..o2
    };
    let r = s.refused(links_fix(fix("#5", "confirm")), fresh, "confirm_refused");
    assert_eq!(r.error.unwrap().get_str("case"), Some("not-a-guess"));
    let mut acc = fix("#5", "accept");
    acc.expect = Some("docs/notes.md".into());
    s.refused(links_fix(acc), in_tree(), "E404");
    s.refused(links_fix(fix("#5", "accept")), in_tree(), "usage");
    s.refused(links_fix(fix("#5", "bogus")), in_tree(), "usage");
}

/// `--drop` makes a file node `removed` (TR-051) and its referrer `suspect` ([40 §2.9]); `--restore` brings it back
/// (TR-054, I-F14's explicit door); `--same-as` unifies two nodes and re-points the anchors (LV-006).
#[test]
fn links_fix_drop_restore_and_same_as() {
    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    let mut d = fix("#5", "drop");
    d.reason = Some("obsolete".into());
    s.ok(links_fix(d), in_tree());
    let st = tip_state(&s);
    assert_eq!(st.nodes[&Nid(5)].status, "removed");
    assert_eq!(st.nodes[&Nid(5)].text("reason"), Some("obsolete"));
    let rows = crate::derived::recompute_all(&st);
    assert!(
        rows[&Nid(2)].suspect,
        "an at edge into a removed file makes its source suspect"
    );
    s.ok(links_fix(fix("#5", "restore")), in_tree());
    assert_eq!(tip_state(&s).nodes[&Nid(5)].status, "present");
    let r = s.ok(
        Cmd::FileAdd {
            paths: vec!["docs/notes.md".into()],
            kind: None,
            root: None,
        },
        in_tree(),
    );
    let Data::FileAdd(files) = &r.data else {
        panic!()
    };
    let notes = files[0].1;
    let mut same = fix("#5", "same-as");
    same.same_as = Some(Target::Id(notes));
    s.ok(links_fix(same), in_tree());
    let st = tip_state(&s);
    assert_eq!(st.nodes[&Nid(5)].status, "removed");
    assert_eq!(
        st.nodes[&Nid(5)].fields.get("replaced_by"),
        Some(&Value::Ref(notes))
    );
    assert!(
        st.nodes[&Nid(2)]
            .out
            .keys()
            .any(|k| k.kind == "at" && k.dst == notes)
    );
    assert!(
        !st.nodes[&Nid(2)]
            .out
            .keys()
            .any(|k| k.kind == "at" && k.dst == Nid(5))
    );
}

/// On anchors ([40 §3.7]): `--pin` makes a historical citation; `--repin` recaptures an exact match and needs `--at`
/// after an inexact one (`repin_needs_at`, exit 6), keeping the anchor's uid and `captured`; `--drop` removes it.
#[test]
fn links_fix_on_anchors() {
    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    // The quoted line moves down two lines: an exact `moved` match.
    s.ok(
        env_tree(vec![w(
            "docs/api.md",
            "# API\n\nintro\n\n## Commands\n\nTx, Mutation and Apply.\n",
        )]),
        Ctx::default(),
    );
    s.ok(links_fix(fix("a1", "repin")), in_tree());
    let st = tip_state(&s);
    let (k, p) = st.nodes[&Nid(2)]
        .out
        .iter()
        .find(|(k, _)| k.kind == "at")
        .unwrap();
    let a = p.anchor.as_deref().unwrap();
    assert_eq!(a.hint, Some((5, 5)));
    assert_eq!(
        s.st.files.anchors.get(&k.disc.unwrap()),
        Some(&1),
        "the uid is kept"
    );
    // The quote edited: not exact any more.
    s.ok(
        env_tree(vec![w(
            "docs/api.md",
            "# API\n\nintro\n\n## Command list\n\nTx, Mutation and Apply.\n",
        )]),
        Ctx::default(),
    );
    let fresh = Ctx {
        no_dedupe: true,
        ..in_tree()
    };
    let r = s.refused(links_fix(fix("a1", "repin")), fresh, "repin_needs_at");
    assert_eq!(r.error.unwrap().get_str("anchor"), Some("a1"));
    let mut at = fix("a1", "repin");
    at.at = Some("docs/api.md:5".into());
    s.ok(links_fix(at), in_tree());
    s.ok(links_fix(fix("a1", "pin")), in_tree());
    let st = tip_state(&s);
    let p = st.nodes[&Nid(2)]
        .out
        .iter()
        .find(|(k, _)| k.kind == "at")
        .unwrap()
        .1;
    assert_eq!(p.anchor.as_deref().unwrap().mode, "pinned");
    s.ok(links_fix(fix("a1", "drop")), in_tree());
    assert!(
        !tip_state(&s).nodes[&Nid(2)]
            .out
            .keys()
            .any(|k| k.kind == "at")
    );
    let fresh = Ctx {
        no_dedupe: true,
        ..in_tree()
    };
    s.refused(links_fix(fix("a1", "drop")), fresh, "not_found");
}

/// `--prefix FROM TO` ([40 §3.7]): a `confirmed` `path_moves` entry on the root node and the glob rewrites; the
/// confirm roles only (WV-039).
#[test]
fn links_fix_prefix_confirms_a_directory_move() {
    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    s.ok(
        tx(vec![set(
            3,
            &[("files_owned", P::List(vec![t("docs/**"), t("src/*.rs")]))],
        )]),
        orch(),
    );
    let mut p = fix("#4", "prefix");
    p.from = Some("docs".into());
    p.to = Some("handbook".into());
    s.ok(links_fix(p), in_tree());
    let st = tip_state(&s);
    let Some(Value::Set(ms)) = st.nodes[&Nid(4)].fields.get("path_moves") else {
        panic!()
    };
    let Value::PathMove(m) = &ms[0] else { panic!() };
    assert_eq!(m.class, MoveClass::Confirmed);
    assert_eq!(
        (m.from.text.as_str(), m.to.text.as_str()),
        ("docs/", "handbook/")
    );
    let Some(Value::Set(globs)) = st.nodes[&Nid(3)].fields.get("files_owned") else {
        panic!()
    };
    assert!(globs.contains(&Value::Text("handbook/**".into())));
    assert!(globs.contains(&Value::Text("src/*.rs".into())));
}

/// `FileRm` ([API §12.4]; [40 §3.5]): without `yes` a dry run with the impact; with `yes` the deletion, the node
/// `removed` with `reason` and `replaced_by`, and the anchors that resolve in the replacement re-pointed to it.
#[test]
fn file_rm_dry_run_then_removal() {
    let mut s = bound();
    s.ok(env_tree(vec![w("docs/v2.md", API_TEXT)]), Ctx::default());
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    link(&mut s, 3, "docs/api.md");
    let rm = |yes: bool| Cmd::FileRm {
        paths: vec!["docs/api.md".into()],
        reason: Some("superseded".into()),
        replaced_by: Some("docs/v2.md".into()),
        trash: false,
        recursive: false,
        yes,
    };
    let r = s.ok(rm(false), in_tree());
    assert_eq!(r.outcome, Outcome::Dry);
    let Data::Intent(d) = &r.data else { panic!() };
    let im = d.impact.as_ref().unwrap();
    assert_eq!(im.links, vec![Nid(3)]);
    assert_eq!(im.anchors, vec!["a1".to_string()]);
    assert!(s.st.files.intents.is_empty(), "a dry run opens no intent");
    let r = s.ok(rm(true), in_tree());
    let Data::Intent(d) = &r.data else { panic!() };
    assert_eq!(d.items[0].outcome, "done");
    assert!(!s.st.files.fs.trees[TREE].files.contains_key("docs/api.md"));
    let st = tip_state(&s);
    assert_eq!(st.nodes[&Nid(5)].status, "removed");
    let q = st
        .nodes
        .iter()
        .find(|(_, x)| {
            x.kind == "artifact" && crate::links::file_node(Nid(0), x, 0).path == "docs/v2.md"
        })
        .map(|(n, _)| *n)
        .unwrap();
    assert_eq!(
        st.nodes[&Nid(5)].fields.get("replaced_by"),
        Some(&Value::Ref(q))
    );
    assert!(
        st.nodes[&Nid(2)]
            .out
            .keys()
            .any(|k| k.kind == "at" && k.dst == q),
        "the span anchor resolves in Q"
    );
    assert!(
        st.nodes[&Nid(3)]
            .out
            .keys()
            .any(|k| k.kind == "at" && k.dst == q),
        "the whole-file anchor"
    );
    let c = &s.st.dag.commits[&r.rev_new.unwrap()];
    assert_eq!(c.stmt_sym.as_deref(), Some("rm"));
}

/// `FileRevert` ([API §12.4]; [40 §3.6]; LH-006) moves a directory move back through the protocol; a plain `revert` of
/// the moving commit warns `graph_only_revert` (LH-005); a commit that closed no intent is `not_found` (`intent`).
#[test]
fn file_revert_and_the_graph_only_revert_warning() {
    let mut s = moved();
    s.ok(
        env_tree(vec![mv("handbook/reference.md", "handbook/api.md")]),
        Ctx::default(),
    );
    let rv = s.run(
        Cmd::Revert {
            commit: "s3".into(),
            onto: None,
            mainline: None,
            message: String::new(),
        },
        Ctx {
            dry: true,
            ..in_tree()
        },
    );
    assert!(
        rv.warnings.contains(&"graph_only_revert".to_string()),
        "{:?}",
        rv.error
    );
    s.refused(
        Cmd::FileRevert {
            commit: "s2".into(),
        },
        in_tree(),
        "not_found",
    );
    let r = s.ok(
        Cmd::FileRevert {
            commit: "s3".into(),
        },
        in_tree(),
    );
    let Data::Intent(d) = &r.data else { panic!() };
    assert_eq!(d.items[0].outcome, "done");
    assert_eq!(
        crate::links::intent::item_text(&d.items[0]),
        ("project:handbook".into(), Some("project:docs".into()))
    );
    assert!(s.st.files.fs.trees[TREE].files.contains_key("docs/api.md"));
    let f = file_node(&s, 5);
    assert_eq!(
        (f.path.as_str(), f.relink.as_deref()),
        ("docs/api.md", Some("explicit/intent"))
    );
    let c = &s.st.dag.commits[&r.rev_new.unwrap()];
    assert_eq!(c.stmt_sym.as_deref(), Some("revert"));
}

/// `file rm --trash` moves the file into the store's trash; `file revert` brings it back and the node is `present`
/// again; a removal without `trash` has no bytes to restore and ends `missing` ([API] open point 38).
#[test]
fn trash_removals_revert() {
    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    let rm = |trash: bool, p: &str| Cmd::FileRm {
        paths: vec![p.into()],
        reason: None,
        replaced_by: None,
        trash,
        recursive: false,
        yes: true,
    };
    let r = s.ok(rm(true, "docs/api.md"), in_tree());
    let seq = r.rev_new.unwrap();
    assert!(!s.st.files.fs.trees[TREE].files.contains_key("docs/api.md"));
    assert_eq!(s.st.files.intents[0].op, crate::links::IntentOp::RmTrash);
    s.ok(
        Cmd::FileRevert {
            commit: format!("s{seq}"),
        },
        in_tree(),
    );
    assert!(s.st.files.fs.trees[TREE].files.contains_key("docs/api.md"));
    assert_eq!(tip_state(&s).nodes[&Nid(5)].status, "present");
    let r = s.ok(
        Cmd::FileAdd {
            paths: vec!["docs/notes.md".into()],
            kind: None,
            root: None,
        },
        in_tree(),
    );
    let _ = r;
    let r = s.ok(rm(false, "docs/notes.md"), in_tree());
    let seq = r.rev_new.unwrap();
    let r = s.ok(
        Cmd::FileRevert {
            commit: format!("s{seq}"),
        },
        in_tree(),
    );
    assert_eq!(r.exit, 8);
    let Data::Intent(d) = &r.data else { panic!() };
    assert_eq!(d.items[0].outcome, "missing");
    assert_eq!(
        s.st.files.intents.last().unwrap().state,
        IntentState::Aborted(3)
    );
}

/// The plan of the file-system verbs ([API §12.4] step 1): outside the writer tree `not_writer_tree` (exit 5); a
/// missing destination parent `not_found` (`directory`); an item that fails reports its outcome and the rest commit
/// (exit 8); a volume that cannot flush a directory refuses with `no_dir_flush` (exit 7).
#[test]
fn file_mv_plan_and_partial_failure() {
    let mut s = bound();
    link(&mut s, 2, "docs/api.md:3");
    let fm = |srcs: &[&str], dst: &str| Cmd::FileMv {
        srcs: srcs.iter().map(|x| x.to_string()).collect(),
        dst: dst.into(),
        git: false,
        retry_ms: None,
    };
    let r = s.refused(
        fm(&["docs/api.md"], "docs/b.md"),
        in_tree(),
        "not_writer_tree",
    );
    assert_eq!(r.exit, 5);
    bind(&mut s);
    s.refused(fm(&["docs/api.md"], "gone/b.md"), in_tree(), "not_found");
    s.ok(env_tree(vec![mkdir("arch")]), Ctx::default());
    let r = s.ok(fm(&["docs/api.md", "docs/none.md"], "arch"), in_tree());
    assert_eq!(r.exit, 8);
    let Data::Intent(d) = &r.data else { panic!() };
    assert_eq!(
        d.items.iter().map(|i| i.outcome).collect::<Vec<_>>(),
        vec!["done", "missing"]
    );
    assert_eq!(file_node(&s, 5).path, "arch/api.md");
    let mut caps = crate::r4::tree::VolumeCaps::NTFS;
    caps.dir_flush_doubtful = true;
    s.st.files.fs.trees.get_mut(TREE).unwrap().caps = caps;
    let r = s.refused(
        fm(&["arch/api.md"], "docs/api.md"),
        in_tree(),
        "no_dir_flush",
    );
    assert_eq!(r.exit, 7);
}

/// `WorktreeBind` on a tree ([F18 §3.5]): a second tree for a designated branch, or a second branch for a designated
/// tree, is `binding_conflict` (exit 5) unless `replace`, whose displaced designated row keeps resolving branches.
#[test]
fn binding_conflicts_and_replace() {
    let mut s = bound();
    bind(&mut s);
    s.ok(
        Cmd::EnvTree {
            tree: "C:/work/other".into(),
            volume: Some("C".into()),
            caps: None,
            ops: vec![w("a.md", "a\n")],
        },
        Ctx::default(),
    );
    let bd = |dir: &str, r: &str, replace: bool| Cmd::WorktreeBind {
        dir: dir.into(),
        ref_: r.into(),
        replace,
    };
    let r = s.refused(
        bd("C:/work/other", "main", false),
        orch(),
        "binding_conflict",
    );
    assert_eq!(r.error.unwrap().get_str("writer_tree"), Some(TREE));
    s.ok(
        Cmd::BranchCreate {
            name: "x".into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    s.refused(bd(TREE, "lane/x", false), orch(), "binding_conflict");
    let r = s.ok(bd("C:/work/other", "main", true), orch());
    let Data::Bind(d) = &r.data else { panic!() };
    assert_eq!(d.replaced, vec![(TREE.to_string(), "main".to_string())]);
    let d = s.st.designation();
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].tree, "C:/work/other");
    let old =
        s.st.heads
            .get(crate::heads::HeadKind::Directory, TREE)
            .unwrap();
    assert!(!old.designated);
    // A directory that is not a tree binds only.
    let r = s.ok(bd("C:/work/moirai/docs", "lane/x", false), orch());
    assert!(r.warnings.contains(&"not_a_tree".to_string()));
}

/// Check ordinary designation and both conflict orientations against the public I-F12 fixture ([F18 §3.5]).
#[test]
fn if12_writer_designation_v1_fixture() {
    use crate::heads::{HeadKind, Target as HeadTarget};
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::path::Path;

    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/canonical/if12-writer-designation-v1.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!(
                "IF12_FIXTURE_INPUT_ABSENT: File::open {}: {error}",
                path.display()
            );
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take((IF12_FIXTURE_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let steps = if12_fixture_steps(&bytes);

    let mut s = S::base();
    let reply = s.run(
        tx(vec![node(
            "if12",
            "task",
            &[("title", t("I-F12 fork point")), ("priority", t("P1"))],
        )]),
        orch(),
    );
    assert_eq!(reply.outcome, Outcome::Ok, "I-F12 fork point: {reply:?}");
    assert_eq!(reply.branch.as_deref(), Some("main"));
    let fork = reply.commit.expect("I-F12 setup must commit on main");
    let reply = s.run(
        Cmd::BranchCreate {
            name: "topic".into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    assert_eq!(reply.outcome, Outcome::Ok, "I-F12 topic ref: {reply:?}");
    let Data::BranchCreate(branch, _, kind, commit) = reply.data else {
        panic!("I-F12 setup expected BranchCreate data: {:?}", reply.data);
    };
    assert_eq!(
        (branch.as_str(), kind, commit),
        ("lane/topic", crate::dag::RefKind::Work, Some(fork))
    );
    for tree in [TREE, IF12_OTHER_TREE] {
        let reply = s.run(
            Cmd::EnvTree {
                tree: tree.into(),
                volume: None,
                caps: None,
                ops: Vec::new(),
            },
            Ctx::default(),
        );
        assert_eq!(
            reply.outcome,
            Outcome::Ok,
            "I-F12 register {tree}: {reply:?}"
        );
        let Data::Tree(data) = reply.data else {
            panic!(
                "I-F12 setup expected EnvTree data for {tree}: {:?}",
                reply.data
            );
        };
        assert_eq!(data.tree, tree);
    }

    let readback = |s: &mut S| {
        let designation = s.st.designation();
        let reply = s.run(Cmd::Runtime, Ctx::default());
        assert_eq!(reply.outcome, Outcome::Ok, "I-F12 readback: {reply:?}");
        let Data::Runtime(snapshot) = reply.data else {
            panic!("I-F12 expected Runtime data: {:?}", reply.data);
        };
        let directories = snapshot
            .heads
            .into_iter()
            .filter(|head| head.kind == HeadKind::Directory)
            .collect::<Vec<_>>();
        (designation, directories)
    };
    let (mut previous_designation, mut previous_directories) = readback(&mut s);
    assert!(previous_designation.is_empty(), "I-F12 initial designation");
    assert!(
        previous_directories.is_empty(),
        "I-F12 initial directory heads"
    );

    for (index, case) in steps.into_iter().enumerate() {
        let step = index + 1;
        let (tree, branch) = case.binding;
        let reply = s.run(
            Cmd::WorktreeBind {
                dir: tree.into(),
                ref_: branch.into(),
                replace: case.replace,
            },
            orch(),
        );
        let (designation, directories) = readback(&mut s);
        let replacement = match case.expected {
            If12Expected::Ok {
                designated,
                displaced,
            } => {
                assert_eq!(
                    (reply.outcome, reply.exit),
                    (Outcome::Ok, 0),
                    "I-F12 step {step}: bind outcome: {:?}",
                    reply.error
                );
                let Data::Bind(data) = reply.data else {
                    panic!("I-F12 step {step}: expected Bind data: {:?}", reply.data);
                };
                assert_eq!(
                    (data.dir.as_str(), data.ref_.as_deref(), data.designated),
                    (tree, Some(branch), designated),
                    "I-F12 step {step}: bind directory, ref and designation"
                );
                assert_eq!(
                    (data.expected_ref.as_deref(), data.base.as_deref()),
                    (None, None),
                    "I-F12 step {step}: bind extension"
                );
                let replaced = data
                    .replaced
                    .iter()
                    .map(|(dir, ref_)| (dir.as_str(), ref_.as_str()))
                    .collect::<Vec<_>>();
                assert_eq!(
                    replaced.as_slice(),
                    displaced.as_slice(),
                    "I-F12 step {step}: displaced pairs"
                );
                case.replace.then_some(data)
            }
            If12Expected::Refused {
                code,
                exit,
                witness,
            } => {
                assert_eq!(
                    (reply.outcome, reply.exit),
                    (Outcome::Refused, exit),
                    "I-F12 step {step}: bind outcome"
                );
                let error = reply.error.expect("I-F12 refusal requires error data");
                assert_eq!(error.code, code, "I-F12 step {step}: refusal code");
                // The attempted pair selects the actual witness orientation.
                let actual = match (tree, branch) {
                    (IF12_OTHER_TREE, "main") => {
                        error.get_str("writer_tree").map(If12Witness::Tree)
                    }
                    (TREE, "lane/topic") => error.get_str("ref").map(If12Witness::Branch),
                    _ => panic!("I-F12 step {step}: unexpected refusal for {tree} and {branch}"),
                };
                assert_eq!(actual, Some(witness), "I-F12 step {step}: refusal witness");
                assert_eq!(
                    designation, previous_designation,
                    "I-F12 step {step}: designation after refusal"
                );
                assert_eq!(
                    directories, previous_directories,
                    "I-F12 step {step}: directory heads after refusal"
                );
                None
            }
        };

        let pairs = designation
            .iter()
            .map(|row| (row.tree.as_str(), row.branch.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            pairs,
            [case.survivor],
            "I-F12 step {step}: designation relation"
        );
        let raw_pairs = directories
            .iter()
            .filter(|head| head.designated)
            .map(|head| {
                let HeadTarget::Ref(ref_) = &head.target else {
                    panic!(
                        "I-F12 step {step}: designated directory {} does not target a ref",
                        head.key
                    );
                };
                (head.key.as_str(), ref_.as_str())
            })
            .collect::<Vec<_>>();
        assert_eq!(
            raw_pairs,
            [case.survivor],
            "I-F12 step {step}: raw designated directory heads"
        );

        if let Some(data) = replacement {
            let [(displaced_tree, displaced_branch)] = data.replaced.as_slice() else {
                panic!("I-F12 step {step}: replacement must displace one pair");
            };
            assert_eq!(
                directories.len(),
                2,
                "I-F12 step {step}: replacement directory heads"
            );
            for (dir, branch, designated) in [
                (tree, branch, true),
                (displaced_tree.as_str(), displaced_branch.as_str(), false),
            ] {
                let head = directories
                    .iter()
                    .find(|head| head.key == dir)
                    .unwrap_or_else(|| {
                        panic!("I-F12 step {step}: missing directory head for {dir}")
                    });
                assert_eq!(
                    (
                        &head.target,
                        head.designated,
                        head.expected_ref.as_deref(),
                        head.base.as_deref()
                    ),
                    (&HeadTarget::Ref(branch.into()), designated, None, None),
                    "I-F12 step {step}: directory head for {dir}"
                );
            }
        }
        previous_designation = designation;
        previous_directories = directories;
    }
}

const IF12_OTHER_TREE: &str = "C:/work/other";
const IF12_FIXTURE_CAP: usize = 512;
type If12Pair = (&'static str, &'static str);

#[derive(Debug, PartialEq, Eq)]
enum If12Witness<'a> {
    Tree(&'a str),
    Branch(&'a str),
}

enum If12Expected<'a> {
    Ok {
        designated: bool,
        displaced: Option<If12Pair>,
    },
    Refused {
        code: &'a str,
        exit: u8,
        witness: If12Witness<'static>,
    },
}

struct If12Step<'a> {
    binding: If12Pair,
    replace: bool,
    expected: If12Expected<'a>,
    survivor: If12Pair,
}

fn if12_fixture_steps(bytes: &[u8]) -> Vec<If12Step<'_>> {
    assert!(
        bytes.len() <= IF12_FIXTURE_CAP,
        "IF12_FIXTURE_GRAMMAR: input exceeds {IF12_FIXTURE_CAP} bytes"
    );
    let body = bytes
        .strip_suffix(b"\n")
        .expect("IF12_FIXTURE_GRAMMAR: missing terminal LF");
    let records = body
        .split(|&byte| byte == b'\n')
        .enumerate()
        .map(|(index, record)| {
            let line = index + 1;
            assert!(
                !record.contains(&b'\r'),
                "IF12_FIXTURE_GRAMMAR: CR on line {line}"
            );
            assert!(
                (1..=64).contains(&record.len())
                    && record.iter().all(|byte| (b' '..=b'~').contains(byte)),
                "IF12_FIXTURE_GRAMMAR: expected 1 to 64 printable ASCII bytes on line {line}"
            );
            std::str::from_utf8(record).expect("validated ASCII")
        })
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 9, "IF12_FIXTURE_GRAMMAR: record count");
    assert_eq!(
        records[0], "if12-writer-designation-v1",
        "IF12_FIXTURE_GRAMMAR: version on line 1"
    );
    let inputs = [
        ((TREE, "main"), false),
        ((IF12_OTHER_TREE, "main"), false),
        ((TREE, "lane/topic"), false),
        ((IF12_OTHER_TREE, "main"), true),
    ];
    records[1..]
        .as_chunks::<2>()
        .0
        .iter()
        .zip(inputs)
        .enumerate()
        .map(|(index, (records, input))| {
            let line = 2 * index + 2;
            let fields = records[0].split(' ').collect::<Vec<_>>();
            let (binding, replace, expected) = if12_parse_bind(&fields)
                .unwrap_or_else(|| panic!("IF12_FIXTURE_GRAMMAR: invalid bind on line {line}"));
            assert_eq!(
                (binding, replace),
                input,
                "IF12_FIXTURE_GRAMMAR: bind input on line {line}"
            );

            let fields = records[1].split(' ').collect::<Vec<_>>();
            let survivor = match fields.as_slice() {
                ["designations", tree, branch] => if12_tree(tree).zip(if12_branch(branch)),
                _ => None,
            }
            .unwrap_or_else(|| {
                panic!(
                    "IF12_FIXTURE_GRAMMAR: invalid designations on line {}",
                    line + 1
                )
            });
            If12Step {
                binding,
                replace,
                expected,
                survivor,
            }
        })
        .collect()
}

fn if12_parse_bind<'a>(fields: &[&'a str]) -> Option<(If12Pair, bool, If12Expected<'a>)> {
    let ["bind", tree, branch, replace, result @ ..] = fields else {
        return None;
    };
    let binding = (if12_tree(tree)?, if12_branch(branch)?);
    let replace = replace.parse().ok()?;
    let expected = match result {
        ["ok", designated, displacement @ ..] => If12Expected::Ok {
            designated: designated.parse().ok()?,
            displaced: match displacement {
                ["-"] => None,
                [tree, branch] => Some((if12_tree(tree)?, if12_branch(branch)?)),
                _ => return None,
            },
        },
        [code @ "binding_conflict", exit @ "5", kind, value] => If12Expected::Refused {
            code,
            exit: exit.parse().ok()?,
            witness: match *kind {
                "tree" => If12Witness::Tree(if12_tree(value)?),
                "branch" => If12Witness::Branch(if12_branch(value)?),
                _ => return None,
            },
        },
        _ => return None,
    };
    Some((binding, replace, expected))
}

fn if12_tree(token: &str) -> Option<&'static str> {
    match token {
        "A" => Some(TREE),
        "B" => Some(IF12_OTHER_TREE),
        _ => None,
    }
}

fn if12_branch(token: &str) -> Option<&'static str> {
    match token {
        "main" => Some("main"),
        "topic" => Some("lane/topic"),
        _ => None,
    }
}

/// An ordinary directory binding covers only its own Git top-level ([F18 §§3.4–3.6], I-F12).
#[test]
fn ordinary_if12_nested_worktree_writer_designation_from_fixture() {
    use crate::heads::{HeadKind, Target as HeadTarget};
    use crate::links::designated_tree;
    use crate::r4::git::Head;
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::path::Path;

    const REPO: &str = "if12-nested";
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/canonical/if12-nested-writer-designation-v1.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!(
                "IF12_NESTED_FIXTURE_INPUT_ABSENT: File::open {}: {error}",
                path.display()
            );
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take((IF12_FIXTURE_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let (trees, steps) = if12_nested_fixture(&bytes);

    let mut s = S::base();
    let reply = s.run(
        tx(vec![node(
            "if12",
            "task",
            &[("title", t("I-F12 fork point")), ("priority", t("P1"))],
        )]),
        orch(),
    );
    assert_eq!(
        reply.outcome,
        Outcome::Ok,
        "I-F12 nested fork point: {reply:?}"
    );
    assert_eq!(reply.branch.as_deref(), Some("main"));
    let fork = reply
        .commit
        .expect("I-F12 nested setup must commit on main");
    for (name, qualified) in IF12_NESTED_REFS {
        let reply = s.run(
            Cmd::BranchCreate {
                name: name.into(),
                from: Some("main".into()),
                kind: None,
            },
            orch(),
        );
        assert_eq!(
            reply.outcome,
            Outcome::Ok,
            "I-F12 nested {name} ref: {reply:?}"
        );
        let Data::BranchCreate(branch, _, kind, commit) = reply.data else {
            panic!(
                "I-F12 nested setup expected BranchCreate data: {:?}",
                reply.data
            );
        };
        assert_eq!(
            (branch.as_str(), kind, commit),
            (qualified, crate::dag::RefKind::Work, Some(fork))
        );
    }

    for &If12NestedTreeRecord { line, root, .. } in &trees {
        let reply = s.run(
            Cmd::EnvTree {
                tree: root.into(),
                volume: None,
                caps: None,
                ops: Vec::new(),
            },
            Ctx::default(),
        );
        assert_eq!(
            reply.outcome,
            Outcome::Ok,
            "I-F12 nested record {line} register {root}: {reply:?}"
        );
        let Data::Tree(data) = reply.data else {
            panic!(
                "I-F12 nested record {line} expected EnvTree data for {root}: {:?}",
                reply.data
            );
        };
        assert_eq!(data.tree, root, "I-F12 nested record {line} canonical root");
    }
    let [parent, child] = &trees;
    assert_ne!(
        parent.root, child.root,
        "I-F12 nested roots must be distinct"
    );
    let mut child_components = child.root.split('/');
    assert!(
        parent
            .root
            .split('/')
            .all(|part| child_components.next() == Some(part))
            && child_components.next().is_some(),
        "I-F12 nested roots: {} must be a strict component-wise descendant of {}",
        child.root,
        parent.root
    );

    let reply = s.run(
        Cmd::EnvGit {
            repo: REPO.into(),
            algo: Some(Algo::Sha1),
            commits: vec![EnvGitCommit {
                id: parent.git.base.into(),
                parents: Vec::new(),
                committer_time: 1_789_999_000,
                author_time: 1_789_999_000,
                tree: Vec::new(),
            }],
            refs: vec![(parent.git.full_ref(), Some(parent.git.base.into()))],
            heads: trees
                .iter()
                .map(|tree| (tree.root.into(), EnvHead::Ref(tree.git.full_ref())))
                .collect(),
        },
        Ctx::default(),
    );
    assert_eq!(
        reply.outcome,
        Outcome::Ok,
        "I-F12 nested Git setup: {reply:?}"
    );
    let Data::Git(repo_name, commits) = reply.data else {
        panic!("I-F12 nested setup expected EnvGit data: {:?}", reply.data);
    };
    assert_eq!((repo_name.as_str(), commits), (REPO, 1));
    let git = &s.st.files.git;
    for &If12NestedTreeRecord {
        line,
        root,
        git: expected,
    } in &trees
    {
        let Some((repo, Head::Ref(head))) = git.heads.get(root) else {
            panic!("I-F12 nested record {line} expected symbolic HEAD at exact root {root}");
        };
        assert_eq!(repo, REPO, "I-F12 nested record {line} Git repository");
        assert_eq!(
            head.as_bytes(),
            expected.full_ref().as_bytes(),
            "I-F12 nested record {line} symbolic HEAD"
        );
        let (repo, head) = git
            .of_tree(root)
            .unwrap_or_else(|| panic!("I-F12 nested record {line} expected Git at {root}"));
        let base = repo
            .head_commit(head)
            .map(|id| format!("{}:{id}", repo.algo.name()));
        assert_eq!(
            base.as_deref(),
            Some(expected.base),
            "I-F12 nested record {line} Git base"
        );
    }

    let check_row = |s: &mut S, root: &str, expected: Option<If12NestedRow>, observation: &str| {
        let reply = s.run(Cmd::Runtime, Ctx::default());
        assert_eq!(
            reply.outcome,
            Outcome::Ok,
            "{observation} Runtime: {reply:?}"
        );
        let Data::Runtime(snapshot) = reply.data else {
            panic!("{observation} expected Runtime data: {:?}", reply.data);
        };
        let row = snapshot
            .heads
            .iter()
            .find(|row| row.kind == HeadKind::Directory && row.key == root);
        if let Some(expected) = expected {
            let row = row
                .unwrap_or_else(|| panic!("{observation} missing exact directory row for {root}"));
            assert_eq!(
                row.target,
                HeadTarget::Ref(expected.branch.into()),
                "{observation} target"
            );
            assert_eq!(
                row.designated, expected.designated,
                "{observation} designated"
            );
            assert_eq!(
                row.expected_ref.as_deref(),
                Some(expected.git.head),
                "{observation} expected_ref"
            );
            assert_eq!(
                row.base.as_deref(),
                Some(expected.git.base),
                "{observation} base"
            );
        } else {
            assert!(
                row.is_none(),
                "{observation} unexpected exact directory row for {root}: {row:?}"
            );
        }
    };
    assert!(
        designated_tree(&s.st.conf).is_none(),
        "I-F12 nested setup files.main-tree"
    );
    for tree in &trees {
        check_row(
            &mut s,
            tree.root,
            None,
            &format!("I-F12 nested initial row at record {}", tree.line),
        );
    }

    for step in steps {
        let root = match step.tree {
            If12NestedTree::Parent => parent.root,
            If12NestedTree::Child => child.root,
        };
        let observation = format!("I-F12 nested fixture record {}", step.line);
        match step.operation {
            If12NestedOperation::Bind(branch) => {
                let reply = s.run(
                    Cmd::WorktreeBind {
                        dir: root.into(),
                        ref_: branch.into(),
                        replace: false,
                    },
                    orch(),
                );
                assert_eq!(reply.outcome, Outcome::Ok, "{observation} bind: {reply:?}");
            }
            If12NestedOperation::Row(expected) => check_row(&mut s, root, expected, &observation),
            If12NestedOperation::Writer { branch, expected } => {
                let ctx = Ctx {
                    branch: Some(branch.into()),
                    tree: Some(root.into()),
                    ..Ctx::default()
                };
                let caller = s.st.resolve(&ctx, false).unwrap_or_else(|error| {
                    panic!("{observation} resolve explicit caller: {error:?}")
                });
                assert_eq!(caller.branch, branch, "{observation} caller branch");
                assert_eq!(
                    caller.tree.as_deref(),
                    Some(root),
                    "{observation} caller tree"
                );
                let tree =
                    s.st.tree_ctx(&caller, &ctx)
                        .unwrap_or_else(|| panic!("{observation} missing tree context"));
                assert_eq!(tree.root, root, "{observation} exact context root");
                assert_eq!(tree.writer, expected, "{observation} writer");
            }
        }
    }
}

const IF12_NESTED_REFS: [(&str, &str); 2] = [("topic", "lane/topic"), ("review", "lane/review")];

#[derive(PartialEq, Eq)]
enum If12NestedTree {
    Parent,
    Child,
}

#[derive(Clone, Copy)]
struct If12NestedGit {
    head: &'static str,
    base: &'static str,
}

impl If12NestedGit {
    fn full_ref(self) -> String {
        format!("refs/heads/{}", self.head)
    }
}

struct If12NestedTreeRecord<'a> {
    line: usize,
    root: &'a str,
    git: If12NestedGit,
}

struct If12NestedRow {
    branch: &'static str,
    designated: bool,
    git: If12NestedGit,
}

enum If12NestedOperation {
    Bind(&'static str),
    Row(Option<If12NestedRow>),
    Writer {
        branch: &'static str,
        expected: bool,
    },
}

struct If12NestedStep {
    line: usize,
    tree: If12NestedTree,
    operation: If12NestedOperation,
}

fn if12_nested_fixture(bytes: &[u8]) -> ([If12NestedTreeRecord<'_>; 2], Vec<If12NestedStep>) {
    const OPERATIONS: [&str; 11] = [
        "bind", "row", "row", "writer", "writer", "bind", "row", "row", "writer", "writer",
        "writer",
    ];
    assert!(
        bytes.len() <= IF12_FIXTURE_CAP,
        "IF12_NESTED_FIXTURE_GRAMMAR: input exceeds {IF12_FIXTURE_CAP} bytes"
    );
    let body = bytes
        .strip_suffix(b"\n")
        .expect("IF12_NESTED_FIXTURE_GRAMMAR: missing terminal LF");
    let records = body
        .split(|&byte| byte == b'\n')
        .enumerate()
        .map(|(index, record)| {
            let line = index + 1;
            assert!(
                (1..=64).contains(&record.len())
                    && record.iter().all(|byte| (b' '..=b'~').contains(byte)),
                "IF12_NESTED_FIXTURE_GRAMMAR: expected 1 to 64 printable ASCII bytes on record {line}"
            );
            std::str::from_utf8(record).expect("validated ASCII")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        records.len(),
        14,
        "IF12_NESTED_FIXTURE_GRAMMAR: record count"
    );
    assert_eq!(
        records[0], "if12-nested-writer-designation-v1",
        "IF12_NESTED_FIXTURE_GRAMMAR: version on record 1"
    );

    let tree_record = |line: usize| {
        let fields = records[line - 1].split(' ').collect::<Vec<_>>();
        let &["tree", symbol, root, head, base] = fields.as_slice() else {
            panic!("IF12_NESTED_FIXTURE_GRAMMAR: invalid tree on record {line}");
        };
        let symbol = if12_nested_tree(symbol).unwrap_or_else(|| {
            panic!("IF12_NESTED_FIXTURE_GRAMMAR: invalid tree symbol on record {line}")
        });
        let valid_root = root.strip_prefix('/').is_some_and(|path| {
            path.split('/').all(|part| {
                !part.is_empty()
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
            })
        });
        assert!(
            valid_root,
            "IF12_NESTED_FIXTURE_GRAMMAR: invalid root on record {line}"
        );
        let git = if12_nested_git(head, base).unwrap_or_else(|| {
            panic!("IF12_NESTED_FIXTURE_GRAMMAR: invalid Git values on record {line}")
        });
        (symbol, If12NestedTreeRecord { line, root, git })
    };
    let (first_symbol, first) = tree_record(2);
    let (second_symbol, second) = tree_record(3);
    assert!(
        first_symbol != second_symbol,
        "IF12_NESTED_FIXTURE_GRAMMAR: expected distinct tree symbols on records 2 and 3"
    );
    let trees = match first_symbol {
        If12NestedTree::Parent => [first, second],
        If12NestedTree::Child => [second, first],
    };

    let steps = records[3..]
        .iter()
        .zip(OPERATIONS)
        .enumerate()
        .map(|(index, (record, operation))| {
            let line = index + 4;
            let fields = record.split(' ').collect::<Vec<_>>();
            assert_eq!(
                fields[0], operation,
                "IF12_NESTED_FIXTURE_GRAMMAR: operation on record {line}"
            );
            let (tree, operation) = if12_nested_operation(&fields).unwrap_or_else(|| {
                panic!("IF12_NESTED_FIXTURE_GRAMMAR: invalid {operation} on record {line}")
            });
            If12NestedStep {
                line,
                tree,
                operation,
            }
        })
        .collect();
    (trees, steps)
}

fn if12_nested_operation(fields: &[&str]) -> Option<(If12NestedTree, If12NestedOperation)> {
    let [kind, tree, args @ ..] = fields else {
        return None;
    };
    let branch = |token| {
        IF12_NESTED_REFS
            .iter()
            .find_map(|&(name, qualified)| (token == name).then_some(qualified))
    };
    let operation = match (*kind, args) {
        ("bind", [ref_]) => If12NestedOperation::Bind(branch(*ref_)?),
        ("row", ["-"]) => If12NestedOperation::Row(None),
        ("row", [ref_, designated, head, base]) => If12NestedOperation::Row(Some(If12NestedRow {
            branch: branch(*ref_)?,
            designated: designated.parse().ok()?,
            git: if12_nested_git(head, base)?,
        })),
        ("writer", [ref_, expected]) => If12NestedOperation::Writer {
            branch: branch(*ref_)?,
            expected: expected.parse().ok()?,
        },
        _ => return None,
    };
    Some((if12_nested_tree(tree)?, operation))
}

fn if12_nested_tree(token: &str) -> Option<If12NestedTree> {
    match token {
        "parent" => Some(If12NestedTree::Parent),
        "child" => Some(If12NestedTree::Child),
        _ => None,
    }
}

fn if12_nested_git(head: &str, base: &str) -> Option<If12NestedGit> {
    (head == "shared-head" && base == "shared-base").then_some(If12NestedGit {
        head: "shared-head",
        base: HEAD,
    })
}

/// `Check` ([API §12.7]): the pinned commit of a measurement against the bound worktree's tip; a commit the history
/// does not hold is `unknown`; no commit and no key.
#[test]
fn check_reads_ancestry() {
    let mut s = bound();
    bind(&mut s);
    let head = crate::links::git_oid(Algo::Sha1, &crate::links::git_hex(HEAD)).unwrap();
    s.ok(
        tx(vec![node(
            "m",
            "measurement",
            &[
                ("title", t("latency")),
                ("measured_on", t(HEAD)),
                ("env_host", t("laptop")),
            ],
        )]),
        orch(),
    );
    let before = s.st.commit_seq;
    let r = s.ok(
        Cmd::Check {
            id: Target::Id(Nid(4)),
        },
        in_tree(),
    );
    let Data::Check(c) = &r.data else { panic!() };
    assert_eq!(c.verdict, "ancestor");
    assert_eq!(c.commit.as_deref(), Some(HEAD));
    assert_eq!(c.tip.as_deref(), Some(HEAD));
    assert_eq!(s.st.commit_seq, before, "Check never commits");
    assert!(!s.st.files.facts.is_empty());
    let _ = head;
}

/// `EnvCrash in-next` interrupts a `FileMv`: the result is `outcome_unknown` and the candidate without the command keeps
/// the tree and opens no intent ([API §6.7]); a directory move is of the bulk class ([API §9.10]).
#[test]
fn a_crash_interrupts_a_file_move() {
    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    s.ok(Cmd::EnvCrash { in_next: true }, Ctx::default());
    let r = s.run(
        Cmd::FileMv {
            srcs: vec!["docs".into()],
            dst: "handbook".into(),
            git: false,
            retry_ms: None,
        },
        in_tree(),
    );
    assert_eq!(r.error.unwrap().code, "outcome_unknown");
    assert!(s.st.reserved.is_some(), "a directory move is bulk class");
    s.st.adopt_without();
    assert!(s.st.files.intents.is_empty());
    assert!(s.st.files.fs.trees[TREE].files.contains_key("docs/api.md"));
}

/// `Mutation` with a file named mutation is its command ([API §9.7]): `tx.link_file` captures as `LinkFile` does.
#[test]
fn a_file_named_mutation_runs_its_command() {
    let mut s = bound();
    bind(&mut s);
    let r = s.ok(
        Cmd::Mutation {
            name: "tx.link_file".into(),
            params: vec![
                ("node".into(), t("#2")),
                ("spec".into(), t("docs/api.md:3")),
            ],
            message: String::new(),
            move_lease: None,
        },
        Ctx {
            door: Door::Mcp,
            ..in_tree()
        },
    );
    assert_eq!(row(&r, "anchor"), "a1");
    let c = &s.st.dag.commits[&r.rev_new.unwrap()];
    assert_eq!(
        (c.stmt_origin, c.stmt_sym.as_deref()),
        ("named-mutation", Some("tx.link_file"))
    );
}

/// The commit header's git group ([API §4.4]; [F07 §3.6] item 5): a command in a tree bound to a history records the
/// repository format, HEAD, the branch, the tree's canonical root text and the binding's base.
#[test]
fn commits_carry_the_tree_git_group() {
    let mut s = bound();
    bind(&mut s);
    let r = s.ok(tx(vec![task("n", "in the tree")]), in_tree());
    let g = s.st.dag.commits[&r.rev_new.unwrap()].git.clone().unwrap();
    let head = crate::links::git_oid(Algo::Sha1, &crate::links::git_hex(HEAD)).unwrap();
    assert_eq!(g.algo, Algo::Sha1);
    assert_eq!(g.head, Some(head.digest.clone()));
    assert_eq!((g.branch.as_str(), g.worktree.as_str()), ("main", TREE));
    assert_eq!(g.base, Some(head.digest));
    let r = s.ok(tx(vec![task("m", "outside")]), orch());
    assert!(s.st.dag.commits[&r.rev_new.unwrap()].git.is_none());
}

/// `Complete`'s link settle ([API §10.5] step 4): the completed task's links in its branch's designated tree are
/// settled in a separate commit of the command, named by the yields' `settle_commit`.
#[test]
fn complete_settles_the_task_links() {
    let mut s = bound();
    bind(&mut s);
    let r = s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(2))],
            next: false,
            scope: None,
            role: Some("developer".into()),
            agent: Some("dev".into()),
            ttl: None,
            start: true,
            run: None,
            session: false,
        },
        orch(),
    );
    let lease = r.yields[0].rows[0][0].1.clone();
    let dev = Ctx {
        lease: Some(lease),
        tree: Some(TREE.into()),
        ..Default::default()
    };
    link(&mut s, 2, "docs/api.md:3");
    s.ok(
        env_tree(vec![mv("docs/api.md", "docs/moved.md")]),
        Ctx::default(),
    );
    s.ok(
        env_git(
            HEAD2,
            &[
                (
                    "docs/moved.md",
                    "sha1:4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d",
                ),
                (
                    "docs/notes.md",
                    "sha1:5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e",
                ),
            ],
            &[HEAD],
        ),
        Ctx::default(),
    );
    let r = s.ok(
        Cmd::Complete {
            id: Target::Id(Nid(2)),
            outcome: "done".into(),
            summary: "written".into(),
            evidence: vec![],
            move_lease: None,
        },
        dev,
    );
    let settle = r.yields[0].rows[0]
        .iter()
        .find(|(k, _)| k == "settle_commit")
        .map(|(_, v)| v.clone())
        .unwrap();
    assert_eq!(settle, format!("s{}", r.rev_new.unwrap() + 1));
    assert_eq!(file_node(&s, 5).path, "docs/moved.md");
}

/// The runtime snapshot's `intents` ([API §15.7]): each intent with its state and outcomes; a closed one leaves after
/// `gc.trash-expire`.
#[test]
fn runtime_intents_keep_their_window() {
    let mut s = moved();
    let rt = s.st.runtime();
    assert_eq!(rt.intents.len(), 1);
    assert_eq!(rt.intents[0].items[0].outcome, 1);
    s.ok(
        Cmd::EnvClock(crate::clock::EnvClock {
            advance_ms: Some(15 * 86_400_000),
            ..Default::default()
        }),
        Ctx::default(),
    );
    assert!(s.st.runtime().intents.is_empty());
}

/// A reader tree writes `PENDING` rows only ([API §12.6]; [40 §5.3]): the tree designated for `lane/x` settles `main`'s
/// link without a commit and keeps the observation for the writer tree.
#[test]
fn a_reader_tree_writes_pending_rows_only() {
    let mut s = bound();
    s.ok(
        Cmd::BranchCreate {
            name: "x".into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    s.ok(
        Cmd::WorktreeBind {
            dir: TREE.into(),
            ref_: "lane/x".into(),
            replace: false,
        },
        orch(),
    );
    link(&mut s, 2, "docs/api.md:3");
    s.ok(
        env_tree(vec![mv("docs/api.md", "docs/b.md")]),
        Ctx::default(),
    );
    let (c, ctx) = sync(None);
    let r = s.ok(c, ctx);
    assert_eq!(r.rev_new, None);
    assert_eq!(row(&r, "pending"), "1");
    let p = &s.st.files.rt.pending[0];
    assert_eq!(
        (p.n, p.from.as_str(), p.to.as_str()),
        (5, "docs/api.md", "docs/b.md")
    );
    assert_eq!(p.source, crate::r4::cascade::PendingSource::ReaderSettle);
}

/// [API §4.3] row 5: a tree-derived write with `ctx.tree` outside the presented task lease's lane tree is
/// `tree_mismatch` (exit 5), with the lane tree.
#[test]
fn a_tree_outside_the_lease_lane_is_refused() {
    let mut s = bound();
    s.ok(
        tx(vec![node(
            "l",
            "lane",
            &[
                ("title", t("x")),
                ("store_branch", t("lane/x")),
                ("worktree_path", t("abs:C:/work/lane")),
            ],
        )]),
        orch(),
    );
    s.ok(
        Cmd::BranchCreate {
            name: "x".into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    let r = s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(2))],
            next: false,
            scope: None,
            role: Some("developer".into()),
            agent: Some("dev".into()),
            ttl: None,
            start: false,
            run: None,
            session: false,
        },
        orch_on("lane/x"),
    );
    let lease = r.yields[0].rows[0][0].1.clone();
    let r = s.refused(
        Cmd::LinksSync {
            scope: None,
            budget_ms: None,
            since: None,
            deep: false,
            all: false,
            force: false,
        },
        Ctx {
            lease: Some(lease),
            tree: Some(TREE.into()),
            ..Default::default()
        },
        "tree_mismatch",
    );
    let e = r.error.unwrap();
    assert_eq!(e.exit, 5);
    assert_eq!(e.get_str("lane_tree"), Some("C:/work/lane"));
}

/// I-F1 at write time ([F18 §2.1]): a re-point to a path another live node holds is `path_claimed` (exit 6).
#[test]
fn a_held_path_is_claimed() {
    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    link(&mut s, 3, "docs/notes.md");
    let r = s.refused(
        Cmd::FileRelink {
            from: "docs/api.md".into(),
            to: "docs/notes.md".into(),
        },
        in_tree(),
        "path_claimed",
    );
    let e = r.error.unwrap();
    assert_eq!(e.exit, 6);
    assert_eq!(e.get_str("path"), Some("docs/notes.md"));
}

/// A replay of a `FileMv` rebuilds its data from the intent's records ([API §7.5]); `EnvTree` applies its operations
/// together or not at all.
#[test]
fn file_mv_replays_and_env_tree_is_atomic() {
    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    let mut ctx = in_tree();
    ctx.key = Some("mv-1".into());
    let mvc = Cmd::FileMv {
        srcs: vec!["docs".into()],
        dst: "handbook".into(),
        git: false,
        retry_ms: None,
    };
    let r = s.ok(mvc.clone(), ctx.clone());
    let again = s.run(mvc, ctx);
    assert_eq!(again.outcome, Outcome::Replayed);
    assert_eq!(again.data, r.data);
    assert_eq!(again.commit, r.commit);
    let before = s.st.files.fs.clone();
    s.refused(
        env_tree(vec![w("x.md", "x\n"), mv("none.md", "y.md")]),
        Ctx::default(),
        "usage",
    );
    assert_eq!(s.st.files.fs, before);
}

/// One step of a random file-link stream.
#[derive(Clone, Debug)]
enum FOp {
    /// A raw move of the file at one name to another (no hook, no intent).
    Raw(usize, usize),
    /// A copy to another name.
    Copy(usize, usize),
    /// A rewrite in place.
    Edit(usize, u8),
    /// A commit of the whole tree on `refs/heads/main`.
    Commit,
    /// `FileMv`.
    Mv(usize, usize),
    /// `FileRm` with `yes`.
    Rm(usize),
    /// `LinkFile` of #2 at the file (whole-file and first-line anchors alternate).
    Link(usize, bool),
    /// `LinksSync`.
    Sync,
}

const NAMES: [&str; 6] = ["a.md", "b.md", "c.md", "d/e.md", "d/f.md", "g.md"];

fn fop() -> impl proptest::strategy::Strategy<Value = FOp> {
    use proptest::prelude::*;
    let i = 0..NAMES.len();
    prop_oneof![
        3 => (i.clone(), i.clone()).prop_map(|(a, b)| FOp::Raw(a, b)),
        1 => (i.clone(), i.clone()).prop_map(|(a, b)| FOp::Copy(a, b)),
        1 => (i.clone(), any::<u8>()).prop_map(|(a, x)| FOp::Edit(a, x)),
        2 => Just(FOp::Commit),
        2 => (i.clone(), i.clone()).prop_map(|(a, b)| FOp::Mv(a, b)),
        1 => i.clone().prop_map(FOp::Rm),
        3 => (i.clone(), any::<bool>()).prop_map(|(a, l)| FOp::Link(a, l)),
        3 => Just(FOp::Sync),
    ]
}

/// The invariants of the file layer on a branch's tip ([F18 §2.1] I-F1, §2.2 I-F2, §2.3 I-F3), and P1 against ground
/// truth ([40 §8.3.2]): each node the last command re-pointed by an automatic re-bind on file identity (`changed`)
/// holds, at its new path, the file it was linked to (an intent follows the path it moved, whatever file is there).
fn file_invariants(
    s: &S,
    branch: &str,
    ids: &BTreeMap<u32, u64>,
    changed: &[u32],
) -> Result<(), String> {
    let tip = s.st.dag.live(branch).and_then(|r| r.tip);
    let st = s.st.dag.state_at(tip, &s.st.alloc);
    let view = s.st.view_of(&st, tip);
    let bad = crate::r4::inv::if1_one_live_file_per_path(&view.files);
    if !bad.is_empty() {
        return Err(format!("I-F1: {bad:?}"));
    }
    for (n, x) in &st.nodes {
        if x.kind == "artifact" {
            let origin = match x.fields.get("origin_path") {
                Some(Value::Path(p)) => p.text.clone(),
                _ => return Err(format!("{n}: no origin_path")),
            };
            let pred = match x.fields.get("origin_pred") {
                Some(Value::Ref(m)) => Some(s.st.alloc.uids[m]),
                _ => None,
            };
            if crate::r4::uid::uid_file(x.text("root").unwrap_or("project"), &origin, pred) != x.uid
            {
                return Err(format!("I-F2: {n}"));
            }
        }
        if x.kind == "area"
            && let Some(r) = x.text("root")
            && crate::r4::uid::uid_root(r) != x.uid
        {
            return Err(format!("I-F2: root node {n}"));
        }
        for (k, p) in x.out.iter().filter(|(k, _)| k.kind == "at") {
            let (Some(d), Some(a)) = (k.disc, p.anchor.as_deref()) else {
                return Err(format!("I-F3: {n} -at-> {}", k.dst));
            };
            let pred = a.pred.map(crate::value::Uid);
            if crate::r4::uid::uid_anchor(x.uid, a.captured, pred) != d {
                return Err(format!("I-F2: anchor of {n}"));
            }
        }
    }
    let t = &s.st.files.fs.trees[TREE];
    for f in view.files.iter().filter(|f| {
        !f.tombstone && f.status == crate::r4::uid::FileStatus::Present && changed.contains(&f.n)
    }) {
        let exact = matches!(
            f.relink.as_deref(),
            Some("lazy/file-id" | "lazy/dir-id" | "hook/file-id")
        );
        if let (true, Some(id)) = (exact, ids.get(&f.n)) {
            match t.stat(&f.path) {
                crate::r4::tree::StatOut::Present(x) if x.id.id == *id => {}
                other => {
                    return Err(format!(
                        "P1: #{} at {} ({other:?}), linked to file {id}",
                        f.n, f.path
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Random file-link streams on a lane whose designated tree is the simulated tree ([60 §4.2] row "File links"): raw
/// moves, copies, edits, commits, `FileMv`, `FileRm`, `LinkFile` and `LinksSync` keep I-F1, I-F2 and I-F3 on every
/// state, and no exact automatic or intent re-bind points at another file than the one linked (P1).
#[test]
fn random_file_streams_keep_the_invariants() {
    let mut runner = crate::r4::tests::runner(24);
    // Over all cases: settles that re-bound a link, and intents carried out.
    let rebinds = std::cell::Cell::new((0usize, 0usize));
    let result = runner.run(&proptest::collection::vec(fop(), 4..24), |ops| {
        let mut s = bound();
        s.ok(
            Cmd::BranchCreate {
                name: "x".into(),
                from: Some("main".into()),
                kind: None,
            },
            orch(),
        );
        s.ok(
            Cmd::WorktreeBind {
                dir: TREE.into(),
                ref_: "lane/x".into(),
                replace: false,
            },
            orch(),
        );
        let lane = || Ctx {
            branch: Some("lane/x".into()),
            no_dedupe: true,
            ..in_tree()
        };
        s.ok(
            env_tree(vec![
                w("a.md", "alpha one\nalpha two\n"),
                w("b.md", "beta one\nbeta two\n"),
            ]),
            Ctx::default(),
        );
        let mut ids: BTreeMap<u32, u64> = BTreeMap::new();
        let mut head = HEAD.to_string();
        let mut commits = 0u32;
        for op in &ops {
            let before = s.st.dag.live("lane/x").and_then(|r| r.tip);
            let t = &s.st.files.fs.trees[TREE];
            let at = |i: usize| t.files.contains_key(NAMES[i]);
            match op {
                FOp::Raw(a, b) if at(*a) && !at(*b) && a != b => {
                    s.ok(env_tree(vec![mv(NAMES[*a], NAMES[*b])]), Ctx::default());
                }
                FOp::Copy(a, b) if at(*a) && !at(*b) && a != b => {
                    s.ok(
                        env_tree(vec![TreeOp::Cp {
                            from: NAMES[*a].into(),
                            to: NAMES[*b].into(),
                            keep_btime: false,
                        }]),
                        Ctx::default(),
                    );
                }
                FOp::Edit(a, x) if at(*a) => {
                    let text = format!("edited {x}\nsecond line {x}\n");
                    s.ok(env_tree(vec![w(NAMES[*a], &text)]), Ctx::default());
                }
                FOp::Commit => {
                    commits += 1;
                    let id = format!("sha1:{:040x}", 0xa000 + commits);
                    let tree: Vec<(String, String)> = t
                        .files
                        .iter()
                        .map(|(p, f)| {
                            let o = crate::r4::text::oid(Algo::Sha1, &f.bytes);
                            (p.clone(), format!("sha1:{}", crate::value::hex(&o.digest)))
                        })
                        .collect();
                    let tree: Vec<(&str, &str)> =
                        tree.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
                    s.ok(env_git(&id, &tree, &[&head]), Ctx::default());
                    head = id;
                }
                FOp::Mv(a, b)
                    if at(*a) && !at(*b) && a != b && !NAMES[*b].starts_with(NAMES[*a]) =>
                {
                    let r = s.run(
                        Cmd::FileMv {
                            srcs: vec![NAMES[*a].into()],
                            dst: NAMES[*b].into(),
                            git: false,
                            retry_ms: None,
                        },
                        lane(),
                    );
                    prop_ok(&r, &["not_found", "path_claimed", "not_fresh"])?;
                    if r.outcome == Outcome::Ok {
                        let (a, b) = rebinds.get();
                        rebinds.set((a, b + 1));
                    }
                }
                FOp::Rm(a) if at(*a) => {
                    let r = s.run(
                        Cmd::FileRm {
                            paths: vec![NAMES[*a].into()],
                            reason: None,
                            replaced_by: None,
                            trash: false,
                            recursive: false,
                            yes: true,
                        },
                        lane(),
                    );
                    prop_ok(&r, &["not_fresh"])?;
                }
                FOp::Link(a, line) if at(*a) => {
                    let spec = if *line {
                        format!("{}:1", NAMES[*a])
                    } else {
                        NAMES[*a].to_string()
                    };
                    let id = t.files[NAMES[*a]].id;
                    let r = s.run(
                        Cmd::LinkFile {
                            node: Target::Id(Nid(2)),
                            specs: vec![spec],
                            watch: None,
                            planned: false,
                            quote: None,
                            end: None,
                        },
                        lane(),
                    );
                    prop_ok(&r, &["path_claimed"])?;
                    if r.outcome == Outcome::Ok {
                        let n = r.yields[0].rows[0][0]
                            .1
                            .trim_start_matches('#')
                            .parse::<u32>()
                            .unwrap();
                        ids.entry(n).or_insert(id);
                    }
                }
                FOp::Sync => {
                    let (c, _) = sync(None);
                    let r = s.run(c, lane());
                    prop_ok(&r, &[])?;
                    if row(&r, "rebound") != "[]" {
                        let (a, b) = rebinds.get();
                        rebinds.set((a + 1, b));
                    }
                }
                _ => continue,
            }
            let last = s.st.dag.live("lane/x").and_then(|r| r.tip);
            let changed: Vec<u32> = last
                .filter(|c| Some(*c) != before)
                .map(|c| {
                    s.st.dag.commits[&c]
                        .changeset
                        .keys()
                        .filter_map(|k| match k {
                            Key::Node(n, Aspect::Observation) => Some(n.0),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            if let Err(e) = file_invariants(&s, "lane/x", &ids, &changed) {
                return Err(proptest::test_runner::TestCaseError::fail(format!(
                    "after {op:?}: {e}"
                )));
            }
        }
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
    let (settled, moved) = rebinds.get();
    assert!(
        settled > 0 && moved > 0,
        "{settled} re-binding settles, {moved} file moves"
    );
}

/// A command of a random stream either lands or is refused with one of the codes the step allows.
fn prop_ok(r: &Reply, allowed: &[&str]) -> Result<(), proptest::test_runner::TestCaseError> {
    match (&r.outcome, &r.error) {
        (Outcome::Ok | Outcome::Dry, _) => Ok(()),
        (Outcome::Refused, Some(e)) if allowed.contains(&e.code.as_str()) => Ok(()),
        (_, e) => Err(proptest::test_runner::TestCaseError::fail(format!(
            "unexpected {:?}: {e:?}",
            r.outcome
        ))),
    }
}

/// The hooks that write for R4 ([API §18]; [RULES/role-write-policy] WH-007, WH-008): the git hooks settle the tree's
/// links with `LinksSync` through the door `hook` and refresh the displayed provenance as a lazy record; the evidence
/// hooks append lazy rows only.
#[test]
fn the_git_hooks_settle_through_links_sync() {
    use crate::hooks::{Write as HW, fs_evidence, git_hooks, run};
    let mut s = moved();
    s.ok(
        env_git(
            HEAD2,
            &[
                (
                    "handbook/notes.md",
                    "sha1:5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e",
                ),
                (
                    "handbook/reference.md",
                    "sha1:4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d",
                ),
            ],
            &[HEAD],
        ),
        Ctx::default(),
    );
    let w = git_hooks(&s.st.conf, &in_tree());
    assert!(w.contains(&HW::Lazy("binding-refresh")));
    assert!(
        matches!(&w[0], HW::Command(c, cx) if matches!(**c, Cmd::LinksSync { .. }) && cx.door == Door::Hook)
    );
    let r = run(&mut s.st, &w);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].outcome, Outcome::Ok);
    assert_eq!(file_node(&s, 5).relink.as_deref(), Some("lazy/file-id"));
    assert_eq!(fs_evidence(), vec![HW::Lazy("runtime-evidence")]);
}

/// `EnvGit` adds a commit once and never changes it; a changed commit is refused and changes nothing ([API §6.6]).
#[test]
fn env_git_commits_never_change() {
    let mut s = bound();
    let before = s.st.files.git.clone();
    let r = s.run(
        env_git(
            HEAD,
            &[(
                "docs/api.md",
                "sha1:6161616161616161616161616161616161616161",
            )],
            &[],
        ),
        Ctx::default(),
    );
    assert_eq!(r.error.unwrap().code, "usage");
    assert_eq!(s.st.files.git, before);
}

/// One `FILEOBS.creation` rule for every writer of the row ([F20 §5.2]; [F11 §12.5]; [`crate::r4::tree::Tree`]'s
/// `recorded_creation`): on a volume without creation times (`VolumeCaps.btime` = `absent`, FAT) a file verb records
/// none, as a settle does; on NTFS it records the stat's.
#[test]
fn file_verbs_record_creation_times_only_where_the_volume_has_them() {
    let add = || Cmd::FileAdd {
        paths: vec!["docs/notes.md".into()],
        kind: None,
        root: None,
    };
    let creation = |s: &S| {
        let rows: Vec<Option<i64>> =
            s.st.files
                .rt
                .fileobs
                .iter()
                .filter(|((_, t), _)| t == TREE)
                .map(|(_, r)| r.creation_ns)
                .collect();
        assert_eq!(rows.len(), 1, "{rows:?}");
        rows[0]
    };
    let mut fat = S::base();
    fat.ok(
        Cmd::EnvTree {
            tree: TREE.into(),
            volume: Some("F".into()),
            caps: Some(crate::r4::tree::VolumeCaps::FAT),
            ops: vec![mkdir("docs"), w("docs/notes.md", "notes\n")],
        },
        Ctx::default(),
    );
    bind(&mut fat);
    fat.ok(add(), in_tree());
    assert_eq!(creation(&fat), None);
    let mut ntfs = bound();
    bind(&mut ntfs);
    ntfs.ok(add(), in_tree());
    assert!(creation(&ntfs).is_some());
}

/// A context on `lane/<l>` in the tree, without the per-key dedupe, so that one command may run on two lanes.
fn on_lane(l: &str) -> Ctx {
    Ctx {
        branch: Some(format!("lane/{l}")),
        no_dedupe: true,
        ..in_tree()
    }
}

/// Binds the tree to `lane/<l>`, replacing its binding when `replace`.
fn bind_lane(s: &mut S, l: &str, replace: bool) {
    s.ok(
        Cmd::WorktreeBind {
            dir: TREE.into(),
            ref_: format!("lane/{l}"),
            replace,
        },
        orch(),
    );
}

/// `FileAdd` of `paths` on `lane/<l>`: the `#N` of each, in the order given.
fn add_on(s: &mut S, l: &str, paths: &[&str]) -> Vec<Nid> {
    let r = s.ok(
        Cmd::FileAdd {
            paths: paths.iter().map(|p| p.to_string()).collect(),
            kind: None,
            root: None,
        },
        on_lane(l),
    );
    let Data::FileAdd(files) = &r.data else {
        panic!("{:?}", r.data)
    };
    files.iter().map(|f| f.1).collect()
}

/// `merge lane/<src> --into lane/<dst>`.
fn merge_lanes(s: &mut S, src: &str, dst: &str) -> crate::history::MergeData {
    let r = s.ok(
        Cmd::Merge {
            src: format!("lane/{src}"),
            into: Some(format!("lane/{dst}")),
            policy: None,
            strict: None,
            base: None,
            message: String::new(),
        },
        orch(),
    );
    let Data::Merge(d) = r.data else {
        panic!("{:?}", r.data)
    };
    *d
}

/// The state at the tip of a ref.
fn state_of(s: &S, r: &str) -> std::rc::Rc<crate::state::State> {
    let tip = s.st.dag.live(r).and_then(|x| x.tip);
    s.st.dag.state_at(tip, &s.st.alloc)
}

const ARTIFACT_PATH: &str = "docs/notes.md";
const ARTIFACT_MOVED: &str = "docs/notes-moved.md";
const ARTIFACT_DELETE_REASON: &str = "Retired ordinary artifact";
const ARTIFACT_POLICY: &str = "merge.policy.artifact";

fn artifact_tip(s: &S, branch: &str) -> Option<u64> {
    s.st.dag.live(branch).and_then(|r| r.tip)
}

fn artifact_edge(kind: &str, dst: Nid) -> EdgeKey {
    EdgeKey {
        kind: kind.into(),
        dst,
        disc: None,
    }
}

fn artifact_policy_item(value: &str) -> Item {
    Item::Policy(PolicyItem {
        name: ARTIFACT_POLICY.into(),
        value: Some(value.into()),
    })
}

fn artifact_policy_key() -> Key {
    Key::Schema(ItemKey::Policy(ARTIFACT_POLICY.into()))
}

fn assert_artifact_policy(state: &State, policy: Option<&str>) {
    assert_eq!(
        state.kstate(&artifact_policy_key()),
        KState::Plain(policy.map(|value| KVal::Item(artifact_policy_item(value))))
    );
}

fn write_artifact_policy(s: &mut S, branch: &str, value: &str) {
    s.ok(
        Cmd::Schema {
            items: vec![artifact_policy_item(value)],
            message: String::new(),
        },
        orch_on(branch),
    );
    assert_artifact_policy(&state_of(s, branch), (value != "none").then_some(value));
}

fn assert_artifact_observation(state: &State, artifact: Nid, expected_path: &str) {
    let n = state.live(artifact).expect("live artifact observation");
    let KState::Plain(Some(KVal::Observation(values))) =
        state.kstate(&Key::Node(artifact, Aspect::Observation))
    else {
        panic!("missing plain artifact observation");
    };
    assert_eq!(values[0], path(expected_path));
    assert_eq!(values, OBSERVATION.map(|name| n.fields.get(name).cloned()));
}

struct ArtifactHistory {
    store: S,
    artifact: Nid,
    other: Option<Nid>,
    base: u64,
    deleted: u64,
    edited: u64,
}

impl ArtifactHistory {
    const COMMON_TARGET: Nid = Nid(2);
    const EDIT_TARGET: Nid = Nid(3);

    fn new(contextual: bool) -> Self {
        let mut s = bound();
        bind(&mut s);
        let mut paths = vec![ARTIFACT_PATH.into()];
        if contextual {
            paths.push("docs/api.md".into());
        }
        let add = s.ok(
            Cmd::FileAdd {
                paths,
                kind: None,
                root: None,
            },
            in_tree(),
        );
        let Data::FileAdd(files) = add.data else {
            panic!("expected FileAdd evidence");
        };
        assert_eq!(files.len(), if contextual { 2 } else { 1 });
        assert!(files.iter().all(|f| f.2));
        let registered_at = |expected| {
            files
                .iter()
                .find(|f| crate::links::path_text(&f.0) == expected)
                .expect("registered artifact at the expected path")
                .1
        };
        let artifact = registered_at("project:docs/notes.md");
        let other = contextual.then(|| registered_at("project:docs/api.md"));
        assert_ne!(other, Some(artifact));

        let link = |src, kind: &str, dst| Stmt::Link {
            src: Target::Id(src),
            kind: kind.into(),
            dst: Target::Id(dst),
            pinned: None,
        };
        s.ok(
            tx(vec![link(artifact, "derived_from", Self::COMMON_TARGET)]),
            in_tree(),
        );
        let base = artifact_tip(&s, "main").unwrap();
        let base_state = state_of(&s, "main");
        let u = base_state.live(artifact).unwrap();
        let uid = crate::r4::uid::uid_file("project", ARTIFACT_PATH, None);
        assert_eq!(u.uid, uid);
        assert_eq!(s.st.alloc.uidx[&uid], artifact);
        assert_eq!(u.kind, "artifact");
        assert!(!u.fields.contains_key("origin_pred"));
        assert_artifact_observation(&base_state, artifact, ARTIFACT_PATH);
        assert_eq!(
            u.out,
            BTreeMap::from([(
                artifact_edge("derived_from", Self::COMMON_TARGET),
                EdgeProps::default()
            )])
        );

        for lane in ["dead", "edit"] {
            s.ok(
                Cmd::BranchCreate {
                    name: lane.into(),
                    from: Some("main".into()),
                    kind: None,
                },
                orch(),
            );
            assert_eq!(artifact_tip(&s, &format!("lane/{lane}")), Some(base));
        }
        let delete = s.ok(
            tx(vec![Stmt::Delete {
                target: Target::Id(artifact),
                policy: None,
                replaced_by: None,
                release: false,
                reason: Some(ARTIFACT_DELETE_REASON.into()),
            }]),
            orch_on("lane/dead"),
        );
        let deleted = delete.rev_new.unwrap();
        assert_eq!(s.st.dag.commits[&deleted].parents, [base]);
        let deleted_state = state_of(&s, "lane/dead");
        let dead = &deleted_state.nodes[&artifact];
        assert_eq!(
            dead.fields.get("title"),
            Some(&Value::Text(ARTIFACT_PATH.into()))
        );
        assert_eq!(
            deleted_state.kstate(&Key::Node(artifact, Aspect::Observation)),
            KState::ABSENT
        );
        assert!(!dead.fields.contains_key("aliases"));
        assert_eq!(dead.out, u.out);

        bind_lane(&mut s, "edit", true);
        s.ok(
            env_tree(vec![mv(ARTIFACT_PATH, ARTIFACT_MOVED)]),
            Ctx::default(),
        );
        let relink = s.ok(
            Cmd::FileRelink {
                from: ARTIFACT_PATH.into(),
                to: ARTIFACT_MOVED.into(),
            },
            on_lane("edit"),
        );
        assert_eq!(row(&relink, "target"), format!("#{}", artifact.0));
        s.ok(
            tx(vec![link(artifact, "derived_from", Self::EDIT_TARGET)]),
            on_lane("edit"),
        );
        if let Some(other) = other {
            s.ok(
                tx(vec![link(other, "duplicate_of", artifact)]),
                on_lane("edit"),
            );
            let edge = Key::Node(other, Aspect::Edge(artifact_edge("duplicate_of", artifact)));
            for state in [&base_state, &deleted_state] {
                assert!(state.live(other).unwrap().out.is_empty());
                assert_eq!(state.kstate(&edge), KState::ABSENT);
            }
            let state = state_of(&s, "lane/edit");
            assert!(state.live(other).is_some());
            assert_eq!(
                state.kstate(&edge),
                KState::Plain(Some(KVal::Edge(EdgeProps::default())))
            );
        }
        let edited = artifact_tip(&s, "lane/edit").unwrap();
        let edited_state = state_of(&s, "lane/edit");
        let edit = edited_state.live(artifact).unwrap();
        assert_artifact_observation(&edited_state, artifact, ARTIFACT_MOVED);
        assert_eq!(
            edit.fields.get("aliases"),
            Value::set(vec![path(ARTIFACT_PATH).unwrap()]).as_ref()
        );
        assert_eq!(
            edit.out,
            BTreeMap::from([
                (
                    artifact_edge("derived_from", Self::COMMON_TARGET),
                    EdgeProps::default()
                ),
                (
                    artifact_edge("derived_from", Self::EDIT_TARGET),
                    EdgeProps::default()
                ),
            ])
        );
        let live = KVal::Live("artifact".into());
        let deleted_value = KVal::Deleted {
            kind: "artifact".into(),
            reason: Some(ARTIFACT_DELETE_REASON.into()),
            replaced_by: None,
        };
        let existence = Key::Node(artifact, Aspect::Existence);
        for (state, expected) in [
            (&base_state, live.clone()),
            (&deleted_state, deleted_value),
            (&edited_state, live),
        ] {
            assert_eq!(state.kstate(&existence), KState::Plain(Some(expected)));
            let n = &state.nodes[&artifact];
            assert_eq!(n.uid, uid);
            assert!(!n.fields.contains_key("origin_pred"));
            assert!(n.parent.is_none() && n.order.is_none());
            assert!(n.conflicts.is_empty());
            for target in [Self::COMMON_TARGET, Self::EDIT_TARGET] {
                let t = state.live(target).unwrap();
                assert_eq!(t.kind, "task");
                assert!(!t.out.keys().any(|edge| edge.dst == artifact));
            }
        }
        Self {
            store: s,
            artifact,
            other,
            base,
            deleted,
            edited,
        }
    }

    fn refs(dead: Side) -> (&'static str, &'static str) {
        match dead {
            Side::Ours => ("lane/dead", "lane/edit"),
            Side::Theirs => ("lane/edit", "lane/dead"),
        }
    }

    fn at(&self, seq: u64) -> std::rc::Rc<State> {
        self.store.st.dag.state_at(Some(seq), &self.store.st.alloc)
    }

    fn existence(&self) -> Key {
        Key::Node(self.artifact, Aspect::Existence)
    }

    fn merge(&mut self, dead: Side, command: Option<&str>, strict: Option<bool>) -> Reply {
        let (dst, src) = Self::refs(dead);
        assert!(artifact_tip(&self.store, &crate::history::staging_name(dst, src)).is_none());
        self.store.run(
            Cmd::Merge {
                src: src.into(),
                into: Some(dst.into()),
                policy: command.map(str::to_string),
                strict,
                base: None,
                message: String::new(),
            },
            orch(),
        )
    }

    /// Check the exact reply and commit before examining the value. Read the actual destination and stage
    /// snapshots even on failure so a parent red distinguishes the selected side and the missing conflict.
    fn check_merge(&self, reply: &Reply, case: &ArtifactMergeCase, parents: [u64; 2]) -> u64 {
        let [before, source] = parents;
        let dead = case.dead;
        let (dst, src) = Self::refs(dead);
        let stage_ref = crate::history::staging_name(dst, src);
        let stage = artifact_tip(&self.store, &stage_ref);
        let destination = artifact_tip(&self.store, dst).unwrap();
        let observed = self.at(stage.unwrap_or(destination));
        let Data::Merge(data) = &reply.data else {
            panic!("{case:?}: no merge data: {:?}", reply.error);
        };
        let staged = self.other.is_some() || (case.conflict && case.strict.effective());
        let expected = if staged {
            (Outcome::Staged, 6, "staged")
        } else {
            (Outcome::Ok, 0, "landed")
        };
        let describe = || {
            format!(
                "{case:?}: destination {before}->{destination}, stage {stage:?}, candidate artifact live={}; conflicts={:?}",
                observed.live(self.artifact).is_some(),
                data.conflicts
            )
        };
        assert_eq!(
            (reply.outcome, reply.exit, data.outcome),
            expected,
            "{}",
            describe()
        );
        let conflicts = if case.conflict {
            vec![(
                format!("#{}.existence", self.artifact.0),
                "DeleteVsModify".into(),
            )]
        } else {
            vec![]
        };
        assert_eq!(data.conflicts, conflicts, "{}", describe());
        assert_eq!((data.into.as_str(), data.src.as_str()), (dst, src));
        assert_eq!(data.lca, [self.base]);
        assert!(!data.virtual_base && data.sync.is_none());
        assert_eq!(artifact_tip(&self.store, src), Some(source));
        assert_eq!(artifact_tip(&self.store, "main"), Some(self.base));
        let seq = if staged {
            assert_eq!(destination, before);
            assert_eq!(data.staging_ref.as_deref(), Some(stage_ref.as_str()));
            stage.expect("dedicated staged candidate")
        } else {
            assert_ne!(destination, before);
            assert!(stage.is_none() && data.staging_ref.is_none());
            destination
        };
        let commit = &self.store.st.dag.commits[&seq];
        assert_eq!(commit.parents, [before, source]);
        assert!(commit.sync_base.is_none() && commit.resolves.is_empty());
        let expected_stage = if staged && (case.command.is_some() || case.strict.effective()) {
            Some(Stage {
                base: None,
                policy: case.command.map(str::to_string),
                strict: case.strict.effective(),
            })
        } else {
            None
        };
        assert_eq!(commit.stage, expected_stage);
        if let Some(other) = self.other {
            let expectation = artifact_edge("duplicate_of", self.artifact);
            let edge_key = Key::Node(other, Aspect::Edge(expectation.clone()));
            let [violation] = data.violations.as_slice() else {
                panic!("{case:?}: expected one violation: {:?}", data.violations);
            };
            assert_eq!(
                violation.key,
                format!("edge:#{}:duplicate_of:#{}", other.0, self.artifact.0)
            );
            assert_eq!(
                (violation.class.as_str(), violation.code),
                ("DanglingEdge", 66)
            );
            let [record] = commit.violations.as_slice() else {
                panic!(
                    "{case:?}: expected one stored Violation op: {:?}",
                    commit.violations
                );
            };
            assert_eq!(
                (record.class, record.code, record.key.as_ref()),
                ("DanglingEdge", 66, Some(&edge_key))
            );
            assert_eq!(
                observed.live(other).unwrap().out,
                BTreeMap::from([(expectation, EdgeProps::default())])
            );
        } else {
            assert!(data.violations.is_empty(), "{:?}", data.violations);
            assert!(commit.violations.is_empty(), "{:?}", commit.violations);
        }
        self.check_selected(&observed, case);
        seq
    }

    fn check_selected(&self, state: &State, case: &ArtifactMergeCase) {
        let selected = if case.selected == case.dead {
            self.deleted
        } else {
            self.edited
        };
        let chosen = self.at(selected);
        let expected_node = &chosen.nodes[&self.artifact];
        let mut actual_node = state.nodes[&self.artifact].clone();
        if case.conflict {
            let base = self.at(self.base);
            let dead = self.at(self.deleted);
            let edit = self.at(self.edited);
            let (o, t) = if case.dead == Side::Ours {
                (&dead, &edit)
            } else {
                (&edit, &dead)
            };
            let plain = |s: &State| {
                let KState::Plain(value) = s.kstate(&self.existence()) else {
                    panic!("expected plain parent existence");
                };
                value
            };
            let image = |s: &State, expected_path| {
                s.live(self.artifact).map(|n| {
                    let image = crate::canon::node_image(&s.schema, n);
                    assert_eq!(
                        image.get(&Aspect::Field("path".into())),
                        path(expected_path).map(KVal::Value).as_ref()
                    );
                    for name in OBSERVATION {
                        assert_eq!(
                            image.get(&Aspect::Field(name.into())),
                            n.fields.get(name).cloned().map(KVal::Value).as_ref()
                        );
                    }
                    assert!(
                        !image
                            .keys()
                            .any(|a| matches!(a, Aspect::Edge(_) | Aspect::Hierarchy))
                    );
                    image
                })
            };
            let conflict = Conflict {
                class: "DeleteVsModify".into(),
                base: plain(&base),
                ours: plain(o),
                theirs: plain(t),
                prov: Some(case.selected),
                images: [
                    image(&base, ARTIFACT_PATH),
                    image(o, ARTIFACT_MOVED),
                    image(t, ARTIFACT_MOVED),
                ],
            };
            assert_eq!(
                state.kstate(&self.existence()),
                KState::Conflict(Box::new(conflict.clone()))
            );
            assert_eq!(
                actual_node.conflicts.remove(&Aspect::Existence),
                Some(conflict)
            );
        } else {
            assert_eq!(
                state.kstate(&self.existence()),
                chosen.kstate(&self.existence())
            );
        }
        assert_eq!(&actual_node, expected_node, "{case:?}: exact selected node");
        assert_eq!(
            state.kstate(&Key::Node(self.artifact, Aspect::Observation)),
            chosen.kstate(&Key::Node(self.artifact, Aspect::Observation))
        );
        for target in [Self::COMMON_TARGET, Self::EDIT_TARGET] {
            assert!(state.live(target).is_some());
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum ArtifactStrict {
    Off,
    Store,
    Command,
}

impl ArtifactStrict {
    const ALL: [Self; 3] = [Self::Off, Self::Store, Self::Command];

    fn configure(self, s: &mut S) -> Option<bool> {
        match self {
            Self::Off => None,
            Self::Store => {
                s.ok(
                    Cmd::ConfigSet {
                        key: "merge.strict".into(),
                        value: "true".into(),
                        scope: crate::confcmd::FileScope::Store,
                    },
                    Ctx::default(),
                );
                None
            }
            Self::Command => Some(true),
        }
    }

    fn effective(self) -> bool {
        !matches!(self, Self::Off)
    }
}

#[derive(Clone, Copy, Debug)]
struct ArtifactMergeCase {
    dead: Side,
    stored: Option<&'static str>,
    command: Option<&'static str>,
    strict: ArtifactStrict,
    selected: Side,
    conflict: bool,
}

impl ArtifactMergeCase {
    fn run(self, source_only: bool, contextual: bool) -> (ArtifactHistory, Reply, [u64; 2]) {
        let mut history = ArtifactHistory::new(contextual);
        let (dst, src) = ArtifactHistory::refs(self.dead);
        if source_only {
            write_artifact_policy(&mut history.store, src, "ours");
        }
        match self.stored {
            Some("none") => {
                write_artifact_policy(&mut history.store, dst, "theirs");
                write_artifact_policy(&mut history.store, dst, "none");
            }
            Some(value) => write_artifact_policy(&mut history.store, dst, value),
            None => assert_artifact_policy(&state_of(&history.store, dst), None),
        }
        let strict = self.strict.configure(&mut history.store);
        let parents = [
            artifact_tip(&history.store, dst).unwrap(),
            artifact_tip(&history.store, src).unwrap(),
        ];
        let next_id = history.store.st.next_id;
        let reply = history.merge(self.dead, self.command, strict);
        assert_eq!(
            history.store.st.next_id, next_id,
            "{self:?}: unchanged allocator"
        );
        (history, reply, parents)
    }

    fn check(self) {
        let (history, reply, before) = self.run(false, false);
        history.check_merge(&reply, &self, before);
    }
}

fn other_artifact_side(side: Side) -> Side {
    match side {
        Side::Ours => Side::Theirs,
        Side::Theirs => Side::Ours,
    }
}

fn artifact_side_policy(side: Side) -> &'static str {
    match side {
        Side::Ours => "ours",
        Side::Theirs => "theirs",
    }
}

#[test]
fn ordinary_artifact_default_keeps_delete_vs_modify() {
    for dead in [Side::Ours, Side::Theirs] {
        for strict in ArtifactStrict::ALL {
            for (stored, source_only) in [(None, false), (Some("none"), false), (None, true)] {
                let case = ArtifactMergeCase {
                    dead,
                    stored,
                    command: None,
                    strict,
                    selected: Side::Ours,
                    conflict: true,
                };
                let (history, reply, before) = case.run(source_only, false);
                let candidate = history.check_merge(&reply, &case, before);
                assert_artifact_policy(&history.at(candidate), source_only.then_some("ours"));
            }
        }
    }
}

#[test]
fn ordinary_artifact_stored_provisional_policies_keep_conflicts() {
    for dead in [Side::Ours, Side::Theirs] {
        for strict in ArtifactStrict::ALL {
            for (stored, selected) in [
                ("delete-wins", dead),
                ("resurrect", other_artifact_side(dead)),
            ] {
                ArtifactMergeCase {
                    dead,
                    stored: Some(stored),
                    command: None,
                    strict,
                    selected,
                    conflict: true,
                }
                .check();
            }
        }
    }
}

#[test]
fn ordinary_artifact_command_overrides_stored_provisional_policy() {
    for dead in [Side::Ours, Side::Theirs] {
        for strict in ArtifactStrict::ALL {
            for (command, opposite, selected) in [
                ("resurrect", "delete-wins", other_artifact_side(dead)),
                ("delete-wins", "resurrect", dead),
            ] {
                for stored in [None, Some(opposite)] {
                    ArtifactMergeCase {
                        dead,
                        stored,
                        command: Some(command),
                        strict,
                        selected,
                        conflict: true,
                    }
                    .check();
                }
            }
        }
    }
}

#[test]
fn ordinary_artifact_stored_side_copies_the_whole_artifact() {
    for dead in [Side::Ours, Side::Theirs] {
        for strict in ArtifactStrict::ALL {
            for selected in [Side::Ours, Side::Theirs] {
                ArtifactMergeCase {
                    dead,
                    stored: Some(artifact_side_policy(selected)),
                    command: None,
                    strict,
                    selected,
                    conflict: false,
                }
                .check();
            }
        }
    }
}

fn check_mixed_artifact_policies(agree: bool) {
    let mut failures = Vec::new();
    for dead in [Side::Ours, Side::Theirs] {
        for (command, selected) in [
            ("resurrect", other_artifact_side(dead)),
            ("delete-wins", dead),
        ] {
            let stored_side = if agree {
                selected
            } else {
                other_artifact_side(selected)
            };
            for strict in ArtifactStrict::ALL {
                let case = ArtifactMergeCase {
                    dead,
                    stored: Some(artifact_side_policy(stored_side)),
                    command: Some(command),
                    strict,
                    selected,
                    conflict: true,
                };
                // Keep all directions, flags and strict settings independently visible on the failing parent.
                let (history, reply, before) = case.run(false, false);
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    history.check_merge(&reply, &case, before);
                }))
                .is_err()
                {
                    failures.push(case);
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "failed mixed policy cases: {failures:?}"
    );
}

#[test]
fn ordinary_artifact_command_overrides_stored_automatic_side() {
    check_mixed_artifact_policies(false);
}

#[test]
fn ordinary_artifact_command_retains_conflict_when_stored_side_agrees() {
    check_mixed_artifact_policies(true);
}

#[test]
fn ordinary_artifact_resolve_restores_live_only_owned_edge() {
    for dead in [Side::Ours, Side::Theirs] {
        let case = ArtifactMergeCase {
            dead,
            stored: Some("delete-wins"),
            command: None,
            strict: ArtifactStrict::Off,
            selected: dead,
            conflict: true,
        };
        let (mut history, reply, before) = case.run(false, false);
        let landed = history.check_merge(&reply, &case, before);
        let state = history.at(landed);
        let edge = Key::Node(
            history.artifact,
            Aspect::Edge(artifact_edge("derived_from", ArtifactHistory::EDIT_TARGET)),
        );
        assert_eq!(state.kstate(&edge), KState::ABSENT);
        let expected_edge = history.at(history.edited).kstate(&edge);
        assert_eq!(
            expected_edge,
            KState::Plain(Some(KVal::Edge(EdgeProps::default())))
        );
        let selected = other_artifact_side(dead);
        let take = match selected {
            Side::Ours => Take::Ours,
            Side::Theirs => Take::Theirs,
        };
        let choice = take.choice();
        let (dst, _) = ArtifactHistory::refs(dead);
        let resolve = history.store.ok(
            tx(vec![Stmt::Resolve {
                key: format!("#{}.existence", history.artifact.0),
                take,
            }]),
            orch_on(dst),
        );
        let seq = resolve.rev_new.expect("explicit resolve wrote a commit");
        assert_eq!(artifact_tip(&history.store, dst), Some(seq));
        let commit = &history.store.st.dag.commits[&seq];
        assert_eq!(commit.parents, [landed]);
        assert_eq!(commit.resolves, [(history.existence(), choice)]);
        assert_eq!(
            commit.changeset.get(&edge),
            Some(&(KState::ABSENT, expected_edge))
        );
        history.check_selected(
            &history.at(seq),
            &ArtifactMergeCase {
                selected,
                conflict: false,
                ..case
            },
        );
    }
}

#[test]
fn ordinary_artifact_continue_reuses_recorded_policy() {
    let case = ArtifactMergeCase {
        dead: Side::Ours,
        stored: None,
        command: Some("resurrect"),
        strict: ArtifactStrict::Command,
        selected: Side::Theirs,
        conflict: true,
    };
    let (mut history, reply, before) = case.run(false, false);
    let initial = history.check_merge(&reply, &case, before);
    let seed = history.at(initial);
    assert_artifact_policy(&seed, None);
    let expected_stage = Some(Stage {
        base: None,
        policy: Some("resurrect".into()),
        strict: true,
    });
    let args = history.store.st.dag.commits[&initial].stage.clone();
    assert_eq!(args, expected_stage);

    let (dst, src) = ArtifactHistory::refs(case.dead);
    let staging = crate::history::staging_name(dst, src);
    write_artifact_policy(&mut history.store, dst, "ours");
    let updated = artifact_tip(&history.store, dst).unwrap();
    assert_ne!(updated, before[0]);
    assert_eq!(
        history.at(updated).nodes[&history.artifact],
        history.at(before[0]).nodes[&history.artifact]
    );
    assert_artifact_policy(&history.at(history.base), None);
    assert_artifact_policy(&state_of(&history.store, src), None);
    assert_eq!(artifact_tip(&history.store, &staging), Some(initial));

    let next_id = history.store.st.next_id;
    let continued = history.store.run(
        Cmd::MergeContinue {
            src: Some(src.into()),
            into: Some(dst.into()),
        },
        orch(),
    );
    assert_eq!(history.store.st.next_id, next_id);
    let replay_case = ArtifactMergeCase {
        stored: Some("ours"),
        ..case
    };
    let replay = history.check_merge(&continued, &replay_case, [updated, before[1]]);
    assert_ne!(replay, initial);
    let restaged = &history.store.st.dag.commits[&replay];
    assert_eq!(restaged.stage, args);
    assert_artifact_policy(&history.at(replay), Some("ours"));
    let key = artifact_policy_key();
    assert_ne!(seed.kstate(&key), history.at(replay).kstate(&key));
    assert!(!restaged.changeset.contains_key(&key));
}

#[test]
fn ordinary_artifact_automatic_deletion_stages_other_owners_dangling_edge() {
    for dead in [Side::Ours, Side::Theirs] {
        let case = ArtifactMergeCase {
            dead,
            stored: Some(artifact_side_policy(dead)),
            command: None,
            strict: ArtifactStrict::Off,
            selected: dead,
            conflict: false,
        };
        case.check();
        let (history, reply, before) = case.run(false, true);
        history.check_merge(&reply, &case, before);
    }
}

/// An ordinary put can inherit only from a parent holding the same conflict at its final key ([F11 §10], [F12 §7.3]).
/// A conflict carried across RK-005 is still a new put at the successor because neither actual parent holds that key.
#[test]
fn a_rekeyed_conflict_has_no_parent_match_at_its_landed_key() {
    use crate::canon::{CKey, CVal, kstate_cval};
    use crate::merge::{self, Fresh, canonical_key};
    use crate::state::{Alloc, State};
    use crate::value::Uid;

    let mut s = bound();
    let original_path = "docs/f.md";
    s.ok(env_tree(vec![w(original_path, "eff\n")]), Ctx::default());
    let tip = |s: &S, branch: &str| s.st.dag.live(branch).unwrap().tip.unwrap();
    let fork = |s: &mut S, name: &str, from: &str| {
        s.ok(
            Cmd::BranchCreate {
                name: name.into(),
                from: Some(from.into()),
                kind: None,
            },
            orch(),
        );
    };
    let base_seq = tip(&s, "main");
    fork(&mut s, "x", "main");
    fork(&mut s, "dead", "main");
    bind_lane(&mut s, "x", false);
    let [old_nid] = add_on(&mut s, "x", &[original_path])[..] else {
        panic!("one file registration on x");
    };
    let registered_seq = tip(&s, "lane/x");
    let predecessor = s.st.alloc.uid(old_nid);
    fork(&mut s, "y", "lane/x");
    fork(&mut s, "control", "lane/x");

    bind_lane(&mut s, "dead", true);
    assert_eq!(add_on(&mut s, "dead", &[original_path]), [old_nid]);
    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(old_nid),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }]),
        orch_on("lane/dead"),
    );
    let deleted_seq = tip(&s, "lane/dead");

    let [x_path, y_path] = ["docs/f-x.md", "docs/f-y.md"];
    let mut relink = |lane: &str, to: &str, moves| {
        bind_lane(&mut s, lane, true);
        s.ok(env_tree(moves), Ctx::default());
        s.ok(
            Cmd::FileRelink {
                from: original_path.into(),
                to: to.into(),
            },
            on_lane(lane),
        );
        tip(&s, &format!("lane/{lane}"))
    };
    let x_seq = relink("x", x_path, vec![mv(original_path, x_path)]);
    let y_seq = relink(
        "y",
        y_path,
        vec![mv(x_path, original_path), mv(original_path, y_path)],
    );

    let observation = Aspect::Observation;
    let old_key = Key::Node(old_nid, observation.clone());
    let expected_key = |uid| CKey::Node {
        uid,
        class: 5,
        name: String::new(),
        dst: None,
        disc: None,
    };
    let expected_old_key = expected_key(predecessor);
    let state_at = |s: &S, seq| s.st.dag.state_at(Some(seq), &s.st.alloc);
    let registered = state_at(&s, registered_seq);
    let x = state_at(&s, x_seq);
    let y = state_at(&s, y_seq);
    let plain = |state: &State, expected_path: &str| {
        let file = state.live(old_nid).expect("a single registered file");
        assert_eq!(file.uid, predecessor);
        assert_eq!(file.fields.get("path"), path(expected_path).as_ref());
        let Some(CVal::Plain(bytes)) = kstate_cval(&observation, &state.kstate(&old_key), &|n| {
            s.st.alloc.uid(n)
        }) else {
            panic!("plain observation for {expected_path}");
        };
        bytes
    };
    let base = plain(&registered, original_path);
    let ours = plain(&x, x_path);
    let theirs = plain(&y, y_path);
    assert_ne!(ours, theirs);
    let expected = Some(CVal::Conflict {
        class: "FieldEdit".into(),
        base: base.clone(),
        ours: ours.clone(),
        theirs,
        prov: None,
    });

    let seed = merge_lanes(&mut s, "y", "x");
    assert_eq!(seed.outcome, "landed");
    assert_eq!(seed.lca, [registered_seq]);
    assert!(seed.violations.is_empty(), "{:?}", seed.violations);
    assert_eq!(
        seed.conflicts,
        [(format!("{old_nid}.observation"), "FieldEdit".to_string())]
    );
    let seed_seq = tip(&s, "lane/x");
    let seed_state = state_at(&s, seed_seq);
    let seed_commit = &s.st.dag.commits[&seed_seq];
    assert_eq!(seed_commit.parents, [x_seq, y_seq]);
    let uid = |n| s.st.alloc.uid(n);
    let (key, (before, after)) = seed_commit
        .changeset
        .get_key_value(&old_key)
        .expect("seed observation net put");
    assert_eq!(
        canonical_key(key, &uid, &seed_state.schema),
        expected_old_key
    );
    assert_eq!(
        kstate_cval(&observation, before, &uid),
        Some(CVal::Plain(ours))
    );
    assert_eq!(kstate_cval(&observation, after, &uid), expected);
    assert_eq!(
        kstate_cval(&observation, &seed_state.kstate(&old_key), &uid),
        expected
    );

    let same_key = merge_lanes(&mut s, "x", "control");
    assert_eq!(same_key.outcome, "landed");
    assert_eq!(same_key.lca, [registered_seq]);
    assert!(same_key.violations.is_empty(), "{:?}", same_key.violations);
    let same_seq = tip(&s, "lane/control");
    let same_state = state_at(&s, same_seq);
    let same_commit = &s.st.dag.commits[&same_seq];
    assert_eq!(same_commit.parents, [registered_seq, seed_seq]);
    let uid = |n| s.st.alloc.uid(n);
    let (key, (before, after)) = same_commit
        .changeset
        .get_key_value(&old_key)
        .expect("same-key observation net put");
    assert_eq!(
        canonical_key(key, &uid, &same_state.schema),
        expected_old_key
    );
    assert_eq!(
        kstate_cval(&observation, before, &uid),
        Some(CVal::Plain(base))
    );
    assert_eq!(kstate_cval(&observation, after, &uid), expected);
    assert_eq!(
        kstate_cval(&observation, &same_state.kstate(&old_key), &uid),
        expected
    );
    let parents = [same_commit.parents[0], same_commit.parents[1]];
    assert_eq!(
        parents.map(|seq| {
            let parent = state_at(&s, seq);
            kstate_cval(&observation, &parent.kstate(key), &uid) == expected
        }),
        [false, true],
        "same-key put parent matches"
    );

    // Derive the successor independently of the re-key implementation (RK-003).
    let mut hasher = blake3::Hasher::new();
    for part in [
        b"klotho-file-v1".as_slice(),
        b"project",
        original_path.as_bytes(),
        &predecessor.0,
    ] {
        hasher.update(&u32::try_from(part.len()).unwrap().to_le_bytes());
        hasher.update(part);
    }
    let successor = Uid(hasher.finalize().as_bytes()[..16].try_into().unwrap());
    assert_ne!(successor, predecessor);
    let expected_successor_key = expected_key(successor);

    // Probe EP-MG against the three pre-landing states and allocator.
    let before_probe = written(&s);
    let next_id = s.st.next_id;
    let base = state_at(&s, base_seq);
    let deleted = state_at(&s, deleted_seq);
    assert_eq!(tip(&s, "lane/dead"), deleted_seq);
    assert_eq!(tip(&s, "lane/x"), seed_seq);
    assert!(!base.nodes.contains_key(&old_nid));
    let existence_key = Key::Node(old_nid, Aspect::Existence);
    let deleted_existence = kstate_cval(&Aspect::Existence, &deleted.kstate(&existence_key), &uid);
    assert!(matches!(
        deleted.kstate(&existence_key),
        KState::Plain(Some(KVal::Deleted { .. }))
    ));
    assert_ne!(seed_state.live(old_nid).unwrap().status, "removed");
    for state in [&base, &deleted, &seed_state] {
        assert!(!state.nodes.values().any(|node| node.uid == successor));
    }
    let allocator = &s.st.alloc;
    assert!(!allocator.uidx.contains_key(&successor));
    let provisional_id = {
        let mut fresh = Fresh::default();
        let pending = merge::typed(
            &base,
            &deleted,
            &seed_state,
            &merge::Ctx {
                op: merge::Op::Merge,
                dst_main: false,
                dst_plan: false,
                policy: None,
                auto: &crate::policy::merge_policies(&deleted.schema),
                uid: &uid,
                nid: &|u| allocator.nid(u),
                origin: None,
                strict: false,
                dropped: &s.st.dropped,
            },
            &mut fresh,
        );
        assert_eq!(fresh.by_uid.len(), 1);
        let id = fresh.by_uid[&successor];
        assert_eq!(pending.uids[&id], successor);
        assert_eq!(id, Nid(u32::MAX));
        assert!(id.0 > next_id);
        assert_ne!(id, old_nid);
        let candidate = &pending.m.st;
        let probe_uid = |n| pending.uids.get(&n).copied().unwrap_or_else(|| uid(n));
        assert_eq!(
            kstate_cval(
                &Aspect::Existence,
                &candidate.kstate(&existence_key),
                &probe_uid
            ),
            deleted_existence
        );
        let node = candidate.live(id).expect("provisional successor is live");
        assert_eq!(node.uid, successor);
        assert_eq!(node.fields.get("origin_pred"), Some(&Value::Ref(old_nid)));
        let key = Key::Node(id, observation.clone());
        assert_eq!(
            canonical_key(&key, &probe_uid, &candidate.schema),
            expected_successor_key
        );
        assert_eq!(
            pending.m.rows.get(&key).map(String::as_str),
            Some("MR-004"),
            "typed successor observation rule"
        );
        assert_eq!(
            kstate_cval(&observation, &candidate.kstate(&key), &probe_uid),
            expected,
            "typed successor observation"
        );
        id
    };
    assert_eq!(written(&s), before_probe);
    assert!(!s.st.alloc.uidx.contains_key(&successor));

    let rekeyed = merge_lanes(&mut s, "x", "dead");
    assert_eq!(rekeyed.outcome, "landed");
    assert_eq!(rekeyed.lca, [base_seq]);
    assert!(rekeyed.violations.is_empty(), "{:?}", rekeyed.violations);
    let result_seq = tip(&s, "lane/dead");
    let result_commit = &s.st.dag.commits[&result_seq];
    assert_eq!(result_commit.parents, [deleted_seq, seed_seq]);
    let result = state_at(&s, result_seq);
    let final_id = s.st.alloc.uidx[&successor];
    assert_eq!(final_id, Nid(next_id));
    assert_ne!(final_id, provisional_id);
    let uid = |n| s.st.alloc.uid(n);
    assert_eq!(
        kstate_cval(&Aspect::Existence, &result.kstate(&existence_key), &uid),
        deleted_existence
    );
    let node = result.live(final_id).expect("landed successor is live");
    assert_eq!(node.uid, successor);
    assert_eq!(node.fields.get("origin_pred"), Some(&Value::Ref(old_nid)));
    let (key, (before, after)) = result_commit
        .changeset
        .get_key_value(&Key::Node(final_id, observation.clone()))
        .expect("landed successor observation net put");
    assert_eq!(
        canonical_key(key, &uid, &result.schema),
        expected_successor_key
    );
    assert_eq!(*before, KState::ABSENT);
    assert_eq!(kstate_cval(&observation, after, &uid), expected);
    assert_eq!(
        kstate_cval(&observation, &result.kstate(key), &uid),
        expected
    );
    assert!(!result_commit.changeset.iter().any(
        |(key, (_, after))| matches!(key, Key::Node(n, _) if *n == old_nid)
            && matches!(after, KState::Conflict(_))
    ));
    let parents = [result_commit.parents[0], result_commit.parents[1]].map(|seq| state_at(&s, seq));
    assert_eq!(
        parents.each_ref().map(|parent| {
            let value = parent.kstate(key);
            assert_eq!(value, KState::ABSENT);
            kstate_cval(&observation, &value, &uid) == expected
        }),
        [false, false],
        "re-keyed put parent matches"
    );
    assert_eq!(
        kstate_cval(&observation, &parents[1].kstate(&old_key), &uid),
        expected,
        "the source still holds the conflict at the predecessor key"
    );
}

/// UD-007: an ordinary graph Delete of a FileKey is inverted by a recorded Undelete at the same identity.
#[test]
fn r4c13_revert_engine_deletion_of_a_derived_file() {
    r4c13::revert_deleted();
}

/// XB-007: an absent-base Merge re-keys both artifacts, retaining tombstones and rewriting referrers in both directions.
#[test]
fn a_merge_that_re_keys_file_nodes_lands_their_successors_in_either_direction() {
    r4c13::merge_deleted();
}

/// XB-007: an absent-base Merge skips the occupied first successor and preserves both landed PathClaim values.
#[test]
fn a_re_key_derives_again_past_a_successor_the_other_side_registered() {
    r4c13::merge_removed();
}

mod r4c13 {
    use super::*;
    use crate::api::{MarkerOut, RuntimeSnap, SnapNode, Snapshot};
    use crate::dag::Commit;
    use crate::history::MergeData;
    use crate::state::{Node, Tomb};
    use crate::value::hex;
    use std::collections::{BTreeSet, VecDeque};

    const INPUT: &str = "../../fixtures/canonical/r4c13-derived-restore-rekey-v1.cases";
    const UD: &str = "ud-007-derived-file-revert";
    const ENGINE: &str = "xb-007-engine-deleted";
    const STATUS: &str = "xb-007-status-removed";

    fn read_input() -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(INPUT);
        std::fs::read_to_string(&path).unwrap_or_else(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                panic!("R4C13_INPUT_ABSENT: {}", path.display());
            }
            panic!("R4C13_INPUT_READ: {}: {err}", path.display())
        })
    }

    type Record<'a> = Vec<&'a str>;

    fn fields<'a, const N: usize>(record: &[&'a str], prefix: &[&str]) -> [&'a str; N] {
        assert!(
            record.starts_with(prefix),
            "R4C13 input: expected {prefix:?}, got {record:?}"
        );
        record[prefix.len()..]
            .try_into()
            .unwrap_or_else(|_| panic!("R4C13 input: wrong field count in {record:?}"))
    }

    fn next<'a, const N: usize>(lines: &mut VecDeque<Record<'a>>, prefix: &[&str]) -> [&'a str; N] {
        let record = lines
            .pop_front()
            .unwrap_or_else(|| panic!("R4C13 input: missing {prefix:?}"));
        fields(&record, prefix)
    }

    fn section<'a>(lines: &mut VecDeque<Record<'a>>, end: &str) -> VecDeque<Record<'a>> {
        let mut records = VecDeque::new();
        loop {
            let line = lines
                .pop_front()
                .unwrap_or_else(|| panic!("R4C13 input: missing {end}"));
            if line == [end] {
                return records;
            }
            assert!(
                !line.is_empty() && !records.contains(&line),
                "R4C13 input: empty or duplicate record {line:?}"
            );
            records.push_back(line);
        }
    }

    fn number(text: &str) -> Nid {
        Nid(text.parse().expect("R4C13 input: node number"))
    }

    fn count(text: &str) -> usize {
        text.parse().expect("R4C13 input: count")
    }

    fn optional(text: &str) -> Option<&str> {
        (text != "-").then_some(text)
    }

    fn bytes(text: &str) -> Vec<u8> {
        assert!(
            text.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "R4C13 input: expected lower-case hexadecimal",
        );
        let (pairs, remainder) = text.as_bytes().as_chunks::<2>();
        assert!(remainder.is_empty(), "R4C13 input: odd hex length");
        pairs
            .iter()
            .map(|pair| {
                let digits = std::str::from_utf8(pair).expect("R4C13 input: ASCII hex");
                u8::from_str_radix(digits, 16).expect("R4C13 input: hex byte")
            })
            .collect()
    }

    fn uid(text: &str) -> Uid {
        Uid(bytes(text).try_into().expect("R4C13 input: 16-byte UID"))
    }

    #[derive(Clone)]
    struct Case<'a> {
        input: VecDeque<Record<'a>>,
        expect: VecDeque<Record<'a>>,
    }

    impl<'a> Case<'a> {
        fn input<const N: usize>(&mut self, tag: &str) -> [&'a str; N] {
            next(&mut self.input, &[tag])
        }

        fn has_input(&self, tag: &str) -> bool {
            self.input.front().is_some_and(|r| r[0] == tag)
        }

        fn expect<const N: usize>(&mut self, prefix: &[&str]) -> [&'a str; N] {
            let at = self
                .expect
                .iter()
                .position(|r| r.starts_with(prefix))
                .unwrap_or_else(|| panic!("R4C13 input: missing observation {prefix:?}"));
            fields(&self.expect.remove(at).unwrap(), prefix)
        }

        fn has_expect(&self, prefix: &[&str]) -> bool {
            self.expect.iter().any(|r| r.starts_with(prefix))
        }

        fn finish(&self) {
            assert!(
                self.input.is_empty() && self.expect.is_empty(),
                "R4C13 input: unconsumed input {:?} or observations {:?}",
                self.input,
                self.expect,
            );
        }
    }

    struct Common<'a> {
        root: &'a str,
        tasks: [&'a str; 3],
        task_ids: [Nid; 3],
        root_row: [&'a str; 5],
    }

    fn parse<'a>(source: &'a str, case: &str) -> (Common<'a>, Case<'a>) {
        let mut lines: VecDeque<Record<'_>> = source
            .lines()
            .map(|line| line.split_ascii_whitespace().collect())
            .collect();
        next::<0>(&mut lines, &["r4c13-derived-restore-rekey-v1"]);
        next::<0>(&mut lines, &["common-input"]);
        let [root] = next(&mut lines, &["root"]);
        let tasks = next(&mut lines, &["tasks"]);
        next::<0>(&mut lines, &["common-expect"]);
        let task_ids = next(&mut lines, &["tasks"]).map(number);
        let root_row = next(&mut lines, &["root"]);
        let mut selected = None;
        for name in [UD, ENGINE, STATUS] {
            next::<0>(&mut lines, &["case", name]);
            next::<0>(&mut lines, &["input"]);
            let input = section(&mut lines, "expect");
            let expect = section(&mut lines, "end");
            if name == case {
                selected = Some(Case { input, expect });
            }
        }
        assert!(lines.is_empty(), "R4C13 input: trailing records");
        (
            Common {
                root,
                tasks,
                task_ids,
                root_row,
            },
            selected.expect("R4C13 case"),
        )
    }

    struct Replay<'a> {
        store: S,
        case: Case<'a>,
        root: &'a str,
        paths: BTreeMap<&'a str, &'a str>,
        trees: BTreeMap<&'a str, String>,
        files: BTreeMap<(&'a str, &'a str), Nid>,
        base: Snapshot,
    }

    impl<'a> Replay<'a> {
        fn new(common: &Common<'a>, mut case: Case<'a>) -> Self {
            let mut store = S::base();
            store.ok(tx(common.tasks.map(|role| task(role, role)).into()), orch());
            let base = state(&mut store, Some("main"), None);
            assert_eq!(base.nodes.len(), common.task_ids.len());
            for (id, role) in common.task_ids.into_iter().zip(common.tasks) {
                let task = snapshot_node(&base, id, "seeded tasks");
                assert!(task.node.tomb.is_none() && task.derived.is_some());
                assert_eq!(
                    (task.node.kind.as_str(), task.node.text("title")),
                    ("task", Some(role))
                );
            }
            while case.has_input("fork") {
                let [branch, from] = case.input("fork");
                assert_eq!(Some(from), base.ref_.as_deref());
                let reply = store.ok(
                    Cmd::BranchCreate {
                        name: branch.into(),
                        from: Some(from.into()),
                        kind: None,
                    },
                    orch(),
                );
                let Data::BranchCreate(name, _, _, fork) = reply.data else {
                    panic!("R4C13 fork data: {:?}", reply.data);
                };
                assert_eq!((name.as_str(), fork), (branch, base.commit));
            }

            let mut trees = BTreeMap::new();
            let mut tree_roles = BTreeSet::new();
            while case.has_input("tree") {
                let [branch, alias] = case.input("tree");
                assert!(
                    tree_roles.insert(alias),
                    "R4C13 input: duplicate tree alias {alias}"
                );
                assert!(
                    trees
                        .insert(branch, format!("C:/work/r4c13-{alias}"))
                        .is_none(),
                    "R4C13 input: duplicate tree branch {branch}"
                );
            }
            let mut paths = BTreeMap::new();
            let mut dirs = BTreeSet::new();
            while case.has_input("file") {
                let [alias, path] = case.input::<2>("file");
                assert!(
                    paths.insert(alias, path).is_none(),
                    "R4C13 input: duplicate file alias {alias}"
                );
                let mut rest = path;
                while let Some((parent, _)) = rest.rsplit_once('/') {
                    dirs.insert(parent);
                    rest = parent;
                }
            }
            for (branch, tree) in &trees {
                assert!(
                    matches!(store.ok(Cmd::EnvTree {
                    tree: tree.clone(), volume: Some("C".into()), caps: None,
                    ops: dirs.iter().map(|dir| mkdir(dir)).collect(),
                }, Ctx::default()).data, Data::Tree(d) if d.tree == *tree),
                    "R4C13 tree {tree}"
                );
                let Cmd::EnvGit {
                    repo,
                    algo,
                    commits,
                    refs,
                    ..
                } = env_git(HEAD, &[], &[])
                else {
                    unreachable!();
                };
                assert_eq!(
                    store
                        .ok(
                            Cmd::EnvGit {
                                repo,
                                algo,
                                commits,
                                refs,
                                heads: vec![(tree.clone(), EnvHead::Ref("refs/heads/main".into()))],
                            },
                            Ctx::default()
                        )
                        .data,
                    Data::Git("moirai".into(), 1)
                );
                let reply = store.ok(
                    Cmd::WorktreeBind {
                        dir: tree.clone(),
                        ref_: (*branch).into(),
                        replace: false,
                    },
                    orch(),
                );
                let Data::Bind(binding) = reply.data else {
                    panic!("R4C13 bind {tree} to {branch}: {:?}", reply.data);
                };
                assert_eq!(
                    (
                        binding.dir.as_str(),
                        binding.ref_.as_deref(),
                        binding.designated
                    ),
                    (tree.as_str(), Some(*branch), true),
                    "R4C13 designated tree {tree}",
                );
            }
            Self {
                store,
                case,
                root: common.root,
                paths,
                trees,
                files: BTreeMap::new(),
                base,
            }
        }

        fn tree_ctx(&self, branch: &str) -> Ctx {
            Ctx {
                tree: Some(self.trees[branch].clone()),
                no_dedupe: true,
                ..orch_on(branch)
            }
        }

        fn add(&mut self) -> (Nid, u64, Vec<u8>) {
            let [branch, file, content] = self.case.input("add");
            let path = self.paths[file];
            let bytes = bytes(content);
            let ctx = self.tree_ctx(branch);
            self.store.ok(
                Cmd::EnvTree {
                    tree: self.trees[branch].clone(),
                    volume: Some("C".into()),
                    caps: None,
                    ops: vec![TreeOp::Write {
                        path: path.into(),
                        bytes: bytes.clone(),
                        btime_ns: None,
                    }],
                },
                Ctx::default(),
            );
            let reply = self.store.ok(
                Cmd::FileAdd {
                    paths: vec![path.into()],
                    kind: None,
                    root: Some(self.root.into()),
                },
                ctx,
            );
            let seq = written(&reply, branch);
            let Data::FileAdd(rows) = reply.data else {
                panic!("R4C13 FileAdd data: {:?}", reply.data);
            };
            let [expected_id, created] = self.case.expect(&["add-result", branch, file]);
            let expected = [(
                path_value(self.root, path),
                number(expected_id),
                created.parse::<bool>().expect("R4C13 input: created flag"),
            )];
            assert_eq!(rows, expected, "R4C13 add-result {branch} {file}");
            let id = rows[0].1;
            self.files.insert((branch, file), id);
            (id, seq, bytes)
        }

        fn anchor(&mut self) -> &'a str {
            let [branch, source, file, selector] = self.case.input("anchor");
            assert_eq!(selector, "file", "R4C13 input: whole-file selector");
            let ctx = self.tree_ctx(branch);
            let reply = self.store.ok(
                Cmd::LinkFile {
                    node: Target::Id(number(source)),
                    specs: vec![self.paths[file].into()],
                    watch: None,
                    planned: false,
                    quote: None,
                    end: None,
                },
                ctx,
            );
            written(&reply, branch);
            selector
        }

        fn mention(&mut self) -> u64 {
            let [branch, source, file] = self.case.input("mention");
            let dst = self.files[&(branch, file)];
            let reply = self.store.ok(
                tx(vec![Stmt::Set {
                    target: Target::Id(number(source)),
                    fields: vec![],
                    incr: vec![],
                    body: Some(Some(format!("see {dst}"))),
                    guard: None,
                }]),
                orch_on(branch),
            );
            written(&reply, branch)
        }

        fn delete(&mut self) -> Deletion {
            let [branch, file, reason, replacement] = self.case.input("delete");
            let id = self.files[&(branch, file)];
            let reason = optional(reason).map(str::to_string);
            let replacement = optional(replacement).map(number);
            let reply = self.store.ok(
                tx(vec![Stmt::Delete {
                    target: Target::Id(id),
                    policy: None,
                    replaced_by: replacement.map(Target::Id),
                    release: false,
                    reason: reason.clone(),
                }]),
                orch_on(branch),
            );
            let seq = written(&reply, branch);
            Deletion {
                alias: format!("delete-{file}"),
                id,
                seq,
                reply,
                dead: KVal::Deleted {
                    kind: "artifact".into(),
                    reason,
                    replaced_by: replacement,
                },
            }
        }

        fn view(&mut self, branch: &str, scope: &str, seq: Option<u64>) -> Snapshot {
            let snap = state(&mut self.store, Some(branch), None);
            assert_eq!(snap.commit, seq, "R4C13 {scope} revision");
            check_view(&mut self.case, scope, &snap);
            snap
        }

        fn merge(&mut self, input: [&str; 3], dest_parent: &Snapshot) -> (MergeData, u64) {
            let [arm, into, src] = input;
            assert_eq!(dest_parent.ref_.as_deref(), Some(into));
            let reply = self.store.ok(
                Cmd::Merge {
                    src: src.into(),
                    into: Some(into.into()),
                    policy: None,
                    strict: None,
                    base: None,
                    message: String::new(),
                },
                orch(),
            );
            let seq = written(&reply, into);
            assert_eq!(reply.rev, dest_parent.commit, "R4C13 Merge {arm} parent");
            let Data::Merge(data) = reply.data else {
                panic!("R4C13 Merge {arm} data: {:?}", reply.data);
            };
            assert_eq!(
                data.lca,
                [self.base.commit.unwrap()],
                "R4C13 Merge {arm} LCA"
            );
            assert!(!data.virtual_base, "R4C13 Merge {arm} virtual base");
            (*data, seq)
        }
    }

    fn check_landing(case: &mut Case<'_>, arm: &str, data: &MergeData) {
        let [dst, source, outcome, conflicts, violations, staging] = case.expect(&["landing", arm]);
        assert_eq!(
            (
                data.into.as_str(),
                data.src.as_str(),
                data.outcome,
                data.conflicts.len(),
                data.violations.len(),
                data.staging_ref.as_deref()
            ),
            (
                dst,
                source,
                outcome,
                count(conflicts),
                count(violations),
                optional(staging)
            ),
            "R4C13 landing {arm}",
        );
    }

    struct Deletion {
        alias: String,
        id: Nid,
        seq: u64,
        reply: Reply,
        dead: KVal,
    }

    fn written(reply: &Reply, branch: &str) -> u64 {
        assert_eq!(
            (reply.outcome, reply.exit, reply.branch.as_deref()),
            (Outcome::Ok, 0, Some(branch)),
            "{reply:?}"
        );
        let seq = reply.commit.expect("R4C13 successful write commit");
        assert_eq!(reply.rev_new, Some(seq), "R4C13 successful write must land");
        assert!(seq > reply.rev.expect("R4C13 write parent revision"));
        seq
    }

    fn state(store: &mut S, branch: Option<&str>, at: Option<u64>) -> Snapshot {
        let reply = store.ok(
            Cmd::State {
                ref_: branch.map(str::to_string),
                at,
                parts: None,
            },
            orch(),
        );
        let Data::State(snap) = reply.data else {
            panic!("R4C13 State data: {:?}", reply.data);
        };
        assert_eq!((snap.ref_.as_deref(), snap.parts), (branch, [true; 3]));
        assert_eq!(reply.rev, Some(snap.commit.unwrap_or(0)));
        if let Some(at) = at {
            assert_eq!(snap.commit, Some(at));
        }
        *snap
    }

    fn history(store: &mut S, branch: &str, since_seq: u64) -> Vec<Commit> {
        let reply = store.ok(
            Cmd::History {
                ref_: Some(branch.into()),
                since_seq,
            },
            orch(),
        );
        let Data::History(commits, _) = reply.data else {
            panic!("R4C13 History data: {:?}", reply.data);
        };
        commits
    }

    fn snapshot_node<'s>(snap: &'s Snapshot, id: Nid, scope: &str) -> &'s SnapNode {
        snap.nodes
            .iter()
            .find(|row| row.id == id)
            .unwrap_or_else(|| panic!("R4C13 State {scope}: missing {id}"))
    }

    fn path_value(root: &str, path: &str) -> PathVal {
        PathVal {
            root: root.into(),
            text: path.into(),
        }
    }

    fn check_root(common: &Common<'_>, snap: &Snapshot) {
        let [id, literal_uid, kind, root, title] = common.root_row;
        let row = snapshot_node(snap, number(id), "implicit root");
        assert!(row.node.tomb.is_none() && row.derived.is_some());
        assert_eq!(
            (
                row.node.uid,
                row.node.kind.as_str(),
                row.node.text("root"),
                row.node.text("title")
            ),
            (uid(literal_uid), kind, Some(root), Some(title)),
            "R4C13 implicit root",
        );
        assert_eq!(row.node.text("root"), Some(common.root));
    }

    fn check_view(case: &mut Case<'_>, scope: &str, snap: &Snapshot) {
        let [live, dead] = case.expect(&["inventory", scope]).map(count);
        let mut ids = BTreeSet::new();
        for _ in 0..live {
            let [id, literal_uid, kind, status, root, origin, pred, observed] =
                case.expect(&["row", scope]);
            let id = number(id);
            assert!(ids.insert(id), "R4C13 input: repeated row {scope} {id}");
            let row = snapshot_node(snap, id, scope);
            assert!(
                row.node.tomb.is_none() && row.derived.is_some(),
                "R4C13 State {scope}: {id} must be tombstone-free with a derived row",
            );
            assert_eq!(
                (
                    row.node.uid,
                    row.node.kind.as_str(),
                    row.node.status.as_str(),
                    row.node.text("root")
                ),
                (uid(literal_uid), kind, status, Some(root)),
                "R4C13 State {scope} {id} identity/status",
            );
            assert_eq!(
                row.node.fields.get("origin_path"),
                Some(&Value::Path(path_value(root, origin))),
                "R4C13 State {scope} {id} origin"
            );
            assert_eq!(
                row.node.fields.get("origin_pred").cloned(),
                optional(pred).map(|p| Value::Ref(number(p))),
                "R4C13 State {scope} {id} predecessor"
            );
            assert_eq!(
                row.node.fields.get("path"),
                Some(&Value::Path(path_value(root, observed))),
                "R4C13 State {scope} {id} observation"
            );
        }
        for _ in 0..dead {
            let [id, literal_uid, kind, title, reason, replacement] = case.expect(&["tomb", scope]);
            let id = number(id);
            assert!(ids.insert(id), "R4C13 input: repeated row {scope} {id}");
            let row = snapshot_node(snap, id, scope);
            assert!(
                row.derived.is_none(),
                "R4C13 State {scope}: {id} has a live derived row"
            );
            assert_eq!(
                (
                    row.node.uid,
                    row.node.kind.as_str(),
                    row.node.text("title"),
                    &row.node.tomb
                ),
                (
                    uid(literal_uid),
                    kind,
                    Some(title),
                    &Some(Tomb {
                        reason: optional(reason).map(str::to_string),
                        replaced_by: optional(replacement).map(number),
                    })
                ),
                "R4C13 State {scope} {id} tombstone",
            );
            assert!(
                ["root", "origin_path", "origin_pred"]
                    .into_iter()
                    .chain(OBSERVATION)
                    .all(|field| !row.node.fields.contains_key(field)),
                "R4C13 State {scope}: {id} retains live fields",
            );
        }
        let actual: BTreeSet<_> = snap
            .nodes
            .iter()
            .filter(|row| row.node.kind == "artifact")
            .map(|row| row.id)
            .collect();
        assert_eq!(actual, ids, "R4C13 State {scope} inventory {live} {dead}");
    }

    fn existence(
        case: &mut Case<'_>,
        alias: &str,
        commit: &Commit,
        deletion: &Deletion,
    ) -> (KState, KState) {
        let [id, op, from, to] = case.expect(&["existence", alias]);
        let id = number(id);
        assert_eq!(id, deletion.id);
        let value = |side| {
            KState::Plain(Some(match side {
                "live" => KVal::Live("artifact".into()),
                "deleted" => deletion.dead.clone(),
                _ => panic!("R4C13 input: unknown existence side {side}"),
            }))
        };
        let pairs: Vec<_> = commit
            .changeset
            .iter()
            .filter(|(key, _)| matches!(key, Key::Node(_, Aspect::Existence)))
            .collect();
        let [pair] = pairs.as_slice() else {
            panic!(
                "R4C13 History {alias} {id}: expected one recorded existence pair, got {pairs:?}"
            );
        };
        let (key, actual) = *pair;
        assert_eq!(
            key,
            &Key::Node(id, Aspect::Existence),
            "R4C13 History {alias} existence key"
        );
        assert_eq!(
            actual,
            &(value(from), value(to)),
            "R4C13 History {alias} {id} recorded existence pair"
        );
        let operation = match actual {
            (KState::Plain(Some(KVal::Live(_))), KState::Plain(Some(KVal::Deleted { .. }))) => {
                "Delete"
            }
            (KState::Plain(Some(KVal::Deleted { .. })), KState::Plain(Some(KVal::Live(_)))) => {
                "Undelete"
            }
            _ => panic!("R4C13 History {alias} {id}: invalid recorded existence pair {actual:?}"),
        };
        assert_eq!(operation, op, "R4C13 History {alias} {id} operation");
        actual.clone()
    }

    fn marker(
        case: &mut Case<'_>,
        role: &str,
        aliases: &BTreeMap<&str, u64>,
        actual: &[MarkerOut],
    ) {
        let [kind, id, branch, origin, cause, outcome] = case.expect(&["marker", role]);
        let [marker] = actual else {
            panic!("R4C13 {role} markers: {actual:?}")
        };
        assert_eq!(
            (
                marker.kind.name(),
                marker.id,
                marker.ref_.as_str(),
                marker.commit,
                marker.cause.name(),
                marker.outcome.as_deref()
            ),
            (
                kind,
                number(id),
                branch,
                aliases[origin],
                cause,
                optional(outcome)
            ),
            "R4C13 {role} marker",
        );
    }

    fn file_bytes(replay: &Replay<'_>, branch: &str, file: &str) -> Vec<u8> {
        let tree = &replay.store.st.files.fs.trees[&replay.trees[branch]];
        let path = replay.paths[file];
        let StatOut::Present(stat) = tree.stat(path) else {
            panic!("R4C13 modeled tree {branch}: missing {path}");
        };
        assert_eq!(stat.disk_path, path);
        tree.read(&stat.disk_path)
            .expect("R4C13 modeled tree bytes")
            .to_vec()
    }

    pub(super) fn revert_deleted() {
        let source = read_input();
        let (common, case) = parse(&source, UD);
        let mut replay = Replay::new(&common, case);
        let base = replay.base.commit;
        replay.view("main", "before", base);
        let (id, registered, supplied) = replay.add();
        let before = replay.view("main", "registered", Some(registered));
        check_root(&common, &before);
        let original = &snapshot_node(&before, id, "registered").node;
        let [tree_branch, file, tree_outcome] = replay.case.expect(&["tree-result"]);
        assert_eq!(tree_outcome, "same-bytes");
        assert_eq!(replay.files[&(tree_branch, file)], id);
        let before_bytes = file_bytes(&replay, tree_branch, file);
        assert_eq!(before_bytes, supplied, "R4C13 modeled tree before Delete");

        let deletion = replay.delete();
        assert_eq!(deletion.id, id);
        assert_eq!(deletion.reply.rev, Some(registered));
        let dead = replay.view("main", "deleted", Some(deletion.seq));
        let deleted_node = &snapshot_node(&dead, id, "deleted").node;
        assert_eq!(deleted_node.uid, original.uid);
        let after_delete = history(&mut replay.store, "main", registered);
        let [d] = after_delete.as_slice() else {
            panic!("R4C13 History after Delete: {after_delete:?}");
        };
        assert_eq!(
            (d.seq, d.parents.as_slice()),
            (deletion.seq, &[registered][..])
        );
        let forward = existence(&mut replay.case, &deletion.alias, d, &deletion);

        let [onto, origin_role] = replay.case.input("revert");
        let mut aliases = BTreeMap::from([(deletion.alias.as_str(), d.seq)]);
        let origin = aliases[origin_role];
        let reply = replay.store.ok(
            Cmd::Revert {
                commit: format!("s{origin}"),
                onto: Some(onto.into()),
                mainline: None,
                message: String::new(),
            },
            orch(),
        );
        let restored = written(&reply, onto);
        assert_eq!(reply.rev, Some(origin));
        let Data::Merge(data) = &reply.data else {
            panic!("R4C13 Revert data: {:?}", reply.data)
        };
        let after_revert = history(&mut replay.store, onto, registered);
        let [old, r] = after_revert.as_slice() else {
            panic!("R4C13 History after Revert: {after_revert:?}");
        };
        assert_eq!(old, d);
        assert_eq!(
            (r.seq, r.kind, r.origin, r.parents.as_slice()),
            (restored, "revert", Some(origin), &[origin][..])
        );
        assert_eq!(
            (r.stmt_origin, r.stmt_sym.as_deref()),
            ("verb", Some("revert"))
        );
        let reverse = existence(&mut replay.case, "revert-N", r, &deletion);
        assert_eq!(
            reverse,
            (forward.1, forward.0),
            "R4C13 Revert recorded inverse"
        );
        aliases.insert("revert-N", r.seq);

        let after = replay.view(onto, "restored", Some(restored));
        let revived = &snapshot_node(&after, id, "restored").node;
        assert_eq!(
            revived.uid, original.uid,
            "R4C13 Revert restores the original identity"
        );
        for field in OBSERVATION {
            assert_eq!(
                revived.fields.get(field),
                original.fields.get(field),
                "R4C13 Revert restores observation field {field}"
            );
        }
        let still_dead = state(&mut replay.store, None, Some(origin));
        assert_eq!(
            snapshot_node(&still_dead, id, "historical Delete").node,
            *deleted_node
        );
        assert_eq!(
            file_bytes(&replay, tree_branch, file),
            before_bytes,
            "R4C13 modeled tree after Revert"
        );

        let [
            branch,
            origin,
            outcome,
            conflicts,
            violations,
            staging,
            affected,
        ] = replay.case.expect(&["reverted"]);
        assert_eq!(
            (
                data.into.as_str(),
                data.origin,
                data.outcome,
                data.conflicts.len(),
                data.violations.len(),
                data.staging_ref.as_deref()
            ),
            (
                branch,
                Some(aliases[origin]),
                outcome,
                count(conflicts),
                count(violations),
                optional(staging)
            ),
            "R4C13 Revert result",
        );
        assert_eq!(data.src, format!("c{}", hex(&d.id)));
        assert_eq!(data.affected, [number(affected)], "R4C13 Revert affected");
        assert_eq!(reply.markers, data.markers, "R4C13 Revert marker agreement");
        marker(
            &mut replay.case,
            &deletion.alias,
            &aliases,
            &deletion.reply.markers,
        );
        marker(&mut replay.case, "revert-N", &aliases, &reply.markers);
        assert!(
            !reply
                .warnings
                .iter()
                .any(|warning| warning == "graph_only_revert")
        );
        replay.case.finish();
    }

    fn file_edges(snap: &Snapshot) -> impl Iterator<Item = (Nid, &EdgeKey, &EdgeProps)> {
        snap.nodes.iter().flat_map(|row| {
            row.node.out.iter().filter_map(move |(key, block)| {
                matches!(key.kind.as_str(), "at" | "mentions").then_some((row.id, key, block))
            })
        })
    }

    fn check_edge_count(case: &mut Case<'_>, scope: &str, snap: &Snapshot) {
        let [expected] = case.expect(&["edge-count", scope]).map(count);
        assert_eq!(
            file_edges(snap).count(),
            expected,
            "R4C13 edges {scope} count"
        );
    }

    fn check_edges(
        case: &mut Case<'_>,
        scope: &str,
        snap: &Snapshot,
        selector: Option<&str>,
        previous: Option<&Snapshot>,
    ) {
        let actual: Vec<_> = file_edges(snap).collect();
        let mut keys = BTreeSet::new();
        while case.has_expect(&["edge", scope]) {
            let [src, kind, dst, property] = case.expect(&["edge", scope]);
            let (src, dst) = (number(src), number(dst));
            assert!(
                keys.insert((src, kind, dst)),
                "R4C13 input: repeated edge {scope} {src} {kind} {dst}"
            );
            let matches: Vec<_> = actual
                .iter()
                .filter(|(n, key, _)| *n == src && key.kind == kind && key.dst == dst)
                .collect();
            let [edge] = matches.as_slice() else {
                panic!("R4C13 edges {scope}: expected {src} {kind} {dst}; observed {actual:?}");
            };
            let (_, key, block) = **edge;
            match property {
                "empty" => {
                    assert_eq!(
                        (key.disc, block),
                        (None, &EdgeProps::default()),
                        "R4C13 edges {scope} {src} {kind} {dst}"
                    );
                }
                "captured-file" => {
                    assert!(
                        key.disc.is_some() && block.anchor.is_some(),
                        "R4C13 {scope} captured anchor"
                    );
                    assert_eq!(block.anchor.as_ref().map(|a| a.kind.as_str()), selector);
                }
                "same-anchor-block" => {
                    let before = previous.expect("R4C13 pre-merge anchor");
                    let (_, old_key, old_block) = file_edges(before)
                        .find(|(n, key, _)| *n == src && key.kind == kind)
                        .expect("R4C13 observed pre-merge anchor");
                    assert_eq!(
                        (key.disc, block),
                        (old_key.disc, old_block),
                        "R4C13 {scope} preserves the whole anchor edge"
                    );
                }
                _ => panic!("R4C13 input: unknown edge property {property}"),
            }
        }
        assert_eq!(actual.len(), keys.len(), "R4C13 edges {scope} membership");
        if let Some(before) = previous {
            for (src, old, _) in file_edges(before) {
                assert!(
                    !actual.iter().any(|(n, key, _)| *n == src && *key == old),
                    "R4C13 edges {scope}: old pointer {src} {old:?} survived"
                );
            }
        }
    }

    fn runtime(store: &mut S) -> RuntimeSnap {
        let reply = store.ok(Cmd::Runtime, orch());
        let Data::Runtime(runtime) = reply.data else {
            panic!("R4C13 Runtime data: {:?}", reply.data);
        };
        *runtime
    }

    pub(super) fn merge_deleted() {
        let source = read_input();
        let (common, mut case) = parse(&source, ENGINE);
        // Keep the two arms' merge inputs and landing observations separate. Their common
        // setup and readbacks are instantiated against a fresh store for each arm.
        let mut merges = Vec::new();
        let mut setup = VecDeque::new();
        while let Some(record) = case.input.pop_front() {
            if record[0] != "merge" {
                assert!(merges.is_empty(), "R4C13 input: setup after merge");
                setup.push_back(record);
            } else {
                let [arm, _, _] = fields(&record, &["merge"]);
                let landing: [&str; 6] = case.expect(&["landing", arm]);
                let mut expected = vec!["landing", arm];
                expected.extend(landing);
                merges.push((record, expected));
            }
        }
        let [(first, _), (second, _)] = merges.as_slice() else {
            panic!("R4C13 input: expected the two engine merge orientations");
        };
        let [first_into, first_src]: [&str; 2] = fields(first, &["merge", "A"]);
        let [second_into, second_src]: [&str; 2] = fields(second, &["merge", "B"]);
        assert_eq!(
            (first_into, first_src),
            (second_src, second_into),
            "R4C13 opposite engine orientations"
        );
        let mut landed_nodes = Vec::new();
        for (merge, expected) in merges {
            let mut arm = case.clone();
            arm.input.clone_from(&setup);
            arm.input.push_back(merge);
            arm.expect.push_back(expected);
            landed_nodes.push(merge_deleted_arm(&common, arm));
        }
        assert_eq!(
            landed_nodes[0], landed_nodes[1],
            "R4C13 engine states in both directions"
        );
    }

    fn merge_deleted_arm(common: &Common<'_>, case: Case<'_>) -> Vec<(Nid, Node)> {
        let mut replay = Replay::new(common, case);
        check_view(&mut replay.case, "lca", &replay.base);
        replay.add();
        replay.add();
        let selector = replay.anchor();
        let x_seq = replay.mention();
        let x = replay.view("lane/x", "x-parent", Some(x_seq));
        check_root(common, &x);
        check_edges(&mut replay.case, "x-parent", &x, Some(selector), None);
        replay.add();
        let (_, y_seq, _) = replay.add();
        let y_before = replay.view("lane/y", "y-before-deletes", Some(y_seq));
        check_root(common, &y_before);
        let query = replay.store.ok(Cmd::TxLq {
            lq: "TX { DEFINE QUERY the_f() SHAPE node AS { MATCH (a:artifact) WHERE a = #5 RETURN a } }".into(),
            params: crate::lq::ctx::Params::new(), message: String::new(), if_targets: None,
        }, orch_on("lane/y"));
        let query_seq = written(&query, "lane/y");
        assert_eq!(query.rev, Some(y_seq));
        let f = replay.delete();
        let g = replay.delete();
        let y = replay.view("lane/y", "y-parent", Some(g.seq));
        check_edge_count(&mut replay.case, "y-parent", &y);
        let commits = history(&mut replay.store, "lane/y", query_seq);
        let [d_f, d_g] = commits.as_slice() else {
            panic!("R4C13 y Delete history: {commits:?}")
        };
        assert_eq!((d_f.seq, d_g.seq), (f.seq, g.seq));
        assert_eq!(
            (d_f.parents.as_slice(), d_g.parents.as_slice()),
            (&[query_seq][..], &[f.seq][..])
        );
        existence(&mut replay.case, &f.alias, d_f, &f);
        existence(&mut replay.case, &g.alias, d_g, &g);

        let input = replay.case.input::<3>("merge");
        let [_, into, src] = input;
        let dst = [&x, &y]
            .into_iter()
            .find(|snap| snap.ref_.as_deref() == Some(into))
            .unwrap();
        let src_parent = [&x, &y]
            .into_iter()
            .find(|snap| snap.ref_.as_deref() == Some(src))
            .unwrap();
        assert_ne!(dst.ref_, src_parent.ref_, "R4C13 distinct merge parents");
        let next = runtime(&mut replay.store).counters.1;
        let (merge, seq) = replay.merge(input, dst);
        assert_eq!(
            state(&mut replay.store, Some(src), None),
            *src_parent,
            "R4C13 source parent after Merge"
        );
        let landed = replay.view(into, "landed", Some(seq));
        check_edges(&mut replay.case, "landed", &landed, None, Some(&x));
        let (source, old, _) = file_edges(&x)
            .find(|(_, key, _)| key.kind == "mentions")
            .expect("R4C13 observed x-parent mentions");
        let landed_task = snapshot_node(&landed, source, "landed original referrer");
        assert!(
            landed_task.node.out.keys().all(|key| key.dst != old.dst),
            "R4C13 landed task {source} still points to old destination {}",
            old.dst,
        );
        check_landing(&mut replay.case, input[0], &merge);
        let mut successors: Vec<_> = landed
            .nodes
            .iter()
            .filter_map(|row| {
                if let Some(Value::Ref(pred)) = row.node.fields.get("origin_pred") {
                    let old = snapshot_node(&x, *pred, "x-parent file observation");
                    let oid = old.node.fields.get("oid").expect("R4C13 source file OID");
                    assert_eq!(
                        row.node.fields.get("oid"),
                        Some(oid),
                        "R4C13 successor preserves the source OID"
                    );
                    Some((row.node.uid, row.id))
                } else {
                    None
                }
            })
            .collect();
        successors.sort_unstable();
        assert_eq!(
            successors.into_iter().map(|(_, id)| id).collect::<Vec<_>>(),
            [Nid(next), Nid(next + 1)],
            "R4C13 successors allocated in ascending UID order",
        );
        assert_eq!(
            runtime(&mut replay.store).counters.1,
            next + 2,
            "R4C13 two allocator advances"
        );
        assert!(
            landed
                .schema
                .iter()
                .any(|(key, _)| matches!(key, ItemKey::Query(name) if name == "the_f"))
        );
        replay.case.finish();
        landed
            .nodes
            .into_iter()
            .map(|row| (row.id, row.node))
            .collect()
    }

    pub(super) fn merge_removed() {
        let source = read_input();
        let (common, case) = parse(&source, STATUS);
        let mut replay = Replay::new(&common, case);
        check_view(&mut replay.case, "lca", &replay.base);
        replay.add();
        let x_seq = replay.mention();
        let x = replay.view("lane/x", "x-parent", Some(x_seq));
        check_root(&common, &x);
        check_edges(&mut replay.case, "x-parent", &x, None, None);
        let (_, y_seq, _) = replay.add();
        let y_before = replay.view("lane/y", "y-before-rm", Some(y_seq));
        check_root(&common, &y_before);

        let [branch, file, reason, replacement, confirmed, trash] = replay.case.input("file-rm");
        assert_eq!(
            (confirmed, trash),
            ("yes", "no-trash"),
            "R4C13 input: confirmed no-trash removal"
        );
        let path = replay.paths[file];
        let original = replay.files[&(branch, file)];
        let ctx = replay.tree_ctx(branch);
        let reply = replay.store.ok(
            Cmd::FileRm {
                paths: vec![path.into()],
                reason: optional(reason).map(str::to_string),
                replaced_by: optional(replacement).map(str::to_string),
                trash: false,
                recursive: false,
                yes: true,
            },
            ctx,
        );
        let removed = written(&reply, branch);
        assert_eq!(reply.rev, Some(y_seq));
        let Data::Intent(intent) = reply.data else {
            panic!("R4C13 FileRm intent: {:?}", reply.data)
        };
        let [item] = intent.items.as_slice() else {
            panic!("R4C13 FileRm items: {:?}", intent.items)
        };
        let [outcome] = replay.case.expect(&["rm-result", branch, file]);
        assert_eq!(
            (&item.src, &item.dst, item.outcome),
            (&path_value(replay.root, path), &None, outcome)
        );
        let intent_id = intent
            .intent
            .as_deref()
            .and_then(|id| id.strip_prefix("i-"))
            .and_then(|id| id.parse::<u64>().ok())
            .expect("R4C13 FileRm intent id");
        let runtime = runtime(&mut replay.store);
        let record = runtime
            .intents
            .iter()
            .find(|row| row.id == intent_id)
            .expect("R4C13 FileRm runtime intent");
        assert_eq!(
            (
                record.branch.as_str(),
                record.tree.as_str(),
                record.commit,
                record.state.name()
            ),
            (
                branch,
                replay.trees[branch].as_str(),
                Some(removed),
                outcome
            ),
            "R4C13 FileRm recorded intent"
        );
        let [tree_result] = replay.case.expect(&["tree-result", branch, file]);
        assert_eq!(tree_result, "absent-after-rm");
        let tree = &replay.store.st.files.fs.trees[&replay.trees[branch]];
        assert!(
            matches!(tree.stat(path), StatOut::Absent),
            "R4C13 modeled tree after FileRm"
        );

        let y_removed = replay.view(branch, "y-after-rm", Some(removed));
        let commits = history(&mut replay.store, branch, y_seq);
        let [rm] = commits.as_slice() else {
            panic!("R4C13 FileRm History: {commits:?}")
        };
        assert_eq!((rm.seq, rm.parents.as_slice()), (removed, &[y_seq][..]));
        let op_role = format!("file-rm-{file}");
        let [id, from, to] = replay.case.expect(&["status", &op_role]);
        let id = number(id);
        assert_eq!(id, original);
        let before = snapshot_node(&y_before, id, "y-before-rm");
        let after = snapshot_node(&y_removed, id, "y-after-rm");
        assert_eq!(
            (before.node.status.as_str(), after.node.status.as_str()),
            (from, to)
        );
        assert_eq!(
            rm.changeset.get(&Key::Node(id, Aspect::Status)),
            Some(&(
                KState::ABSENT,
                KState::Plain(Some(KVal::Status {
                    status: to.into(),
                    resolution: "none".into()
                }))
            )),
            "R4C13 History {op_role} {id} recorded status pair",
        );
        assert!(
            !rm.changeset.contains_key(&Key::Node(id, Aspect::Existence)),
            "R4C13 FileRm preserves existence"
        );

        let (_, replaced, _) = replay.add();
        let y = replay.view(branch, "y-parent", Some(replaced));
        check_edge_count(&mut replay.case, "y-parent", &y);
        let input = replay.case.input::<3>("merge");
        assert_eq!(y.ref_.as_deref(), Some(input[2]));
        let (merge, seq) = replay.merge(input, &x);
        let landed = replay.view(input[1], "landed", Some(seq));
        check_edges(&mut replay.case, "landed", &landed, None, Some(&x));
        check_landing(&mut replay.case, input[0], &merge);

        let mut expected = BTreeSet::new();
        while replay.case.has_expect(&["conflict"]) {
            let [class, key] = replay.case.expect(&["conflict"]);
            let id = key
                .strip_prefix('#')
                .and_then(|s| s.strip_suffix(".observation"))
                .map(number)
                .expect("R4C13 input: observation key");
            assert!(
                expected.insert((key.to_string(), class.to_string())),
                "R4C13 input: repeated conflict {key}"
            );
            assert_eq!(
                snapshot_node(&landed, id, "landed PathClaim")
                    .node
                    .conflicts
                    .get(&Aspect::Observation)
                    .map(|c| c.class.as_str()),
                Some(class),
                "R4C13 landed observation conflict {key}",
            );
        }
        assert_eq!(
            merge.conflicts.len(),
            expected.len(),
            "R4C13 reply conflict count"
        );
        assert_eq!(
            merge.conflicts.into_iter().collect::<BTreeSet<_>>(),
            expected,
            "R4C13 reply conflicts"
        );
        assert!(
            !snapshot_node(&landed, original, "landed removed original")
                .node
                .conflicts
                .contains_key(&Aspect::Observation),
            "R4C13 removed row does not claim a path"
        );
        replay.case.finish();
    }
}

/// A `sync` that re-keys file nodes lands their successors in ascending uid order ([RULES/link-merge-rules] RK-001 to
/// RK-003, RK-008), on the `sync` path of ADV-C-5, where S is dst: `lane/x` registers `docs/a.md`, `docs/b.md` and
/// `docs/c.md` (#5 to #7); `main` registers the same files (the same uids, so the same `#N`s) and deletes them. `sync
/// lane/x` moves each to its uid′ on lane/x; the three uid′s hold the provisional `#N`s 2^32 − 1 to 2^32 − 3 while the
/// validators run and land as three new `#N`s in ascending uid order ([API §9.6] item 2), and every commit's cached
/// state equals the fold of its changesets.
#[test]
fn a_sync_that_re_keys_three_file_nodes_lands_them_in_uid_order() {
    let mut s = bound();
    s.ok(
        env_tree(vec![
            w("docs/a.md", "a\n"),
            w("docs/b.md", "b\n"),
            w("docs/c.md", "c\n"),
        ]),
        Ctx::default(),
    );
    s.ok(
        Cmd::BranchCreate {
            name: "x".into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    let files = ["docs/a.md", "docs/b.md", "docs/c.md"];
    bind_lane(&mut s, "x", false);
    assert_eq!(add_on(&mut s, "x", &files), vec![Nid(5), Nid(6), Nid(7)]);
    s.ok(
        Cmd::WorktreeBind {
            dir: TREE.into(),
            ref_: "main".into(),
            replace: true,
        },
        orch(),
    );
    let on_main = Ctx {
        branch: Some("main".into()),
        no_dedupe: true,
        ..in_tree()
    };
    let r = s.ok(
        Cmd::FileAdd {
            paths: files.iter().map(|p| p.to_string()).collect(),
            kind: None,
            root: None,
        },
        on_main,
    );
    let Data::FileAdd(added) = &r.data else {
        panic!("{:?}", r.data)
    };
    assert_eq!(
        added.iter().map(|f| f.1).collect::<Vec<_>>(),
        vec![Nid(5), Nid(6), Nid(7)]
    );
    for n in [5, 6, 7] {
        s.ok(
            tx(vec![Stmt::Delete {
                target: Target::Id(Nid(n)),
                policy: None,
                replaced_by: None,
                release: false,
                reason: None,
            }]),
            orch_on("main"),
        );
    }
    let next = s.st.next_id;
    let r = s.ok(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        Ctx {
            no_dedupe: true,
            ..orch_on("lane/x")
        },
    );
    let Data::Merge(d) = &r.data else {
        panic!("{:?}", r.data)
    };
    assert_eq!(d.outcome, "landed", "{:?} {:?}", d.conflicts, d.violations);
    assert_eq!(s.st.next_id, next + 3, "RK-008: three new #Ns");
    let mut fresh: Vec<_> = [(5, "docs/a.md"), (6, "docs/b.md"), (7, "docs/c.md")]
        .iter()
        .map(|(n, p)| {
            let u = s.st.alloc.uids[&Nid(*n)];
            let u2 = crate::r4::uid::uid_file("project", p, Some(u));
            (u2, s.st.alloc.uidx[&u2])
        })
        .collect();
    fresh.sort();
    assert_eq!(
        fresh.iter().map(|x| x.1).collect::<Vec<_>>(),
        vec![Nid(next), Nid(next + 1), Nid(next + 2)]
    );
    let st = state_of(&s, "lane/x");
    for (_, n) in &fresh {
        assert!(st.nodes[n].live(), "{n}");
    }
    for n in [5, 6, 7] {
        assert!(!st.nodes[&Nid(n)].live(), "#{n}");
    }
    for seq in s.st.dag.commits.keys() {
        assert!(
            *s.st.dag.state_at(Some(*seq), &s.st.alloc)
                == s.st.dag.state_from_scratch(Some(*seq), &s.st.alloc),
            "s{seq}"
        );
    }
    s.st.dag.verify_ids(&s.st.alloc).unwrap();
}

/// What a refused command must leave as it was ([F04 §5.7]: "nothing is written"): every live ref with its tip,
/// staging refs included, `next_id`, `commit_seq` and the `#N` allocation table's size.
fn written(s: &S) -> (BTreeMap<String, Option<u64>>, u32, u64, usize) {
    let refs =
        s.st.dag
            .refs
            .values()
            .filter(|r| !r.deleted)
            .map(|r| (r.name.clone(), r.tip))
            .collect();
    (refs, s.st.next_id, s.st.commit_seq, s.st.alloc.rows.len())
}

/// `Merge` of `src` into `into`, with `strict` and `base` as given.
fn merge_cmd(src: &str, into: &str, strict: Option<bool>, base: Option<String>) -> Cmd {
    Cmd::Merge {
        src: src.into(),
        into: Some(into.into()),
        policy: None,
        strict,
        base,
        message: String::new(),
    }
}

/// The history of [`a_re_key_derives_again_past_a_successor_the_other_side_registered`] up to its merge: the merge of
/// `lane/y` into `lane/x` re-keys `lane/x`'s U to one new uid′ ([RULES/link-merge-rules] RK-004, RK-008), with two
/// `PathClaim` conflict values.
fn past_successor_lanes() -> S {
    let mut s = bound();
    s.ok(env_tree(vec![w("docs/f.md", "eff\n")]), Ctx::default());
    for l in ["x", "y"] {
        s.ok(
            Cmd::BranchCreate {
                name: l.into(),
                from: Some("main".into()),
                kind: None,
            },
            orch(),
        );
    }
    bind_lane(&mut s, "x", false);
    assert_eq!(add_on(&mut s, "x", &["docs/f.md"]), vec![Nid(5)]);
    bind_lane(&mut s, "y", true);
    assert_eq!(add_on(&mut s, "y", &["docs/f.md"]), vec![Nid(5)]);
    s.ok(
        Cmd::FileRm {
            paths: vec!["docs/f.md".into()],
            reason: None,
            replaced_by: None,
            trash: false,
            recursive: false,
            yes: true,
        },
        on_lane("y"),
    );
    s.ok(env_tree(vec![w("docs/f.md", "new eff\n")]), Ctx::default());
    assert_eq!(add_on(&mut s, "y", &["docs/f.md"]), vec![Nid(6)]);
    s
}

/// The uid′ the merge of [`past_successor_lanes`] gives `lane/x`'s U (RK-004).
fn past_successor_uid(s: &S) -> crate::value::Uid {
    let u = s.st.alloc.uids[&Nid(5)];
    let u1 = crate::r4::uid::uid_file("project", "docs/f.md", Some(u));
    crate::r4::uid::uid_file("project", "docs/f.md", Some(u1))
}

/// W3D-SF-6 ([F04 §5.7]; [F19] `id_space_exhausted`): the last `#N` a write may allocate is 2^32 − 2, so a merge whose
/// landing needs one new `#N` with `next_id` = 2^32 − 1 is refused with exit 7 and writes nothing: no commit, no
/// staging ref, no `#N`. At `next_id` = 2^32 − 2 the same merge lands, and uid′ takes the last allocatable `#N`.
#[test]
fn a_landing_that_needs_the_last_node_id_is_refused_and_writes_nothing() {
    let mut s = past_successor_lanes();
    s.st.next_id = u32::MAX;
    let before = written(&s);
    let r = s.refused(
        merge_cmd("lane/y", "lane/x", None, None),
        orch(),
        "id_space_exhausted",
    );
    assert_eq!(r.exit, 7);
    assert_eq!(written(&s), before, "nothing was written");
    let mut s = past_successor_lanes();
    s.st.next_id = u32::MAX - 1;
    let d = merge_lanes(&mut s, "y", "x");
    assert_eq!(d.outcome, "landed");
    let u2 = past_successor_uid(&s);
    assert_eq!(
        s.st.alloc.uidx[&u2],
        Nid(4294967294),
        "F04 §5.7: the last #N"
    );
    assert_eq!(s.st.next_id, u32::MAX);
}

/// W3D-SF-6 ([F04 §5.7]): the check precedes every append, staging included. Under strict the merge of
/// [`past_successor_lanes`] stages its `PathClaim` values (LS-002); with `next_id` = 2^32 − 1 it is refused with exit 7
/// and creates no staging ref.
#[test]
fn a_staging_landing_that_needs_the_last_node_id_is_refused() {
    let mut s = past_successor_lanes();
    let r = s.run(merge_cmd("lane/y", "lane/x", Some(true), None), orch());
    assert_eq!(r.outcome, Outcome::Staged, "LS-002: strict stages");
    assert!(s.st.dag.live("merge/lane/x/from/lane/y").is_some());
    let mut s = past_successor_lanes();
    s.st.next_id = u32::MAX;
    let before = written(&s);
    let r = s.refused(
        merge_cmd("lane/y", "lane/x", Some(true), None),
        orch(),
        "id_space_exhausted",
    );
    assert_eq!(r.exit, 7);
    assert_eq!(written(&s), before, "nothing was written");
    assert!(s.st.dag.live("merge/lane/x/from/lane/y").is_none());
}

/// `lane/x` registers `files` (#5 on); `main` registers the same files (the same uids, so the same `#N`s) and deletes
/// them, so a `sync` of `lane/x` re-keys each on `lane/x` (LC-003; RK-003), as in
/// [`a_sync_that_re_keys_three_file_nodes_lands_them_in_uid_order`].
fn sync_rekey_lanes(files: &[&str]) -> S {
    let mut s = bound();
    s.ok(
        env_tree(files.iter().map(|f| w(f, "eff\n")).collect()),
        Ctx::default(),
    );
    s.ok(
        Cmd::BranchCreate {
            name: "x".into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    bind_lane(&mut s, "x", false);
    let nids = add_on(&mut s, "x", files);
    s.ok(
        Cmd::WorktreeBind {
            dir: TREE.into(),
            ref_: "main".into(),
            replace: true,
        },
        orch(),
    );
    s.ok(
        Cmd::FileAdd {
            paths: files.iter().map(|p| p.to_string()).collect(),
            kind: None,
            root: None,
        },
        Ctx {
            branch: Some("main".into()),
            no_dedupe: true,
            ..in_tree()
        },
    );
    for n in nids {
        s.ok(
            tx(vec![Stmt::Delete {
                target: Target::Id(n),
                policy: None,
                replaced_by: None,
                release: false,
                reason: None,
            }]),
            orch_on("main"),
        );
    }
    s
}

/// W3D-SF-6 ([F04 §5.7]; [F12 §9.6]): a merge into `main` lands its step-0 sync first, and that sync is a landing.
/// When the sync must give a re-keyed uid′ a new `#N` and `next_id` = 2^32 − 1, the merge is refused with exit 7: no
/// sync commit on `lane/x`, nothing on `main`, no staging ref.
#[test]
fn a_step_0_sync_that_needs_the_last_node_id_is_refused() {
    let mut s = sync_rekey_lanes(&["docs/a.md"]);
    s.st.next_id = u32::MAX;
    let before = written(&s);
    let r = s.refused(
        merge_cmd("lane/x", "main", None, None),
        orch(),
        "id_space_exhausted",
    );
    assert_eq!(r.exit, 7);
    assert_eq!(written(&s), before, "nothing was written");
}

/// W3D-SF-6 ([F04 §5.7]) with a real node at `#N` = 2^32 − 2: `main` creates it last, which leaves `next_id` =
/// 2^32 − 1, and a `sync` of `lane/x` brings two new uids, whose provisional `#N`s count down from 2^32 − 1. The sync is
/// refused with exit 7, and the real node keeps its `#N`, uid and state on every ref.
#[test]
fn a_landing_past_a_real_node_at_the_last_but_one_id_is_refused() {
    let mut s = sync_rekey_lanes(&["docs/a.md", "docs/b.md"]);
    s.st.next_id = u32::MAX - 1;
    s.ok(tx(vec![task("last", "the last node")]), orch_on("main"));
    assert_eq!(s.st.next_id, u32::MAX);
    let last = Nid(4294967294);
    let uid = s.st.alloc.uids[&last];
    let held = state_of(&s, "main").nodes[&last].clone();
    let before = written(&s);
    let r = s.refused(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        Ctx {
            no_dedupe: true,
            ..orch_on("lane/x")
        },
        "id_space_exhausted",
    );
    assert_eq!(r.exit, 7);
    assert_eq!(written(&s), before, "nothing was written");
    assert_eq!(s.st.alloc.uids[&last], uid);
    assert_eq!(s.st.alloc.uidx[&uid], last);
    assert_eq!(state_of(&s, "main").nodes[&last], held);
    assert!(!state_of(&s, "lane/x").nodes.contains_key(&last));
}

/// The history of R-87 item 1's `--base` case: `main` registers `docs/f.md` (U) after commit X; `lane/x` forks,
/// deletes U, and `main` makes another commit, so a merge of `lane/x` into `main` runs step 0. The step-0 sync runs
/// over [F12 §4.3]'s base, where U is live, and lands clean; the merge over X finds U absent in its base, live on
/// `main` and deleted on `lane/x`, and re-keys it (LC-003): uid′ needs a new `#N`. Returns the store, X and U's `#N`.
fn based_rekey_lanes() -> (S, u64, Nid) {
    let mut s = bound();
    s.ok(env_tree(vec![w("docs/f.md", "eff\n")]), Ctx::default());
    let x = s.st.dag.live("main").and_then(|r| r.tip).expect("X");
    s.ok(
        Cmd::WorktreeBind {
            dir: TREE.into(),
            ref_: "main".into(),
            replace: true,
        },
        orch(),
    );
    let r = s.ok(
        Cmd::FileAdd {
            paths: vec!["docs/f.md".into()],
            kind: None,
            root: None,
        },
        Ctx {
            branch: Some("main".into()),
            no_dedupe: true,
            ..in_tree()
        },
    );
    let Data::FileAdd(added) = &r.data else {
        panic!("{:?}", r.data)
    };
    let u = added[0].1;
    s.ok(
        Cmd::BranchCreate {
            name: "x".into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(u),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }]),
        orch_on("lane/x"),
    );
    s.ok(tx(vec![task("later", "a later task")]), orch_on("main"));
    (s, x, u)
}

/// R-87 item 1, option (A) ([F04 §5.7]; [F19] `id_space_exhausted`, "nothing was written"; [F12 §9.6]: the clean sync
/// and the merge are one group): `merge lane/x --into main --base X`, whose step-0 sync lands clean while the merge then
/// needs a new `#N`, is refused with exit 7 at `next_id` = 2^32 − 1 and writes nothing: no sync on `lane/x`, no merge on
/// `main`, no staging ref, `next_id` and `commit_seq` unchanged. At a lower `next_id` the sync lands on `lane/x` and the
/// merge re-keys U.
#[test]
fn a_based_merge_into_main_that_needs_the_last_node_id_writes_no_sync() {
    let (mut s, x, n) = based_rekey_lanes();
    let src_tip = s.st.dag.live("lane/x").and_then(|r| r.tip);
    let r = s.ok(
        merge_cmd("lane/x", "main", None, Some(format!("s{x}"))),
        orch(),
    );
    let Data::Merge(d) = &r.data else {
        panic!("{:?}", r.data)
    };
    assert!(d.sync.is_some(), "step 0 ran");
    assert_ne!(
        s.st.dag.live("lane/x").and_then(|r| r.tip),
        src_tip,
        "the sync landed on lane/x"
    );
    let u = s.st.alloc.uids[&n];
    let u2 = crate::r4::uid::uid_file("project", "docs/f.md", Some(u));
    assert!(s.st.alloc.uidx.contains_key(&u2), "LC-003 re-keyed U");
    let (mut s, x, _) = based_rekey_lanes();
    s.st.next_id = u32::MAX;
    let before = written(&s);
    let r = s.refused(
        merge_cmd("lane/x", "main", None, Some(format!("s{x}"))),
        orch(),
        "id_space_exhausted",
    );
    assert_eq!(r.exit, 7);
    assert_eq!(written(&s), before, "nothing was written");
    for g in ["merge/lane/x/from/main", "merge/main/from/lane/x"] {
        assert!(s.st.dag.live(g).is_none(), "{g}");
    }
}

/// [`past_successor_lanes`] with two more files registered on `main` before the lanes fork, F = `docs/p.md` (#5) and
/// G = `docs/q.md` (#6), so U is #7 and the re-created file #8; `lane/x` adds `U duplicate_of F` and `lane/y` adds
/// `F duplicate_of G`. The merge of `lane/y` into `lane/x` moves U's edge to uid′ (RK-006).
fn staged_successor_lanes() -> S {
    let mut s = bound();
    s.ok(
        env_tree(vec![
            w(
                "docs/p.md",
                "pee
",
            ),
            w(
                "docs/q.md",
                "queue
",
            ),
            w(
                "docs/f.md",
                "eff
",
            ),
        ]),
        Ctx::default(),
    );
    s.ok(
        Cmd::WorktreeBind {
            dir: TREE.into(),
            ref_: "main".into(),
            replace: true,
        },
        orch(),
    );
    let r = s.ok(
        Cmd::FileAdd {
            paths: vec!["docs/p.md".into(), "docs/q.md".into()],
            kind: None,
            root: None,
        },
        Ctx {
            branch: Some("main".into()),
            no_dedupe: true,
            ..in_tree()
        },
    );
    let Data::FileAdd(added) = &r.data else {
        panic!("{:?}", r.data)
    };
    assert_eq!(
        added.iter().map(|f| f.1).collect::<Vec<_>>(),
        vec![Nid(5), Nid(6)]
    );
    for l in ["x", "y"] {
        s.ok(
            Cmd::BranchCreate {
                name: l.into(),
                from: Some("main".into()),
                kind: None,
            },
            orch(),
        );
    }
    bind_lane(&mut s, "x", true);
    assert_eq!(add_on(&mut s, "x", &["docs/f.md"]), vec![Nid(7)]);
    s.ok(
        tx(vec![super::link(7, "duplicate_of", 5)]),
        orch_on("lane/x"),
    );
    bind_lane(&mut s, "y", true);
    assert_eq!(add_on(&mut s, "y", &["docs/f.md"]), vec![Nid(7)]);
    s.ok(
        Cmd::FileRm {
            paths: vec!["docs/f.md".into()],
            reason: None,
            replaced_by: None,
            trash: false,
            recursive: false,
            yes: true,
        },
        on_lane("y"),
    );
    s.ok(
        env_tree(vec![w(
            "docs/f.md",
            "new eff
",
        )]),
        Ctx::default(),
    );
    assert_eq!(add_on(&mut s, "y", &["docs/f.md"]), vec![Nid(8)]);
    s.ok(
        tx(vec![super::link(5, "duplicate_of", 6)]),
        orch_on("lane/y"),
    );
    s
}

/// Whether a reply text names a provisional `#N` ([API §9.6] item 2: never a placeholder such as `#4294967295`).
fn placeholder(text: &str) -> bool {
    text.contains("#4294967")
}

/// W3D-SF-5 ([API §9.6] item 2; [RULES/link-merge-rules] RK-008): every `#N` a merge-family reply reports is the `#N`
/// the node lands with. The merge of [`past_successor_lanes`] lands uid′ as `#L`, L the `next_id` read before it, and
/// its `conflicts` name `#L.observation`. In [`staged_successor_lanes`] the re-keyed edge `uid′ duplicate_of F` heads a
/// chain of two (V07, `Cardinality`), so the merge stages: the staged reply's violation key, `description` and
/// `suggested` name `#L`, and so do the staged commit's stored `Violation` op's ([F06 §7.7]; R-85 ruling 5).
#[test]
fn a_re_keying_merge_reports_landing_ids_landed_and_staged() {
    let mut s = past_successor_lanes();
    let l = s.st.next_id;
    let d = merge_lanes(&mut s, "y", "x");
    assert_eq!(d.outcome, "landed");
    let mut keys: Vec<String> = d.conflicts.iter().map(|(k, _)| k.clone()).collect();
    keys.sort();
    let mut want = vec!["#6.observation".to_string(), format!("#{l}.observation")];
    want.sort();
    assert_eq!(keys, want);
    assert_eq!(s.st.alloc.uidx[&past_successor_uid(&s)], Nid(l));
    let mut s = staged_successor_lanes();
    let l = s.st.next_id;
    let r = s.run(merge_cmd("lane/y", "lane/x", None, None), orch());
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let Data::Merge(d) = &r.data else {
        panic!("{:?}", r.data)
    };
    let ln = format!("#{l}");
    assert!(
        d.conflicts
            .iter()
            .any(|(k, _)| *k == format!("{ln}.observation")),
        "{:?}",
        d.conflicts
    );
    let v: Vec<_> = d
        .violations
        .iter()
        .filter(|v| v.class == "Cardinality")
        .collect();
    assert_eq!(v.len(), 1, "{:?}", d.violations);
    let v = v[0];
    assert_eq!(v.key, format!("edge:{ln}:duplicate_of:#5"));
    assert!(v.description.contains(&ln), "{}", v.description);
    assert!(v.suggested.contains(&ln), "{}", v.suggested);
    let all = format!("{:?} {:?} {:?}", d.conflicts, d.violations, r.error);
    assert!(!placeholder(&all), "{all}");
    let g = s.st.dag.live("merge/lane/x/from/lane/y").expect("staged");
    let c = &s.st.dag.commits[&g.tip.expect("a staged commit")];
    let op = c
        .violations
        .iter()
        .find(|v| v.class == "Cardinality")
        .expect("the stored Violation op");
    assert!(matches!(&op.key, Some(Key::Node(n, Aspect::Edge(_))) if *n == Nid(l)));
    assert!(op.description.contains(&ln), "{}", op.description);
    assert!(op.suggested.contains(&ln), "{}", op.suggested);
    assert!(!placeholder(&format!("{:?}", c.violations)));
}

/// [`sync_rekey_lanes`] over `docs/a.md`, after which `main` registers the re-created file again (#6, the uid derived
/// from U, F08 §11.2): a `sync` of `lane/x` re-keys U past it (RK-004) to one new uid′, and both live files at
/// `docs/a.md` hold a `PathClaim` conflict value (PC-001, PC-002).
fn sync_past_successor_lanes() -> S {
    let mut s = sync_rekey_lanes(&["docs/a.md"]);
    s.ok(env_tree(vec![w("docs/a.md", "new a\n")]), Ctx::default());
    let r = s.ok(
        Cmd::FileAdd {
            paths: vec!["docs/a.md".into()],
            kind: None,
            root: None,
        },
        Ctx {
            branch: Some("main".into()),
            no_dedupe: true,
            ..in_tree()
        },
    );
    let Data::FileAdd(added) = &r.data else {
        panic!("{:?}", r.data)
    };
    assert_eq!(added[0].1, Nid(6));
    s
}

/// A `sync` of `lane/x`, a `--check` preview when `check`, run under `dry` when `dry`.
fn sync_x(s: &mut S, check: bool, dry: bool) -> crate::api::Reply {
    s.run(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check,
        },
        Ctx {
            no_dedupe: true,
            dry,
            ..orch_on("lane/x")
        },
    )
}

/// W3D-SF-5, R-87 item 5 ([API §9.6] item 2): a preview or a dry run allocates nothing and reports, for the k-th new uid
/// in ascending uid order, `HEAD.next_id` + k − 1. `sync --check` and a dry `sync` of [`sync_past_successor_lanes`],
/// which bring one new uid, name it `#<next_id>` in `conflicts` and in `affected`, name no placeholder, and leave
/// `next_id` and every tip as they were.
#[test]
fn a_checked_or_dry_sync_reports_next_id_for_a_new_uid() {
    for (check, dry) in [(true, false), (false, true)] {
        let mut s = sync_past_successor_lanes();
        let next = s.st.next_id;
        let before = written(&s);
        let r = sync_x(&mut s, check, dry);
        assert!(
            matches!(r.outcome, Outcome::Ok | Outcome::Dry),
            "{:?}",
            r.error
        );
        let Data::Merge(d) = &r.data else {
            panic!("{:?}", r.data)
        };
        assert!(
            d.conflicts
                .iter()
                .any(|(k, _)| *k == format!("#{next}.observation")),
            "{check} {dry}: {:?}",
            d.conflicts
        );
        assert!(d.affected.contains(&Nid(next)), "{:?}", d.affected);
        let all = format!("{:?} {:?} {:?}", d.conflicts, d.violations, d.hints);
        assert!(!placeholder(&all), "{all}");
        assert!(
            d.affected.iter().all(|n| n.0 < u32::MAX - 16),
            "{:?}",
            d.affected
        );
        assert_eq!(written(&s), before, "a preview writes nothing");
    }
}

/// W3D-SF-6 for a preview (critique I-2; [API §9.6], "the would-be result"; [F04 §5.7]): at `next_id` = 2^32 − 1,
/// `sync --check` and a dry `sync` that would need one new `#N` return the refusal the landing would, exit 7
/// `id_space_exhausted`, and leave every tip and `next_id` as they were.
#[test]
fn a_checked_or_dry_sync_at_the_last_node_id_is_refused() {
    for (check, dry) in [(true, false), (false, true)] {
        let mut s = sync_past_successor_lanes();
        s.st.next_id = u32::MAX;
        let before = written(&s);
        let r = sync_x(&mut s, check, dry);
        assert_eq!(r.outcome, Outcome::Refused, "{check} {dry}");
        assert_eq!(
            r.error.as_ref().map(|e| (e.code.as_str(), e.exit)),
            Some(("id_space_exhausted", 7))
        );
        assert_eq!(written(&s), before);
    }
}

/// W3D-SF-5, R-87 item 5 ([API §9.6] item 2): a dry cherry-pick reports a new uid as `#<next_id>`. `lane/y` registers
/// `docs/f.md` (U, commit C), removes it and registers it again (#6, the uid derived from U). A dry `cherry-pick C
/// --onto lane/y` re-keys U past #6 (LC-003 over b = parent(C), o = `lane/y`, t = state(C); RK-004): its `conflicts`
/// name `#<next_id>.observation` and no placeholder, and nothing is written.
#[test]
fn a_dry_cherry_pick_reports_next_id_for_a_new_uid() {
    let mut s = bound();
    s.ok(env_tree(vec![w("docs/f.md", "eff\n")]), Ctx::default());
    s.ok(
        Cmd::BranchCreate {
            name: "y".into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    bind_lane(&mut s, "y", false);
    assert_eq!(add_on(&mut s, "y", &["docs/f.md"]), vec![Nid(5)]);
    let c = s.st.dag.live("lane/y").and_then(|r| r.tip).expect("C");
    s.ok(
        Cmd::FileRm {
            paths: vec!["docs/f.md".into()],
            reason: None,
            replaced_by: None,
            trash: false,
            recursive: false,
            yes: true,
        },
        on_lane("y"),
    );
    s.ok(env_tree(vec![w("docs/f.md", "new eff\n")]), Ctx::default());
    assert_eq!(add_on(&mut s, "y", &["docs/f.md"]), vec![Nid(6)]);
    let next = s.st.next_id;
    let before = written(&s);
    let r = s.run(
        Cmd::CherryPick {
            commit: format!("s{c}"),
            onto: Some("lane/y".into()),
            message: String::new(),
        },
        Ctx {
            dry: true,
            ..orch()
        },
    );
    assert_eq!(r.outcome, Outcome::Dry, "{:?}", r.error);
    let Data::Merge(d) = &r.data else {
        panic!("{:?}", r.data)
    };
    assert!(
        d.conflicts
            .iter()
            .any(|(k, _)| *k == format!("#{next}.observation")),
        "{:?}",
        d.conflicts
    );
    let all = format!("{:?} {:?} {:?}", d.conflicts, d.violations, d.hints);
    assert!(!placeholder(&all), "{all}");
    assert_eq!(written(&s), before, "a dry run writes nothing");
}

/// A `LinkFile` of #2 to `specs` in the tree, under `dry` when `dry`.
fn link_specs(s: &mut S, specs: &[&str], dry: bool) -> Reply {
    s.run(
        Cmd::LinkFile {
            node: Target::Id(Nid(2)),
            specs: specs.iter().map(|x| x.to_string()).collect(),
            watch: None,
            planned: false,
            quote: None,
            end: None,
        },
        Ctx { dry, ..in_tree() },
    )
}

/// W3D-SF-6 ([F04 §5.7]; [F19] `id_space_exhausted`): the last anchor handle a write may allocate is `a4294967294`
/// (2^32 − 2). At `next_anchor` = 2^32 − 1 a `LinkFile` that creates one anchor is refused with exit 7, a dry one too,
/// and nothing is written; at 2^32 − 2 one new anchor takes `a4294967294`, and two are refused.
#[test]
fn an_anchor_that_needs_the_last_handle_is_refused() {
    let last = u64::from(u32::MAX);
    for dry in [false, true] {
        let mut s = bound();
        bind(&mut s);
        s.st.next_anchor = last;
        let before = written(&s);
        let r = link_specs(&mut s, &["docs/api.md:3"], dry);
        assert_eq!(r.outcome, Outcome::Refused, "dry {dry}");
        assert_eq!(
            r.error.as_ref().map(|e| (e.code.as_str(), e.exit)),
            Some(("id_space_exhausted", 7))
        );
        assert_eq!(written(&s), before);
        assert_eq!(s.st.next_anchor, last);
        assert!(s.st.files.anchors.is_empty());
    }
    let mut s = bound();
    bind(&mut s);
    s.st.next_anchor = last - 1;
    let r = link_specs(&mut s, &["docs/api.md:3"], false);
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(row(&r, "anchor"), "a4294967294", "the last handle");
    assert_eq!(s.st.next_anchor, last);
    let mut s = bound();
    bind(&mut s);
    s.st.next_anchor = last - 1;
    let before = written(&s);
    let r = link_specs(&mut s, &["docs/api.md:3", "docs/api.md:5"], false);
    assert_eq!(
        r.error.as_ref().map(|e| (e.code.as_str(), e.exit)),
        Some(("id_space_exhausted", 7))
    );
    assert_eq!(written(&s), before);
    assert_eq!(s.st.next_anchor, last - 1);
}

/// R-52 SF-7 with R-83 ([RULES/link-merge-rules] RK-005; [API §15.4]): uid′'s creating commit is the merge that
/// re-keys it, so on `lane/x`, whose first-parent chain holds that merge, LQ's `created` of uid′ reads the merge
/// (`Dag::local_seqs_all`, the newest first-parent-chain commit that takes the existence from absent).
#[test]
fn a_re_keyed_uids_created_is_the_re_keying_merge_on_the_chain() {
    let mut s = past_successor_lanes();
    let d = merge_lanes(&mut s, "y", "x");
    assert_eq!(d.outcome, "landed");
    let n2 = s.st.alloc.uidx[&past_successor_uid(&s)];
    let tip = s.st.dag.live("lane/x").and_then(|x| x.tip);
    assert_eq!(
        s.st.dag.local_seqs_all(tip).get(&n2).map(|t| t.1),
        tip,
        "API §15.4: the re-keying merge on the chain"
    );
}

/// [RULES/link-merge-rules] RK-004/RK-005 and [F08 §4]: re-keying a registered artifact keeps its original creator.
/// A developer registers U on `lane/x`. On `lane/y` the orchestrator registers U, removes it and registers its
/// successor. The orchestrator's merge re-keys `lane/x`'s U to uid′, which keeps the developer as its creator.
#[test]
fn a_re_keyed_uid_keeps_its_predecessors_creator() {
    use crate::state::Creator;

    let mut s = bound();
    s.ok(env_tree(vec![w("docs/f.md", "eff\n")]), Ctx::default());
    for l in ["x", "y"] {
        s.ok(
            Cmd::BranchCreate {
                name: l.into(),
                from: Some("main".into()),
                kind: None,
            },
            orch(),
        );
    }
    bind_lane(&mut s, "x", false);
    let grant = s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(2))],
            next: false,
            scope: None,
            role: Some("developer".into()),
            agent: Some("file-author".into()),
            ttl: None,
            start: false,
            run: None,
            session: false,
        },
        on_lane("x"),
    );
    let developer = Ctx {
        branch: Some("lane/x".into()),
        lease: Some(row(&grant, "lease").into()),
        tree: Some(TREE.into()),
        no_dedupe: true,
        ..Ctx::default()
    };
    let caller = s.st.resolve(&developer, false).unwrap();
    assert_eq!(
        (
            caller.branch.as_str(),
            caller.actor.as_str(),
            caller.role.as_str()
        ),
        ("lane/x", "file-author", "developer")
    );
    let tree =
        s.st.tree_ctx(&caller, &developer)
            .expect("the capture tree exists");
    assert!(
        tree.writer,
        "the developer captures in the lane's writer tree"
    );
    let registered = s.ok(
        Cmd::FileAdd {
            paths: vec!["docs/f.md".into()],
            kind: Some("impl".into()),
            root: None,
        },
        developer,
    );
    assert_eq!(registered.outcome, Outcome::Ok);
    let Data::FileAdd(files) = &registered.data else {
        panic!("expected a FileAdd result");
    };
    let [(path, predecessor, true)] = files.as_slice() else {
        panic!("FileAdd must create one predecessor: {files:?}");
    };
    assert_eq!(
        (path.root.as_str(), path.text.as_str()),
        ("project", "docs/f.md")
    );
    let predecessor = *predecessor;
    assert_eq!(predecessor, Nid(5));
    let created = registered
        .commit
        .expect("FileAdd committed the predecessor");
    assert_eq!(registered.rev_new, Some(created));
    assert_eq!(s.st.dag.live("lane/x").unwrap().tip, Some(created));
    let capture = &s.st.dag.commits[&created];
    let creator = Creator {
        actor: "file-author".into(),
        role: "developer".into(),
    };
    assert_eq!(
        (&capture.actor, &capture.role),
        (&creator.actor, &creator.role)
    );
    let source = state_of(&s, "lane/x");
    let original = source.live(predecessor).unwrap();
    assert_eq!(original.text("artifact_kind"), Some("impl"));
    assert_eq!(original.creator, creator);
    let original_alloc = (original.uid, creator.clone(), "lane/x".into(), created);
    assert_eq!(s.st.alloc.rows[&predecessor], original_alloc);

    bind_lane(&mut s, "y", true);
    assert_eq!(add_on(&mut s, "y", &["docs/f.md"]), vec![predecessor]);
    s.ok(
        Cmd::FileRm {
            paths: vec!["docs/f.md".into()],
            reason: None,
            replaced_by: None,
            trash: false,
            recursive: false,
            yes: true,
        },
        on_lane("y"),
    );
    s.ok(env_tree(vec![w("docs/f.md", "new eff\n")]), Ctx::default());
    assert_eq!(add_on(&mut s, "y", &["docs/f.md"]), vec![Nid(6)]);
    let source_tip = s.st.dag.live("lane/y").unwrap().tip.unwrap();
    let uid = past_successor_uid(&s);
    assert_ne!(uid, original.uid);
    assert!(!s.st.alloc.uidx.contains_key(&uid));
    let successor = Nid(s.st.next_id);
    let d = merge_lanes(&mut s, "y", "x");
    assert_eq!(d.outcome, "landed");
    let landed = s.st.dag.live("lane/x").unwrap().tip.unwrap();
    let commit = &s.st.dag.commits[&landed];
    assert_eq!(commit.kind, "merge");
    assert_eq!(commit.parents, [created, source_tip]);
    assert_eq!(
        (commit.actor.as_str(), commit.role.as_str()),
        ("orch", "orchestrator")
    );
    assert_eq!(s.st.alloc.rows[&predecessor], original_alloc);
    assert_eq!(s.st.alloc.uidx[&uid], successor);
    assert_eq!(s.st.alloc.uids[&successor], uid);
    let allocation = &s.st.alloc.rows[&successor];
    assert_eq!(allocation.1.role, creator.role, "fresh ALLOC creator role");
    assert_eq!(*allocation, (uid, creator.clone(), "lane/x".into(), landed));
    let cached = state_of(&s, "lane/x");
    let folded = s.st.dag.state_from_scratch(Some(landed), &s.st.alloc);
    for (view, label) in [(&*cached, "cached"), (&folded, "folded")] {
        let node = view.live(successor).expect("the re-keyed artifact is live");
        assert_eq!(node.uid, uid, "{label} successor uid");
        assert_eq!(node.creator, creator, "{label} successor creator");
        assert_eq!(
            node.fields.get("origin_pred"),
            Some(&Value::Ref(Nid(6))),
            "{label} successor origin"
        );
    }
}

/// `FileRm`'s mention test ([API §12.4] `impact.mentions`) reads a dropped body as no text ([F06 §8.1] DB-6; [F08
/// §10.4]): a node whose body names the removed path and whose title does not is listed before its body is dropped and
/// no longer after.
#[test]
fn file_rm_reads_a_dropped_body_as_no_text() {
    let mut s = bound();
    s.ok(env_tree(vec![w("docs/v2.md", API_TEXT)]), Ctx::default());
    bind(&mut s);
    let body = "the commands are in docs/api.md";
    s.ok(
        tx(vec![
            node("m", "task", &[("title", t("Read the chapter"))]),
            Stmt::Set {
                target: Target::Var("m".into()),
                fields: vec![],
                incr: vec![],
                body: Some(Some(body.into())),
                guard: None,
            },
        ]),
        orch(),
    );
    let m = *tip_state(&s)
        .nodes
        .iter()
        .find(|(_, x)| x.text("title") == Some("Read the chapter"))
        .unwrap()
        .0;
    let rm = Cmd::FileRm {
        paths: vec!["docs/api.md".into()],
        reason: Some("superseded".into()),
        replaced_by: Some("docs/v2.md".into()),
        trash: false,
        recursive: false,
        yes: false,
    };
    let mentions = |s: &S| -> Vec<Nid> {
        let mut c = S { st: s.st.clone() };
        let r = c.ok(rm.clone(), in_tree());
        assert_eq!(r.outcome, Outcome::Dry);
        let Data::Intent(d) = &r.data else {
            panic!("{:?}", r.data)
        };
        d.impact.as_ref().unwrap().mentions.clone()
    };
    assert_eq!(mentions(&s), vec![m], "the body names the path");
    let hash = crate::canon::body_hash(&crate::state::Body::Text(body.into()));
    s.ok(
        Cmd::BodyDrop {
            hashes: vec![crate::value::hex(&hash)],
            reason: "secret".into(),
            note: String::new(),
            by: Some("owner".into()),
        },
        in_tree(),
    );
    assert_eq!(
        mentions(&s),
        Vec::<Nid>::new(),
        "a dropped body has no text"
    );
}

const I14_PATH: &str = "artifact.txt";
const I14_BODY: &str = "artifact bytes\n";
const I14_T0: i64 = 1_790_000_000_000;

fn i14_clock(s: &mut S, offset: i64) {
    s.ok(
        Cmd::EnvClock(crate::clock::EnvClock {
            set_wall_ms: Some(I14_T0 + offset),
            ..Default::default()
        }),
        Ctx::default(),
    );
}

fn i14_ctx() -> Ctx {
    Ctx {
        no_dedupe: true,
        ..in_tree()
    }
}

fn i14_tree(s: &mut S, ctx: &Ctx, caps: Option<crate::r4::tree::VolumeCaps>, ops: Vec<TreeOp>) {
    s.ok(
        Cmd::EnvTree {
            tree: ctx.tree.clone().unwrap(),
            volume: None,
            caps,
            ops,
        },
        Ctx::default(),
    );
}

fn i14_fixture() -> S {
    let mut s = S::base();
    i14_tree(&mut s, &i14_ctx(), None, vec![w(I14_PATH, I14_BODY)]);
    bind(&mut s);
    s
}

fn i14_add(s: &mut S, ctx: &Ctx, path: &str, root: Option<&str>) -> (Nid, Option<u64>) {
    let r = s.ok(
        Cmd::FileAdd {
            paths: vec![path.into()],
            kind: None,
            root: root.map(str::to_string),
        },
        ctx.clone(),
    );
    let Data::FileAdd(files) = r.data else {
        panic!("{:?}", r.data)
    };
    (files[0].1, r.rev_new)
}

fn i14_open(s: &mut S, ctx: &Ctx, path: &str) -> (Nid, u64) {
    let r = s.ok(
        Cmd::RunOpen {
            name: "Synthetic run".into(),
            fields: vec![("expected_artifacts".into(), P::List(vec![t(path)]))],
        },
        ctx.clone(),
    );
    let Data::RunOpen(run, _) = r.data else {
        panic!("{:?}", r.data)
    };
    (run, r.rev_new.unwrap())
}

fn i14_manual(
    s: &mut S,
    ctx: &Ctx,
    path: Option<&str>,
    started: Option<i64>,
    imported: bool,
) -> Nid {
    let mut fields = vec![("title", t("Synthetic run"))];
    if let Some(path) = path {
        fields.push(("expected_artifacts", P::List(vec![t(path)])));
    }
    if let Some(started) = started {
        fields.push(("started", P::Int(started)));
    }
    let r = s.ok(tx(vec![node("run", "run", &fields)]), ctx.clone());
    if imported {
        let c = s.st.dag.commits.get_mut(&r.rev_new.unwrap()).unwrap();
        c.stmt_origin = "import";
        c.stmt_sym = None;
    }
    r.statements[0].targets[0]
}

fn i14_produced(s: &mut S, ctx: &Ctx, run: Nid, artifact: Nid) {
    s.ok(
        tx(vec![super::link(run.0, "produced", artifact.0)]),
        ctx.clone(),
    );
}

fn i14_green(run: Nid, started: Option<P>) -> Cmd {
    let mut fields = vec![("status", t("green"))];
    if let Some(started) = started {
        fields.push(("started", started));
    }
    tx(vec![set(run.0, &fields)])
}

fn i14_close_verb() -> Cmd {
    Cmd::RunClose {
        name: "Synthetic run".into(),
        outcome: "green".into(),
    }
}

fn i14_reject(s: &mut S, ctx: &Ctx, c: Cmd) {
    let branch = ctx.branch.as_deref().unwrap_or("main");
    let tip = s.st.dag.live(branch).unwrap().tip;
    let r = s.run(c, ctx.clone());
    assert_eq!(
        r.outcome,
        Outcome::Refused,
        "I14 expected refusal, got {:?}",
        r.data
    );
    let e = r.error.unwrap();
    assert_eq!((e.code.as_str(), e.exit), ("E404", 6), "{e:?}");
    assert!(e.detail.contains("(I14)"), "{e:?}");
    assert_eq!(s.st.dag.live(branch).unwrap().tip, tip);
}

fn i14_runtime<'a>(s: &'a S, ctx: &Ctx, artifact: Nid) -> &'a crate::r4::cascade::FileObs {
    &s.st.files.rt.fileobs[&(artifact.0, ctx.tree.clone().unwrap())]
}

fn i14_oid(algo: Algo) -> crate::value::Oid {
    crate::r4::text::oid(algo, I14_BODY.as_bytes())
}

fn i14_sync() -> Cmd {
    Cmd::LinksSync {
        scope: None,
        budget_ms: None,
        since: None,
        deep: false,
        all: true,
        force: false,
    }
}

fn i14_lane(s: &mut S, name: &str, replace: bool) -> Ctx {
    if s.st.dag.live("main").unwrap().tip.is_none() {
        s.ok(tx(vec![task("seed", "Synthetic seed")]), orch());
    }
    s.ok(
        Cmd::BranchCreate {
            name: name.into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    bind_lane(s, name, replace);
    on_lane(name)
}

fn i14_sha256(s: &mut S) {
    let head = format!("sha256:{}", "42".repeat(32));
    let Cmd::EnvGit {
        repo,
        commits,
        refs,
        heads,
        ..
    } = env_git(&head, &[], &[])
    else {
        unreachable!()
    };
    s.ok(
        Cmd::EnvGit {
            repo,
            algo: Some(Algo::Sha256),
            commits,
            refs,
            heads,
        },
        Ctx::default(),
    );
}

fn i14_named(s: &mut S) {
    i14_sha256(s);
    s.ok(
        Cmd::ConfigSet {
            key: "roots.readback".into(),
            value: TREE.into(),
            scope: crate::confcmd::FileScope::User,
        },
        Ctx::default(),
    );
}

fn i14_case_recent_metadata_without_readback() {
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    let (run, _) = i14_open(&mut s, &ctx, I14_PATH);
    i14_clock(&mut s, 1000);
    let (artifact, Some(seq)) = i14_add(&mut s, &ctx, I14_PATH, None) else {
        panic!("no create")
    };
    assert!(s.st.dag.commits[&seq].hlc >> 16 > I14_T0 as u64);
    i14_produced(&mut s, &ctx, run, artifact);
    assert!(
        s.st.files
            .rt
            .fileobs
            .remove(&(artifact.0, TREE.into()))
            .is_some()
    );
    i14_reject(&mut s, &ctx, i14_green(run, None));
}

fn i14_case_preopen_same_second_readback() {
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    i14_clock(&mut s, 100);
    let (artifact, _) = i14_add(&mut s, &ctx, I14_PATH, None);
    assert_eq!(
        i14_runtime(&s, &ctx, artifact).verified_at >> 16,
        I14_T0 as u64 + 100
    );
    i14_clock(&mut s, 500);
    let (run, open) = i14_open(&mut s, &ctx, I14_PATH);
    i14_produced(&mut s, &ctx, run, artifact);
    i14_reject(&mut s, &ctx, i14_close_verb());
    let opened = s.st.dag.commits[&open].hlc;
    assert_eq!(i14_add(&mut s, &ctx, I14_PATH, None), (artifact, None));
    let reread = i14_runtime(&s, &ctx, artifact).verified_at;
    assert_eq!(reread >> 16, opened >> 16);
    assert!(reread > opened);
    s.ok(i14_close_verb(), ctx);
}

fn i14_case_eligible_reader_readback() {
    let mut s = i14_fixture();
    let primary = i14_ctx();
    let (artifact, _) = i14_add(&mut s, &primary, I14_PATH, None);
    i14_clock(&mut s, 1000);
    let (run, _) = i14_open(&mut s, &primary, I14_PATH);
    i14_produced(&mut s, &primary, run, artifact);
    let reader = Ctx {
        tree: Some("C:/reader".into()),
        ..primary.clone()
    };
    i14_tree(&mut s, &reader, None, vec![w(I14_PATH, I14_BODY)]);
    i14_clock(&mut s, 2000);
    assert_eq!(i14_add(&mut s, &reader, I14_PATH, None), (artifact, None));
    i14_reject(&mut s, &primary, i14_green(run, None));
    s.ok(i14_green(run, None), reader);
}

fn i14_case_named_root_file_verb_oid() {
    let mut s = i14_fixture();
    i14_named(&mut s);
    let ctx = i14_ctx();
    let (run, _) = i14_open(&mut s, &ctx, I14_PATH);
    i14_clock(&mut s, 1000);
    let (artifact, _) = i14_add(&mut s, &ctx, I14_PATH, Some("readback"));
    let expected = i14_oid(Algo::Sha1);
    assert_eq!(
        tip_state(&s).live(artifact).unwrap().fields["oid"],
        Value::Oid(expected.clone())
    );
    assert_eq!(
        i14_runtime(&s, &ctx, artifact).last_oid,
        Some(expected),
        "named file verb typed OID"
    );
    i14_produced(&mut s, &ctx, run, artifact);
    s.ok(i14_green(run, None), ctx);
}

const IF4_ORDINARY_FIXTURE: &str = "../../fixtures/canonical/if4-ordinary-mtime-v1.cases";
const IF4_ORDINARY_FIXTURE_CAP: usize = 384;

#[derive(Clone, Copy)]
enum If4Action {
    Rename,
    RenameRewrite,
}

struct If4Arm<'a> {
    name: &'static str,
    action: If4Action,
    mtime_ns: i64,
    kind: &'a str,
    rebound_count: usize,
    rebound_from: &'a str,
    rebound_to: &'a str,
}

struct If4Fixture<'a> {
    from: &'a str,
    to: &'a str,
    body: String,
    seed_ms: i64,
    move_ms: i64,
    settle_ms: i64,
    arms: [If4Arm<'a>; 2],
    typed_changesets: &'a str,
    canonical_inputs: &'a str,
}

fn if4_read_fixture() -> Vec<u8> {
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::path::Path;

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(IF4_ORDINARY_FIXTURE);
    let file = File::open(&path).unwrap_or_else(|error| {
        let reason = if error.kind() == ErrorKind::NotFound {
            "IF4_ORDINARY_FIXTURE_OPEN_ABSENT"
        } else {
            "IF4_ORDINARY_FIXTURE_OPEN"
        };
        panic!(
            "{reason}: File::open {}: {:?}: {error}",
            path.display(),
            error.kind()
        );
    });
    let mut bytes = Vec::new();
    file.take((IF4_ORDINARY_FIXTURE_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("IF4_ORDINARY_FIXTURE_READ: {}: {error}", path.display()));
    bytes
}

fn if4_decimal(token: &str, width: usize) -> Option<i64> {
    if token.len() != width || token.starts_with('0') || !token.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    token.parse().ok()
}

fn if4_basename(token: &str) -> bool {
    (1..=32).contains(&token.len())
        && !matches!(token, "." | "..")
        && token.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

impl<'a> If4Fixture<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        if bytes.len() > IF4_ORDINARY_FIXTURE_CAP {
            return Err("input exceeds 384 bytes".into());
        }
        let bytes = bytes.strip_suffix(b"\n").ok_or("missing final LF")?;
        let lines: Vec<_> = bytes.split(|&b| b == b'\n').collect();
        let [
            version,
            movement,
            body,
            clock,
            arm_a,
            arm_b,
            first_a,
            first_b,
            typed,
            canonical,
        ] = lines.as_slice()
        else {
            return Err(format!("expected 10 records, got {}", lines.len()));
        };
        for (index, line) in lines.iter().enumerate() {
            if line.is_empty()
                || line.len() > 64
                || !line.iter().all(|b| (b' '..=b'~').contains(b))
                || line.starts_with(b" ")
                || line.ends_with(b" ")
                || line.windows(2).any(|pair| pair == b"  ")
            {
                return Err(format!("record {}: invalid framing", index + 1));
            }
        }
        let tokens = |line: &'a [u8]| {
            std::str::from_utf8(line)
                .expect("checked printable ASCII")
                .split(' ')
                .collect::<Vec<_>>()
        };
        if *version != b"if4-ordinary-mtime-v1" {
            return Err("record 1: expected if4-ordinary-mtime-v1".into());
        }
        let movement = tokens(movement);
        let ["move", from, to] = movement.as_slice() else {
            return Err("record 2: expected move with two basenames".into());
        };
        if from == to || !if4_basename(from) || !if4_basename(to) {
            return Err("record 2: invalid or repeated basename".into());
        }
        let body = tokens(body);
        let ["body", body] = body.as_slice() else {
            return Err("record 3: expected body with one token".into());
        };
        if !(1..=32).contains(&body.len())
            || !body
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
        {
            return Err("record 3: invalid body token".into());
        }
        let clock = tokens(clock);
        let ["clock", seed, movement, settle] = clock.as_slice() else {
            return Err("record 4: expected clock with three samples".into());
        };
        let wall = |token| {
            if4_decimal(token, 13)
                .filter(|&ms| ms <= (u64::MAX >> 16) as i64 && ms.checked_mul(1_000_000).is_some())
        };
        let [Some(seed_ms), Some(move_ms), Some(settle_ms)] =
            [wall(seed), wall(movement), wall(settle)]
        else {
            return Err("record 4: invalid clock sample".into());
        };
        if !(seed_ms < move_ms && move_ms < settle_ms) {
            return Err("record 4: clock samples must increase strictly".into());
        }

        let arm = |name, index, line: &'a [u8], first: &'a [u8]| {
            let arm_record = tokens(line);
            let (action, mtime) = match (name, arm_record.as_slice()) {
                ("A", ["arm", "A", "rename", mtime]) => (If4Action::Rename, *mtime),
                ("B", ["arm", "B", "rename-rewrite", mtime]) => (If4Action::RenameRewrite, *mtime),
                _ => return Err(format!("record {index}: invalid arm {name}")),
            };
            let mtime_ns = if4_decimal(mtime, 19)
                .ok_or_else(|| format!("record {index}: invalid arm {name} mtime"))?;
            let first_record = tokens(first);
            let [
                "first",
                first_arm,
                kind @ "ordinary",
                count,
                rebound_from,
                rebound_to,
            ] = first_record.as_slice()
            else {
                return Err(format!(
                    "record {}: invalid first settle for arm {name}",
                    index + 2
                ));
            };
            if *first_arm != name || !if4_basename(rebound_from) || !if4_basename(rebound_to) {
                return Err(format!(
                    "record {}: invalid first settle arm or path for {name}",
                    index + 2
                ));
            }
            let rebound_count = match *count {
                "0" => 0,
                "1" => 1,
                _ => {
                    return Err(format!(
                        "record {}: invalid first settle count for arm {name}",
                        index + 2
                    ));
                }
            };
            Ok(If4Arm {
                name,
                action,
                mtime_ns,
                kind,
                rebound_count,
                rebound_from,
                rebound_to,
            })
        };
        let relation = |line: &'a [u8], record, index| {
            let fields = tokens(line);
            match fields.as_slice() {
                [key, relation @ ("equal" | "different")] if *key == record => Ok(*relation),
                _ => Err(format!("record {index}: invalid {record} relation")),
            }
        };
        Ok(Self {
            from,
            to,
            body: format!("{body}\n"),
            seed_ms,
            move_ms,
            settle_ms,
            arms: [arm("A", 5, arm_a, first_a)?, arm("B", 6, arm_b, first_b)?],
            typed_changesets: relation(typed, "typed-changesets", 9)?,
            canonical_inputs: relation(canonical, "canonical-inputs", 10)?,
        })
    }
}

struct If4PreparedArm {
    store: S,
    ctx: Ctx,
    artifact: Nid,
    artifact_uid: Uid,
    run: Nid,
    parent: u64,
    stat: Stat,
    observed_oid: crate::value::Oid,
    bootstrap: crate::clock::Hlc,
}

struct I14SettleEvidence {
    pre_hlc: crate::clock::Hlc,
    header: Header,
    changeset: Changeset,
    canonical_input: Vec<u8>,
}

fn if4_set_wall(s: &mut S, wall_ms: i64) {
    let hlc = s.st.hlc;
    let reply = s.ok(
        Cmd::EnvClock(crate::clock::EnvClock {
            set_wall_ms: Some(wall_ms),
            ..Default::default()
        }),
        Ctx::default(),
    );
    let Data::Clock(applied_ms, ..) = reply.data else {
        panic!("EnvClock omitted its measured wall: {:?}", reply.data);
    };
    assert_eq!(applied_ms, wall_ms);
    assert_eq!(s.st.env.wall_ms, wall_ms);
    assert_eq!(s.st.hlc, hlc, "EnvClock changed HLC counters");
}

fn if4_prepare_arm(fixture: &If4Fixture<'_>, arm: &If4Arm<'_>) -> If4PreparedArm {
    let mut s = S::base();
    let bootstrap_wall = s.st.env.wall_ms;
    let bootstrap = s.st.hlc;
    assert!(bootstrap.seq >= (bootstrap_wall as u64) << 16);
    let ctx = i14_ctx();
    i14_tree(&mut s, &ctx, None, vec![]);
    let tree = &s.st.files.fs.trees[TREE];
    assert_eq!(tree.stat(fixture.from), StatOut::Absent);
    assert_eq!(tree.stat(fixture.to), StatOut::Absent);

    if4_set_wall(&mut s, fixture.seed_ms);
    i14_tree(&mut s, &ctx, None, vec![w(fixture.from, &fixture.body)]);
    let tree = &s.st.files.fs.trees[TREE];
    let StatOut::Present(seed) = tree.stat(fixture.from) else {
        panic!("arm {}: seed file missing", arm.name);
    };
    assert_eq!(seed.disk_path, fixture.from);
    assert_eq!(tree.read(&seed.disk_path), Ok(fixture.body.as_bytes()));
    assert_eq!(seed.mtime_ns, fixture.seed_ms * 1_000_000);
    assert_eq!(seed.btime_ns, fixture.seed_ms * 1_000_000);
    assert_eq!(tree.stat(fixture.to), StatOut::Absent);

    bind(&mut s);
    i14_named(&mut s);
    let ctx = i14_lane(&mut s, "readback", true);
    let lane = ctx.branch.as_deref().unwrap();
    let before_add = s.st.dag.live(lane).unwrap().tip;
    assert_eq!(s.st.env.wall_ms, fixture.seed_ms);
    let added = s.ok(
        Cmd::FileAdd {
            paths: vec![fixture.from.into()],
            kind: None,
            root: Some("readback".into()),
        },
        ctx.clone(),
    );
    assert_eq!(added.outcome, Outcome::Ok);
    let Data::FileAdd(files) = added.data else {
        panic!("arm {}: FileAdd omitted its result", arm.name);
    };
    let [(path, artifact, true)] = files.as_slice() else {
        panic!(
            "arm {}: expected one created artifact, got {files:?}",
            arm.name
        );
    };
    let artifact = *artifact;
    assert_eq!(
        (path.root.as_str(), path.text.as_str()),
        ("readback", fixture.from)
    );
    let added_tip = added.rev_new.expect("FileAdd did not land");
    assert_ne!(Some(added_tip), before_add);
    assert_eq!(added.rev, before_add);
    assert_eq!(added.commit, Some(added_tip));
    assert_eq!(s.st.dag.live(lane).unwrap().tip, Some(added_tip));
    let registered = s.st.dag.state_at(Some(added_tip), &s.st.alloc);
    let artifact_node = registered.live(artifact).expect("registered artifact");
    let artifact_uid = artifact_node.uid;
    let (run, _) = i14_open(&mut s, &ctx, fixture.to);
    i14_produced(&mut s, &ctx, run, artifact);

    if4_set_wall(&mut s, fixture.move_ms);
    let before = i14_runtime(&s, &ctx, artifact).mtime_ns;
    let mut ops = vec![mv(fixture.from, fixture.to)];
    if matches!(arm.action, If4Action::RenameRewrite) {
        ops.push(w(fixture.to, &fixture.body));
    }
    i14_tree(&mut s, &ctx, None, ops);
    let tree = &s.st.files.fs.trees[TREE];
    assert_eq!(tree.stat(fixture.from), StatOut::Absent);
    let StatOut::Present(stat) = tree.stat(fixture.to) else {
        panic!("arm {}: renamed file missing", arm.name);
    };
    assert_eq!(stat.disk_path, fixture.to);
    let observed = tree.read(&stat.disk_path).expect("read destination bytes");
    assert_eq!(observed, fixture.body.as_bytes());
    assert!(
        i14_runtime(&s, &ctx, artifact)
            .file_id
            .as_ref()
            .unwrap()
            .same(&stat.id)
    );
    assert_eq!(
        stat.mtime_ns, arm.mtime_ns,
        "IF4_ORDINARY_DESTINATION_MTIME: arm {}",
        arm.name
    );
    match arm.action {
        If4Action::Rename => assert_eq!(before, stat.mtime_ns),
        If4Action::RenameRewrite => assert!(stat.mtime_ns > before),
    }
    let observed_oid = crate::r4::text::oid(Algo::Sha1, observed);
    assert_eq!(
        artifact_node.fields["oid"],
        Value::Oid(observed_oid.clone())
    );
    assert_eq!(
        artifact_node.fields["bytes"],
        Value::Int(observed.len() as i64)
    );
    let parent = s.st.dag.live(lane).unwrap().tip.expect("lane parent");
    If4PreparedArm {
        store: s,
        ctx,
        artifact,
        artifact_uid,
        run,
        parent,
        stat: *stat,
        observed_oid,
        bootstrap,
    }
}

/// Split the members of a canonical JSON array or object without losing nested or quoted commas.
fn if4_json_members(text: &str, open: char, close: char) -> Option<Vec<&str>> {
    let inner = text.strip_prefix(open)?.strip_suffix(close)?;
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut members = Vec::new();
    let mut ends = Vec::new();
    let (mut quoted, mut escaped) = (false, false);
    let mut start = 0;
    for (index, byte) in inner.bytes().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else {
                match byte {
                    b'\\' => escaped = true,
                    b'"' => quoted = false,
                    _ => (),
                }
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'[' => ends.push(b']'),
            b'{' => ends.push(b'}'),
            b']' | b'}' if ends.pop() != Some(byte) => return None,
            b',' if ends.is_empty() => {
                let member = inner[start..index].trim();
                if member.is_empty() {
                    return None;
                }
                members.push(member);
                start = index + 1;
            }
            _ => (),
        }
    }
    let last = inner[start..].trim();
    if quoted || !ends.is_empty() || last.is_empty() {
        return None;
    }
    members.push(last);
    Some(members)
}

fn if4_json_string(text: &str) -> bool {
    let Some(inner) = text.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return false;
    };
    let mut bytes = inner.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            0..=31 | b'"' => return false,
            b'\\' => match bytes.next() {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => (),
                Some(b'u')
                    if (0..4).all(|_| bytes.next().is_some_and(|b| b.is_ascii_hexdigit())) => {}
                _ => return false,
            },
            _ => (),
        }
    }
    true
}

fn if4_check_rebound(reply: &Reply, arm: &If4Arm<'_>, artifact: Nid) {
    let [yield_] = reply.yields.as_slice() else {
        panic!("arm {}: expected the sole tx.links_sync yield", arm.name);
    };
    assert_eq!(yield_.proc, "tx.links_sync");
    assert_eq!(yield_.rows.len(), 1);
    let rows = if4_json_members(row(reply, "rebound"), '[', ']')
        .unwrap_or_else(|| panic!("arm {}: invalid rebound array", arm.name));
    assert_eq!(
        rows.len(),
        arm.rebound_count,
        "IF4_ORDINARY_REBOUND_COUNT: arm {} expected {} actual {}",
        arm.name,
        arm.rebound_count,
        rows.len(),
    );
    let [rebound] = rows.as_slice() else {
        panic!("arm {}: expected exactly one rebound", arm.name);
    };
    let members = if4_json_members(rebound, '{', '}').expect("invalid rebound object");
    let mut fields = BTreeMap::new();
    for member in members {
        let (key, value) = member.split_once(':').expect("invalid rebound member");
        assert!(
            if4_json_string(value),
            "invalid rebound member value: {member}"
        );
        assert!(
            fields.insert(key, value).is_none(),
            "duplicate rebound member: {key}"
        );
    }
    assert_eq!(fields.len(), 4);
    assert_eq!(fields["\"file\""], format!("\"{artifact}\""));
    assert_eq!(
        fields["\"from\""],
        format!("\"readback:{}\"", arm.rebound_from)
    );
    assert_eq!(fields["\"to\""], format!("\"readback:{}\"", arm.rebound_to));
    assert!(fields.contains_key("\"evidence\""));
}

fn if4_first_settle(
    prepared: If4PreparedArm,
    fixture: &If4Fixture<'_>,
    arm: &If4Arm<'_>,
) -> I14SettleEvidence {
    let If4PreparedArm {
        store: mut s,
        ctx,
        artifact,
        artifact_uid,
        run,
        parent,
        stat,
        observed_oid,
        bootstrap,
    } = prepared;
    let lane = ctx.branch.as_deref().unwrap();
    let commit_count = s.st.dag.commits.len();
    assert_eq!(s.st.dag.live(lane).unwrap().tip, Some(parent));
    assert!(ctx.key.is_none());
    if4_set_wall(&mut s, fixture.settle_ms);
    assert_eq!(s.st.env.wall_ms, fixture.settle_ms);
    let pre_hlc = s.st.hlc;
    assert!(pre_hlc.seq >= bootstrap.seq);
    let reply = s.ok(i14_sync(), ctx.clone());
    assert_eq!(s.st.env.wall_ms, fixture.settle_ms);
    assert_eq!(reply.outcome, Outcome::Ok);
    if4_check_rebound(&reply, arm, artifact);

    let seq = reply.rev_new.expect("named settle did not land");
    assert_ne!(seq, parent);
    assert_eq!(s.st.dag.commits.len(), commit_count + 1);
    assert_eq!(s.st.dag.live(lane).unwrap().tip, Some(seq));
    assert_eq!(reply.rev, Some(parent));
    assert_eq!(reply.commit, Some(seq));
    assert_eq!(row(&reply, "commit"), format!("s{seq}"));
    let commit = &s.st.dag.commits[&seq];
    assert_eq!(commit.parents, [parent]);
    assert_eq!(commit.provenance, Provenance::Local);
    assert_eq!(commit.kind, arm.kind);
    assert_eq!(commit.stmt_sym.as_deref(), Some("tx.links_sync"));
    assert!(
        commit
            .changeset
            .contains_key(&Key::Node(artifact, Aspect::Observation)),
        "settle landed an artifact observation"
    );

    let state = s.st.dag.state_at(Some(seq), &s.st.alloc);
    let file = state.live(artifact).expect("landed artifact");
    assert_eq!(file.uid, artifact_uid);
    assert!(
        matches!(&file.fields["path"], Value::Path(path) if path.root == "readback" && path.text == fixture.to)
    );
    let expected = crate::r4::text::oid(Algo::Sha1, fixture.body.as_bytes());
    assert_eq!(observed_oid, expected);
    assert_eq!(
        file.fields["oid"],
        Value::Oid(expected.clone()),
        "named settle typed OID"
    );
    assert_eq!(stat.size, fixture.body.len() as u64);
    assert_eq!(file.fields["bytes"], Value::Int(stat.size as i64));

    // CK-4 uses the sampled wall or one tick beyond both preceding durable maxima.
    let previous_max = pre_hlc.seq.max(pre_hlc.commit);
    let expected_hlc = ((fixture.settle_ms as u64) << 16).max(previous_max.checked_add(1).unwrap());
    assert_eq!(commit.hlc, expected_hlc);
    assert_eq!(commit.append_hlc, expected_hlc);
    assert!(commit.hlc > previous_max);
    assert_eq!(s.st.hlc.commit, expected_hlc);
    let header = s.st.dag.header(commit);
    assert_eq!(header.hlc, expected_hlc);
    assert!(header.git.is_some(), "named settle Git provenance");
    assert_eq!(canon::commit_id(&header, &commit.digest), commit.id);
    assert!(!commit.changeset.is_empty());
    let evidence = I14SettleEvidence {
        pre_hlc,
        canonical_input: canon::commit_input(&header, &commit.digest),
        header,
        changeset: commit.changeset.clone(),
    };

    if4_set_wall(&mut s, fixture.settle_ms + 1_000);
    s.ok(i14_sync(), ctx.clone());
    assert_eq!(i14_runtime(&s, &ctx, artifact).last_oid, Some(expected));
    s.ok(i14_green(run, None), ctx);
    evidence
}

fn i14_case_abs_settle_observed_path() {
    use crate::r4::cascade::{Params, Runtime, View};
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    let (artifact, _) = i14_add(&mut s, &ctx, I14_PATH, None);
    let mut f = file_node(&s, artifact.0);
    f.root = "abs".into();
    f.path = format!("{TREE}/{I14_PATH}");
    let out = crate::r4::settle::settle(
        &[f.n],
        &View {
            files: vec![f.clone()],
            ..View::default()
        },
        &s.st.files.fs,
        &s.st.files.git,
        &Runtime::default(),
        TREE,
        &Params {
            settle: true,
            eligible: true,
            algo: Algo::Sha256,
            ..Params::default()
        },
        9 << 16,
    );
    assert_eq!(
        out.results[&artifact.0].state,
        crate::r4::strings::State::Ok
    );
    let observed = &out.fileobs[0].1;
    assert_eq!(
        observed.last_oid,
        Some(i14_oid(Algo::Sha1)),
        "absolute settle typed OID"
    );
    assert_eq!(observed.path_seen, None);
    let read = observed.readback.as_ref().unwrap();
    assert_eq!((read.disk_path.as_str(), read.hlc), (I14_PATH, 9 << 16));

    let other = Ctx {
        tree: Some("C:/other".into()),
        ..ctx
    };
    i14_tree(&mut s, &other, None, vec![w(I14_PATH, I14_BODY)]);
    let out = crate::r4::settle::settle(
        &[f.n],
        &View {
            files: vec![f],
            ..View::default()
        },
        &s.st.files.fs,
        &s.st.files.git,
        &Runtime::default(),
        other.tree.as_deref().unwrap(),
        &Params {
            settle: true,
            eligible: true,
            algo: Algo::Sha256,
            ..Params::default()
        },
        9 << 16,
    );
    assert_eq!(out.fileobs[0].1.readback, None);
    assert_eq!(out.fileobs[0].1.last_oid, None);
}

fn i14_case_fat_earlier_path_is_not_candidate_path() {
    let mut s = S::base();
    let ctx = i14_ctx();
    i14_tree(
        &mut s,
        &ctx,
        Some(crate::r4::tree::VolumeCaps::FAT),
        vec![w("a.txt", I14_BODY), w("b.txt", I14_BODY)],
    );
    bind(&mut s);
    let (a, _) = i14_add(&mut s, &ctx, "a.txt", None);
    let branch = i14_lane(&mut s, "readback", true);
    let (run, _) = i14_open(&mut s, &branch, "b.txt");
    i14_produced(&mut s, &branch, run, a);
    i14_clock(&mut s, 1000);
    s.ok(
        Cmd::FileRelink {
            from: a.to_string(),
            to: "b.txt".into(),
        },
        branch.clone(),
    );
    i14_clock(&mut s, 2000);
    assert_eq!(i14_add(&mut s, &branch, "b.txt", None), (a, None));
    let b = i14_runtime(&s, &branch, a).clone();
    assert_eq!(i14_add(&mut s, &ctx, "a.txt", None), (a, None));
    let a_read = i14_runtime(&s, &ctx, a);
    assert_eq!(
        (
            a_read.verified_at,
            a_read.mtime_ns,
            a_read.size,
            a_read.parent_dir,
            &a_read.last_oid
        ),
        (b.verified_at, b.mtime_ns, b.size, b.parent_dir, &b.last_oid)
    );
    let dry = Ctx {
        dry: true,
        ..branch
    };
    i14_reject(&mut s, &dry, i14_green(run, None));
    let mut unwitnessed = b.clone();
    unwitnessed.readback = None;
    s.st.files
        .rt
        .fileobs
        .insert((a.0, TREE.into()), unwitnessed);
    i14_reject(&mut s, &dry, i14_green(run, None));
    assert_eq!(b.readback.as_ref().unwrap().disk_path, "b.txt");
    s.st.files.rt.fileobs.insert((a.0, TREE.into()), b);
    assert_eq!(
        s.ok(i14_green(run, None), dry.clone()).outcome,
        Outcome::Dry
    );
    i14_tree(
        &mut s,
        &dry,
        None,
        vec![TreeOp::Deny {
            path: "b.txt".into(),
            on: true,
        }],
    );
    assert_eq!(s.ok(i14_green(run, None), dry).outcome, Outcome::Dry);
}

fn i14_missing_start(imported: bool) {
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    let run = i14_manual(&mut s, &ctx, Some(I14_PATH), None, imported);
    i14_clock(&mut s, 1000);
    let (a, _) = i14_add(&mut s, &ctx, I14_PATH, None);
    i14_produced(&mut s, &ctx, run, a);
    i14_reject(&mut s, &ctx, i14_green(run, None));
}

fn i14_case_start_missing_manual() {
    i14_missing_start(false);
}

fn i14_case_start_missing_imported() {
    i14_missing_start(true);
}

fn i14_case_start_revised_floor() {
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    let (run, _) = i14_open(&mut s, &ctx, I14_PATH);
    i14_clock(&mut s, 1000);
    let (a, _) = i14_add(&mut s, &ctx, I14_PATH, None);
    i14_produced(&mut s, &ctx, run, a);
    let started = P::Int(I14_T0 / 1000 + 1);
    i14_reject(&mut s, &ctx, i14_green(run, Some(started.clone())));
    i14_reject(
        &mut s,
        &ctx,
        i14_green(run, Some(P::Int(I14_T0 / 1000 + 2))),
    );
    i14_clock(&mut s, 1001);
    assert_eq!(i14_add(&mut s, &ctx, I14_PATH, None), (a, None));
    s.ok(i14_green(run, Some(started)), ctx);
}

fn i14_preopen_with_edited_start(started: P) {
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    let (a, _) = i14_add(&mut s, &ctx, I14_PATH, None);
    i14_clock(&mut s, 1000);
    let (run, _) = i14_open(&mut s, &ctx, I14_PATH);
    i14_produced(&mut s, &ctx, run, a);
    i14_reject(&mut s, &ctx, i14_green(run, Some(started.clone())));
    assert_eq!(i14_add(&mut s, &ctx, I14_PATH, None), (a, None));
    s.ok(i14_green(run, Some(started)), ctx);
}

fn i14_case_start_revised_preserves_open() {
    i14_preopen_with_edited_start(P::Int(I14_T0 / 1000 - 1));
}

fn i14_case_start_removed_preserves_open() {
    i14_preopen_with_edited_start(P::Null);
}

fn i14_case_imported_declared_time() {
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    i14_clock(&mut s, 1000);
    let (a, _) = i14_add(&mut s, &ctx, I14_PATH, None);
    i14_clock(&mut s, 2000);
    let run = i14_manual(&mut s, &ctx, Some(I14_PATH), Some(I14_T0 / 1000), true);
    i14_produced(&mut s, &ctx, run, a);
    s.ok(i14_green(run, None), ctx);
}

fn i14_case_imported_declared_time_boundary() {
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    i14_clock(&mut s, 1000);
    let (a, _) = i14_add(&mut s, &ctx, I14_PATH, None);
    i14_clock(&mut s, 2000);
    let run = i14_manual(&mut s, &ctx, Some(I14_PATH), Some(I14_T0 / 1000 + 1), true);
    i14_produced(&mut s, &ctx, run, a);
    i14_reject(&mut s, &ctx, i14_green(run, None));
}

fn i14_case_planned_bind_readback() {
    let mut s = i14_fixture();
    let ctx = i14_lane(&mut s, "readback", true);
    let (run, opened) = i14_open(&mut s, &ctx, "planned.txt");
    let r = s.ok(
        Cmd::LinkFile {
            node: Target::Id(run),
            specs: vec!["planned.txt".into()],
            watch: None,
            planned: true,
            quote: None,
            end: None,
        },
        ctx.clone(),
    );
    let a = Nid(row(&r, "file").trim_start_matches('#').parse().unwrap());
    i14_produced(&mut s, &ctx, run, a);
    i14_clock(&mut s, 10_000);
    i14_tree(&mut s, &ctx, None, vec![w("planned.txt", I14_BODY)]);
    let dry = Ctx {
        dry: true,
        ..ctx.clone()
    };
    assert_eq!(s.ok(i14_sync(), dry).outcome, Outcome::Dry);
    assert_eq!(
        state_of(&s, "lane/readback").live(a).unwrap().status,
        "planned"
    );
    assert!(!s.st.files.rt.fileobs.contains_key(&(a.0, TREE.into())));
    s.ok(i14_sync(), ctx.clone());
    let st = state_of(&s, "lane/readback");
    let f = st.live(a).unwrap();
    assert_eq!(f.status, "present");
    let expected = i14_oid(Algo::Sha1);
    assert_eq!(f.fields["oid"], Value::Oid(expected.clone()));
    assert_eq!(
        s.st.files
            .rt
            .fileobs
            .get(&(a.0, TREE.into()))
            .and_then(|r| r.last_oid.as_ref()),
        Some(&expected),
        "planned bind runtime OID"
    );
    let read = i14_runtime(&s, &ctx, a).readback.as_ref().unwrap();
    assert_eq!(read.disk_path, "planned.txt");
    assert!(read.hlc > s.st.dag.commits[&opened].hlc);
    s.ok(i14_close_verb(), ctx);
}

fn i14_case_conflict_settle_readback() {
    use crate::r4::cascade::{Params, Side, View};
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    let (a, _) = i14_add(&mut s, &ctx, I14_PATH, None);
    let mut f = file_node(&s, a.0);
    i14_tree(&mut s, &ctx, None, vec![mv(I14_PATH, "chosen.txt")]);
    let expected = i14_oid(Algo::Sha1);
    let side = |path: &str| Side {
        path: path.into(),
        oid: Some(expected.clone()),
        observed_git: None,
        observed_blob: None,
    };
    f.conflict = Some(Box::new([side(I14_PATH), side("chosen.txt")]));
    let out = crate::r4::settle::settle(
        &[a.0],
        &View {
            files: vec![f],
            ..View::default()
        },
        &s.st.files.fs,
        &s.st.files.git,
        &s.st.files.rt,
        TREE,
        &Params {
            settle: true,
            eligible: true,
            writer: true,
            ..Params::default()
        },
        9 << 16,
    );
    assert_eq!(out.resolved.len(), 1, "{:?}", out.results);
    assert_eq!(out.resolved[0].to, "chosen.txt");
    assert_eq!(out.resolved[0].oid, Some(expected.clone()));
    assert_eq!(
        out.fileobs
            .iter()
            .find(|(k, _)| k == &(a.0, TREE.into()))
            .and_then(|(_, r)| r.last_oid.as_ref()),
        Some(&expected),
        "conflict runtime OID"
    );
    let read = out.fileobs[0].1.readback.as_ref().unwrap();
    assert_eq!((read.disk_path.as_str(), read.hlc), ("chosen.txt", 9 << 16));
}

fn i14_case_planned_bind_suppressed() {
    let mut s = i14_fixture();
    let ctx = i14_lane(&mut s, "readback", true);
    let (run, _) = i14_open(&mut s, &ctx, "Planned.txt");
    let r = s.ok(
        Cmd::LinkFile {
            node: Target::Id(run),
            specs: vec!["Planned.txt".into()],
            watch: None,
            planned: true,
            quote: None,
            end: None,
        },
        ctx.clone(),
    );
    let a = Nid(row(&r, "file").trim_start_matches('#').parse().unwrap());
    i14_clock(&mut s, 10_000);
    i14_tree(&mut s, &ctx, None, vec![w("planned.txt", I14_BODY)]);
    let (held, _) = i14_add(&mut s, &ctx, "planned.txt", None);
    assert_ne!(a, held);
    s.ok(i14_sync(), ctx.clone());
    let st = state_of(&s, "lane/readback");
    assert_eq!(st.live(a).unwrap().status, "planned");
    assert!(!s.st.files.rt.fileobs.contains_key(&(a.0, TREE.into())));
}

fn i14_case_fresh_matching_bytes() {
    use crate::status::History;

    const PATH: &str = "artifact.txt";
    const BYTES: &str = "synthetic artifact\n";
    const WRONG: &str = "different bytes\n";
    const START: i64 = 1_790_000_001;

    let mut s = S::base();
    let ctx = Ctx {
        no_dedupe: true,
        ..in_tree()
    };
    let add = || Cmd::FileAdd {
        paths: vec![PATH.into()],
        kind: None,
        root: None,
    };
    let write = |bytes| env_tree(vec![w(PATH, bytes)]);
    let advance = || {
        Cmd::EnvClock(crate::clock::EnvClock {
            advance_ms: Some(1000),
            ..Default::default()
        })
    };
    let row = |s: &S, n: Nid| s.st.files.rt.fileobs[&(n.0, TREE.to_string())].clone();
    s.ok(write(BYTES), Ctx::default());
    bind(&mut s);
    let r = s.ok(add(), ctx.clone());
    let artifact = match r.data {
        Data::FileAdd(files) => {
            assert_eq!(files.len(), 1);
            assert!(files[0].2);
            files[0].1
        }
        data => panic!("register returned {data:?}"),
    };
    let start_ms = (START * 1000) as u64;
    let stored = tip_state(&s).live(artifact).unwrap().fields["oid"].clone();
    let expected_oid = crate::r4::text::oid(Algo::Sha1, BYTES.as_bytes());
    assert_eq!(stored, Value::Oid(expected_oid.clone()));
    let initial = row(&s, artifact);
    assert_eq!(initial.last_oid, Some(expected_oid.clone()));
    assert!(initial.verified_at >> 16 < start_ms);

    s.ok(advance(), Ctx::default());
    let r = s.ok(
        tx(vec![node(
            "run",
            "run",
            &[
                ("title", t("Verify synthetic artifact")),
                ("started", P::Int(START)),
                ("expected_artifacts", P::List(vec![t(PATH)])),
            ],
        )]),
        ctx.clone(),
    );
    let run = r.statements[0].targets[0];
    assert_eq!(tip_state(&s).live(run).unwrap().status, "running");
    let r = s.ok(
        tx(vec![super::link(run.0, "produced", artifact.0)]),
        ctx.clone(),
    );
    let tip = r.rev_new;
    assert!(tip.is_some());
    let history = |s: &S| {
        s.st.dag
            .history(tip)
            .changed_ms(artifact, &Aspect::Observation)
    };
    let change_ms = history(&s).unwrap();
    assert!(change_ms < start_ms);
    let close = || tx(vec![set(run.0, &[("status", t("green"))])]);

    let stale = s.refused(close(), ctx.clone(), "E404");
    assert!(stale.error.unwrap().detail.contains("(I14)"));
    assert_eq!(tip_state(&s).live(run).unwrap().status, "running");

    s.ok(advance(), Ctx::default());
    s.ok(write(WRONG), Ctx::default());
    let r = s.ok(add(), ctx.clone());
    assert_eq!(r.rev_new, None);
    let before = row(&s, artifact);
    s.ok(
        add(),
        Ctx {
            dry: true,
            ..ctx.clone()
        },
    );
    assert_eq!(row(&s, artifact), before);
    let mismatch = row(&s, artifact);
    assert!(mismatch.verified_at >> 16 >= start_ms);
    assert_eq!(
        mismatch.last_oid,
        Some(crate::r4::text::oid(Algo::Sha1, WRONG.as_bytes()))
    );
    assert_ne!(mismatch.last_oid, Some(expected_oid.clone()));
    let wrong = s.refused(close(), ctx.clone(), "E404");
    assert!(wrong.error.unwrap().detail.contains("(I14)"));

    s.ok(advance(), Ctx::default());
    s.ok(write(BYTES), Ctx::default());
    let r = s.ok(add(), ctx.clone());
    assert_eq!(r.rev_new, None);
    assert!(
        matches!(r.data, Data::FileAdd(files) if files.len() == 1 && files[0].1 == artifact && !files[0].2)
    );
    assert_eq!(s.st.dag.live("main").unwrap().tip, tip);
    let fresh = row(&s, artifact);
    assert!(fresh.verified_at >> 16 > start_ms);
    assert_eq!(fresh.last_oid, Some(expected_oid));
    assert_eq!(tip_state(&s).live(artifact).unwrap().fields["oid"], stored);

    let dry = Ctx {
        dry: true,
        ..ctx.clone()
    };
    assert_eq!(s.ok(close(), dry).outcome, Outcome::Dry);
    assert_eq!(s.st.dag.live("main").unwrap().tip, tip);
    assert_eq!(tip_state(&s).live(run).unwrap().status, "running");
    let result = s.run(close(), ctx);
    assert_eq!(
        result.outcome,
        Outcome::Ok,
        "fresh matching I14 readback should admit green"
    );
    assert_eq!(tip_state(&s).live(run).unwrap().status, "green");
}

fn i14_case_named_fingerprint_matches_runtime_read() {
    let mut s = i14_fixture();
    i14_named(&mut s);
    let ctx = i14_lane(&mut s, "readback", true);
    let (a, _) = i14_add(&mut s, &ctx, I14_PATH, Some("readback"));
    s.ok(i14_sync(), ctx.clone());
    let last = i14_runtime(&s, &ctx, a).last_oid.as_ref().unwrap();
    let fingerprint = crate::r4::text::fingerprint(I14_BODY.as_bytes()).unwrap();
    assert_eq!(
        s.st.files.rt.fprint.get(last),
        Some(&fingerprint),
        "fingerprint must remain addressable by the observed artifact OID",
    );
}

fn i14_case_named_cross_tree_pending_digest() {
    use crate::r4::cascade::{
        PClass, Params, PendingRow, PendingSource, Runtime, View, resolve_file,
    };
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    let (a, _) = i14_add(&mut s, &ctx, I14_PATH, None);
    let mut file = file_node(&s, a.0);
    file.root = "readback".into();
    file.path = "old.txt".into();
    file.oid = Some(i14_oid(Algo::Sha1));
    let view = View {
        files: vec![file.clone()],
        ..View::default()
    };
    let p = Params {
        eligible: true,
        algo: Algo::Sha256,
        named_roots: BTreeMap::from([("readback".into(), TREE.into())]),
        ..Params::default()
    };
    let out = resolve_file(
        &file,
        &view,
        &s.st.files.fs,
        &s.st.files.git,
        &Runtime {
            pending: vec![PendingRow {
                n: a.0,
                tree: "C:/reader".into(),
                class: PClass::Exact,
                source: PendingSource::ReaderSettle,
                evidence: 3,
                oid: Some(i14_oid(Algo::Sha256)),
                from: "old.txt".into(),
                to: I14_PATH.into(),
                hlc: 7 << 16,
            }],
            ..Runtime::default()
        },
        TREE,
        &p,
    );
    assert_eq!(out.evidence, Some((7, "lazy")), "{out:?}");
    assert_eq!(out.at.as_deref(), Some(I14_PATH));
}

fn i14_case_identity_and_failed_read() {
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    let (run, _) = i14_open(&mut s, &ctx, I14_PATH);
    i14_clock(&mut s, 1000);
    let (a, _) = i14_add(&mut s, &ctx, I14_PATH, None);
    i14_produced(&mut s, &ctx, run, a);
    let old_id = i14_runtime(&s, &ctx, a).file_id.clone().unwrap();
    i14_tree(
        &mut s,
        &ctx,
        None,
        vec![
            TreeOp::Rm {
                path: I14_PATH.into(),
            },
            w(I14_PATH, I14_BODY),
        ],
    );
    let crate::r4::tree::StatOut::Present(new_stat) = s.st.files.fs.trees[TREE].stat(I14_PATH)
    else {
        panic!("replacement file missing");
    };
    assert!(!new_stat.id.same(&old_id));
    i14_reject(&mut s, &ctx, i14_green(run, None));

    assert_eq!(i14_add(&mut s, &ctx, I14_PATH, None), (a, None));
    let large = "x".repeat(128 * 1024 + 1);
    i14_tree(&mut s, &ctx, None, vec![w(I14_PATH, &large)]);
    s.ok(
        Cmd::ConfigSet {
            key: "files.max-read-bytes".into(),
            value: "128KiB".into(),
            scope: crate::confcmd::FileScope::Store,
        },
        Ctx::default(),
    );
    s.ok(i14_sync(), ctx.clone());
    let refused_read = i14_runtime(&s, &ctx, a);
    assert_eq!(refused_read.last_oid, None);
    assert_eq!(refused_read.readback, None);
    i14_reject(&mut s, &ctx, i14_green(run, None));

    i14_tree(&mut s, &ctx, None, vec![w(I14_PATH, I14_BODY)]);
    assert_eq!(i14_add(&mut s, &ctx, I14_PATH, None), (a, None));
    s.ok(i14_green(run, None), ctx);
}

fn i14_case_epoch_and_empty() {
    let mut s = i14_fixture();
    let ctx = i14_ctx();
    let empty = i14_manual(&mut s, &ctx, None, None, false);
    s.ok(i14_green(empty, None), ctx.clone());
    let mut s = i14_fixture();
    let run = i14_manual(&mut s, &ctx, Some(I14_PATH), Some(0), false);
    let (artifact, _) = i14_add(&mut s, &ctx, I14_PATH, None);
    i14_produced(&mut s, &ctx, run, artifact);
    s.ok(i14_green(run, None), ctx);
}

/// I14 requires matching byte-read evidence from the candidate artifact's selected tree and path, after the run start.
#[test]
fn i14_requires_fresh_matching_artifact_readback() {
    let bytes = if4_read_fixture();
    let fixture = If4Fixture::parse(&bytes)
        .unwrap_or_else(|error| panic!("IF4_ORDINARY_FIXTURE_GRAMMAR: {error}"));
    i14_case_fresh_matching_bytes();
    i14_case_recent_metadata_without_readback();
    i14_case_preopen_same_second_readback();
    i14_case_eligible_reader_readback();
    i14_case_named_root_file_verb_oid();
    let [arm_a, arm_b] = &fixture.arms;
    let baseline = if4_prepare_arm(&fixture, arm_a);
    let advanced = if4_prepare_arm(&fixture, arm_b);
    assert_ne!(baseline.stat.mtime_ns, advanced.stat.mtime_ns);
    let mut same_stat = advanced.stat.clone();
    same_stat.mtime_ns = baseline.stat.mtime_ns;
    assert_eq!(baseline.stat, same_stat, "stat inputs except mtime");
    assert_eq!(baseline.artifact, advanced.artifact);
    assert_eq!(baseline.artifact_uid, advanced.artifact_uid);
    let a = &baseline.store.st;
    let b = &advanced.store.st;
    assert_eq!(
        a.dag.commits[&baseline.parent].id,
        b.dag.commits[&advanced.parent].id
    );
    assert_eq!(
        a.dag.state_at(Some(baseline.parent), &a.alloc),
        b.dag.state_at(Some(advanced.parent), &b.alloc)
    );
    let baseline = if4_first_settle(baseline, &fixture, arm_a);
    let advanced = if4_first_settle(advanced, &fixture, arm_b);
    assert_eq!(baseline.pre_hlc, advanced.pre_hlc);
    assert_eq!(baseline.header, advanced.header);
    i14_case_named_fingerprint_matches_runtime_read();
    i14_case_named_cross_tree_pending_digest();
    i14_case_abs_settle_observed_path();
    i14_case_fat_earlier_path_is_not_candidate_path();
    i14_case_identity_and_failed_read();
    i14_case_start_missing_manual();
    i14_case_start_missing_imported();
    i14_case_start_revised_floor();
    i14_case_start_revised_preserves_open();
    i14_case_start_removed_preserves_open();
    i14_case_imported_declared_time();
    i14_case_imported_declared_time_boundary();
    i14_case_epoch_and_empty();
    i14_case_planned_bind_readback();
    i14_case_conflict_settle_readback();
    i14_case_planned_bind_suppressed();

    // spec: [F18 §2.4] I-F4
    let typed_equal = baseline.changeset == advanced.changeset;
    let canonical_equal = baseline.canonical_input == advanced.canonical_input;
    let relations = format_args!(
        "typed_equal={typed_equal} canonical_equal={canonical_equal} typed_expected={} canonical_expected={}",
        fixture.typed_changesets, fixture.canonical_inputs,
    );
    assert_eq!(
        typed_equal,
        fixture.typed_changesets == "equal",
        "IF4_ORDINARY_TYPED_CHANGESETS: {relations}"
    );
    assert_eq!(
        canonical_equal,
        fixture.canonical_inputs == "equal",
        "IF4_ORDINARY_CANONICAL_INPUTS: {relations}"
    );
}

const R14_E3D_CAP: usize = 2048;
const R14_E3D_LINE_CAP: usize = 128;
const R14_E3D_CASE_COUNT: usize = 6;
const R14_E3D_HEADER: &str = "%% r14-e3d";
const R14_E3D_ID_PREFIX: &str = "e3d-";
const R14_E3D_SOURCE_DIR: &str = "source";
const R14_E3D_TARGET_DIR: &str = "vault";
const R14_E3D_P: &str = "source/item";
const R14_E3D_Q: &str = "vault/item";
const R14_E3D_CAPTURED: &str = "version\n";
const R14_E3D_RECENT: &str = "recent!\n";
const R14_E3D_EQUAL_SIZE: &str = "altered\n";
const R14_E3D_OTHER_SIZE: &str = "different size\n";
const R14_E3D_GRANULARITY_NS: u64 = 10_000_000;
const R14_E3D_BASELINE_KEY: &str = "r14-e3d-baseline";
const R14_E3D_EXPERIMENT_KEY: &str = "r14-e3d-experiment";

/// The six native arms of the E3d exact-admission probe ([F20 §5.3]); a case's mode token alone selects one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum R14E3dMode {
    ChildId,
    SizeAndTeq,
    VersionedOid,
    LastOid,
    SizeOnly,
    TeqOnly,
}

/// The adapter's own setup constants of one arm: whether the relocated child keeps its identity, the content it gets
/// and the clock offset of that write. Nothing here is read from the expected artifact.
struct R14E3dArm {
    keep_child_id: bool,
    text: &'static str,
    offset: i64,
}

impl R14E3dMode {
    const ALL: [Self; 6] = [
        Self::ChildId,
        Self::SizeAndTeq,
        Self::VersionedOid,
        Self::LastOid,
        Self::SizeOnly,
        Self::TeqOnly,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::ChildId => "child-id",
            Self::SizeAndTeq => "size-and-teq",
            Self::VersionedOid => "versioned-oid",
            Self::LastOid => "last-oid",
            Self::SizeOnly => "size-only",
            Self::TeqOnly => "teq-only",
        }
    }

    fn parse(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == token)
    }

    fn arrange(self) -> R14E3dArm {
        match self {
            Self::ChildId => R14E3dArm {
                keep_child_id: true,
                text: R14_E3D_OTHER_SIZE,
                offset: 2_000,
            },
            Self::SizeAndTeq => R14E3dArm {
                keep_child_id: false,
                text: R14_E3D_EQUAL_SIZE,
                offset: 1,
            },
            Self::VersionedOid => R14E3dArm {
                keep_child_id: false,
                text: R14_E3D_CAPTURED,
                offset: 2_000,
            },
            Self::LastOid => R14E3dArm {
                keep_child_id: false,
                text: R14_E3D_RECENT,
                offset: 2_000,
            },
            Self::SizeOnly => R14E3dArm {
                keep_child_id: false,
                text: R14_E3D_EQUAL_SIZE,
                offset: 2_000,
            },
            Self::TeqOnly => R14E3dArm {
                keep_child_id: false,
                text: R14_E3D_OTHER_SIZE,
                offset: 1,
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum R14E3dRelation {
    Eq,
    Ne,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum R14E3dSize {
    Eq,
    Ne,
    Any,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum R14E3dTime {
    SameBucket,
    SameBucketDistinct,
    DifferentBucket,
}

/// The expect-inputs group: relations of the actual relocated child to the prior keyed observation.
struct R14E3dInputs {
    child_id: R14E3dRelation,
    size: R14E3dSize,
    time: R14E3dTime,
    versioned_oid: R14E3dRelation,
    last_oid: R14E3dRelation,
}

/// The native-proposal fields of a writer or reader group; a present group means exactly one proposal.
struct R14E3dProposal {
    class: u8,
    evidence: u8,
    path: String,
    auto: bool,
}

/// One of the two effective-mode expectation groups; its values are compared, never used as setup.
struct R14E3dOutcome<'a> {
    state: u8,
    details: Vec<u8>,
    exact_evidence: Option<u8>,
    how: Option<&'a str>,
    exact_target: Option<&'a str>,
    proposal: Option<R14E3dProposal>,
}

/// The expect-row group: the installed observation's recorded state and observation source only.
struct R14E3dRow<'a> {
    state: u8,
    observation_source: &'a str,
}

struct R14E3dCase<'a> {
    id: &'a str,
    mode: R14E3dMode,
    inputs: R14E3dInputs,
    writer: R14E3dOutcome<'a>,
    reader: R14E3dOutcome<'a>,
    row: R14E3dRow<'a>,
}

/// The input facts sampled from the actual relocated child before the writer settle.
struct R14E3dSampled {
    q: Box<crate::r4::tree::Stat>,
    oid: crate::value::Oid,
    same_child_id: bool,
    same_size: bool,
    same_bucket: bool,
    distinct_raw: bool,
    same_versioned_oid: bool,
    same_last_oid: bool,
}

/// A canonical decimal code in 1-255, without sign or leading zero.
fn r14_e3d_code(token: &str) -> Option<u8> {
    let bytes = token.as_bytes();
    if bytes.is_empty() || bytes.len() > 3 || (bytes.len() > 1 && bytes[0] == b'0') {
        return None;
    }
    if !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    token
        .parse::<u8>()
        .ok()
        .filter(|code| (1..=255).contains(code))
}

/// Two segments separated by one slash, each 1-16 characters starting with a lower-case letter.
fn r14_e3d_path(token: &str) -> bool {
    let mut segments = token.split('/');
    let (Some(first), Some(second), None) = (segments.next(), segments.next(), segments.next())
    else {
        return false;
    };
    [first, second].into_iter().all(|segment| {
        let bytes = segment.as_bytes();
        (1..=16).contains(&bytes.len())
            && bytes[0].is_ascii_lowercase()
            && bytes[1..]
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
    })
}

/// One code, or two codes separated by a literal comma in their native order.
fn r14_e3d_details(token: &str) -> Option<Vec<u8>> {
    let codes: Option<Vec<u8>> = token.split(',').map(r14_e3d_code).collect();
    let codes = codes?;
    (1..=2).contains(&codes.len()).then_some(codes)
}

fn r14_e3d_relation(token: &str) -> Option<R14E3dRelation> {
    match token {
        "eq" => Some(R14E3dRelation::Eq),
        "ne" => Some(R14E3dRelation::Ne),
        _ => None,
    }
}

fn r14_e3d_size(token: &str) -> Option<R14E3dSize> {
    match token {
        "eq" => Some(R14E3dSize::Eq),
        "ne" => Some(R14E3dSize::Ne),
        "*" => Some(R14E3dSize::Any),
        _ => None,
    }
}

fn r14_e3d_time(token: &str) -> Option<R14E3dTime> {
    match token {
        "same-bucket" => Some(R14E3dTime::SameBucket),
        "same-bucket-distinct" => Some(R14E3dTime::SameBucketDistinct),
        "different-bucket" => Some(R14E3dTime::DifferentBucket),
        _ => None,
    }
}

fn r14_e3d_class_code(class: crate::r4::cascade::PClass) -> u8 {
    use crate::r4::cascade::PClass;

    match class {
        PClass::Exact => 1,
        PClass::Strong => 2,
        PClass::Copy => 3,
        PClass::Weak => 4,
    }
}

/// One nonempty directive line: the literal prefix, the directive name, then its single-spaced nonempty fields.
fn r14_e3d_line<'a>(
    lines: &mut std::str::SplitTerminator<'a, char>,
    directive: &str,
) -> Result<Vec<&'a str>, &'static str> {
    let line = lines.next().ok_or("missing directive line")?;
    if line.len() > R14_E3D_LINE_CAP {
        return Err("line byte cap");
    }
    let fields: Vec<&str> = line.split(' ').collect();
    if fields.len() < 2 || fields[0] != "%%" || fields[1] != directive {
        return Err("directive name or order");
    }
    if fields[2..].iter().any(|field| field.is_empty()) {
        return Err("empty field");
    }
    Ok(fields)
}

/// The shape and type of one effective-mode expectation group; values are compared independently later.
fn r14_e3d_outcome<'a>(fields: &[&'a str]) -> Result<R14E3dOutcome<'a>, &'static str> {
    let fields = &fields[2..];
    let (head, proposal_fields) = match fields.len() {
        6 if fields[5] == "-" => (&fields[..5], None),
        9 => (&fields[..5], Some(&fields[5..])),
        _ => return Err("outcome arity or proposal framing"),
    };
    let [state, details, evidence, how, target] = head else {
        return Err("outcome arity");
    };
    let exact_evidence = if *evidence == "-" {
        None
    } else {
        Some(r14_e3d_code(evidence).ok_or("outcome exact evidence code")?)
    };
    let how = match *how {
        "-" => None,
        "lazy" => Some("lazy"),
        _ => return Err("outcome how token"),
    };
    let exact_target = if *target == "-" {
        None
    } else if r14_e3d_path(target) {
        Some(*target)
    } else {
        return Err("outcome exact target path");
    };
    let proposal = match proposal_fields {
        None => None,
        Some([class, evidence, path, auto]) => Some(R14E3dProposal {
            class: r14_e3d_code(class).ok_or("proposal class code")?,
            evidence: r14_e3d_code(evidence).ok_or("proposal evidence code")?,
            path: if r14_e3d_path(path) {
                (*path).to_string()
            } else {
                return Err("proposal path");
            },
            auto: match *auto {
                "true" => true,
                "false" => false,
                _ => return Err("proposal auto token"),
            },
        }),
        Some(_) => return Err("proposal arity"),
    };
    Ok(R14E3dOutcome {
        state: r14_e3d_code(state).ok_or("outcome state code")?,
        details: r14_e3d_details(details).ok_or("outcome detail codes")?,
        exact_evidence,
        how,
        exact_target,
        proposal,
    })
}

/// Parse the expected-only artifact: shape and type only, with the full token rules of the admitted grammar.
fn r14_e3d_expectations(bytes: &[u8]) -> Result<Vec<R14E3dCase<'_>>, &'static str> {
    use std::collections::BTreeSet;

    if bytes.is_empty() || bytes.len() > R14_E3D_CAP {
        return Err("file byte cap");
    }
    if bytes.last() != Some(&b'\n')
        || bytes
            .iter()
            .any(|b| *b != b'\n' && !(b' '..=b'~').contains(b))
    {
        return Err("printable ASCII with terminal LF");
    }
    let text = std::str::from_utf8(bytes).expect("ASCII validated");
    let mut lines = text.split_terminator('\n');
    if lines.next() != Some(R14_E3D_HEADER) {
        return Err("version header");
    }
    let mut cases = Vec::new();
    let mut ids = BTreeSet::new();
    let mut modes = BTreeSet::new();
    for index in 0..R14_E3D_CASE_COUNT {
        if index > 0 && lines.next() != Some("") {
            return Err("case separator");
        }
        let fields = r14_e3d_line(&mut lines, "case")?;
        if fields.len() != 3 {
            return Err("case arity");
        }
        let id = fields[2];
        let suffix = id.strip_prefix(R14_E3D_ID_PREFIX).ok_or("case ID prefix")?;
        if R14E3dMode::parse(suffix).is_none() {
            return Err("case ID vocabulary");
        }
        if !ids.insert(id) {
            return Err("duplicate case ID");
        }

        let fields = r14_e3d_line(&mut lines, "mode")?;
        if fields.len() != 3 {
            return Err("mode arity");
        }
        let mode = R14E3dMode::parse(fields[2]).ok_or("mode vocabulary")?;
        if !modes.insert(mode.name()) {
            return Err("duplicate mode");
        }

        let fields = r14_e3d_line(&mut lines, "expect-inputs")?;
        if fields.len() != 7 {
            return Err("expect-inputs arity");
        }
        let inputs = R14E3dInputs {
            child_id: r14_e3d_relation(fields[2]).ok_or("child-id token")?,
            size: r14_e3d_size(fields[3]).ok_or("size token")?,
            time: r14_e3d_time(fields[4]).ok_or("time token")?,
            versioned_oid: r14_e3d_relation(fields[5]).ok_or("versioned-oid token")?,
            last_oid: r14_e3d_relation(fields[6]).ok_or("last-oid token")?,
        };

        let writer = r14_e3d_outcome(&r14_e3d_line(&mut lines, "expect-writer")?)?;
        let reader = r14_e3d_outcome(&r14_e3d_line(&mut lines, "expect-reader")?)?;

        let fields = r14_e3d_line(&mut lines, "expect-row")?;
        if fields.len() != 4 {
            return Err("expect-row arity");
        }
        let row = R14E3dRow {
            state: r14_e3d_code(fields[2]).ok_or("row state code")?,
            observation_source: if r14_e3d_path(fields[3]) {
                fields[3]
            } else {
                return Err("row observation source path");
            },
        };

        let fields = r14_e3d_line(&mut lines, "end")?;
        if fields.len() != 2 {
            return Err("end arity");
        }
        cases.push(R14E3dCase {
            id,
            mode,
            inputs,
            writer,
            reader,
            row,
        });
    }
    if lines.next().is_some() {
        return Err("extra data after the final case");
    }
    Ok(cases)
}

fn r14_e3d_record<T: std::fmt::Debug + PartialEq>(
    failures: &mut Vec<String>,
    case: &str,
    group: &str,
    field: &str,
    expected: T,
    observed: T,
) {
    if expected != observed {
        failures.push(format!(
            "case={case} group={group} field={field}: expected {expected:?}, observed {observed:?}"
        ));
    }
}

/// The expect-inputs group against the facts sampled from the actual relocated child, before the writer settle.
fn r14_e3d_compare_inputs(
    failures: &mut Vec<String>,
    case: &str,
    expected: &R14E3dInputs,
    sampled: &R14E3dSampled,
) {
    let want = |relation: R14E3dRelation| match relation {
        R14E3dRelation::Eq => "eq",
        R14E3dRelation::Ne => "ne",
    };
    let got = |actual: bool| if actual { "eq" } else { "ne" };
    r14_e3d_record(
        failures,
        case,
        "inputs",
        "child-id",
        want(expected.child_id),
        got(sampled.same_child_id),
    );
    // A lone star measures and reports the size relation without requiring one side of it.
    if let R14E3dSize::Eq | R14E3dSize::Ne = expected.size {
        let relation = match expected.size {
            R14E3dSize::Eq => R14E3dRelation::Eq,
            _ => R14E3dRelation::Ne,
        };
        r14_e3d_record(
            failures,
            case,
            "inputs",
            "size",
            want(relation),
            got(sampled.same_size),
        );
    }
    let (want_bucket, want_distinct) = match expected.time {
        R14E3dTime::SameBucket => (true, None),
        R14E3dTime::SameBucketDistinct => (true, Some(true)),
        R14E3dTime::DifferentBucket => (false, None),
    };
    r14_e3d_record(
        failures,
        case,
        "inputs",
        "time-bucket",
        want_bucket,
        sampled.same_bucket,
    );
    if let Some(want) = want_distinct {
        r14_e3d_record(
            failures,
            case,
            "inputs",
            "time-raw-distinct",
            want,
            sampled.distinct_raw,
        );
    }
    r14_e3d_record(
        failures,
        case,
        "inputs",
        "versioned-oid",
        want(expected.versioned_oid),
        got(sampled.same_versioned_oid),
    );
    r14_e3d_record(
        failures,
        case,
        "inputs",
        "last-oid",
        want(expected.last_oid),
        got(sampled.same_last_oid),
    );
}

/// The retained native shape of one actual result; every check here reads the observation, never the artifact.
fn r14_e3d_check_native(
    failures: &mut Vec<String>,
    case: &str,
    group: &str,
    actual: &crate::r4::cascade::FileResult,
) {
    use crate::r4::cascade::PClass;
    use crate::r4::settle::relink_of;
    use crate::r4::strings::State as LinkState;

    r14_e3d_record(
        failures,
        case,
        group,
        "fresh-uncommitted",
        true,
        actual.fresh && !actual.committed,
    );
    r14_e3d_record(
        failures,
        case,
        group,
        "no-guess-or-candidates",
        true,
        actual.guess.is_none() && actual.candidates.is_empty() && actual.committed_moves.is_empty(),
    );
    let exact = actual.state == LinkState::MovedAuto;
    let manual = actual.state == LinkState::MovedNeedsConfirm;
    r14_e3d_record(failures, case, group, "state-class", true, exact || manual);
    if exact {
        r14_e3d_record(
            failures,
            case,
            group,
            "relink",
            Some("lazy/dir-id"),
            relink_of(actual).as_deref(),
        );
        let want_sibling: Vec<String> = actual.at.iter().cloned().collect();
        r14_e3d_record(
            failures,
            case,
            group,
            "sibling-exact",
            want_sibling,
            actual.sibling_exact.clone(),
        );
        r14_e3d_record(
            failures,
            case,
            group,
            "no-proposal",
            true,
            actual.proposals.is_empty(),
        );
    }
    if manual {
        r14_e3d_record(
            failures,
            case,
            group,
            "no-exact-target-or-evidence",
            true,
            actual.at.is_none()
                && actual.evidence.is_none()
                && relink_of(actual).is_none()
                && actual.sibling_exact.is_empty(),
        );
        r14_e3d_record(
            failures,
            case,
            group,
            "proposal-count",
            1usize,
            actual.proposals.len(),
        );
        if let [proposal] = actual.proposals.as_slice() {
            r14_e3d_record(
                failures,
                case,
                group,
                "proposal-class",
                PClass::Strong,
                proposal.class,
            );
            r14_e3d_record(failures, case, group, "proposal-auto", false, proposal.auto);
            r14_e3d_record(
                failures,
                case,
                group,
                "proposal-unscored",
                true,
                proposal.score.is_none() && proposal.pieces.is_empty(),
            );
        }
    }
}

/// One effective-mode expectation group against its own actual result; the other mode is never consulted.
fn r14_e3d_compare_outcome(
    failures: &mut Vec<String>,
    case: &str,
    group: &str,
    expected: &R14E3dOutcome<'_>,
    actual: &crate::r4::cascade::FileResult,
) {
    r14_e3d_record(
        failures,
        case,
        group,
        "state",
        expected.state,
        actual.state.code(),
    );
    let details: Vec<u8> = actual.details.iter().map(|detail| detail.code).collect();
    r14_e3d_record(
        failures,
        case,
        group,
        "details",
        &expected.details,
        &details,
    );
    r14_e3d_record(
        failures,
        case,
        group,
        "exact-evidence",
        expected.exact_evidence,
        actual.evidence.map(|(token, _)| token),
    );
    r14_e3d_record(
        failures,
        case,
        group,
        "how",
        expected.how,
        actual.evidence.map(|(_, how)| how),
    );
    r14_e3d_record(
        failures,
        case,
        group,
        "exact-target",
        expected.exact_target,
        actual.at.as_deref(),
    );
    match (&expected.proposal, actual.proposals.as_slice()) {
        (None, []) => {}
        (Some(want), [got]) => {
            r14_e3d_record(
                failures,
                case,
                group,
                "proposal-class",
                want.class,
                r14_e3d_class_code(got.class),
            );
            r14_e3d_record(
                failures,
                case,
                group,
                "proposal-evidence",
                want.evidence,
                got.evidence,
            );
            r14_e3d_record(
                failures,
                case,
                group,
                "proposal-path",
                want.path.as_str(),
                got.path.as_str(),
            );
            r14_e3d_record(failures, case, group, "proposal-auto", want.auto, got.auto);
        }
        (want, got) => r14_e3d_record(
            failures,
            case,
            group,
            "proposal-count",
            usize::from(want.is_some()),
            got.len(),
        ),
    }
}

/// The installed observation's own invariants, corroborated against the separately sampled child and the saved
/// baseline row. No writer or reader result supplies any of these values.
fn r14_e3d_check_row(
    failures: &mut Vec<String>,
    case: &str,
    prior: &crate::r4::cascade::FileObs,
    saved: &crate::r4::cascade::FileObs,
    q: &crate::r4::tree::Stat,
    actual_oid: &crate::value::Oid,
) {
    use crate::r4::cascade::FileObs;

    if saved
        .readback
        .as_ref()
        .is_some_and(|readback| readback.disk_path == q.disk_path)
    {
        r14_e3d_record(
            failures,
            case,
            "row-native",
            "child-id",
            true,
            saved.file_id.as_ref().is_some_and(|id| id.same(&q.id)),
        );
        r14_e3d_record(
            failures,
            case,
            "row-native",
            "parent",
            Some(q.parent),
            saved.parent_dir,
        );
        r14_e3d_record(failures, case, "row-native", "size", q.size, saved.size);
        r14_e3d_record(
            failures,
            case,
            "row-native",
            "mtime",
            q.mtime_ns,
            saved.mtime_ns,
        );
        if let Some(created) = saved.creation_ns {
            r14_e3d_record(
                failures,
                case,
                "row-native",
                "creation",
                Some(q.btime_ns),
                Some(created),
            );
        }
        r14_e3d_record(
            failures,
            case,
            "row-native",
            "last-oid",
            Some(actual_oid.clone()),
            saved.last_oid.clone(),
        );
        r14_e3d_record(
            failures,
            case,
            "row-native",
            "path-seen",
            Some(q.disk_path.as_str()),
            saved.path_seen.as_deref(),
        );
    } else {
        let retained = FileObs {
            recorded: saved.recorded.clone(),
            ..prior.clone()
        };
        r14_e3d_record(
            failures,
            case,
            "row-native",
            "baseline-retained",
            retained,
            saved.clone(),
        );
        r14_e3d_record(
            failures,
            case,
            "row-native",
            "retained-path-seen",
            None,
            saved.path_seen.as_deref(),
        );
    }
}

/// The expect-row group against the installed observation's recorded state and observation source only.
fn r14_e3d_compare_row(
    failures: &mut Vec<String>,
    case: &str,
    expected: &R14E3dRow<'_>,
    saved: &crate::r4::cascade::FileObs,
) {
    r14_e3d_record(
        failures,
        case,
        "row",
        "state",
        Some(expected.state),
        saved.recorded.as_ref().map(|(state, _)| state.code()),
    );
    r14_e3d_record(
        failures,
        case,
        "row",
        "observation-source",
        Some(expected.observation_source),
        saved
            .readback
            .as_ref()
            .map(|readback| readback.disk_path.as_str()),
    );
}

fn r14_e3d_check_case(case: &R14E3dCase<'_>, failures: &mut Vec<String>) {
    use crate::r4::settle::settle;
    use crate::r4::strings::State as LinkState;
    use crate::r4::text::oid;
    use crate::r4::tree::{Location, StatOut, VolumeCaps};

    let name = case.id;
    let arm = case.mode.arrange();

    // One fresh state per arm, selected by the mode alone.
    let mut s = S::base();
    let ctx = in_tree();
    i14_clock(&mut s, -2_000);
    let caps = VolumeCaps {
        mtime_granularity_ns: R14_E3D_GRANULARITY_NS,
        ..VolumeCaps::NTFS
    };
    i14_tree(
        &mut s,
        &ctx,
        Some(caps),
        vec![w(R14_E3D_P, R14_E3D_CAPTURED)],
    );
    bind(&mut s);
    let (artifact, tip) = i14_add(&mut s, &ctx, R14_E3D_P, None);
    assert!(tip.is_some(), "{name}: FileAdd commits the tracked path");
    let graph_before = tip_state(&s);
    let versioned = file_node(&s, artifact.0);
    let uid = graph_before.live(artifact).unwrap().uid;
    assert_eq!(
        (versioned.root.as_str(), versioned.path.as_str()),
        ("project", R14_E3D_P)
    );
    assert!(versioned.aliases.is_empty() && versioned.relink.is_none());
    let algo = s.st.root_algo("project", TREE);
    let captured = oid(algo, R14_E3D_CAPTURED.as_bytes());
    let last = oid(algo, R14_E3D_RECENT.as_bytes());
    assert_ne!(
        captured, last,
        "{name}: the two recorded operands must differ"
    );
    assert_eq!(versioned.oid.as_ref(), Some(&captured));
    assert_eq!(
        s.st.files.fs.trees[TREE].read(R14_E3D_P).unwrap(),
        R14_E3D_CAPTURED.as_bytes()
    );

    // The ordinary in-place rewrite at the original path and the keyed baseline observation.
    i14_clock(&mut s, 0);
    s.ok(env_tree(vec![w(R14_E3D_P, R14_E3D_RECENT)]), Ctx::default());
    let baseline = s.ok(
        i14_sync(),
        Ctx {
            key: Some(R14_E3D_BASELINE_KEY.into()),
            ..ctx.clone()
        },
    );
    assert_eq!(
        (
            row(&baseline, "states"),
            row(&baseline, "rebound"),
            row(&baseline, "commit")
        ),
        (r#"{"ok":1}"#, "[]", "null")
    );
    assert_eq!(file_node(&s, artifact.0), versioned);
    assert_eq!(s.st.dag.live("main").unwrap().tip, tip);

    let key = (artifact.0, TREE.to_string());
    let prior = s.st.files.rt.fileobs[&key].clone();
    let original_id = prior.file_id.as_ref().unwrap();
    let parent = prior.parent_dir.unwrap();
    {
        let tree = &s.st.files.fs.trees[TREE];
        let StatOut::Present(p) = tree.stat(R14_E3D_P) else {
            panic!("{name}: original path missing");
        };
        assert_eq!(tree.dir_id(R14_E3D_SOURCE_DIR), Some(parent));
        assert_eq!(tree.dir_id(R14_E3D_TARGET_DIR), None);
        assert_eq!(tree.stat(R14_E3D_Q), StatOut::Absent);
        assert!(original_id.same(&p.id));
        assert_eq!((p.size, p.mtime_ns), (prior.size, prior.mtime_ns));
        assert_eq!(prior.mtime_ns, I14_T0 * 1_000_000);
        assert_eq!(prior.last_oid.as_ref(), Some(&last));
        assert_eq!(
            prior.recorded.as_ref().map(|(state, _)| *state),
            Some(LinkState::Ok)
        );
        assert_eq!(prior.readback.as_ref().unwrap().disk_path, R14_E3D_P);
        assert_eq!(prior.path_seen, None);
        assert_eq!(tree.read(R14_E3D_P).unwrap(), R14_E3D_RECENT.as_bytes());
    }

    // The actual parent rename and the arm's child operation; the baseline row must survive both.
    i14_clock(&mut s, arm.offset);
    let mut ops = vec![mv(R14_E3D_SOURCE_DIR, R14_E3D_TARGET_DIR)];
    if !arm.keep_child_id {
        ops.push(TreeOp::Rm {
            path: R14_E3D_Q.into(),
        });
    }
    ops.push(w(R14_E3D_Q, arm.text));
    s.ok(env_tree(ops), Ctx::default());
    i14_clock(&mut s, 4_000);

    // Every input fact is sampled here, before writer-mode sampling or installation.
    let sampled = {
        let fs = &s.st.files.fs;
        let tree = &fs.trees[TREE];
        assert_eq!(
            s.st.files.rt.fileobs[&key], prior,
            "{name}: EnvTree must leave the baseline intact"
        );
        assert_eq!(tree.stat(R14_E3D_P), StatOut::Absent);
        assert_eq!(tree.dir_id(R14_E3D_SOURCE_DIR), None);
        assert_eq!(tree.dir_id(R14_E3D_TARGET_DIR), Some(parent));
        assert!(tree.caps.id_locate && tree.caps.id_kind != 0);
        assert_eq!(
            fs.locate_dir(&tree.volume, tree.caps.id_kind, parent),
            Some(Location::Tree(TREE.into(), R14_E3D_TARGET_DIR.into()))
        );
        let StatOut::Present(q) = tree.stat(R14_E3D_Q) else {
            panic!("{name}: moved child missing");
        };
        assert_eq!(
            (q.disk_path.as_str(), q.nlink, q.parent),
            (R14_E3D_Q, 1, parent)
        );
        assert_ne!(q.id.kind, 0);
        assert_eq!(
            fs.locate_id(original_id),
            arm.keep_child_id
                .then(|| Location::Tree(TREE.into(), R14_E3D_Q.into()))
        );
        assert_eq!(
            fs.locate_id(&q.id),
            Some(Location::Tree(TREE.into(), R14_E3D_Q.into()))
        );
        assert_eq!(q.mtime_ns - prior.mtime_ns, arm.offset * 1_000_000);
        assert_eq!(tree.caps.granularity(), R14_E3D_GRANULARITY_NS);
        let granularity = i64::try_from(tree.caps.granularity()).unwrap();
        let body = tree.read(R14_E3D_Q).unwrap();
        assert_eq!(body, arm.text.as_bytes());
        let actual_oid = oid(algo, body);
        R14E3dSampled {
            same_child_id: original_id.same(&q.id),
            same_size: q.size == prior.size,
            same_bucket: q.mtime_ns.div_euclid(granularity)
                == prior.mtime_ns.div_euclid(granularity),
            distinct_raw: q.mtime_ns != prior.mtime_ns,
            same_versioned_oid: versioned.oid.as_ref() == Some(&actual_oid),
            same_last_oid: prior.last_oid.as_ref() == Some(&actual_oid),
            q,
            oid: actual_oid,
        }
    };
    r14_e3d_compare_inputs(failures, name, &case.inputs, &sampled);

    // The live keyed caller and the pre-command writer sample over the one selected artifact.
    let writer_ctx = Ctx {
        key: Some(R14_E3D_EXPERIMENT_KEY.into()),
        ..ctx.clone()
    };
    let writer = s.st.resolve_keyed(&writer_ctx, false, None).unwrap();
    let tc = s.st.tree_ctx(&writer, &writer_ctx).unwrap();
    assert_eq!((writer.branch.as_str(), tc.root.as_str()), ("main", TREE));
    assert!(tc.eligible && tc.writer && !writer_ctx.dry);
    assert_eq!(tc.writer_tree.as_deref(), Some(TREE));
    assert!(s.st.files.git.of_tree(TREE).is_none());
    let selected: Vec<u32> = graph_before
        .nodes
        .iter()
        .filter(|(_, node)| node.live() && node.kind == "artifact")
        .map(|(id, _)| id.0)
        .collect();
    assert_eq!(selected, [artifact.0]);
    let candidate = s.st.file_cand(&writer, tip);
    assert_eq!(candidate.st, *graph_before);
    let view = s.st.view_of(&candidate.st, tip);
    assert_eq!(view.files.len(), 1);
    assert!(view.moves.values().all(Vec::is_empty));
    let rt = s.st.files.runtime();
    assert!(rt.pending.is_empty());
    let params = s.st.params(&tc, &writer.branch, true, &view);
    assert!(params.writer && params.eligible && params.settle && params.main);
    let hlc = s.st.hlc.peek_commit(s.st.env.wall_ms);
    let pre_fs = s.st.files.fs.clone();
    let pre_git = s.st.files.git.clone();
    let counters = (
        s.st.env.wall_ms,
        s.st.hlc,
        s.st.n,
        s.st.commit_seq,
        s.st.next_id,
    );
    let keys: Vec<[u8; 16]> = s.st.idem.entries.keys().copied().collect();
    assert!(!keys.contains(&crate::idem::explicit_key(R14_E3D_EXPERIMENT_KEY)));

    let sample = settle(
        &selected,
        &view,
        &s.st.files.fs,
        &s.st.files.git,
        &rt,
        &tc.root,
        &params,
        hlc,
    );
    assert_eq!(sample.results.len(), 1);
    assert!(
        sample.rebinds.is_empty()
            && sample.binds.is_empty()
            && sample.resolved.is_empty()
            && sample.unified.is_empty()
            && sample.moves.is_empty()
            && sample.anchors.is_empty()
            && sample.pending.is_empty()
            && sample.conditional_fileobs.is_empty()
    );
    let [(candidate_key, candidate_row)] = sample.fileobs.as_slice() else {
        panic!("{name}: one candidate FILEOBS expected");
    };
    assert_eq!(candidate_key, &key);
    let writer_result = &sample.results[&artifact.0];

    // Command effects before the command, and the sample's own read-only discipline.
    assert_eq!(s.st.files.rt.fileobs[&key], prior);
    assert_eq!((artifact.0, tc.root.clone()), key);
    assert_eq!(tip_state(&s), graph_before);
    assert_eq!(graph_before.live(artifact).unwrap().uid, uid);
    assert_eq!(file_node(&s, artifact.0), versioned);
    assert_eq!(s.st.dag.live("main").unwrap().tip, tip);
    assert_eq!(s.st.files.runtime(), rt);
    assert_eq!(s.st.files.fs, pre_fs);
    assert_eq!(s.st.files.git, pre_git);
    assert_eq!(
        (
            s.st.env.wall_ms,
            s.st.hlc,
            s.st.n,
            s.st.commit_seq,
            s.st.next_id
        ),
        counters
    );
    assert_eq!(s.st.idem.entries.keys().copied().collect::<Vec<_>>(), keys);

    r14_e3d_check_native(failures, name, "writer", writer_result);
    r14_e3d_compare_outcome(failures, name, "writer", &case.writer, writer_result);

    // The real keyed, non-dry install over the same singleton live artifact.
    let landed = s.ok(i14_sync(), writer_ctx);
    assert_eq!((landed.outcome, landed.exit), (Outcome::Ok, 0));
    assert_eq!(landed.key.as_deref(), Some(R14_E3D_EXPERIMENT_KEY));
    assert_eq!(
        row(&landed, "states"),
        format!(r#"{{"{}":1}}"#, writer_result.state.name())
    );
    assert_eq!(row(&landed, "rebound"), "[]");
    assert_eq!(row(&landed, "pending"), "0");
    assert_eq!(row(&landed, "commit"), "null");
    assert_eq!(
        (landed.rev, landed.rev_new, landed.commit),
        (tip, None, tip)
    );
    assert!(landed.diff.is_empty());

    let saved = s.st.files.rt.fileobs[&key].clone();
    assert_eq!(
        &saved, candidate_row,
        "{name}: real installed keyed FILEOBS"
    );
    let graph_after = tip_state(&s);
    assert_eq!(graph_after, graph_before);
    assert_eq!(graph_after.live(artifact).unwrap().uid, uid);
    assert_eq!(file_node(&s, artifact.0), versioned);
    assert_eq!(s.st.dag.live("main").unwrap().tip, tip);

    r14_e3d_check_row(failures, name, &prior, &saved, &sampled.q, &sampled.oid);
    r14_e3d_compare_row(failures, name, &case.row, &saved);

    // The independent settle-disabled read over the actual post-command state.
    let reader = s.st.resolve(&ctx, false).unwrap();
    let read_tree = s.st.tree_ctx(&reader, &ctx).unwrap();
    assert_eq!(read_tree, tc);
    let runtime_after_settle = s.st.files.runtime();
    let read =
        s.st.resolve_node(&graph_after, tip, &read_tree, &reader.branch, artifact);
    r14_e3d_check_native(failures, name, "reader", &read);
    r14_e3d_compare_outcome(failures, name, "reader", &case.reader, &read);

    assert_eq!(s.st.files.runtime(), runtime_after_settle);
    assert_eq!(s.st.files.rt.fileobs[&key], saved);
    assert_eq!(s.st.files.fs, pre_fs);
    assert_eq!(s.st.files.git, pre_git);
    assert_eq!(s.st.dag.live("main").unwrap().tip, tip);
    assert_eq!(tip_state(&s), graph_before);

    eprintln!(
        "U613 ARM {name} mode={} child-id={} size={} time-bucket={} raw-distinct={} versioned-oid={} last-oid={} writer={} reader={} row-state={} observed-source={}",
        case.mode.name(),
        sampled.same_child_id,
        sampled.same_size,
        sampled.same_bucket,
        sampled.distinct_raw,
        sampled.same_versioned_oid,
        sampled.same_last_oid,
        writer_result.state.code(),
        read.state.code(),
        saved
            .recorded
            .as_ref()
            .map(|(state, _)| state.code())
            .unwrap_or(0),
        saved
            .readback
            .as_ref()
            .map(|readback| readback.disk_path.as_str())
            .unwrap_or("-"),
    );
}

/// Check the E3d exact-admission reader leaf against the admitted expected-only artifact ([F20 §5.3]).
#[test]
fn r14_e3d_independent_fixture() {
    use std::fs::File;
    use std::io::{ErrorKind, Read};

    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/r4/cases/r14-e3d.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!(
                "R14_E3D_INPUT_ABSENT: File::open {}: {error}",
                path.display()
            );
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take((R14_E3D_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let cases = r14_e3d_expectations(&bytes)
        .unwrap_or_else(|reason| panic!("{}: {reason}", path.display()));

    let mut failures = Vec::new();
    for case in &cases {
        r14_e3d_check_case(case, &mut failures);
    }
    assert!(
        failures.is_empty(),
        "E3d observation mismatches:\n{}",
        failures.join("\n")
    );
}

const R14_TWINS_CAP: usize = 1 << 20;
const R14_TWINS_HEADER: &str = "r14-twins-v1";
const R14_TWINS_FIXTURE: &str = "../../fixtures/r4/cases/r14-twins.cases";
const R14_TWINS_ROOT: &str = "/r14-twins-root";
const R14_TWINS_SIZE_LIMIT: u64 = 32;
const R14_TWINS_SETTLE_HLC: u64 = 0;
const R14_TWINS_UNAVAILABLE_BYTES: &[u8] = b"r14-twins-unavailable";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R14TwinsGit {
    Absent,
    Present,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R14TwinsGitKind {
    Blob,
    Link,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14TwinsGitEntry {
    path: String,
    kind: R14TwinsGitKind,
    oid: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R14TwinsNodeStatus {
    Present,
    Planned,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14TwinsNode {
    uid: String,
    path: String,
    status: R14TwinsNodeStatus,
    last_oid: R14TwinsLastOid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum R14TwinsLastOid {
    Oid(String),
    NoneValue,
    NoRow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14TwinsDisk {
    path: String,
    state: R14TwinsDiskState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum R14TwinsDiskState {
    Ok {
        id: R14TwinsId,
        content: R14TwinsContent,
    },
    Fail,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum R14TwinsId {
    Zero,
    Token(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum R14TwinsContent {
    Available(String),
    Unavailable(R14TwinsReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R14TwinsReason {
    Size,
    CloudOnly,
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum R14TwinsOutcome {
    Continues,
    MissingNotRepresentable,
    AmbiguousNormalization,
    AmbiguousCase,
    Unverified(R14TwinsReason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14TwinsExpect {
    uid: String,
    outcome: R14TwinsOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14TwinsCase {
    id: String,
    content_algo: Algo,
    git_algo: Algo,
    git: R14TwinsGit,
    git_entries: Vec<R14TwinsGitEntry>,
    nodes: Vec<R14TwinsNode>,
    disk: Vec<R14TwinsDisk>,
    expects: Vec<R14TwinsExpect>,
}

struct R14TwinsBound {
    view: crate::r4::cascade::View,
    fs: crate::r4::tree::Fs,
    git: crate::r4::git::Git,
    runtime: crate::r4::cascade::Runtime,
    reader: crate::r4::cascade::Params,
    writer: crate::r4::cascade::Params,
}

fn r14_twins_fields(line: &str) -> Result<Vec<&str>, &'static str> {
    let fields: Vec<&str> = line.split(' ').collect();
    if fields.iter().any(|field| field.is_empty()) {
        return Err("empty field");
    }
    Ok(fields)
}

fn r14_twins_head(line: &str) -> Result<(&str, Vec<&str>), &'static str> {
    let fields = r14_twins_fields(line)?;
    if fields.len() < 2 || fields[0] != "%%" {
        return Err("directive name or order");
    }
    Ok((fields[1], fields))
}

fn r14_twins_directive<'a>(
    line: &'a str,
    name: &str,
    arity: usize,
) -> Result<Vec<&'a str>, &'static str> {
    let fields = r14_twins_fields(line)?;
    if fields.len() < 2 || fields[0] != "%%" || fields[1] != name {
        return Err("directive name or order");
    }
    if fields.len() != arity {
        return Err("directive arity");
    }
    Ok(fields)
}

fn r14_twins_case_id(token: &str) -> bool {
    !token.is_empty()
        && token.split('-').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

fn r14_twins_algo(token: &str) -> Option<Algo> {
    match token {
        "sha1" => Some(Algo::Sha1),
        "sha256" => Some(Algo::Sha256),
        _ => None,
    }
}

fn r14_twins_stored_path(s: &str) -> bool {
    crate::r4::path::stored_rel_path(s).is_ok()
}

fn r14_twins_hex4(chars: &[char], start: usize, end: usize) -> Result<u32, &'static str> {
    if start + 4 > end {
        return Err("path literal");
    }
    let mut value = 0u32;
    for &c in &chars[start..start + 4] {
        if !c.is_ascii_hexdigit() {
            return Err("path literal");
        }
        value = (value << 4) | c.to_digit(16).ok_or("path literal")?;
    }
    Ok(value)
}

fn r14_twins_decode_path(token: &str) -> Result<String, &'static str> {
    if token.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err("path literal");
    }
    let chars: Vec<char> = token.chars().collect();
    if chars.len() < 2 || chars[0] != '"' || chars[chars.len() - 1] != '"' {
        return Err("path literal");
    }
    let end = chars.len() - 1;
    let mut out = String::new();
    let mut i = 1usize;
    while i < end {
        let c = chars[i];
        if c == '"' || (c as u32) < 0x20 {
            return Err("path literal");
        }
        if c == '\\' {
            i += 1;
            if i >= end {
                return Err("path literal");
            }
            match chars[i] {
                '"' => {
                    out.push('"');
                    i += 1;
                }
                '\\' => {
                    out.push('\\');
                    i += 1;
                }
                '/' => {
                    out.push('/');
                    i += 1;
                }
                'b' => {
                    out.push('\u{0008}');
                    i += 1;
                }
                'f' => {
                    out.push('\u{000C}');
                    i += 1;
                }
                'n' => {
                    out.push('\n');
                    i += 1;
                }
                'r' => {
                    out.push('\r');
                    i += 1;
                }
                't' => {
                    out.push('\t');
                    i += 1;
                }
                'u' => {
                    let high = r14_twins_hex4(&chars, i + 1, end)?;
                    i += 5;
                    if (0xD800..=0xDBFF).contains(&high) {
                        if i + 6 > end || chars[i] != '\\' || chars[i + 1] != 'u' {
                            return Err("path literal");
                        }
                        let low = r14_twins_hex4(&chars, i + 2, end)?;
                        i += 6;
                        if !(0xDC00..=0xDFFF).contains(&low) {
                            return Err("path literal");
                        }
                        let code = 0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00);
                        out.push(char::from_u32(code).ok_or("path literal")?);
                    } else if (0xDC00..=0xDFFF).contains(&high) {
                        return Err("path literal");
                    } else {
                        out.push(char::from_u32(high).ok_or("path literal")?);
                    }
                }
                _ => return Err("path literal"),
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    if i != end {
        return Err("path literal");
    }
    if !r14_twins_stored_path(&out) {
        return Err("path token");
    }
    for segment in out.split('/') {
        if !crate::r4::path::representable(crate::r4::path::Os::Linux, segment) {
            return Err("path token");
        }
    }
    Ok(out)
}

fn r14_twins_token_syntax(token: &str) -> bool {
    let mut bytes = token.bytes();
    match bytes.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    bytes.all(|byte| byte.is_ascii_alphanumeric())
}

fn r14_twins_uid_token(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn r14_twins_oid_token(token: &str) -> bool {
    r14_twins_token_syntax(token) && token != "none"
}

fn r14_twins_last_oid(token: &str) -> Result<R14TwinsLastOid, &'static str> {
    if token == "none" {
        return Ok(R14TwinsLastOid::NoneValue);
    }
    if token == "-" {
        return Ok(R14TwinsLastOid::NoRow);
    }
    if r14_twins_oid_token(token) {
        return Ok(R14TwinsLastOid::Oid(token.to_string()));
    }
    Err("last_oid token")
}

fn r14_twins_id_token(token: &str) -> Result<R14TwinsId, &'static str> {
    if token == "0" {
        return Ok(R14TwinsId::Zero);
    }
    if r14_twins_token_syntax(token) && token != "none" {
        return Ok(R14TwinsId::Token(token.to_string()));
    }
    Err("id token")
}

fn r14_twins_reason(token: &str) -> Option<R14TwinsReason> {
    match token {
        "size" => Some(R14TwinsReason::Size),
        "cloud-only" => Some(R14TwinsReason::CloudOnly),
        "unreadable" => Some(R14TwinsReason::Unreadable),
        _ => None,
    }
}

fn r14_twins_content(token: &str) -> Result<R14TwinsContent, &'static str> {
    if let Some(rest) = token.strip_prefix("unavailable:") {
        let reason = r14_twins_reason(rest).ok_or("reason token")?;
        return Ok(R14TwinsContent::Unavailable(reason));
    }
    if r14_twins_oid_token(token) {
        return Ok(R14TwinsContent::Available(token.to_string()));
    }
    Err("content token")
}

fn r14_twins_outcome(token: &str) -> Result<R14TwinsOutcome, &'static str> {
    match token {
        "continues" => Ok(R14TwinsOutcome::Continues),
        "missing-not-representable" => Ok(R14TwinsOutcome::MissingNotRepresentable),
        "ambiguous-normalization" => Ok(R14TwinsOutcome::AmbiguousNormalization),
        "ambiguous-case" => Ok(R14TwinsOutcome::AmbiguousCase),
        _ => {
            if let Some(rest) = token.strip_prefix("unverified:") {
                let reason = r14_twins_reason(rest).ok_or("reason token")?;
                Ok(R14TwinsOutcome::Unverified(reason))
            } else {
                Err("outcome token")
            }
        }
    }
}

fn r14_twins_cases(bytes: &[u8]) -> Result<Vec<R14TwinsCase>, &'static str> {
    if bytes.len() > R14_TWINS_CAP {
        return Err("file byte cap");
    }
    if bytes.is_empty()
        || *bytes.last().ok_or("printable ASCII with terminal LF")? != b'\n'
        || bytes
            .iter()
            .any(|&byte| byte != b'\n' && !(0x20..=0x7E).contains(&byte))
    {
        return Err("printable ASCII with terminal LF");
    }
    let text = std::str::from_utf8(&bytes[..bytes.len() - 1]).expect("ASCII");
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.first().copied() != Some(R14_TWINS_HEADER) {
        return Err("version header");
    }
    let rest = &lines[1..];
    if rest.is_empty() {
        return Err("missing case block");
    }
    let mut blocks: Vec<Vec<&str>> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in rest {
        if line.is_empty() {
            if current.is_empty() || current.last().copied() != Some("%% end") {
                return Err("case separator");
            }
            blocks.push(std::mem::take(&mut current));
        } else {
            current.push(line);
        }
    }
    if current.is_empty() {
        return Err("extra data after the final case");
    }
    blocks.push(current);
    let mut cases = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    for block in blocks {
        let case = r14_twins_case_block(&block)?;
        if !ids.insert(case.id.clone()) {
            return Err("duplicate case ID");
        }
        cases.push(case);
    }
    Ok(cases)
}

fn r14_twins_case_block(lines: &[&str]) -> Result<R14TwinsCase, &'static str> {
    if lines.is_empty() {
        return Err("missing case block");
    }
    let mut idx = 0usize;
    let next_line = |at: usize| lines.get(at).copied().ok_or("directive name or order");

    let fields = r14_twins_directive(next_line(idx)?, "case", 3)?;
    if !r14_twins_case_id(fields[2]) {
        return Err("case ID");
    }
    let id = fields[2].to_string();
    idx += 1;

    let fields = r14_twins_directive(next_line(idx)?, "content-algorithm", 3)?;
    let content_algo = r14_twins_algo(fields[2]).ok_or("algorithm token")?;
    idx += 1;

    let fields = r14_twins_directive(next_line(idx)?, "git-algorithm", 3)?;
    let git_algo = r14_twins_algo(fields[2]).ok_or("algorithm token")?;
    idx += 1;

    let fields = r14_twins_directive(next_line(idx)?, "git", 3)?;
    let git = match fields[2] {
        "absent" => R14TwinsGit::Absent,
        "present" => R14TwinsGit::Present,
        _ => return Err("directive name or order"),
    };
    idx += 1;

    let mut git_entries = Vec::new();
    let mut git_entry_paths = std::collections::BTreeSet::new();
    while idx < lines.len() {
        let (name, _) = r14_twins_head(lines[idx])?;
        if name != "git-entry" {
            break;
        }
        let fields = r14_twins_directive(lines[idx], "git-entry", 5)?;
        if git == R14TwinsGit::Absent {
            return Err("git-entry without git");
        }
        let path = r14_twins_decode_path(fields[2])?;
        let kind = match fields[3] {
            "blob" => R14TwinsGitKind::Blob,
            "link" => R14TwinsGitKind::Link,
            _ => return Err("git kind"),
        };
        if !r14_twins_oid_token(fields[4]) {
            return Err("oid token");
        }
        if !git_entry_paths.insert(path.clone()) {
            return Err("duplicate path");
        }
        git_entries.push(R14TwinsGitEntry {
            path,
            kind,
            oid: fields[4].to_string(),
        });
        idx += 1;
    }

    let mut nodes = Vec::new();
    let mut uids = std::collections::BTreeSet::new();
    let mut live_paths = std::collections::BTreeSet::new();
    while idx < lines.len() {
        let (name, _) = r14_twins_head(lines[idx])?;
        if name != "node" {
            break;
        }
        let fields = r14_twins_directive(lines[idx], "node", 6)?;
        let uid = fields[2];
        if !r14_twins_uid_token(uid) {
            return Err("uid token");
        }
        if !uids.insert(uid.to_string()) {
            return Err("duplicate uid");
        }
        let path = r14_twins_decode_path(fields[3])?;
        let status = match fields[4] {
            "present" => R14TwinsNodeStatus::Present,
            "planned" => R14TwinsNodeStatus::Planned,
            "removed" => R14TwinsNodeStatus::Removed,
            _ => return Err("node status"),
        };
        let last_oid = r14_twins_last_oid(fields[5])?;
        if matches!(
            status,
            R14TwinsNodeStatus::Present | R14TwinsNodeStatus::Planned
        ) && !live_paths.insert(path.clone())
        {
            return Err("duplicate live node path");
        }
        nodes.push(R14TwinsNode {
            uid: uid.to_string(),
            path,
            status,
            last_oid,
        });
        idx += 1;
    }
    if nodes.is_empty() {
        return Err("directive name or order");
    }

    let mut disk = Vec::new();
    let mut disk_paths = std::collections::BTreeSet::new();
    while idx < lines.len() {
        let (name, _) = r14_twins_head(lines[idx])?;
        if name != "disk" {
            break;
        }
        let fields = r14_twins_directive(lines[idx], "disk", 6)?;
        let path = r14_twins_decode_path(fields[2])?;
        if !disk_paths.insert(path.clone()) {
            return Err("duplicate path");
        }
        let state = match fields[3] {
            "ok" => R14TwinsDiskState::Ok {
                id: r14_twins_id_token(fields[4])?,
                content: r14_twins_content(fields[5])?,
            },
            "fail" => {
                if fields[4] != "-" {
                    return Err("fail id");
                }
                if fields[5] != "-" {
                    return Err("fail content");
                }
                R14TwinsDiskState::Fail
            }
            _ => return Err("disk state"),
        };
        disk.push(R14TwinsDisk { path, state });
        idx += 1;
    }

    let mut has_zero = false;
    let mut has_nonzero = false;
    let mut class_content: std::collections::BTreeMap<String, R14TwinsContent> =
        std::collections::BTreeMap::new();
    for d in &disk {
        if let R14TwinsDiskState::Ok { id, content } = &d.state {
            match id {
                R14TwinsId::Zero => has_zero = true,
                R14TwinsId::Token(token) => {
                    has_nonzero = true;
                    match class_content.entry(token.clone()) {
                        std::collections::btree_map::Entry::Occupied(entry) => {
                            if entry.get() != content {
                                return Err("class content mismatch");
                            }
                        }
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            entry.insert(content.clone());
                        }
                    }
                }
            }
        }
    }
    if has_zero && has_nonzero {
        return Err("mixed id kind");
    }
    for d in &disk {
        if !matches!(d.state, R14TwinsDiskState::Ok { .. }) {
            continue;
        }
        let prefix = format!("{}/", d.path);
        if disk
            .iter()
            .any(|other| other.path != d.path && other.path.starts_with(&prefix))
        {
            return Err("tree path conflict");
        }
    }

    let mut expects = Vec::new();
    let mut expect_uids = std::collections::BTreeSet::new();
    while idx < lines.len() {
        let (name, _) = r14_twins_head(lines[idx])?;
        if name != "expect" {
            break;
        }
        let fields = r14_twins_directive(lines[idx], "expect", 4)?;
        let uid = fields[2];
        if !nodes
            .iter()
            .any(|node| node.uid == uid && node.status != R14TwinsNodeStatus::Removed)
        {
            return Err("expect uid");
        }
        if !expect_uids.insert(uid.to_string()) {
            return Err("duplicate expectation");
        }
        expects.push(R14TwinsExpect {
            uid: uid.to_string(),
            outcome: r14_twins_outcome(fields[3])?,
        });
        idx += 1;
    }
    for node in &nodes {
        if node.status != R14TwinsNodeStatus::Removed && !expect_uids.contains(&node.uid) {
            return Err("missing expectation");
        }
    }
    for expect in &expects {
        let node = nodes
            .iter()
            .find(|node| node.uid == expect.uid)
            .ok_or("expect uid")?;
        if node.status == R14TwinsNodeStatus::Planned
            && expect.outcome != R14TwinsOutcome::Continues
        {
            return Err("planned outcome");
        }
        if has_zero && expect.outcome != R14TwinsOutcome::Continues {
            return Err("zero-id outcome");
        }
    }
    r14_twins_directive(next_line(idx)?, "end", 2)?;
    idx += 1;
    if idx != lines.len() {
        return Err("extra data after the final case");
    }
    if git_entries.is_empty() && git_algo != Algo::Sha1 {
        return Err("git algorithm");
    }
    Ok(R14TwinsCase {
        id,
        content_algo,
        git_algo,
        git,
        git_entries,
        nodes,
        disk,
        expects,
    })
}

fn r14_twins_token_bytes(index: usize) -> Vec<u8> {
    format!("r14-twins-cell-{index:08x}").into_bytes()
}

fn r14_twins_unavailable_bytes(reason: R14TwinsReason) -> Vec<u8> {
    match reason {
        R14TwinsReason::Size => {
            let mut bytes = R14_TWINS_UNAVAILABLE_BYTES.to_vec();
            while bytes.len() < 64 {
                bytes.extend_from_slice(R14_TWINS_UNAVAILABLE_BYTES);
            }
            bytes.truncate(64);
            bytes
        }
        R14TwinsReason::CloudOnly | R14TwinsReason::Unreadable => {
            R14_TWINS_UNAVAILABLE_BYTES.to_vec()
        }
    }
}

fn r14_twins_token_table(case: &R14TwinsCase) -> std::collections::BTreeMap<String, usize> {
    let mut tokens = std::collections::BTreeSet::new();
    for disk in &case.disk {
        if let R14TwinsDiskState::Ok {
            content: R14TwinsContent::Available(token),
            ..
        } = &disk.state
        {
            tokens.insert(token.clone());
        }
    }
    for node in &case.nodes {
        if let R14TwinsLastOid::Oid(token) = &node.last_oid {
            tokens.insert(token.clone());
        }
    }
    for entry in &case.git_entries {
        tokens.insert(entry.oid.clone());
    }
    tokens
        .into_iter()
        .enumerate()
        .map(|(index, token)| (token, index))
        .collect()
}

fn r14_twins_caps(id_kind: u8) -> crate::r4::tree::VolumeCaps {
    use crate::r4::tree::{Btime, CaseRule, VolumeCaps};
    VolumeCaps {
        id_kind,
        id_locate: id_kind != 0,
        btime: Btime::Unforgeable,
        ctime_on_rename: Some(true),
        case_rule: CaseRule::Sensitive,
        case_insensitive_default: false,
        norm_insensitive_always: false,
        norm_follows_case: false,
        cloud: true,
        clone_indicators: false,
        nominal_ns: 1,
        mtime_granularity_ns: 0,
        dir_flush_doubtful: false,
    }
}

fn r14_twins_tree(
    case: &R14TwinsCase,
    tokens: &std::collections::BTreeMap<String, usize>,
) -> Result<crate::r4::tree::Fs, &'static str> {
    use crate::r4::path::Os;
    use crate::r4::tree::TreeOp;
    let uses_zero = case.disk.iter().any(|disk| {
        matches!(
            &disk.state,
            R14TwinsDiskState::Ok {
                id: R14TwinsId::Zero,
                ..
            }
        )
    });
    let id_kind = if uses_zero { 0 } else { 3 };
    let mut fs = crate::r4::tree::Fs::default();
    fs.ensure_tree(
        R14_TWINS_ROOT,
        "r14-vol",
        r14_twins_caps(id_kind),
        Os::Linux,
    );
    let mut first_paths: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    for disk in &case.disk {
        let R14TwinsDiskState::Ok { id, content } = &disk.state else {
            continue;
        };
        if let R14TwinsId::Token(token) = id
            && let Some(first) = first_paths.get(token)
        {
            fs.hard_link(R14_TWINS_ROOT, first, &disk.path);
            continue;
        }
        let bytes = match content {
            R14TwinsContent::Available(token) => {
                let index = *tokens.get(token).ok_or("unknown token")?;
                r14_twins_token_bytes(index)
            }
            R14TwinsContent::Unavailable(reason) => r14_twins_unavailable_bytes(*reason),
        };
        fs.apply(
            R14_TWINS_ROOT,
            &TreeOp::Write {
                path: disk.path.clone(),
                bytes,
                btime_ns: None,
            },
            1_000_000,
        )
        .map_err(|_| "tree build")?;
        if matches!(
            content,
            R14TwinsContent::Unavailable(R14TwinsReason::CloudOnly)
        ) {
            fs.apply(
                R14_TWINS_ROOT,
                &TreeOp::Attrs {
                    path: disk.path.clone(),
                    set: vec!["cloud-only".to_string()],
                    clear: Vec::new(),
                },
                1_000_000,
            )
            .map_err(|_| "tree build")?;
        }
        if matches!(
            content,
            R14TwinsContent::Unavailable(R14TwinsReason::Unreadable)
        ) {
            fs.trees
                .get_mut(R14_TWINS_ROOT)
                .ok_or("tree build")?
                .set_content_unreadable(&disk.path, true)
                .map_err(|_| "tree build")?;
        }
        if let R14TwinsId::Token(token) = id {
            first_paths.insert(token.clone(), disk.path.clone());
        }
    }
    Ok(fs)
}

fn r14_twins_view(case: &R14TwinsCase) -> (crate::r4::cascade::View, Vec<u32>) {
    use crate::r4::cascade::{FileNode, View};
    use crate::r4::uid::FileStatus;
    let mut files = Vec::new();
    let mut live_ns = Vec::new();
    for (index, node) in case.nodes.iter().enumerate() {
        let n = (index + 1) as u32;
        let status = match node.status {
            R14TwinsNodeStatus::Present => FileStatus::Present,
            R14TwinsNodeStatus::Planned => FileStatus::Planned,
            R14TwinsNodeStatus::Removed => FileStatus::Removed,
        };
        if node.status != R14TwinsNodeStatus::Removed {
            live_ns.push(n);
        }
        files.push(FileNode {
            n,
            root: "project".to_string(),
            path: node.path.clone(),
            oid: None,
            bytes: None,
            observed_git: None,
            observed_blob: None,
            relink: None,
            aliases: Vec::new(),
            status,
            artifact_kind: None,
            tombstone: false,
            obs_hlc: 0,
            conflict: None,
            path_claim: false,
        });
    }
    (
        View {
            files,
            moves: std::collections::BTreeMap::new(),
            anchor_conflicts: Vec::new(),
        },
        live_ns,
    )
}

fn r14_twins_git(
    case: &R14TwinsCase,
    tokens: &std::collections::BTreeMap<String, usize>,
) -> crate::r4::git::Git {
    use crate::r4::git::{Commit, Git, Head, Repo};
    use crate::r4::text::oid;
    use crate::value::hex;
    match case.git {
        R14TwinsGit::Absent => Git::default(),
        R14TwinsGit::Present => {
            let mut tree = std::collections::BTreeMap::new();
            for entry in &case.git_entries {
                let bytes = r14_twins_token_bytes(tokens[&entry.oid]);
                let blob = hex(&oid(case.git_algo, &bytes).digest);
                tree.insert(entry.path.clone(), blob);
            }
            let mut commits = std::collections::BTreeMap::new();
            commits.insert(
                "c1".to_string(),
                Commit {
                    id: "c1".to_string(),
                    parents: Vec::new(),
                    committer_time: 0,
                    author_time: 0,
                    tree,
                },
            );
            let mut refs = std::collections::BTreeMap::new();
            refs.insert("refs/heads/main".to_string(), "c1".to_string());
            let repo = Repo {
                algo: case.git_algo,
                commits,
                refs,
                blobs: std::collections::BTreeMap::new(),
            };
            let mut repos = std::collections::BTreeMap::new();
            repos.insert("r14-twins".to_string(), repo);
            let mut heads = std::collections::BTreeMap::new();
            heads.insert(
                R14_TWINS_ROOT.to_string(),
                (
                    "r14-twins".to_string(),
                    Head::Ref("refs/heads/main".to_string()),
                ),
            );
            Git { repos, heads }
        }
    }
}

fn r14_twins_runtime(
    case: &R14TwinsCase,
    tokens: &std::collections::BTreeMap<String, usize>,
) -> crate::r4::cascade::Runtime {
    use crate::r4::cascade::{FileObs, Runtime};
    use crate::r4::text::oid;
    let mut runtime = Runtime::default();
    for (index, node) in case.nodes.iter().enumerate() {
        let n = (index + 1) as u32;
        let last_oid = match &node.last_oid {
            R14TwinsLastOid::Oid(token) => {
                let token_index = tokens[token];
                Some(oid(case.content_algo, &r14_twins_token_bytes(token_index)))
            }
            R14TwinsLastOid::NoneValue => None,
            R14TwinsLastOid::NoRow => continue,
        };
        runtime.fileobs.insert(
            (n, R14_TWINS_ROOT.to_string()),
            FileObs {
                last_oid,
                size: u64::MAX,
                mtime_ns: i64::MIN,
                ..FileObs::default()
            },
        );
    }
    runtime
}

fn r14_twins_params(
    case: &R14TwinsCase,
) -> (crate::r4::cascade::Params, crate::r4::cascade::Params) {
    use crate::r4::cascade::{MAX_READ_BYTES, Params};
    let size_limited = case.disk.iter().any(|disk| {
        matches!(
            &disk.state,
            R14TwinsDiskState::Ok {
                content: R14TwinsContent::Unavailable(R14TwinsReason::Size),
                ..
            }
        )
    });
    let reader = Params {
        algo: case.content_algo,
        max_read_bytes: Some(if size_limited {
            R14_TWINS_SIZE_LIMIT
        } else {
            MAX_READ_BYTES
        }),
        ..Params::default()
    };
    let mut writer = reader.clone();
    writer.settle = true;
    writer.writer = true;
    (reader, writer)
}

fn r14_twins_build(case: &R14TwinsCase) -> Result<R14TwinsBound, &'static str> {
    let tokens = r14_twins_token_table(case);
    let fs = r14_twins_tree(case, &tokens)?;
    let (view, _) = r14_twins_view(case);
    let git = r14_twins_git(case, &tokens);
    let runtime = r14_twins_runtime(case, &tokens);
    let (reader, writer) = r14_twins_params(case);
    Ok(R14TwinsBound {
        view,
        fs,
        git,
        runtime,
        reader,
        writer,
    })
}

fn r14_twins_classify(result: &crate::r4::cascade::FileResult) -> R14TwinsOutcome {
    use crate::r4::strings::State;
    let has = |code: u8| result.details.iter().any(|detail| detail.code == code);
    match result.state {
        State::Missing if has(44) => R14TwinsOutcome::MissingNotRepresentable,
        State::Ambiguous if has(27) => R14TwinsOutcome::AmbiguousNormalization,
        State::Ambiguous if has(26) => R14TwinsOutcome::AmbiguousCase,
        State::Unverified if has(58) => R14TwinsOutcome::Unverified(R14TwinsReason::Size),
        State::Unverified if has(54) => R14TwinsOutcome::Unverified(R14TwinsReason::CloudOnly),
        State::Unverified if has(59) => R14TwinsOutcome::Unverified(R14TwinsReason::Unreadable),
        _ => R14TwinsOutcome::Continues,
    }
}

fn r14_twins_compare(
    failures: &mut Vec<String>,
    case: &str,
    uid: &str,
    mode: &str,
    expected: &R14TwinsOutcome,
    observed: &R14TwinsOutcome,
) {
    if expected != observed {
        failures.push(format!(
            "{case} {uid} {mode}: expected {expected:?}, observed {observed:?}"
        ));
    }
}

fn r14_twins_check_case(case: &R14TwinsCase, failures: &mut Vec<String>) {
    use crate::r4::cascade::resolve_file;
    use crate::r4::settle::settle;
    use crate::r4::uid::FileStatus;
    let bound = match r14_twins_build(case) {
        Ok(bound) => bound,
        Err(reason) => {
            failures.push(format!("{} build: {reason}", case.id));
            return;
        }
    };
    let live_ns: Vec<u32> = bound
        .view
        .files
        .iter()
        .filter(|node| node.status != FileStatus::Removed)
        .map(|node| node.n)
        .collect();
    let settled = settle(
        &live_ns,
        &bound.view,
        &bound.fs,
        &bound.git,
        &bound.runtime,
        R14_TWINS_ROOT,
        &bound.writer,
        R14_TWINS_SETTLE_HLC,
    );
    for (index, node) in case.nodes.iter().enumerate() {
        if node.status == R14TwinsNodeStatus::Removed {
            continue;
        }
        let n = (index + 1) as u32;
        let Some(expect) = case.expects.iter().find(|expect| expect.uid == node.uid) else {
            failures.push(format!("{} {} missing expect", case.id, node.uid));
            continue;
        };
        let file_node = bound
            .view
            .files
            .iter()
            .find(|file| file.n == n)
            .expect("live node is in the view");
        let reader_result = resolve_file(
            file_node,
            &bound.view,
            &bound.fs,
            &bound.git,
            &bound.runtime,
            R14_TWINS_ROOT,
            &bound.reader,
        );
        r14_twins_compare(
            failures,
            &case.id,
            &node.uid,
            "reader",
            &expect.outcome,
            &r14_twins_classify(&reader_result),
        );
        match settled.results.get(&n) {
            Some(writer_result) => r14_twins_compare(
                failures,
                &case.id,
                &node.uid,
                "writer",
                &expect.outcome,
                &r14_twins_classify(writer_result),
            ),
            None => failures.push(format!("{} {} writer: no result", case.id, node.uid)),
        }
    }
}

fn r14_twins_controls() {
    r14_twins_control_positive();
    r14_twins_control_negative();
}

fn r14_twins_control_positive() {
    use crate::r4::cascade::resolve_file;
    use crate::value::Algo;
    let input = concat!(
        "r14-twins-v1\n",
        "%% case ctrl-one\n",
        "%% content-algorithm sha1\n",
        "%% git-algorithm sha1\n",
        "%% git absent\n",
        "%% node n1 \"Docs/Plan.md\" present O1\n",
        "%% disk \"Docs/Plan.md\" ok id1 O1\n",
        "%% expect n1 continues\n",
        "%% end\n",
        "\n",
        "%% case ctrl-two\n",
        "%% content-algorithm sha256\n",
        "%% git-algorithm sha1\n",
        "%% git present\n",
        "%% git-entry \"other.md\" blob G1\n",
        "%% node n2 \"docs/plan.md\" planned O2\n",
        "%% node n3 \"other.md\" present -\n",
        "%% disk \"docs/plan.md\" ok id2 O2\n",
        "%% expect n2 continues\n",
        "%% expect n3 continues\n",
        "%% end\n",
    );
    let cases = r14_twins_cases(input.as_bytes()).expect("positive parser control");
    assert_eq!(cases.len(), 2);
    let first = &cases[0];
    assert_eq!(first.id, "ctrl-one");
    assert_eq!(first.content_algo, Algo::Sha1);
    assert_eq!(first.git_algo, Algo::Sha1);
    assert_eq!(first.git, R14TwinsGit::Absent);
    assert!(first.git_entries.is_empty());
    assert_eq!(first.nodes.len(), 1);
    assert_eq!(first.nodes[0].uid, "n1");
    assert_eq!(first.nodes[0].path, "Docs/Plan.md");
    assert_eq!(first.nodes[0].status, R14TwinsNodeStatus::Present);
    assert_eq!(first.nodes[0].last_oid, R14TwinsLastOid::Oid("O1".into()));
    assert_eq!(first.disk.len(), 1);
    assert_eq!(first.disk[0].path, "Docs/Plan.md");
    assert_eq!(
        first.disk[0].state,
        R14TwinsDiskState::Ok {
            id: R14TwinsId::Token("id1".into()),
            content: R14TwinsContent::Available("O1".into()),
        }
    );
    assert_eq!(
        first.expects,
        vec![R14TwinsExpect {
            uid: "n1".into(),
            outcome: R14TwinsOutcome::Continues,
        }]
    );

    let second = &cases[1];
    assert_eq!(second.id, "ctrl-two");
    assert_eq!(second.content_algo, Algo::Sha256);
    assert_eq!(second.git_algo, Algo::Sha1);
    assert_eq!(second.git, R14TwinsGit::Present);
    assert_eq!(second.git_entries.len(), 1);
    assert_eq!(second.git_entries[0].path, "other.md");
    assert_eq!(second.git_entries[0].kind, R14TwinsGitKind::Blob);
    assert_eq!(second.git_entries[0].oid, "G1");
    assert_eq!(second.nodes.len(), 2);
    assert_eq!(second.nodes[0].uid, "n2");
    assert_eq!(second.nodes[0].path, "docs/plan.md");
    assert_eq!(second.nodes[0].status, R14TwinsNodeStatus::Planned);
    assert_eq!(second.nodes[0].last_oid, R14TwinsLastOid::Oid("O2".into()));
    assert_eq!(second.nodes[1].uid, "n3");
    assert_eq!(second.nodes[1].path, "other.md");
    assert_eq!(second.nodes[1].status, R14TwinsNodeStatus::Present);
    assert_eq!(second.nodes[1].last_oid, R14TwinsLastOid::NoRow);
    assert_eq!(second.disk.len(), 1);
    assert_eq!(
        second.disk[0].state,
        R14TwinsDiskState::Ok {
            id: R14TwinsId::Token("id2".into()),
            content: R14TwinsContent::Available("O2".into()),
        }
    );
    assert_eq!(
        second.expects,
        vec![
            R14TwinsExpect {
                uid: "n2".into(),
                outcome: R14TwinsOutcome::Continues,
            },
            R14TwinsExpect {
                uid: "n3".into(),
                outcome: R14TwinsOutcome::Continues,
            },
        ]
    );
    assert_eq!(
        r14_twins_decode_path("\"Docs\\/Plan.md\"").expect("escaped slash"),
        "Docs/Plan.md"
    );
    assert_eq!(
        r14_twins_decode_path("\"caf\\u00e9.md\"").expect("unicode escape"),
        "caf\u{00e9}.md"
    );
    assert_eq!(
        r14_twins_decode_path("\"\\ud83d\\ude00\"").expect("surrogate pair"),
        "\u{1f600}"
    );
    assert!(
        r14_twins_cases(base_zero().as_bytes()).is_ok(),
        "zero-id case must parse"
    );

    let fold_case = R14TwinsCase {
        id: "ctrl-fold-match".to_string(),
        content_algo: Algo::Sha1,
        git_algo: Algo::Sha1,
        git: R14TwinsGit::Absent,
        git_entries: Vec::new(),
        nodes: vec![
            R14TwinsNode {
                uid: "a".to_string(),
                path: "Docs/Plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::Oid("T1".to_string()),
            },
            R14TwinsNode {
                uid: "b".to_string(),
                path: "docs/plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::Oid("T2".to_string()),
            },
        ],
        disk: vec![
            R14TwinsDisk {
                path: "Docs/Plan.md".to_string(),
                state: R14TwinsDiskState::Ok {
                    id: R14TwinsId::Token("id1".to_string()),
                    content: R14TwinsContent::Available("T1".to_string()),
                },
            },
            R14TwinsDisk {
                path: "docs/plan.md".to_string(),
                state: R14TwinsDiskState::Ok {
                    id: R14TwinsId::Token("id1".to_string()),
                    content: R14TwinsContent::Available("T1".to_string()),
                },
            },
        ],
        expects: vec![
            R14TwinsExpect {
                uid: "a".to_string(),
                outcome: R14TwinsOutcome::Continues,
            },
            R14TwinsExpect {
                uid: "b".to_string(),
                outcome: R14TwinsOutcome::MissingNotRepresentable,
            },
        ],
    };
    let mut failures = Vec::new();
    r14_twins_check_case(&fold_case, &mut failures);
    assert!(
        failures.is_empty(),
        "positive fold match: {}",
        failures.join("; ")
    );
    let bound = r14_twins_build(&fold_case).expect("positive fold case builds");
    let node_a = bound
        .view
        .files
        .iter()
        .find(|file| file.n == 1)
        .expect("node a");
    let read_a = resolve_file(
        node_a,
        &bound.view,
        &bound.fs,
        &bound.git,
        &bound.runtime,
        R14_TWINS_ROOT,
        &bound.reader,
    );
    assert_eq!(read_a.state, crate::r4::strings::State::Ok);
    assert_eq!(r14_twins_classify(&read_a), R14TwinsOutcome::Continues);

    let git_case = R14TwinsCase {
        id: "ctrl-git-match".to_string(),
        content_algo: Algo::Sha1,
        git_algo: Algo::Sha1,
        git: R14TwinsGit::Present,
        git_entries: vec![R14TwinsGitEntry {
            path: "Docs/Plan.md".to_string(),
            kind: R14TwinsGitKind::Blob,
            oid: "T1".to_string(),
        }],
        nodes: vec![
            R14TwinsNode {
                uid: "a".to_string(),
                path: "Docs/Plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::NoRow,
            },
            R14TwinsNode {
                uid: "b".to_string(),
                path: "docs/plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::NoRow,
            },
        ],
        disk: fold_case.disk.clone(),
        expects: fold_case.expects.clone(),
    };
    let mut failures = Vec::new();
    r14_twins_check_case(&git_case, &mut failures);
    assert!(
        failures.is_empty(),
        "positive git match: {}",
        failures.join("; ")
    );

    let ambiguous_case = R14TwinsCase {
        id: "ctrl-ambiguous-case".to_string(),
        content_algo: Algo::Sha1,
        git_algo: Algo::Sha1,
        git: R14TwinsGit::Absent,
        git_entries: Vec::new(),
        nodes: vec![
            R14TwinsNode {
                uid: "a".to_string(),
                path: "Docs/Plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::Oid("T2".to_string()),
            },
            R14TwinsNode {
                uid: "b".to_string(),
                path: "docs/plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::Oid("T3".to_string()),
            },
        ],
        disk: fold_case.disk.clone(),
        expects: vec![
            R14TwinsExpect {
                uid: "a".to_string(),
                outcome: R14TwinsOutcome::AmbiguousCase,
            },
            R14TwinsExpect {
                uid: "b".to_string(),
                outcome: R14TwinsOutcome::AmbiguousCase,
            },
        ],
    };
    let mut failures = Vec::new();
    r14_twins_check_case(&ambiguous_case, &mut failures);
    assert!(
        failures.is_empty(),
        "positive ambiguous case: {}",
        failures.join("; ")
    );

    let normalization_case = R14TwinsCase {
        id: "ctrl-ambiguous-normalization".to_string(),
        content_algo: Algo::Sha1,
        git_algo: Algo::Sha1,
        git: R14TwinsGit::Absent,
        git_entries: Vec::new(),
        nodes: vec![
            R14TwinsNode {
                uid: "a".to_string(),
                path: "caf\u{00e9}.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::Oid("T2".to_string()),
            },
            R14TwinsNode {
                uid: "b".to_string(),
                path: "cafe\u{0301}.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::Oid("T2".to_string()),
            },
        ],
        disk: vec![
            R14TwinsDisk {
                path: "caf\u{00e9}.md".to_string(),
                state: R14TwinsDiskState::Ok {
                    id: R14TwinsId::Token("id1".to_string()),
                    content: R14TwinsContent::Available("T1".to_string()),
                },
            },
            R14TwinsDisk {
                path: "cafe\u{0301}.md".to_string(),
                state: R14TwinsDiskState::Ok {
                    id: R14TwinsId::Token("id1".to_string()),
                    content: R14TwinsContent::Available("T1".to_string()),
                },
            },
        ],
        expects: vec![
            R14TwinsExpect {
                uid: "a".to_string(),
                outcome: R14TwinsOutcome::AmbiguousNormalization,
            },
            R14TwinsExpect {
                uid: "b".to_string(),
                outcome: R14TwinsOutcome::AmbiguousNormalization,
            },
        ],
    };
    let mut failures = Vec::new();
    r14_twins_check_case(&normalization_case, &mut failures);
    assert!(
        failures.is_empty(),
        "positive ambiguous normalization: {}",
        failures.join("; ")
    );
}

fn base_zero() -> String {
    concat!(
        "r14-twins-v1\n",
        "%% case neg-zero\n",
        "%% content-algorithm sha1\n",
        "%% git-algorithm sha1\n",
        "%% git absent\n",
        "%% node n1 \"Docs/Plan.md\" present O1\n",
        "%% disk \"Docs/Plan.md\" ok 0 O1\n",
        "%% expect n1 continues\n",
        "%% end\n",
    )
    .to_string()
}

fn r14_twins_control_negative() {
    let base = concat!(
        "r14-twins-v1\n",
        "%% case neg-base\n",
        "%% content-algorithm sha1\n",
        "%% git-algorithm sha1\n",
        "%% git absent\n",
        "%% node n1 \"Docs/Plan.md\" present O1\n",
        "%% disk \"Docs/Plan.md\" ok id1 O1\n",
        "%% expect n1 continues\n",
        "%% end\n",
    );
    assert!(
        r14_twins_cases(base.as_bytes()).is_ok(),
        "negative base must parse"
    );
    let reject = |input: &str, label: &str| {
        assert!(
            r14_twins_cases(input.as_bytes()).is_err(),
            "negative control accepted: {label}"
        );
    };
    reject(&base[..base.len() - 1], "absent terminal LF");
    reject(&base.replace('\n', "\r\n"), "CRLF");
    reject(
        &base.replace("%% case neg-base", " %% case neg-base"),
        "leading space",
    );
    reject(
        &base.replace("%% case neg-base", "%%  case neg-base"),
        "double space",
    );
    reject(
        &base.replace("r14-twins-v1", "r14-twins-v2"),
        "wrong header",
    );
    let block = concat!(
        "%% case neg-base\n",
        "%% content-algorithm sha1\n",
        "%% git-algorithm sha1\n",
        "%% git absent\n",
        "%% node n1 \"Docs/Plan.md\" present O1\n",
        "%% disk \"Docs/Plan.md\" ok id1 O1\n",
        "%% expect n1 continues\n",
        "%% end\n",
    );
    let second = concat!(
        "%% case neg-two\n",
        "%% content-algorithm sha1\n",
        "%% git-algorithm sha1\n",
        "%% git absent\n",
        "%% node n1 \"Docs/Plan.md\" present O1\n",
        "%% disk \"Docs/Plan.md\" ok id1 O1\n",
        "%% expect n1 continues\n",
        "%% end\n",
    );
    reject(&format!("{base}{second}"), "missing case separator");
    reject(&format!("{base}\n"), "extra blank after final end");
    reject(
        &format!("r14-twins-v1\n{block}\n{block}"),
        "duplicate case id",
    );
    reject(
        &base.replace("expect n1 continues", "expect n1 ok"),
        "unknown outcome ok",
    );
    reject(
        &base.replace("expect n1 continues", "expect n1 unverified:budget"),
        "unverified budget",
    );
    reject(
        &base.replace("expect n1 continues", "expect n1 unverified:unstable"),
        "unverified unstable",
    );
    reject(
        &base.replace("ok id1 O1", "ok id1 sha1:abc"),
        "prefixed oid",
    );
    reject(
        &base.replace("ok id1 O1", "ok id1 none"),
        "none as content oid",
    );
    reject(
        &base.replace("ok id1 O1", "ok id1 unavailable:budget"),
        "unknown reason token",
    );
    reject(
        &base.replace("\"Docs/Plan.md\"", "Docs/Plan.md"),
        "unquoted path",
    );
    reject(
        &base.replace("\"Docs/Plan.md\"", "\"Docs\\qPlan.md\""),
        "malformed escape",
    );
    reject(&base.replace("\"Docs/Plan.md\"", "\"../x\""), "dotdot path");
    let long_path = format!("\"{}\"", "a".repeat(256));
    reject(
        &base.replace("\"Docs/Plan.md\"", &long_path),
        "segment over 255 bytes",
    );
    reject(
        &base
            .replace("present O1", "planned O1")
            .replace("expect n1 continues", "expect n1 missing-not-representable"),
        "planned non-continues",
    );
    let mixed = base
        .replace(
            "%% node n1 \"Docs/Plan.md\" present O1\n",
            "%% node n1 \"Docs/Plan.md\" present O1\n%% node n2 \"other.md\" present O1\n",
        )
        .replace(
            "%% disk \"Docs/Plan.md\" ok id1 O1\n",
            "%% disk \"Docs/Plan.md\" ok 0 O1\n%% disk \"other.md\" ok id1 O1\n",
        )
        .replace(
            "%% expect n1 continues\n",
            "%% expect n1 continues\n%% expect n2 continues\n",
        );
    reject(&mixed, "mixed id kind");
    let mismatch = base
        .replace(
            "%% node n1 \"Docs/Plan.md\" present O1\n",
            "%% node n1 \"Docs/Plan.md\" present O1\n%% node n2 \"other.md\" present O2\n",
        )
        .replace(
            "%% disk \"Docs/Plan.md\" ok id1 O1\n",
            "%% disk \"Docs/Plan.md\" ok id1 O1\n%% disk \"other.md\" ok id1 O2\n",
        )
        .replace(
            "%% expect n1 continues\n",
            "%% expect n1 continues\n%% expect n2 continues\n",
        );
    reject(&mismatch, "class content mismatch");
    reject(
        &base.replace(
            "present O1\n",
            "present O1\n%% node n2 \"Docs/Plan.md\" present O1\n",
        ),
        "duplicate live node path",
    );
    reject(
        &base.replace(
            "%% node n1",
            "%% git-entry \"other.md\" blob G1\n%% node n1",
        ),
        "git-entry without git",
    );
    reject(
        &base.replace("git-algorithm sha1", "git-algorithm sha256"),
        "git algorithm without git-entry",
    );
    reject(
        &base.replace("%% content-algorithm sha1\n", ""),
        "missing content algorithm",
    );
    reject(
        &base.replace(
            "%% content-algorithm sha1\n",
            "%% content-algorithm sha1\n%% content-algorithm sha1\n",
        ),
        "duplicated content algorithm",
    );
    reject(
        &base.replace("%% git-algorithm sha1\n", ""),
        "missing git algorithm",
    );
    reject(
        &base.replace(
            "%% git-algorithm sha1\n",
            "%% git-algorithm sha1\n%% git-algorithm sha1\n",
        ),
        "duplicated git algorithm",
    );
    reject(
        &base
            .replace("ok id1 O1", "ok 0 O1")
            .replace("expect n1 continues", "expect n1 ambiguous-case"),
        "zero-id outcome",
    );
    reject(
        &base.replace("%% expect n1 continues\n", ""),
        "missing expectation",
    );
    reject(
        &base.replace(
            "%% expect n1 continues\n",
            "%% expect n1 continues\n%% expect n1 continues\n",
        ),
        "duplicate expectation",
    );
    reject(
        &base.replace("%% end\n", "%% expect n9 continues\n%% end\n"),
        "expect unknown uid",
    );
    reject(
        &base.replace("present O1", "removed O1"),
        "expect removed node",
    );
    reject(
        &base.replace(
            "%% expect n1 continues\n",
            "%% disk \"Docs/Plan.md\" ok id1 O1\n%% expect n1 continues\n",
        ),
        "duplicate disk path",
    );
    reject(
        &base.replace(
            "%% git absent\n",
            "%% git present\n%% git-entry \"other.md\" tree O1\n",
        ),
        "invalid git kind",
    );
    reject(
        &base.replace(
            "%% git absent\n",
            "%% git present\n%% git-entry \"other.md\" blob O1\n%% git-entry \"other.md\" link O2\n",
        ),
        "duplicate git-entry path",
    );

    let no_match = R14TwinsCase {
        id: "neg-no-match".to_string(),
        content_algo: Algo::Sha1,
        git_algo: Algo::Sha1,
        git: R14TwinsGit::Absent,
        git_entries: Vec::new(),
        nodes: vec![
            R14TwinsNode {
                uid: "a".to_string(),
                path: "Docs/Plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::NoRow,
            },
            R14TwinsNode {
                uid: "b".to_string(),
                path: "docs/plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::NoRow,
            },
        ],
        disk: vec![
            R14TwinsDisk {
                path: "Docs/Plan.md".to_string(),
                state: R14TwinsDiskState::Ok {
                    id: R14TwinsId::Token("id1".to_string()),
                    content: R14TwinsContent::Available("T1".to_string()),
                },
            },
            R14TwinsDisk {
                path: "docs/plan.md".to_string(),
                state: R14TwinsDiskState::Ok {
                    id: R14TwinsId::Token("id1".to_string()),
                    content: R14TwinsContent::Available("T1".to_string()),
                },
            },
        ],
        expects: vec![
            R14TwinsExpect {
                uid: "a".to_string(),
                outcome: R14TwinsOutcome::AmbiguousCase,
            },
            R14TwinsExpect {
                uid: "b".to_string(),
                outcome: R14TwinsOutcome::AmbiguousCase,
            },
        ],
    };
    let mut failures = Vec::new();
    r14_twins_check_case(&no_match, &mut failures);
    assert!(
        failures.is_empty(),
        "negative no-match: {}",
        failures.join("; ")
    );

    let unreadable = R14TwinsCase {
        id: "neg-unreadable".to_string(),
        content_algo: Algo::Sha1,
        git_algo: Algo::Sha1,
        git: R14TwinsGit::Absent,
        git_entries: Vec::new(),
        nodes: vec![
            R14TwinsNode {
                uid: "a".to_string(),
                path: "Docs/Plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::NoRow,
            },
            R14TwinsNode {
                uid: "b".to_string(),
                path: "docs/plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::NoRow,
            },
        ],
        disk: vec![
            R14TwinsDisk {
                path: "Docs/Plan.md".to_string(),
                state: R14TwinsDiskState::Ok {
                    id: R14TwinsId::Token("id1".to_string()),
                    content: R14TwinsContent::Unavailable(R14TwinsReason::Unreadable),
                },
            },
            R14TwinsDisk {
                path: "docs/plan.md".to_string(),
                state: R14TwinsDiskState::Ok {
                    id: R14TwinsId::Token("id1".to_string()),
                    content: R14TwinsContent::Unavailable(R14TwinsReason::Unreadable),
                },
            },
        ],
        expects: vec![
            R14TwinsExpect {
                uid: "a".to_string(),
                outcome: R14TwinsOutcome::Unverified(R14TwinsReason::Unreadable),
            },
            R14TwinsExpect {
                uid: "b".to_string(),
                outcome: R14TwinsOutcome::Unverified(R14TwinsReason::Unreadable),
            },
        ],
    };
    let mut failures = Vec::new();
    r14_twins_check_case(&unreadable, &mut failures);
    assert!(
        failures.is_empty(),
        "negative unreadable: {}",
        failures.join("; ")
    );

    let single = R14TwinsCase {
        id: "neg-single".to_string(),
        content_algo: Algo::Sha1,
        git_algo: Algo::Sha1,
        git: R14TwinsGit::Absent,
        git_entries: Vec::new(),
        nodes: vec![R14TwinsNode {
            uid: "a".to_string(),
            path: "Docs/Plan.md".to_string(),
            status: R14TwinsNodeStatus::Present,
            last_oid: R14TwinsLastOid::NoRow,
        }],
        disk: vec![R14TwinsDisk {
            path: "Docs/Plan.md".to_string(),
            state: R14TwinsDiskState::Ok {
                id: R14TwinsId::Token("id1".to_string()),
                content: R14TwinsContent::Available("T1".to_string()),
            },
        }],
        expects: vec![R14TwinsExpect {
            uid: "a".to_string(),
            outcome: R14TwinsOutcome::Continues,
        }],
    };
    let mut failures = Vec::new();
    r14_twins_check_case(&single, &mut failures);
    assert!(
        failures.is_empty(),
        "negative single member: {}",
        failures.join("; ")
    );

    let zero = R14TwinsCase {
        id: "neg-zero".to_string(),
        content_algo: Algo::Sha1,
        git_algo: Algo::Sha1,
        git: R14TwinsGit::Absent,
        git_entries: Vec::new(),
        nodes: vec![
            R14TwinsNode {
                uid: "a".to_string(),
                path: "Docs/Plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::Oid("T1".to_string()),
            },
            R14TwinsNode {
                uid: "b".to_string(),
                path: "docs/plan.md".to_string(),
                status: R14TwinsNodeStatus::Present,
                last_oid: R14TwinsLastOid::Oid("T1".to_string()),
            },
        ],
        disk: vec![
            R14TwinsDisk {
                path: "Docs/Plan.md".to_string(),
                state: R14TwinsDiskState::Ok {
                    id: R14TwinsId::Zero,
                    content: R14TwinsContent::Available("T1".to_string()),
                },
            },
            R14TwinsDisk {
                path: "docs/plan.md".to_string(),
                state: R14TwinsDiskState::Ok {
                    id: R14TwinsId::Zero,
                    content: R14TwinsContent::Available("T1".to_string()),
                },
            },
        ],
        expects: vec![
            R14TwinsExpect {
                uid: "a".to_string(),
                outcome: R14TwinsOutcome::Continues,
            },
            R14TwinsExpect {
                uid: "b".to_string(),
                outcome: R14TwinsOutcome::Continues,
            },
        ],
    };
    let mut failures = Vec::new();
    r14_twins_check_case(&zero, &mut failures);
    assert!(
        failures.is_empty(),
        "negative zero id: {}",
        failures.join("; ")
    );
}

/// Reads the R14 twin-rule fixture through the public grammar and drives the real resolver over every case.
#[test]
fn r14_twins_independent_fixture() {
    use std::fs::File;
    use std::io::{ErrorKind, Read};

    r14_twins_controls();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(R14_TWINS_FIXTURE);
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!(
                "R14_TWINS_INPUT_ABSENT: File::open {}: {error}",
                path.display()
            );
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take((R14_TWINS_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let cases =
        r14_twins_cases(&bytes).unwrap_or_else(|reason| panic!("{}: {reason}", path.display()));

    let mut failures = Vec::new();
    for case in &cases {
        r14_twins_check_case(case, &mut failures);
    }
    assert!(
        failures.is_empty(),
        "R14 twin observation mismatches:\n{}",
        failures.join("\n")
    );
}

const R14_COPY_CAP: usize = 1 << 20;
const R14_COPY_HEADER: &str = "r14-copy-v1";
const R14_COPY_FIXTURE: &str = "../../fixtures/r4/cases/r14-copy.cases";
const R14_COPY_ROOT: &str = "/r14-copy-root";
const R14_COPY_VOLUME: &str = "r14-copy-volume";
const R14_COPY_REPO: &str = "r14-copy-repo";
const R14_COPY_SKEW_NS: i128 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R14CopyOs {
    Windows,
    Linux,
    Macos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R14CopyBtime {
    Absent,
    TunneledNotCopied,
    Unforgeable,
    CopiedByClones,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R14CopyGit {
    Absent,
    Present,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14CopyGitCommit {
    id: String,
    parent: Option<String>,
    committer_secs: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14CopyGitEntry {
    commit: String,
    path: String,
    blob: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R14CopyNodeStatus {
    Present,
    Planned,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14CopyNode {
    name: String,
    path: String,
    status: R14CopyNodeStatus,
    oid: String,
    last_oid: Option<String>,
    bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14CopyObs {
    name: String,
    creation_ns: i64,
    verified_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14CopyDisk {
    path: String,
    oid: String,
    creation_ns: i64,
    changetime_ns: i64,
    clone: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R14CopyMoveClass {
    Explicit,
    Confirmed,
    Committed,
    Observed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14CopyPathMove {
    class: R14CopyMoveClass,
    from: String,
    to: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14CopyLane {
    reference: String,
    globs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum R14CopyEpochKind {
    Full,
    Partial,
    LaneOwned { reference: String, same: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14CopyEpoch {
    kind: R14CopyEpochKind,
    hlc: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum R14CopyCommand {
    Read,
    Settle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum R14CopyExpect {
    MovedAuto(String),
    IdenticalCopy(String),
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct R14CopyCase {
    id: String,
    os: R14CopyOs,
    btime: R14CopyBtime,
    granularity_ns: u64,
    git: R14CopyGit,
    git_commits: Vec<R14CopyGitCommit>,
    git_entries: Vec<R14CopyGitEntry>,
    git_head: Option<String>,
    observed_git: Option<String>,
    nodes: Vec<R14CopyNode>,
    aliases: Vec<String>,
    obs: Vec<R14CopyObs>,
    dirs: Vec<String>,
    disk: Vec<R14CopyDisk>,
    path_moves: Vec<R14CopyPathMove>,
    fsintent: Option<String>,
    lanes: Vec<R14CopyLane>,
    epochs: Vec<R14CopyEpoch>,
    command: R14CopyCommand,
    settle_last: Option<u64>,
    expect: R14CopyExpect,
}

fn r14_copy_fields(line: &str) -> Result<Vec<&str>, &'static str> {
    if line.is_empty() || line.starts_with(' ') || line.ends_with(' ') {
        return Err("empty field");
    }
    let bytes = line.as_bytes();
    let mut fields = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b' ' {
            return Err("empty field");
        }
        let start = i;
        if bytes[i] == b'"' {
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                } else {
                    i += 1;
                }
            }
            if !closed || (i < bytes.len() && bytes[i] != b' ') {
                return Err("string literal");
            }
        } else {
            while i < bytes.len() && bytes[i] != b' ' {
                if bytes[i] == b'"' {
                    return Err("string literal");
                }
                i += 1;
            }
        }
        fields.push(&line[start..i]);
        if i < bytes.len() {
            i += 1;
            if i == bytes.len() {
                return Err("empty field");
            }
        }
    }
    Ok(fields)
}

fn r14_copy_head(line: &str) -> Result<(&str, Vec<&str>), &'static str> {
    let fields = r14_copy_fields(line)?;
    if fields.len() < 2 || fields[0] != "%%" {
        return Err("directive name or order");
    }
    Ok((fields[1], fields))
}

fn r14_copy_case_id(token: &str) -> bool {
    let mut bytes = token.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    bytes.all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'.'
    })
}

fn r14_copy_token(field: &str) -> Result<&str, &'static str> {
    if field.is_empty()
        || field.starts_with('"')
        || field.contains('"')
        || field.bytes().any(|byte| !(0x21..=0x7E).contains(&byte))
    {
        return Err("token");
    }
    Ok(field)
}

fn r14_copy_u64(field: &str, err: &'static str) -> Result<u64, &'static str> {
    if field.is_empty() || !field.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(err);
    }
    field.parse::<u64>().map_err(|_| err)
}

fn r14_copy_i64(field: &str, err: &'static str) -> Result<i64, &'static str> {
    let digits = field.strip_prefix('-').unwrap_or(field);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(err);
    }
    field.parse::<i64>().map_err(|_| err)
}

fn r14_copy_hex4(chars: &[char], start: usize, end: usize) -> Result<u32, &'static str> {
    if start + 4 > end {
        return Err("string literal");
    }
    let mut value = 0u32;
    for &c in &chars[start..start + 4] {
        if !c.is_ascii_hexdigit() {
            return Err("string literal");
        }
        value = (value << 4) | c.to_digit(16).ok_or("string literal")?;
    }
    Ok(value)
}

fn r14_copy_json_string(token: &str) -> Result<String, &'static str> {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() < 2 || chars[0] != '"' || chars[chars.len() - 1] != '"' {
        return Err("string literal");
    }
    let end = chars.len() - 1;
    let mut out = String::new();
    let mut i = 1usize;
    while i < end {
        let c = chars[i];
        if c == '"' || (c as u32) < 0x20 {
            return Err("string literal");
        }
        if c == '\\' {
            i += 1;
            if i >= end {
                return Err("string literal");
            }
            match chars[i] {
                '"' => {
                    out.push('"');
                    i += 1;
                }
                '\\' => {
                    out.push('\\');
                    i += 1;
                }
                '/' => {
                    out.push('/');
                    i += 1;
                }
                'b' => {
                    out.push('\u{0008}');
                    i += 1;
                }
                'f' => {
                    out.push('\u{000C}');
                    i += 1;
                }
                'n' => {
                    out.push('\n');
                    i += 1;
                }
                'r' => {
                    out.push('\r');
                    i += 1;
                }
                't' => {
                    out.push('\t');
                    i += 1;
                }
                'u' => {
                    let high = r14_copy_hex4(&chars, i + 1, end)?;
                    i += 5;
                    if (0xD800..=0xDBFF).contains(&high) {
                        if i + 6 > end || chars[i] != '\\' || chars[i + 1] != 'u' {
                            return Err("string literal");
                        }
                        let low = r14_copy_hex4(&chars, i + 2, end)?;
                        i += 6;
                        if !(0xDC00..=0xDFFF).contains(&low) {
                            return Err("string literal");
                        }
                        let code = 0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00);
                        out.push(char::from_u32(code).ok_or("string literal")?);
                    } else if (0xDC00..=0xDFFF).contains(&high) {
                        return Err("string literal");
                    } else {
                        out.push(char::from_u32(high).ok_or("string literal")?);
                    }
                }
                _ => return Err("string literal"),
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    if i != end {
        return Err("string literal");
    }
    Ok(out)
}

fn r14_copy_path(token: &str, err: &'static str) -> Result<String, &'static str> {
    let path = r14_copy_json_string(token).map_err(|_| err)?;
    if path.is_empty() || path.starts_with('/') || path.ends_with('/') {
        return Err(err);
    }
    Ok(path)
}

fn r14_copy_dir_path(token: &str) -> Result<String, &'static str> {
    let path = r14_copy_json_string(token).map_err(|_| "dir path")?;
    if path.is_empty() || path.starts_with('/') || path.ends_with('/') {
        return Err("dir path");
    }
    Ok(path)
}

fn r14_copy_move_prefix(token: &str) -> Result<String, &'static str> {
    let path = r14_copy_json_string(token).map_err(|_| "path-move prefix")?;
    if path.is_empty() || path.starts_with('/') || !path.ends_with('/') {
        return Err("path-move prefix");
    }
    Ok(path)
}

fn r14_copy_glob(token: &str) -> Result<String, &'static str> {
    let glob = r14_copy_json_string(token).map_err(|_| "glob literal")?;
    if glob.is_empty() || glob.starts_with('/') {
        return Err("glob literal");
    }
    Ok(glob)
}

fn r14_copy_os_token(field: &str) -> Result<R14CopyOs, &'static str> {
    match field {
        "windows" => Ok(R14CopyOs::Windows),
        "linux" => Ok(R14CopyOs::Linux),
        "macos" => Ok(R14CopyOs::Macos),
        _ => Err("os tag"),
    }
}

fn r14_copy_btime_token(field: &str) -> Result<R14CopyBtime, &'static str> {
    match field {
        "absent" => Ok(R14CopyBtime::Absent),
        "tunneled-not-copied" => Ok(R14CopyBtime::TunneledNotCopied),
        "unforgeable" => Ok(R14CopyBtime::Unforgeable),
        "copied-by-clones" => Ok(R14CopyBtime::CopiedByClones),
        _ => Err("btime class"),
    }
}

fn r14_copy_node_status_token(field: &str) -> Result<R14CopyNodeStatus, &'static str> {
    match field {
        "present" => Ok(R14CopyNodeStatus::Present),
        "planned" => Ok(R14CopyNodeStatus::Planned),
        "removed" => Ok(R14CopyNodeStatus::Removed),
        _ => Err("node status"),
    }
}

fn r14_copy_move_class_token(field: &str) -> Result<R14CopyMoveClass, &'static str> {
    match field {
        "explicit" => Ok(R14CopyMoveClass::Explicit),
        "confirmed" => Ok(R14CopyMoveClass::Confirmed),
        "committed" => Ok(R14CopyMoveClass::Committed),
        "observed" => Ok(R14CopyMoveClass::Observed),
        _ => Err("path-move class"),
    }
}

fn r14_copy_cases(bytes: &[u8]) -> Result<Vec<R14CopyCase>, &'static str> {
    if bytes.len() > R14_COPY_CAP {
        return Err("file byte cap");
    }
    if bytes.is_empty()
        || *bytes.last().ok_or("printable ASCII with terminal LF")? != b'\n'
        || bytes
            .iter()
            .any(|&byte| byte != b'\n' && !(0x20..=0x7E).contains(&byte))
    {
        return Err("printable ASCII with terminal LF");
    }
    let text = std::str::from_utf8(&bytes[..bytes.len() - 1]).expect("ASCII");
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.first().copied() != Some(R14_COPY_HEADER) {
        return Err("version header");
    }
    let mut cases = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    let mut current_id: Option<String> = None;
    let mut block: Vec<&str> = Vec::new();
    for &line in &lines[1..] {
        if current_id.is_some() {
            if line == "%% end" {
                let id = current_id.take().expect("case in progress");
                cases.push(r14_copy_case_block(&id, &block)?);
                block.clear();
            } else if line.starts_with("%% ") {
                block.push(line);
            } else {
                return Err("directive name or order");
            }
        } else if let Some(rest) = line.strip_prefix("%% case ") {
            if rest.is_empty() || rest.contains(' ') || !r14_copy_case_id(rest) {
                return Err("case ID");
            }
            if !ids.insert(rest.to_string()) {
                return Err("duplicate case ID");
            }
            current_id = Some(rest.to_string());
        } else if line == "%% case" {
            return Err("case ID");
        }
    }
    if current_id.is_some() {
        return Err("missing %% end");
    }
    if cases.is_empty() {
        return Err("missing case block");
    }
    Ok(cases)
}

fn r14_copy_case_block(id: &str, lines: &[&str]) -> Result<R14CopyCase, &'static str> {
    let mut os: Option<R14CopyOs> = None;
    let mut btime: Option<R14CopyBtime> = None;
    let mut granularity_ns: Option<u64> = None;
    let mut git: Option<R14CopyGit> = None;
    let mut git_commits: Vec<R14CopyGitCommit> = Vec::new();
    let mut commit_ids = std::collections::BTreeSet::new();
    let mut git_entries: Vec<R14CopyGitEntry> = Vec::new();
    let mut git_entry_keys = std::collections::BTreeSet::new();
    let mut git_head: Option<String> = None;
    let mut observed_git: Option<Option<String>> = None;
    let mut nodes: Vec<R14CopyNode> = Vec::new();
    let mut node_names = std::collections::BTreeSet::new();
    let mut aliases: Vec<String> = Vec::new();
    let mut alias_set = std::collections::BTreeSet::new();
    let mut obs: Vec<R14CopyObs> = Vec::new();
    let mut obs_names = std::collections::BTreeSet::new();
    let mut dirs: Vec<String> = Vec::new();
    let mut dir_set = std::collections::BTreeSet::new();
    let mut disk: Vec<R14CopyDisk> = Vec::new();
    let mut disk_paths = std::collections::BTreeSet::new();
    let mut path_moves: Vec<R14CopyPathMove> = Vec::new();
    let mut fsintent: Option<String> = None;
    let mut lanes: Vec<R14CopyLane> = Vec::new();
    let mut lane_refs = std::collections::BTreeSet::new();
    let mut epochs: Vec<R14CopyEpoch> = Vec::new();
    let mut seen_full = false;
    let mut seen_partial = false;
    let mut seen_lane_epochs = std::collections::BTreeSet::new();
    let mut command: Option<R14CopyCommand> = None;
    let mut settle_last: Option<u64> = None;
    let mut expect: Option<R14CopyExpect> = None;

    for &line in lines {
        if line == "%% source"
            || line.starts_with("%% source ")
            || line == "%% note"
            || line.starts_with("%% note ")
        {
            continue;
        }
        let (name, fields) = r14_copy_head(line)?;
        match name {
            "os" => {
                if fields.len() != 3 {
                    return Err("directive arity");
                }
                if os.is_some() {
                    return Err("duplicate os");
                }
                os = Some(r14_copy_os_token(fields[2])?);
            }
            "btime" => {
                if fields.len() != 3 {
                    return Err("directive arity");
                }
                if btime.is_some() {
                    return Err("duplicate btime");
                }
                btime = Some(r14_copy_btime_token(fields[2])?);
            }
            "granularity-ns" => {
                if fields.len() != 3 {
                    return Err("directive arity");
                }
                if granularity_ns.is_some() {
                    return Err("duplicate granularity-ns");
                }
                let value = r14_copy_u64(fields[2], "granularity-ns")?;
                if value == 0 {
                    return Err("granularity-ns");
                }
                granularity_ns = Some(value);
            }
            "git" => {
                if fields.len() != 3 {
                    return Err("directive arity");
                }
                if git.is_some() {
                    return Err("duplicate git");
                }
                git = Some(match fields[2] {
                    "absent" => R14CopyGit::Absent,
                    "present" => R14CopyGit::Present,
                    _ => return Err("git state"),
                });
            }
            "git-commit" => {
                if fields.len() != 5 {
                    return Err("directive arity");
                }
                let commit_id = r14_copy_token(fields[2])?.to_string();
                if !commit_ids.insert(commit_id.clone()) {
                    return Err("duplicate git commit");
                }
                let parent = if fields[3] == "-" {
                    None
                } else {
                    Some(r14_copy_token(fields[3])?.to_string())
                };
                let committer_secs = r14_copy_i64(fields[4], "committer time")?;
                git_commits.push(R14CopyGitCommit {
                    id: commit_id,
                    parent,
                    committer_secs,
                });
            }
            "git-entry" => {
                if fields.len() != 6 {
                    return Err("directive arity");
                }
                let commit = r14_copy_token(fields[2])?.to_string();
                let path = r14_copy_path(fields[3], "git entry path")?;
                if fields[4] != "blob" {
                    return Err("git entry class");
                }
                let blob = r14_copy_token(fields[5])?.to_string();
                if !git_entry_keys.insert((commit.clone(), path.clone())) {
                    return Err("duplicate git entry");
                }
                git_entries.push(R14CopyGitEntry { commit, path, blob });
            }
            "git-head" => {
                if fields.len() != 3 {
                    return Err("directive arity");
                }
                if git_head.is_some() {
                    return Err("duplicate git-head");
                }
                git_head = Some(r14_copy_token(fields[2])?.to_string());
            }
            "observed-git" => {
                if fields.len() != 3 {
                    return Err("directive arity");
                }
                if observed_git.is_some() {
                    return Err("duplicate observed-git");
                }
                observed_git = Some(if fields[2] == "-" {
                    None
                } else {
                    Some(r14_copy_token(fields[2])?.to_string())
                });
            }
            "node" => {
                if fields.len() != 8 {
                    return Err("directive arity");
                }
                let name = r14_copy_token(fields[2])?.to_string();
                if !node_names.insert(name.clone()) {
                    return Err("duplicate node name");
                }
                let path = r14_copy_path(fields[3], "node path")?;
                let status = r14_copy_node_status_token(fields[4])?;
                let oid = r14_copy_token(fields[5])?.to_string();
                let last_oid = if fields[6] == "-" {
                    None
                } else {
                    Some(r14_copy_token(fields[6])?.to_string())
                };
                let bytes = r14_copy_u64(fields[7], "node bytes")?;
                if bytes == 0 {
                    return Err("node bytes");
                }
                nodes.push(R14CopyNode {
                    name,
                    path,
                    status,
                    oid,
                    last_oid,
                    bytes,
                });
            }
            "alias" => {
                if fields.len() != 3 {
                    return Err("directive arity");
                }
                let path = r14_copy_path(fields[2], "alias path")?;
                if !alias_set.insert(path.clone()) {
                    return Err("duplicate alias");
                }
                aliases.push(path);
            }
            "obs" => {
                if fields.len() != 7 {
                    return Err("directive arity");
                }
                if fields[3] != "creation" || fields[5] != "verified-at" {
                    return Err("obs directive shape");
                }
                let name = r14_copy_token(fields[2])?.to_string();
                if !obs_names.insert(name.clone()) {
                    return Err("duplicate obs");
                }
                let creation_ns = r14_copy_i64(fields[4], "obs creation")?;
                let verified_at = r14_copy_u64(fields[6], "obs verified-at")?;
                obs.push(R14CopyObs {
                    name,
                    creation_ns,
                    verified_at,
                });
            }
            "dir" => {
                if fields.len() != 3 {
                    return Err("directive arity");
                }
                let path = r14_copy_dir_path(fields[2])?;
                if !dir_set.insert(path.clone()) {
                    return Err("duplicate dir");
                }
                dirs.push(path);
            }
            "disk" => {
                if !matches!(fields.len(), 6 | 7) {
                    return Err("directive arity");
                }
                let path = r14_copy_path(fields[2], "disk path")?;
                if !disk_paths.insert(path.clone()) {
                    return Err("duplicate disk path");
                }
                let oid = r14_copy_token(fields[3])?.to_string();
                let creation_ns = r14_copy_i64(fields[4], "disk creation")?;
                let changetime_ns = r14_copy_i64(fields[5], "disk changetime")?;
                let clone = if fields.len() == 7 {
                    if fields[6] != "clone" {
                        return Err("disk attribute");
                    }
                    true
                } else {
                    false
                };
                disk.push(R14CopyDisk {
                    path,
                    oid,
                    creation_ns,
                    changetime_ns,
                    clone,
                });
            }
            "path-move" => {
                if fields.len() != 5 {
                    return Err("directive arity");
                }
                let class = r14_copy_move_class_token(fields[2])?;
                let from = r14_copy_move_prefix(fields[3])?;
                let to = r14_copy_move_prefix(fields[4])?;
                path_moves.push(R14CopyPathMove { class, from, to });
            }
            "fsintent" => {
                if fields.len() != 3 {
                    return Err("directive arity");
                }
                if fsintent.is_some() {
                    return Err("duplicate fsintent");
                }
                fsintent = Some(r14_copy_path(fields[2], "fsintent path")?);
            }
            "lane" => {
                if fields.len() < 4 {
                    return Err("directive arity");
                }
                let reference = r14_copy_token(fields[2])?.to_string();
                if !lane_refs.insert(reference.clone()) {
                    return Err("duplicate lane ref");
                }
                let mut globs = Vec::new();
                for field in &fields[3..] {
                    globs.push(r14_copy_glob(field)?);
                }
                if globs.windows(2).any(|window| window[0] >= window[1]) {
                    return Err("lane globs");
                }
                lanes.push(R14CopyLane { reference, globs });
            }
            "epoch" => {
                if fields.len() < 4 {
                    return Err("directive arity");
                }
                match fields[2] {
                    "full-tree" => {
                        if fields.len() != 4 {
                            return Err("directive arity");
                        }
                        if seen_full {
                            return Err("duplicate full-tree epoch");
                        }
                        seen_full = true;
                        epochs.push(R14CopyEpoch {
                            kind: R14CopyEpochKind::Full,
                            hlc: r14_copy_u64(fields[3], "epoch hlc")?,
                        });
                    }
                    "partial" => {
                        if fields.len() != 4 {
                            return Err("directive arity");
                        }
                        if seen_partial {
                            return Err("duplicate partial epoch");
                        }
                        seen_partial = true;
                        epochs.push(R14CopyEpoch {
                            kind: R14CopyEpochKind::Partial,
                            hlc: r14_copy_u64(fields[3], "epoch hlc")?,
                        });
                    }
                    "lane-owned" => {
                        if fields.len() != 6 {
                            return Err("directive arity");
                        }
                        let reference = r14_copy_token(fields[3])?.to_string();
                        let hlc = r14_copy_u64(fields[4], "epoch hlc")?;
                        let same = match fields[5] {
                            "same" => true,
                            "different" => false,
                            _ => return Err("lane-owned epoch digest"),
                        };
                        if !seen_lane_epochs.insert(reference.clone()) {
                            return Err("duplicate lane-owned epoch");
                        }
                        epochs.push(R14CopyEpoch {
                            kind: R14CopyEpochKind::LaneOwned { reference, same },
                            hlc,
                        });
                    }
                    _ => return Err("epoch kind"),
                }
            }
            "command" => {
                if fields.len() != 3 {
                    return Err("directive arity");
                }
                if command.is_some() {
                    return Err("duplicate command");
                }
                command = Some(match fields[2] {
                    "read" => R14CopyCommand::Read,
                    "settle" => R14CopyCommand::Settle,
                    _ => return Err("command"),
                });
            }
            "settle-last" => {
                if fields.len() != 3 {
                    return Err("directive arity");
                }
                if settle_last.is_some() {
                    return Err("duplicate settle-last");
                }
                settle_last = Some(r14_copy_u64(fields[2], "settle-last")?);
            }
            "expect" => {
                if fields.len() < 3 {
                    return Err("directive arity");
                }
                if expect.is_some() {
                    return Err("duplicate expect");
                }
                expect = Some(match fields[2] {
                    "moved-auto" => {
                        if fields.len() != 4 {
                            return Err("directive arity");
                        }
                        R14CopyExpect::MovedAuto(r14_copy_path(fields[3], "expect path")?)
                    }
                    "identical-copy" => {
                        if fields.len() != 4 {
                            return Err("directive arity");
                        }
                        R14CopyExpect::IdenticalCopy(r14_copy_path(fields[3], "expect path")?)
                    }
                    "missing" => {
                        if fields.len() != 3 {
                            return Err("directive arity");
                        }
                        R14CopyExpect::Missing
                    }
                    _ => return Err("expect kind"),
                });
            }
            _ => return Err("unknown directive"),
        }
    }

    let os = os.ok_or("missing os")?;
    let btime = btime.ok_or("missing btime")?;
    let granularity_ns = granularity_ns.ok_or("missing granularity-ns")?;
    let git = git.ok_or("missing git")?;
    let command = command.ok_or("missing command")?;
    let expect = expect.ok_or("missing expect")?;
    if nodes.is_empty() {
        return Err("missing node");
    }
    if nodes.iter().filter(|node| node.name == "f").count() != 1 {
        return Err("exactly one node f");
    }
    let f_node = nodes
        .iter()
        .find(|node| node.name == "f")
        .expect("validated node f");
    if f_node.status != R14CopyNodeStatus::Present {
        return Err("f status");
    }
    for observation in &obs {
        if !node_names.contains(&observation.name) {
            return Err("obs node");
        }
    }
    for alias in &aliases {
        if *alias == f_node.path {
            return Err("alias equals p");
        }
    }
    let observed_git = match git {
        R14CopyGit::Absent => {
            if !git_commits.is_empty()
                || !git_entries.is_empty()
                || git_head.is_some()
                || observed_git.is_some()
            {
                return Err("git directive without git present");
            }
            None
        }
        R14CopyGit::Present => {
            if git_commits.is_empty() {
                return Err("git present without commits");
            }
            let head = git_head.as_ref().ok_or("missing git-head")?;
            if !commit_ids.contains(head) {
                return Err("git-head commit");
            }
            let observed = observed_git.ok_or("missing observed-git")?;
            if let Some(observed_id) = &observed
                && !commit_ids.contains(observed_id)
            {
                return Err("observed-git commit");
            }
            for commit in &git_commits {
                if let Some(parent) = &commit.parent
                    && !commit_ids.contains(parent)
                {
                    return Err("git commit parent");
                }
            }
            for entry in &git_entries {
                if !commit_ids.contains(&entry.commit) {
                    return Err("git-entry commit");
                }
            }
            observed
        }
    };
    if os != R14CopyOs::Macos {
        for file in &disk {
            if file.clone {
                return Err("clone without macos");
            }
        }
    }
    for dir in &dirs {
        if disk_paths.contains(dir) {
            return Err("path is both dir and file");
        }
        let parent = r14_copy_dirname(dir);
        if !parent.is_empty() && !dir_set.contains(parent) {
            return Err("dir parent missing");
        }
    }
    for file in &disk {
        let parent = r14_copy_dirname(&file.path);
        if !parent.is_empty() && !dir_set.contains(parent) {
            return Err("disk parent missing");
        }
    }
    if let Some(path) = &fsintent
        && !disk_paths.contains(path)
    {
        return Err("schema topic 4: fsintent path not on disk");
    }
    for epoch in &epochs {
        if let R14CopyEpochKind::LaneOwned { reference, .. } = &epoch.kind
            && !lane_refs.contains(reference)
        {
            return Err("lane-owned epoch without lane");
        }
    }
    match command {
        R14CopyCommand::Settle => {
            if settle_last.is_none() {
                return Err("settle-last required");
            }
        }
        R14CopyCommand::Read => {
            if settle_last.is_some() {
                return Err("settle-last without settle");
            }
        }
    }
    Ok(R14CopyCase {
        id: id.to_string(),
        os,
        btime,
        granularity_ns,
        git,
        git_commits,
        git_entries,
        git_head,
        observed_git,
        nodes,
        aliases,
        obs,
        dirs,
        disk,
        path_moves,
        fsintent,
        lanes,
        epochs,
        command,
        settle_last,
        expect,
    })
}

fn r14_copy_dirname(path: &str) -> &str {
    path.rfind('/').map_or("", |index| &path[..index])
}

fn r14_copy_digest(label: &str) -> [u8; 16] {
    let oid = crate::r4::text::oid(Algo::Sha1, label.as_bytes());
    let mut digest = [0u8; 16];
    digest.copy_from_slice(&oid.digest[..16]);
    digest
}

struct R14CopyOidValue {
    bytes: Vec<u8>,
    oid: crate::value::Oid,
}

fn r14_copy_oid_table(
    case: &R14CopyCase,
) -> Result<std::collections::BTreeMap<String, R14CopyOidValue>, &'static str> {
    let mut tokens = std::collections::BTreeSet::new();
    for file in &case.disk {
        tokens.insert(file.oid.clone());
    }
    for node in &case.nodes {
        tokens.insert(node.oid.clone());
        if let Some(last_oid) = &node.last_oid {
            tokens.insert(last_oid.clone());
        }
    }
    let mut table = std::collections::BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for (index, token) in tokens.into_iter().enumerate() {
        let bytes = format!("r14-copy-oid-{index:08x}").into_bytes();
        let oid = crate::r4::text::oid(Algo::Sha1, &bytes);
        if !seen.insert(oid.clone()) {
            return Err("oid token collision");
        }
        table.insert(token, R14CopyOidValue { bytes, oid });
    }
    Ok(table)
}

fn r14_copy_blob_table(
    case: &R14CopyCase,
) -> Result<std::collections::BTreeMap<String, String>, &'static str> {
    let mut tokens = std::collections::BTreeSet::new();
    for entry in &case.git_entries {
        tokens.insert(entry.blob.clone());
    }
    let mut table = std::collections::BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for (index, token) in tokens.into_iter().enumerate() {
        let bytes = format!("r14-copy-blob-{index:08x}").into_bytes();
        let blob = crate::value::hex(&crate::r4::text::oid(Algo::Sha1, &bytes).digest);
        if !seen.insert(blob.clone()) {
            return Err("blob token collision");
        }
        table.insert(token, blob);
    }
    Ok(table)
}

fn r14_copy_os_value(os: R14CopyOs) -> crate::r4::path::Os {
    match os {
        R14CopyOs::Windows => crate::r4::path::Os::Windows,
        R14CopyOs::Linux => crate::r4::path::Os::Linux,
        R14CopyOs::Macos => crate::r4::path::Os::Macos,
    }
}

fn r14_copy_btime_value(btime: R14CopyBtime) -> crate::r4::tree::Btime {
    match btime {
        R14CopyBtime::Absent => crate::r4::tree::Btime::Absent,
        R14CopyBtime::TunneledNotCopied => crate::r4::tree::Btime::TunneledNotCopied,
        R14CopyBtime::Unforgeable => crate::r4::tree::Btime::Unforgeable,
        R14CopyBtime::CopiedByClones => crate::r4::tree::Btime::CopiedByClones,
    }
}

fn r14_copy_caps(case: &R14CopyCase) -> crate::r4::tree::VolumeCaps {
    use crate::r4::tree::CaseRule;
    crate::r4::tree::VolumeCaps {
        id_kind: 0,
        id_locate: false,
        btime: r14_copy_btime_value(case.btime),
        ctime_on_rename: match case.os {
            R14CopyOs::Windows | R14CopyOs::Linux => Some(true),
            R14CopyOs::Macos => None,
        },
        case_rule: CaseRule::Sensitive,
        case_insensitive_default: false,
        norm_insensitive_always: false,
        norm_follows_case: false,
        cloud: false,
        clone_indicators: case.os == R14CopyOs::Macos,
        nominal_ns: case.granularity_ns,
        mtime_granularity_ns: 0,
        dir_flush_doubtful: false,
    }
}

fn r14_copy_tree(
    case: &R14CopyCase,
    oids: &std::collections::BTreeMap<String, R14CopyOidValue>,
) -> Result<crate::r4::tree::Fs, &'static str> {
    use crate::r4::tree::Fs;
    let mut fs = Fs::default();
    fs.ensure_tree(
        R14_COPY_ROOT,
        R14_COPY_VOLUME,
        r14_copy_caps(case),
        r14_copy_os_value(case.os),
    );
    for dir in &case.dirs {
        fs.apply(
            R14_COPY_ROOT,
            &TreeOp::Mkdir {
                path: dir.clone(),
                case_sensitive: None,
            },
            0,
        )
        .map_err(|_| "tree build")?;
    }
    for file in &case.disk {
        let bytes = oids
            .get(&file.oid)
            .ok_or("unknown oid token")?
            .bytes
            .clone();
        fs.apply(
            R14_COPY_ROOT,
            &TreeOp::Write {
                path: file.path.clone(),
                bytes,
                btime_ns: None,
            },
            0,
        )
        .map_err(|_| "tree build")?;
        let tree = fs.trees.get_mut(R14_COPY_ROOT).ok_or("tree build")?;
        let entry = tree.files.get_mut(&file.path).ok_or("tree build")?;
        entry.btime_ns = file.creation_ns;
        entry.ctime_ns = file.changetime_ns;
        entry.mtime_ns = 0;
        entry.added_ns = 0;
        if file.clone {
            entry.attrs.insert("clone".to_string());
        }
    }
    Ok(fs)
}

fn r14_copy_view(
    case: &R14CopyCase,
    oids: &std::collections::BTreeMap<String, R14CopyOidValue>,
) -> Result<crate::r4::cascade::View, &'static str> {
    use crate::r4::cascade::{FileNode, View};
    use crate::r4::uid::FileStatus;
    use crate::value::PathMove;
    let mut files = Vec::new();
    for (index, node) in case.nodes.iter().enumerate() {
        let status = match node.status {
            R14CopyNodeStatus::Present => FileStatus::Present,
            R14CopyNodeStatus::Planned => FileStatus::Planned,
            R14CopyNodeStatus::Removed => FileStatus::Removed,
        };
        let is_f = node.name == "f";
        files.push(FileNode {
            n: (index + 1) as u32,
            root: "project".to_string(),
            path: node.path.clone(),
            oid: Some(oids.get(&node.oid).ok_or("unknown oid token")?.oid.clone()),
            bytes: Some(node.bytes),
            observed_git: if is_f && case.git == R14CopyGit::Present {
                case.observed_git.clone()
            } else {
                None
            },
            observed_blob: None,
            relink: Some("explicit/intent".to_string()),
            aliases: if is_f {
                case.aliases.clone()
            } else {
                Vec::new()
            },
            status,
            artifact_kind: Some("source".to_string()),
            tombstone: false,
            obs_hlc: 0,
            conflict: None,
            path_claim: false,
        });
    }
    let mut moves = BTreeMap::new();
    if !case.path_moves.is_empty() {
        let list: Vec<PathMove> = case
            .path_moves
            .iter()
            .enumerate()
            .map(|(index, entry)| PathMove {
                hlc: (index + 1) as u64,
                class: match entry.class {
                    R14CopyMoveClass::Explicit => MoveClass::Explicit,
                    R14CopyMoveClass::Confirmed => MoveClass::Confirmed,
                    R14CopyMoveClass::Committed => MoveClass::Committed,
                    R14CopyMoveClass::Observed => MoveClass::Observed,
                },
                from: PathVal {
                    root: "project".to_string(),
                    text: entry.from.clone(),
                },
                to: PathVal {
                    root: "project".to_string(),
                    text: entry.to.clone(),
                },
                git: None,
            })
            .collect();
        moves.insert("project".to_string(), list);
    }
    Ok(View {
        files,
        moves,
        anchor_conflicts: Vec::new(),
    })
}

fn r14_copy_git(
    case: &R14CopyCase,
    blobs: &std::collections::BTreeMap<String, String>,
) -> crate::r4::git::Git {
    use crate::r4::git::{Commit, Git, Head, Repo};
    if case.git == R14CopyGit::Absent {
        return Git::default();
    }
    let mut commits = BTreeMap::new();
    for commit in &case.git_commits {
        let mut tree = BTreeMap::new();
        for entry in &case.git_entries {
            if entry.commit == commit.id {
                let blob = blobs
                    .get(&entry.blob)
                    .expect("the blob table has every blob token");
                tree.insert(entry.path.clone(), blob.clone());
            }
        }
        commits.insert(
            commit.id.clone(),
            Commit {
                id: commit.id.clone(),
                parents: commit.parent.iter().cloned().collect(),
                committer_time: commit.committer_secs,
                author_time: commit.committer_secs,
                tree,
            },
        );
    }
    let head_id = case.git_head.clone().expect("git present has a head");
    let mut refs = BTreeMap::new();
    refs.insert("refs/heads/main".to_string(), head_id);
    let repo = Repo {
        algo: Algo::Sha1,
        commits,
        refs,
        blobs: BTreeMap::new(),
    };
    let mut repos = BTreeMap::new();
    repos.insert(R14_COPY_REPO.to_string(), repo);
    let mut heads = BTreeMap::new();
    heads.insert(
        R14_COPY_ROOT.to_string(),
        (
            R14_COPY_REPO.to_string(),
            Head::Ref("refs/heads/main".to_string()),
        ),
    );
    Git { repos, heads }
}

type R14CopyLaneScope = ([u8; 16], Vec<String>);

fn r14_copy_lane_scope(case: &R14CopyCase) -> Result<Option<R14CopyLaneScope>, &'static str> {
    let mut epoch_refs = std::collections::BTreeSet::new();
    for epoch in &case.epochs {
        if let R14CopyEpochKind::LaneOwned { reference, .. } = &epoch.kind {
            epoch_refs.insert(reference.clone());
        }
    }
    if epoch_refs.len() > 1 {
        return Err("schema topic 1/2: two distinct lane refs carry lane-owned epochs");
    }
    let selected = if case.lanes.len() == 1 {
        Some(case.lanes[0].reference.clone())
    } else if let Some(reference) = epoch_refs.iter().next() {
        Some(reference.clone())
    } else if case.lanes.is_empty() {
        None
    } else {
        return Err("schema topic 1/2: multiple lane refs without one lane scope");
    };
    match selected {
        None => Ok(None),
        Some(reference) => {
            let lane = case
                .lanes
                .iter()
                .find(|lane| lane.reference == reference)
                .ok_or("lane scope without lane")?;
            let lane_ref = &lane.reference;
            let label = format!("r14-copy-lane-{lane_ref}");
            let digest = r14_copy_digest(&label);
            Ok(Some((digest, lane.globs.clone())))
        }
    }
}

fn r14_copy_runtime(
    case: &R14CopyCase,
    oids: &std::collections::BTreeMap<String, R14CopyOidValue>,
) -> Result<crate::r4::cascade::Runtime, &'static str> {
    use crate::r4::cascade::{EpochKind, FileObs, Intent, Runtime, TreeRow};
    let mut runtime = Runtime::default();
    for (index, node) in case.nodes.iter().enumerate() {
        let n = (index + 1) as u32;
        let last_oid = match &node.last_oid {
            Some(token) => Some(oids.get(token).ok_or("unknown oid token")?.oid.clone()),
            None => None,
        };
        if let Some(observation) = case
            .obs
            .iter()
            .find(|observation| observation.name == node.name)
        {
            runtime.fileobs.insert(
                (n, R14_COPY_ROOT.to_string()),
                FileObs {
                    last_oid,
                    creation_ns: Some(observation.creation_ns),
                    verified_at: observation.verified_at,
                    ..FileObs::default()
                },
            );
        } else if last_oid.is_some() {
            runtime.fileobs.insert(
                (n, R14_COPY_ROOT.to_string()),
                FileObs {
                    last_oid,
                    creation_ns: None,
                    verified_at: 0,
                    ..FileObs::default()
                },
            );
        }
    }
    if let Some(path) = &case.fsintent {
        let f = case
            .nodes
            .iter()
            .find(|node| node.name == "f")
            .ok_or("missing node f")?;
        runtime.intents.push(Intent {
            tree: R14_COPY_ROOT.to_string(),
            items: vec![(f.path.clone(), Some(path.clone()))],
            open: true,
            recovered: false,
        });
    }
    let mut lane_digests = BTreeMap::new();
    for lane in &case.lanes {
        let lane_ref = &lane.reference;
        let label = format!("r14-copy-lane-{lane_ref}");
        lane_digests.insert(lane.reference.clone(), r14_copy_digest(&label));
    }
    let mut epochs: Vec<(EpochKind, u64)> = Vec::new();
    for epoch in &case.epochs {
        let kind = match &epoch.kind {
            R14CopyEpochKind::Full => EpochKind::Full,
            R14CopyEpochKind::Partial => EpochKind::Partial,
            R14CopyEpochKind::LaneOwned { reference, same } => {
                let lane = case
                    .lanes
                    .iter()
                    .find(|lane| lane.reference == *reference)
                    .ok_or("lane-owned epoch without lane")?;
                let digest = if *same {
                    *lane_digests.get(reference).ok_or("lane digest")?
                } else {
                    let mut label = format!("r14-copy-lane-different-{reference}");
                    let mut digest = r14_copy_digest(&label);
                    let mut attempt = 1u64;
                    while lane_digests.values().any(|known| *known == digest) {
                        label = format!("r14-copy-lane-different-{reference}-{attempt}");
                        digest = r14_copy_digest(&label);
                        attempt += 1;
                    }
                    digest
                };
                EpochKind::LaneOwned {
                    digest,
                    globs: lane.globs.clone(),
                }
            }
        };
        epochs.push((kind, epoch.hlc));
    }
    let epochs_present = !epochs.is_empty();
    let max_settle = epochs
        .iter()
        .map(|(_, hlc)| *hlc)
        .chain(case.obs.iter().map(|observation| observation.verified_at))
        .max()
        .unwrap_or(0);
    let (first_settle_done, last_settle_hlc) = match case.command {
        R14CopyCommand::Settle => (true, case.settle_last.ok_or("settle without settle-last")?),
        R14CopyCommand::Read => (epochs_present || max_settle != 0, max_settle),
    };
    runtime.trees.insert(
        R14_COPY_ROOT.to_string(),
        TreeRow {
            first_settle_done,
            last_settle_hlc,
            epochs,
        },
    );
    Ok(runtime)
}

fn r14_copy_params(case: &R14CopyCase) -> Result<crate::r4::cascade::Params, &'static str> {
    let lane_scope = r14_copy_lane_scope(case)?;
    Ok(crate::r4::cascade::Params {
        settle: case.command == R14CopyCommand::Settle,
        skew_ns: R14_COPY_SKEW_NS,
        algo: Algo::Sha1,
        lane_scope,
        ..crate::r4::cascade::Params::default()
    })
}

struct R14CopyBound {
    view: crate::r4::cascade::View,
    fs: crate::r4::tree::Fs,
    git: crate::r4::git::Git,
    runtime: crate::r4::cascade::Runtime,
    params: crate::r4::cascade::Params,
}

fn r14_copy_build(case: &R14CopyCase) -> Result<R14CopyBound, &'static str> {
    let oids = r14_copy_oid_table(case)?;
    let blobs = r14_copy_blob_table(case)?;
    let fs = r14_copy_tree(case, &oids)?;
    let view = r14_copy_view(case, &oids)?;
    let git = r14_copy_git(case, &blobs);
    let runtime = r14_copy_runtime(case, &oids)?;
    let params = r14_copy_params(case)?;
    Ok(R14CopyBound {
        view,
        fs,
        git,
        runtime,
        params,
    })
}

fn r14_copy_expect_text(expect: &R14CopyExpect) -> String {
    match expect {
        R14CopyExpect::MovedAuto(path) => format!("moved-auto {path:?}"),
        R14CopyExpect::IdenticalCopy(path) => format!("identical-copy {path:?}"),
        R14CopyExpect::Missing => "missing".to_string(),
    }
}

fn r14_copy_check_case(case: &R14CopyCase, failures: &mut Vec<String>) {
    use crate::r4::cascade::resolve_file;
    use crate::r4::strings::State;
    let bound = match r14_copy_build(case) {
        Ok(bound) => bound,
        Err(reason) => {
            failures.push(format!("{} build: {reason}", case.id));
            return;
        }
    };
    let Some(index) = case.nodes.iter().position(|node| node.name == "f") else {
        failures.push(format!("{} missing node f", case.id));
        return;
    };
    let node = &bound.view.files[index];
    let result = resolve_file(
        node,
        &bound.view,
        &bound.fs,
        &bound.git,
        &bound.runtime,
        R14_COPY_ROOT,
        &bound.params,
    );
    let proposals: Vec<(u8, &str)> = result
        .proposals
        .iter()
        .map(|proposal| (proposal.detail, proposal.path.as_str()))
        .collect();
    let ok = match &case.expect {
        R14CopyExpect::MovedAuto(path) => {
            result.state == State::MovedAuto && result.at.as_deref() == Some(path.as_str())
        }
        R14CopyExpect::IdenticalCopy(path) => {
            result.state == State::MovedNeedsConfirm
                && result.proposals.len() == 1
                && result.proposals[0].detail == 10
                && result.proposals[0].path.as_str() == path.as_str()
        }
        R14CopyExpect::Missing => {
            result.state == State::Missing
                && result.candidates.is_empty()
                && result.proposals.is_empty()
        }
    };
    if !ok {
        failures.push(format!(
            "{}: expected {}, observed state {:?} at {:?} proposals {:?} candidates {:?}",
            case.id,
            r14_copy_expect_text(&case.expect),
            result.state,
            result.at,
            proposals,
            result.candidates
        ));
    }
}

const R14_COPY_CONTROL_FIXTURE: &str = r#"r14-copy-v1
# control comment
%% case control-parse
%% source control section
%% note control sample
%% os macos
%% btime copied-by-clones
%% granularity-ns 1000
%% git present
%% git-commit c1 - 100
%% git-entry c1 "old.md" blob b1
%% git-head c1
%% observed-git c1
%% node f "old.md" present o1 o2 4096
%% alias "alias-old.md"
%% obs f creation 5000000 verified-at 65536000
%% dir "dir"
%% disk "new.md" o1 5000000 5000000 clone
%% path-move explicit "a/" "b/"
%% fsintent "new.md"
%% lane lane-a "**"
%% epoch full-tree 65536000
%% epoch lane-owned lane-a 65536000 same
%% command settle
%% settle-last 65536000
%% expect identical-copy "new.md"
%% end
"#;

fn r14_copy_control_parse() {
    let parsed =
        r14_copy_cases(R14_COPY_CONTROL_FIXTURE.as_bytes()).expect("control fixture parses");
    assert_eq!(parsed.len(), 1);
    let case = &parsed[0];
    assert_eq!(case.id, "control-parse");
    assert_eq!(case.os, R14CopyOs::Macos);
    assert_eq!(case.btime, R14CopyBtime::CopiedByClones);
    assert_eq!(case.granularity_ns, 1000);
    assert_eq!(case.git, R14CopyGit::Present);
    assert_eq!(case.git_commits.len(), 1);
    assert_eq!(case.git_entries.len(), 1);
    assert_eq!(case.git_head.as_deref(), Some("c1"));
    assert_eq!(case.observed_git.as_deref(), Some("c1"));
    assert_eq!(case.nodes.len(), 1);
    assert_eq!(case.nodes[0].last_oid.as_deref(), Some("o2"));
    assert_eq!(case.aliases.len(), 1);
    assert_eq!(case.aliases[0], "alias-old.md");
    assert_eq!(case.obs.len(), 1);
    assert_eq!(case.dirs.len(), 1);
    assert_eq!(case.dirs[0], "dir");
    assert_eq!(case.disk.len(), 1);
    assert!(case.disk[0].clone);
    assert_eq!(case.path_moves.len(), 1);
    assert_eq!(case.fsintent.as_deref(), Some("new.md"));
    assert_eq!(case.lanes.len(), 1);
    assert_eq!(case.epochs.len(), 2);
    assert_eq!(case.command, R14CopyCommand::Settle);
    assert_eq!(case.settle_last, Some(65_536_000));
    assert_eq!(
        case.expect,
        R14CopyExpect::IdenticalCopy("new.md".to_string())
    );
    assert!(r14_copy_build(case).is_ok());
    assert!(r14_copy_cases(b"wrong-header\n").is_err());
}

fn r14_copy_control_base(expect: R14CopyExpect) -> R14CopyCase {
    R14CopyCase {
        id: "control".to_string(),
        os: R14CopyOs::Linux,
        btime: R14CopyBtime::Unforgeable,
        granularity_ns: 1000,
        git: R14CopyGit::Absent,
        git_commits: Vec::new(),
        git_entries: Vec::new(),
        git_head: None,
        observed_git: None,
        nodes: vec![R14CopyNode {
            name: "f".to_string(),
            path: "old.md".to_string(),
            status: R14CopyNodeStatus::Present,
            oid: "o1".to_string(),
            last_oid: None,
            bytes: 4096,
        }],
        aliases: Vec::new(),
        obs: Vec::new(),
        dirs: Vec::new(),
        disk: vec![R14CopyDisk {
            path: "new.md".to_string(),
            oid: "o1".to_string(),
            creation_ns: 5_000_000,
            changetime_ns: 5_000_000,
            clone: false,
        }],
        path_moves: Vec::new(),
        fsintent: None,
        lanes: Vec::new(),
        epochs: Vec::new(),
        command: R14CopyCommand::Read,
        settle_last: None,
        expect,
    }
}

fn r14_copy_controls() {
    r14_copy_control_parse();

    let mut proposal_case =
        r14_copy_control_base(R14CopyExpect::IdenticalCopy("new.md".to_string()));
    proposal_case.obs.push(R14CopyObs {
        name: "f".to_string(),
        creation_ns: 5_000_000,
        verified_at: 0,
    });
    let mut failures = Vec::new();
    r14_copy_check_case(&proposal_case, &mut failures);
    assert!(
        failures.is_empty(),
        "positive identical-copy control: {}",
        failures.join("; ")
    );

    let mut line3_case = r14_copy_control_base(R14CopyExpect::Missing);
    line3_case.obs.push(R14CopyObs {
        name: "f".to_string(),
        creation_ns: 1_000_000,
        verified_at: 65_536_000,
    });
    line3_case.disk[0].creation_ns = 2_000_000;
    line3_case.disk[0].changetime_ns = 2_000_000;
    let mut failures = Vec::new();
    r14_copy_check_case(&line3_case, &mut failures);
    assert!(
        failures.is_empty(),
        "positive line-3 missing control: {}",
        failures.join("; ")
    );

    let mut intent_case = r14_copy_control_base(R14CopyExpect::MovedAuto("new.md".to_string()));
    intent_case.fsintent = Some("new.md".to_string());
    let mut failures = Vec::new();
    r14_copy_check_case(&intent_case, &mut failures);
    assert!(
        failures.is_empty(),
        "positive moved-auto control: {}",
        failures.join("; ")
    );

    let mut negative_case = r14_copy_control_base(R14CopyExpect::Missing);
    negative_case.obs.push(R14CopyObs {
        name: "f".to_string(),
        creation_ns: 5_000_000,
        verified_at: 0,
    });
    let mut failures = Vec::new();
    r14_copy_check_case(&negative_case, &mut failures);
    assert!(
        !failures.is_empty(),
        "negative control must report a mismatch"
    );
}

/// Reads the R14 copy-rule fixture through the public grammar and drives the real resolver over every case.
#[test]
fn r14_copy_independent_fixture() {
    use std::fs::File;
    use std::io::{ErrorKind, Read};

    r14_copy_controls();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(R14_COPY_FIXTURE);
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!(
                "R14_COPY_INPUT_ABSENT: File::open {}: {error}",
                path.display()
            );
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take((R14_COPY_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let cases =
        r14_copy_cases(&bytes).unwrap_or_else(|reason| panic!("{}: {reason}", path.display()));
    let expectations = cases.len();
    let mut failures = Vec::new();
    for case in &cases {
        r14_copy_check_case(case, &mut failures);
    }
    assert!(
        failures.is_empty(),
        "R14 copy fixture mismatches ({} cases, {} expectations):\n{}",
        cases.len(),
        expectations,
        failures.join("\n")
    );
}

#[test]
fn file_rm_retains_the_explicit_default_status_pair() {
    use crate::dag::RetainedOp;
    use crate::state::{Aspect, KState, Key};

    let mut s = bound();
    bind(&mut s);
    link(&mut s, 2, "docs/api.md:3");
    let before = tip_state(&s);
    let owner = before
        .nodes
        .iter()
        .find_map(|(&n, node)| {
            (node.kind == "artifact" && crate::links::file_node(n, node, 0).path == "docs/api.md")
                .then_some(n)
        })
        .unwrap();
    let status_key = Key::Node(owner, Aspect::Status);
    assert_eq!(before.kstate(&status_key), KState::ABSENT);
    assert_eq!(
        (
            &*before.nodes[&owner].status,
            &*before.nodes[&owner].resolution
        ),
        ("present", "none")
    );

    let rm = |yes| Cmd::FileRm {
        paths: vec!["docs/api.md".into()],
        reason: None,
        replaced_by: None,
        trash: false,
        recursive: false,
        yes,
    };
    let old_seq = s.st.commit_seq;
    assert_eq!(s.ok(rm(false), in_tree()).outcome, Outcome::Dry);
    assert_eq!(s.st.commit_seq, old_seq);
    assert!(s.st.files.intents.is_empty());

    let ctx = Ctx {
        key: Some("retained-rm".into()),
        ..in_tree()
    };
    let reply = s.ok(rm(true), ctx.clone());
    let Data::Intent(intent) = &reply.data else {
        panic!("{reply:?}")
    };
    assert_eq!(intent.items.len(), 1);
    assert_eq!(intent.items[0].outcome, "done");
    assert!(!s.st.files.fs.trees[TREE].files.contains_key("docs/api.md"));
    let seq = reply.rev_new.unwrap();
    let after = tip_state(&s);
    assert_eq!(
        after.live(owner).unwrap().uid,
        before.live(owner).unwrap().uid
    );
    assert_eq!(
        (
            &*after.nodes[&owner].status,
            &*after.nodes[&owner].resolution
        ),
        ("removed", "none")
    );

    let written = super::vcs::retained_history_commit(&mut s, seq);
    assert_eq!(written.changeset[&status_key].0, KState::ABSENT);
    super::vcs::record_retained_history_form(&s, &written, "file-rm");
    assert!(
        s.st.retained_operations(&s.st.dag.commits[&old_seq].id)
            .is_none()
    );
    let replay = s.ok(rm(true), ctx);
    assert_eq!(replay.outcome, Outcome::Replayed);
    assert_eq!(replay.rev_new, Some(seq));
    assert_eq!(s.st.commit_seq, seq);
    assert_eq!(
        s.st.retained_operations(&written.id)
            .expect("RETAINED_FILE_RM_STATUS_MISSING"),
        [RetainedOp::SetStatus {
            owner,
            old: ("present".into(), "none".into()),
            new: ("removed".into(), "none".into()),
        }],
    );

    let restored = s.ok(
        Cmd::Revert {
            commit: format!("c{}", crate::value::hex(&written.id)),
            onto: Some("main".into()),
            mainline: None,
            message: String::new(),
        },
        orch(),
    );
    assert!(restored.warnings.iter().any(|w| w == "graph_only_revert"));
    assert_eq!(tip_state(&s).nodes[&owner].status, "present");
    assert!(!s.st.files.fs.trees[TREE].files.contains_key("docs/api.md"));
}
