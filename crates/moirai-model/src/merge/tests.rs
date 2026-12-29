//! The typed merge on hand-built states: the rows of each class, the rules over conflict-valued bases ([F12 §5.4]),
//! RS-007's hierarchy rule, the existence policies, and properties over random edits of both sides.

use super::*;
use crate::r4::anchor::{Anchor, Consts, Form, Watch, capture};
use crate::r4::text::oid;
use crate::r4::uid::{CaptureId, EdgeAnchor};
use crate::state::{Body, Creator, EdgeProps, Tomb};
use crate::value::{Algo, MoveClass};
use proptest::prelude::*;

fn uid(n: Nid) -> Uid {
    let mut b = [0u8; 16];
    b[12..].copy_from_slice(&n.0.to_be_bytes());
    Uid(b)
}

fn no_nid(_: Uid) -> Option<Nid> {
    None
}

/// A context with no history: every origin RS-007 reads is (0, 0), so a two-sided hierarchy key takes theirs' value
/// (MR-040), unless a test sets [`Ctx::origin`].
fn ctx<'a>(auto: &'a BTreeMap<String, String>, op: Op) -> Ctx<'a> {
    Ctx {
        op,
        dst_main: false,
        dst_plan: false,
        policy: None,
        auto,
        uid: &uid,
        nid: &no_nid,
        origin: None,
        strict: false,
        dropped: &NO_DROPPED,
    }
}

fn run(b: &State, o: &State, t: &State, op: Op) -> Merged {
    let auto = BTreeMap::new();
    merge(b, o, t, &ctx(&auto, op), &mut Fresh::default())
}

fn cs(st: &State) -> canon::Cs {
    canon::canonical_state(st, &uid)
}

/// The base every case edits: tasks #1–#4 and a note #5.
fn base() -> State {
    let s = Schema::default();
    let mut st = State::default();
    for n in 1..=5u32 {
        let kind = if n == 5 { "note" } else { "task" };
        let mut x = Node::new(uid(Nid(n)), kind, &s, Creator::default());
        x.set_field(&s, "title", Some(Value::Text(format!("t{n}"))));
        st.nodes.insert(Nid(n), x);
    }
    st
}

/// FC-012 and FC-013: both ordinary flags take one-sided scalar changes and default to false when cleared.
#[test]
fn pinned_and_archived_flags_merge_as_independent_scalars() {
    let n = Nid(5);
    for (set_flag, clear_flag) in [("pinned", "archived"), ("archived", "pinned")] {
        let mut b = base();
        b.nodes
            .get_mut(&n)
            .unwrap()
            .set_field(&b.schema, clear_flag, Some(Value::Bool(true)));
        let mut ours = b.clone();
        ours.nodes
            .get_mut(&n)
            .unwrap()
            .set_field(&ours.schema, set_flag, Some(Value::Bool(true)));
        let mut theirs = b.clone();
        theirs.nodes.get_mut(&n).unwrap().set_field(
            &theirs.schema,
            clear_flag,
            Some(Value::Bool(false)),
        );

        let merged = run(&b, &ours, &theirs, Op::Merge);
        assert!(merged.conflicts.is_empty(), "{:?}", merged.conflicts);
        assert!(merged.violations.is_empty(), "{:?}", merged.violations);
        let note = &merged.st.nodes[&n];
        assert!(note.live());
        assert_eq!(note.kind, "note");

        for (name, row, canonical, typed) in [
            (
                set_flag,
                "MR-007",
                KState::Plain(Some(KVal::Value(Value::Bool(true)))),
                true,
            ),
            (clear_flag, "MR-008", KState::ABSENT, false),
        ] {
            let key = Key::Node(n, Aspect::Field(name.into()));
            assert_eq!(merged.rows[&key], row, "{name} merge row");
            assert_eq!(merged.st.kstate(&key), canonical, "{name} canonical state");
            assert_eq!(
                note.field(&merged.st.schema, name),
                Some(Value::Bool(typed)),
                "{name} typed readback"
            );
        }
    }
}

/// FC-120 and [F08 §7.1]: a live artifact's derived title is excluded from merge while its path observation remains.
#[test]
fn a_live_artifact_has_no_merge_title_key() {
    let mut rows = rules().table("field-class").rows.iter().filter(|row| {
        row.tok("kind") == "artifact"
            && row.tok("field") == "title"
            && row.tok("basis") != "withdrawn"
    });
    let row = rows.next().expect("missing active artifact.title row");
    assert!(rows.next().is_none(), "multiple active artifact.title rows");
    assert_eq!(row.id, "FC-120");
    assert_eq!(row.tok("type"), "text", "FC-120 type");
    assert_eq!(row.tok("class"), "none", "FC-120 merge class");
    assert_eq!(row.tok("basis"), "design", "FC-120 basis");

    let mut st = State::default();
    let artifact_id = Nid(1);
    let task_id = Nid(2);
    let mut artifact = Node::new(uid(artifact_id), "artifact", &st.schema, Creator::default());
    artifact
        .fields
        .insert("title".into(), Value::Text("fixture title".into()));
    artifact.fields.insert(
        "path".into(),
        Value::Path(PathVal {
            root: "project".into(),
            text: "docs/projection.md".into(),
        }),
    );
    let mut task = Node::new(uid(task_id), "task", &st.schema, Creator::default());
    task.set_field(
        &st.schema,
        "title",
        Some(Value::Text("fixture title".into())),
    );

    let title = Aspect::Field("title".into());
    assert_eq!(
        artifact.get(&st.schema, &title),
        Some(KVal::Value(Value::Text("fixture title".into()))),
        "raw artifact title"
    );
    assert_eq!(
        task.get(&st.schema, &title),
        Some(KVal::Value(Value::Text("fixture title".into()))),
        "raw task title"
    );
    assert!(
        artifact.aspects(true).contains(&title),
        "raw artifact title aspect"
    );
    assert!(
        task.aspects(false).contains(&title),
        "raw task title aspect"
    );
    st.nodes.insert(artifact_id, artifact);
    st.nodes.insert(task_id, task);

    assert_eq!(
        cval(&st, artifact_id, &title),
        KState::ABSENT,
        "projected artifact title"
    );
    let artifact_aspects = aspects(&st, artifact_id);
    assert!(
        !artifact_aspects.contains(&title),
        "projected artifact title aspect"
    );
    assert!(
        artifact_aspects.contains(&Aspect::Observation),
        "projected artifact observation aspect"
    );
    assert_eq!(
        cval(&st, artifact_id, &Aspect::Observation),
        KState::Plain(Some(KVal::Observation(vec![
            Some(Value::Path(PathVal {
                root: "project".into(),
                text: "docs/projection.md".into(),
            })),
            None,
            None,
            None,
            None,
            None,
        ]))),
        "projected artifact observation"
    );
    assert!(
        aspects(&st, task_id).contains(&title),
        "projected task title aspect"
    );
    assert_eq!(
        cval(&st, task_id, &title),
        KState::Plain(Some(KVal::Value(Value::Text("fixture title".into())))),
        "projected task title"
    );
}

fn artifact_observation(size: i64) -> KState {
    KState::Plain(Some(KVal::Observation(vec![
        Some(Value::Path(PathVal {
            root: "project".into(),
            text: "docs/observation.md".into(),
        })),
        None,
        Some(Value::Int(size)),
        None,
        None,
        None,
    ])))
}

fn assert_artifact_observation_merge(row: &str, sizes: [i64; 3], expected: KState) {
    let id = Nid(1);
    let key = Key::Node(id, Aspect::Observation);
    let path = Value::Path(PathVal {
        root: "project".into(),
        text: "docs/observation.md".into(),
    });
    let artifact_uid = uid_file("project", "docs/observation.md", None);
    let [base, dst, src] = sizes.map(|size| {
        let mut state = State::default();
        let mut artifact = Node::new(artifact_uid, "artifact", &state.schema, Creator::default());
        artifact.status = "planned".into();
        artifact.fields.extend([
            ("root".into(), Value::Text("project".into())),
            ("origin_path".into(), path.clone()),
            ("path".into(), path.clone()),
            ("bytes".into(), Value::Int(size)),
        ]);
        state.nodes.insert(id, artifact);
        state
    });

    for ((side, input), size) in [("base", &base), ("dst", &dst), ("src", &src)]
        .into_iter()
        .zip(sizes)
    {
        assert_eq!(
            input.kstate(&key),
            artifact_observation(size),
            "{row} {sizes:?} {side} observation"
        );
        assert_eq!(
            crate::inv::i11_schema_conformance(input),
            Ok(()),
            "{row} {sizes:?} {side} I11"
        );
    }

    let merged = run(&base, &dst, &src, Op::Merge);
    assert_eq!(
        merged.rows.get(&key).map(String::as_str),
        Some(row),
        "{row} {sizes:?} observation row"
    );
    assert_eq!(
        merged.st.kstate(&key),
        expected,
        "{row} {sizes:?} merged observation"
    );
    assert_eq!(merged.conflicts, [], "{row} {sizes:?} conflicts");
    assert_eq!(merged.violations, [], "{row} {sizes:?} violations");
    assert_eq!(
        crate::inv::i11_schema_conformance(&merged.st),
        Ok(()),
        "{row} {sizes:?} merged I11"
    );
    assert_eq!(
        land_or_stage(merged.violations.len(), merged.conflicts.len(), false),
        "land",
        "{row} {sizes:?} disposition"
    );
}

/// Equal changed tips and one-sided changes each select a whole observation.
#[test]
fn artifact_observations_select_equal_and_one_sided_rows() {
    assert_artifact_observation_merge("LM-001", [10, 20, 20], artifact_observation(20));
    assert_artifact_observation_merge("LM-002", [10, 20, 10], artifact_observation(20));
    assert_artifact_observation_merge("LM-003", [10, 10, 20], artifact_observation(20));
}

/// Divergent observations at the same path select the destination in both orientations.
#[test]
fn different_artifact_observations_at_the_same_path_keep_destination() {
    assert_artifact_observation_merge("LM-004", [10, 20, 30], artifact_observation(20));
    assert_artifact_observation_merge("LM-004", [10, 30, 20], artifact_observation(30));
}

fn link_path(root: &str, text: &str) -> PathVal {
    PathVal {
        root: root.into(),
        text: text.into(),
    }
}

fn link_move(root: &str, from: &str, to: &str, hlc: u64, class: MoveClass) -> Value {
    Value::PathMove(Box::new(PathMove {
        hlc,
        class,
        from: link_path(root, from),
        to: link_path(root, to),
        git: None,
    }))
}

fn link_root(schema: &Schema, root: &str) -> Node {
    let mut node = Node::new(uid_root(root), "area", schema, Creator::default());
    node.set_field(schema, "root", Some(Value::Text(root.into())));
    node.set_field(schema, "title", Some(Value::Text(format!("root:{root}"))));
    node
}

fn link_artifact(schema: &Schema, root: &str, origin: &str) -> Node {
    let mut node = Node::new(
        uid_file(root, origin, None),
        "artifact",
        schema,
        Creator::default(),
    );
    node.status = "present".into();
    let path = Value::Path(link_path(root, origin));
    node.set_field(schema, "root", Some(Value::Text(root.into())));
    node.set_field(schema, "origin_path", Some(path.clone()));
    node.set_field(schema, "path", Some(path));
    node
}

const ORIGINAL_ARTIFACT_PATH: &str = "docs/original.md";
const SHARED_ARTIFACT_PATH: &str = "docs/shared.md";

fn artifact_deletion_base() -> State {
    let mut st = State::default();
    st.nodes.insert(Nid(2), link_root(&st.schema, "project"));
    st.nodes.insert(
        Nid(1),
        link_artifact(&st.schema, "project", ORIGINAL_ARTIFACT_PATH),
    );
    st
}

fn assert_live_artifact_at(st: &State, path: &str) {
    let node = &st.nodes[&Nid(1)];
    assert_eq!(node.uid, uid_file("project", ORIGINAL_ARTIFACT_PATH, None));
    assert_eq!(
        node.fields.get("origin_path"),
        Some(&Value::Path(link_path("project", ORIGINAL_ARTIFACT_PATH)))
    );
    assert_eq!(
        cval(st, Nid(1), &Aspect::Existence),
        KState::Plain(Some(KVal::Live("artifact".into())))
    );
    assert!(node.tomb.is_none());
    assert_eq!(
        cval(st, Nid(1), &Aspect::Field("title".into())),
        KState::ABSENT
    );
    assert!(!node.fields.contains_key("title"));
    let KState::Plain(Some(KVal::Observation(observation))) =
        cval(st, Nid(1), &Aspect::Observation)
    else {
        panic!("expected a plain artifact observation");
    };
    assert_eq!(
        observation[0],
        Some(Value::Path(link_path("project", path)))
    );
    assert_eq!(crate::inv::i11_schema_conformance(st), Ok(()));
}

fn manually_rebind_artifact(st: &mut State) {
    let artifact = st.nodes.get_mut(&Nid(1)).unwrap();
    let old_path = artifact.fields["path"].clone();
    let aliases = Value::set(vec![old_path]);
    artifact.set_field(&st.schema, "aliases", aliases.clone());
    artifact.set_field(
        &st.schema,
        "path",
        Some(Value::Path(link_path("project", SHARED_ARTIFACT_PATH))),
    );
    artifact.set_field(
        &st.schema,
        "relink",
        Some(Value::Text("agent/manual".into())),
    );
    assert_eq!(artifact.fields.get("aliases"), aliases.as_ref());
    assert_eq!(artifact.text("relink"), Some("agent/manual"));
    assert_live_artifact_at(st, SHARED_ARTIFACT_PATH);
}

fn delete_rebound_artifact(mut st: State) -> State {
    let node = st.nodes.get_mut(&Nid(1)).unwrap();
    let Value::Path(path) = &node.fields["path"] else {
        panic!("expected an artifact path at deletion");
    };
    node.fields = BTreeMap::from([("title".into(), Value::Text(path.text.clone()))]);
    node.tomb = Some(Tomb::default());
    st
}

fn assert_shared_artifact_tombstone(st: &State) {
    let node = &st.nodes[&Nid(1)];
    assert_eq!(node.uid, uid_file("project", ORIGINAL_ARTIFACT_PATH, None));
    assert_eq!(node.tomb, Some(Tomb::default()));
    assert_eq!(
        cval(st, Nid(1), &Aspect::Existence),
        KState::Plain(Some(KVal::Deleted {
            kind: "artifact".into(),
            reason: None,
            replaced_by: None,
        }))
    );
    let title = Value::Text(SHARED_ARTIFACT_PATH.into());
    assert_eq!(
        cval(st, Nid(1), &Aspect::Field("title".into())),
        KState::Plain(Some(KVal::Value(title.clone())))
    );
    assert_eq!(node.fields.get("title"), Some(&title));
    assert_eq!(cval(st, Nid(1), &Aspect::Observation), KState::ABSENT);
    assert_eq!(node.get(&st.schema, &Aspect::Observation), None);
    assert_eq!(crate::inv::i11_schema_conformance(st), Ok(()));
}

fn assert_clean_artifact_merge(merged: &Merged) {
    assert_eq!(merged.conflicts, []);
    assert_eq!(merged.violations, []);
    assert_eq!(crate::inv::i11_schema_conformance(&merged.st), Ok(()));
    assert_eq!(
        land_or_stage(merged.violations.len(), merged.conflicts.len(), false),
        "land"
    );
}

#[test]
fn two_live_artifact_registrations_share_one_node_and_merge_other_keys() {
    let n = Nid(1);
    let mut base = State::default();
    base.nodes
        .insert(Nid(2), link_root(&base.schema, "project"));
    let [mut dst, mut src] = [base.clone(), base.clone()];
    dst.nodes.insert(
        n,
        link_artifact(&dst.schema, "project", ORIGINAL_ARTIFACT_PATH),
    );
    let mut artifact = link_artifact(&src.schema, "project", ORIGINAL_ARTIFACT_PATH);
    let doc = Value::Enum("doc".into());
    artifact.set_field(&src.schema, "artifact_kind", Some(doc.clone()));
    src.nodes.insert(n, artifact);

    let existence = Key::Node(n, Aspect::Existence);
    let marker = Key::Node(n, Aspect::Field("artifact_kind".into()));
    let status = Key::Node(n, Aspect::Status);
    let observation = Key::Node(n, Aspect::Observation);
    let live = KState::Plain(Some(KVal::Live("artifact".into())));
    let marked = KState::Plain(Some(KVal::Value(doc)));
    assert_eq!(base.kstate(&existence), KState::ABSENT);
    assert_eq!(base.kstate(&marker), KState::ABSENT);
    for tip in [&dst, &src] {
        assert_eq!(tip.kstate(&existence), live);
        assert_eq!(tip.kstate(&status), KState::ABSENT);
        let artifact = &tip.nodes[&n];
        assert_eq!(
            artifact.uid,
            uid_file("project", ORIGINAL_ARTIFACT_PATH, None)
        );
        assert_eq!(artifact.status, "present");
        assert_eq!(artifact.resolution, "none");
        assert_eq!(crate::inv::i11_schema_conformance(tip), Ok(()));
    }
    assert_eq!(dst.kstate(&marker), KState::ABSENT);
    assert_eq!(src.kstate(&marker), marked);

    let merged = run(&base, &dst, &src, Op::Merge);
    assert!(
        merged
            .st
            .nodes
            .iter()
            .filter(|(_, node)| node.kind == "artifact")
            .map(|(&id, _)| id)
            .eq([n])
    );
    assert_live_artifact_at(&merged.st, ORIGINAL_ARTIFACT_PATH);
    let artifact = &merged.st.nodes[&n];
    assert_eq!(artifact.status, "present");
    assert_eq!(artifact.resolution, "none");
    assert_eq!(merged.st.kstate(&status), KState::ABSENT);
    assert!(!merged.rows.contains_key(&status));
    assert_eq!(merged.rows[&observation], "LM-001");
    assert_eq!(merged.rows[&marker], "MR-008");
    assert_eq!(
        merged.st.kstate(&marker),
        marked,
        "source-only artifact kind"
    );
    assert_clean_artifact_merge(&merged);
    assert_eq!(
        merged.rows[&existence], "LM-008",
        "live registration existence row"
    );
}

#[test]
fn artifact_registration_dispatches_origin_path_in_each_tip_orientation() {
    let file = Nid(1);
    let root = "project";
    let path = "docs/a.md";
    let mut base = State::default();
    base.nodes.insert(Nid(2), link_root(&base.schema, root));
    let [mut dst, mut src] = [base.clone(), base.clone()];
    for tip in [&mut dst, &mut src] {
        tip.nodes
            .insert(file, link_artifact(&tip.schema, root, path));
    }
    for state in [&base, &dst, &src] {
        assert_eq!(crate::inv::i11_schema_conformance(state), Ok(()));
    }

    let origin_path = Aspect::Field("origin_path".into());
    let origin_key = Key::Node(file, origin_path.clone());
    let value = Value::Path(link_path(root, path));
    let present = KState::Plain(Some(KVal::Value(value.clone())));
    let absent = KState::ABSENT;
    for (row, ours, theirs, ours_origin, theirs_origin) in [
        ("LM-023", &dst, &src, &present, &present),
        ("LM-024", &dst, &base, &present, &absent),
        ("LM-025", &base, &src, &absent, &present),
    ] {
        assert_eq!(
            [
                cval(&base, file, &origin_path),
                cval(ours, file, &origin_path),
                cval(theirs, file, &origin_path),
            ],
            [KState::ABSENT, ours_origin.clone(), theirs_origin.clone()],
            "{row} canonical origin_path inputs"
        );

        let merged = run(&base, ours, theirs, Op::Merge);
        assert!(
            merged
                .st
                .nodes
                .iter()
                .filter(|(_, node)| node.kind == "artifact")
                .map(|(&id, _)| id)
                .eq([file]),
            "{row} single artifact at the registered id"
        );
        let artifact = &merged.st.nodes[&file];
        assert_eq!(
            artifact.uid,
            uid_file(root, path, None),
            "{row} artifact UID"
        );
        assert!(artifact.live(), "{row} live artifact");
        assert_eq!(
            artifact.fields.get("origin_path"),
            Some(&value),
            "{row} typed origin_path"
        );
        assert_clean_artifact_merge(&merged);
        assert_eq!(merged.rows[&origin_key], row, "{row} origin_path dispatch");
    }
}

#[test]
fn equal_artifact_deletions_keep_the_shared_last_path_title() {
    let mut base = artifact_deletion_base();
    let mut finding = Node::new(uid(Nid(4)), "finding", &base.schema, Creator::default());
    finding.set_field(
        &base.schema,
        "title",
        Some(Value::Text("Stale docs".into())),
    );
    finding.set_field(
        &base.schema,
        "failure_scenario",
        Some(Value::Text("The docs name an obsolete option".into())),
    );
    base.nodes.insert(Nid(4), finding);
    assert_live_artifact_at(&base, ORIGINAL_ARTIFACT_PATH);

    let [mut unmarked, mut marked] = [base.clone(), base.clone()];
    manually_rebind_artifact(&mut unmarked);
    manually_rebind_artifact(&mut marked);
    let edge = EdgeKey {
        kind: "addresses".into(),
        dst: Nid(4),
        disc: None,
    };
    let props = EdgeProps::default();
    marked
        .nodes
        .get_mut(&Nid(1))
        .unwrap()
        .out
        .insert(edge.clone(), props.clone());
    assert_eq!(crate::inv::i11_schema_conformance(&marked), Ok(()));
    let unmarked = delete_rebound_artifact(unmarked);
    let marked = delete_rebound_artifact(marked);
    assert_shared_artifact_tombstone(&unmarked);
    assert_shared_artifact_tombstone(&marked);

    let existence = Key::Node(Nid(1), Aspect::Existence);
    let edge_key = Key::Node(Nid(1), Aspect::Edge(edge.clone()));
    let retained = KState::Plain(Some(KVal::Edge(props.clone())));
    let adjacency = BTreeMap::from([(edge, props)]);
    assert_eq!(base.kstate(&edge_key), KState::ABSENT);
    assert_eq!(unmarked.kstate(&edge_key), KState::ABSENT);
    assert_eq!(marked.kstate(&edge_key), retained);

    for (dst, src, row) in [
        (&unmarked, &marked, "MR-049"),
        (&marked, &unmarked, "MR-048"),
    ] {
        let merged = run(&base, dst, src, Op::Merge);
        assert_eq!(merged.rows[&existence], "LM-009");
        assert_shared_artifact_tombstone(&merged.st);
        assert_eq!(merged.rows[&edge_key], row);
        assert_eq!(merged.st.kstate(&edge_key), retained, "{row} typed edge");
        assert_eq!(merged.st.nodes[&Nid(1)].out, adjacency, "{row} adjacency");
        assert!(merged.st.nodes[&Nid(4)].live());
        assert_clean_artifact_merge(&merged);
    }
}

#[test]
fn one_sided_artifact_deletion_keeps_the_deleting_tip_title() {
    let base = artifact_deletion_base();
    assert_live_artifact_at(&base, ORIGINAL_ARTIFACT_PATH);
    let mut deleted = base.clone();
    manually_rebind_artifact(&mut deleted);
    let deleted = delete_rebound_artifact(deleted);
    assert_shared_artifact_tombstone(&deleted);

    let existence = Key::Node(Nid(1), Aspect::Existence);
    for (dst, src, row) in [(&deleted, &base, "LM-011"), (&base, &deleted, "LM-012")] {
        let merged = run(&base, dst, src, Op::Merge);
        assert_eq!(merged.rows[&existence], row);
        assert_shared_artifact_tombstone(&merged.st);
        assert_clean_artifact_merge(&merged);
    }
}

#[test]
fn two_artifact_link_drops_keep_live_existence_without_a_stored_title() {
    let mut base = State::default();
    base.nodes
        .insert(Nid(2), link_root(&base.schema, "project"));
    let register_and_drop = || {
        let mut st = base.clone();
        let mut artifact = link_artifact(&st.schema, "project", ORIGINAL_ARTIFACT_PATH);
        let observation = artifact.get(&st.schema, &Aspect::Observation);
        artifact.status = "removed".into();
        artifact.set_field(&st.schema, "reason", Some(Value::Text("obsolete".into())));
        assert_eq!(artifact.get(&st.schema, &Aspect::Observation), observation);
        assert_eq!(artifact.text("reason"), Some("obsolete"));
        st.nodes.insert(Nid(1), artifact);
        assert_live_artifact_at(&st, ORIGINAL_ARTIFACT_PATH);
        st
    };
    let dst = register_and_drop();
    let src = register_and_drop();

    let existence = Key::Node(Nid(1), Aspect::Existence);
    let status = Key::Node(Nid(1), Aspect::Status);
    let observation = Key::Node(Nid(1), Aspect::Observation);
    let removed = KState::Plain(Some(KVal::Status {
        status: "removed".into(),
        resolution: "none".into(),
    }));
    let observed = dst.kstate(&observation);
    assert_eq!(crate::inv::i11_schema_conformance(&base), Ok(()));
    assert_eq!(base.kstate(&existence), KState::ABSENT);
    assert_eq!(base.kstate(&status), KState::ABSENT);
    assert_eq!(base.kstate(&observation), KState::ABSENT);
    assert_eq!(dst.kstate(&status), removed);
    assert_eq!(src.kstate(&status), removed);
    assert_eq!(src.kstate(&observation), observed);

    let merged = run(&base, &dst, &src, Op::Merge);
    assert_eq!(merged.rows[&existence], "LM-009");
    assert_eq!(merged.rows[&status], "MR-021");
    assert_eq!(merged.st.kstate(&status), removed);
    assert_eq!(merged.rows[&observation], "LM-001");
    assert_eq!(merged.st.kstate(&observation), observed);
    assert_live_artifact_at(&merged.st, ORIGINAL_ARTIFACT_PATH);
    assert_clean_artifact_merge(&merged);
}

fn project_link_base(origin: &str) -> State {
    let mut st = State::default();
    let schema = &st.schema;
    st.nodes
        .insert(Nid(1), link_artifact(schema, "project", origin));
    st.nodes.insert(Nid(2), link_root(schema, "project"));
    let mut task = Node::new(uid(Nid(3)), "task", schema, Creator::default());
    task.set_field(schema, "title", Some(Value::Text("Review docs".into())));
    task.set_field(
        schema,
        "files_owned",
        Value::set(vec![Value::Text("src/*.rs".into())]),
    );
    st.nodes.insert(Nid(3), task);
    st
}

fn assert_link_merge_outputs(
    base: &State,
    moved: &State,
    edited: &State,
    outputs: &[(Key, Option<&str>, Option<KVal>, &str)],
) {
    for (side, input) in [("base", base), ("moved", moved), ("edited", edited)] {
        assert_eq!(
            crate::inv::i11_schema_conformance(input),
            Ok(()),
            "{side} I11"
        );
    }
    for (dst, src, orientation) in [
        (moved, edited, "move into destination"),
        (edited, moved, "move from source"),
    ] {
        let merged = run(base, dst, src, Op::Merge);
        for (key, row, expected, label) in outputs {
            assert_eq!(
                merged.st.kstate(key),
                KState::Plain(expected.clone()),
                "{orientation} {label}"
            );
            assert_eq!(
                merged.rows.get(key).map(String::as_str),
                *row,
                "{orientation} {label} row"
            );
        }
        assert_eq!(merged.conflicts, [], "{orientation} conflicts");
        assert_eq!(merged.violations, [], "{orientation} violations");
        assert_eq!(
            crate::inv::i11_schema_conformance(&merged.st),
            Ok(()),
            "{orientation} I11"
        );
        assert_eq!(
            land_or_stage(merged.violations.len(), merged.conflicts.len(), false),
            "land",
            "{orientation} disposition"
        );
    }
}

/// LM-005, LM-015, LM-016 and LM-017: a two-step move composes an artifact rename and a newly added glob.
#[test]
fn directory_moves_compose_artifact_aliases_and_task_globs() {
    let path = |text| Value::Path(link_path("project", text));
    let observation = |text, bytes, relink: &str| {
        KVal::Observation(vec![
            Some(path(text)),
            None,
            Some(Value::Int(bytes)),
            None,
            None,
            Some(Value::Text(relink.into())),
        ])
    };
    let prior = link_move("project", "assets/", "resources/", 5, MoveClass::Confirmed);
    let first = link_move("project", "docs/", "book/", 20, MoveClass::Explicit);
    let second = link_move("project", "book/", "manual/", 30, MoveClass::Explicit);
    let independent = link_move("project", "tests/", "checks/", 40, MoveClass::Explicit);

    let project = project_link_base("docs/draft.md");
    let [base, moved, edited] = [
        (
            observation("docs/api.md", 10, "agent/manual"),
            vec![path("docs/draft.md")],
            vec![prior.clone()],
        ),
        (
            observation("manual/api.md", 10, "explicit/intent"),
            vec![
                path("docs/draft.md"),
                path("docs/api.md"),
                path("book/api.md"),
            ],
            vec![prior.clone(), first.clone(), second.clone()],
        ),
        (
            observation("docs/guide.md", 30, "agent/manual"),
            vec![
                path("docs/draft.md"),
                path("docs/api.md"),
                path("docs/guide-draft.md"),
            ],
            vec![prior.clone(), independent.clone()],
        ),
    ]
    .map(|(observation, aliases, moves)| {
        let mut st = project.clone();
        let artifact = st.nodes.get_mut(&Nid(1)).unwrap();
        artifact.put_value(&st.schema, &Aspect::Observation, Some(observation));
        artifact.set_field(&st.schema, "aliases", Value::set(aliases));
        st.nodes
            .get_mut(&Nid(2))
            .unwrap()
            .set_field(&st.schema, "path_moves", Value::set(moves));
        st
    });
    let mut edited = edited;
    edited.nodes.get_mut(&Nid(3)).unwrap().set_field(
        &edited.schema,
        "files_owned",
        Value::set(vec![
            Value::Text("src/*.rs".into()),
            Value::Text("docs/guides/*.md".into()),
        ]),
    );

    assert_link_merge_outputs(
        &base,
        &moved,
        &edited,
        &[
            (
                Key::Node(Nid(1), Aspect::Observation),
                Some("LM-005"),
                Some(observation("manual/guide.md", 30, "merge-compose/prefix")),
                "merged artifact observation",
            ),
            (
                Key::Node(Nid(1), Aspect::Field("aliases".into())),
                Some("LM-015"),
                Value::set(vec![
                    path("book/api.md"),
                    path("docs/api.md"),
                    path("docs/draft.md"),
                    path("docs/guide-draft.md"),
                    path("docs/guide.md"),
                ])
                .map(KVal::Value),
                "merged artifact aliases",
            ),
            (
                Key::Node(Nid(3), Aspect::Field("files_owned".into())),
                Some("LM-016"),
                Value::set(vec![
                    Value::Text("manual/guides/*.md".into()),
                    Value::Text("src/*.rs".into()),
                ])
                .map(KVal::Value),
                "merged task globs",
            ),
            (
                Key::Node(Nid(2), Aspect::Field("path_moves".into())),
                Some("LM-017"),
                Value::set(vec![prior, first, second, independent]).map(KVal::Value),
                "merged project moves",
            ),
        ],
    );
}

/// CP-011: a matching directory move in a named root leaves a newly added project glob at its original path.
#[test]
fn task_glob_addition_ignores_a_named_root_move() {
    let origin = "reference/overview.md";
    let mut base = project_link_base(origin);
    base.nodes.insert(Nid(4), link_root(&base.schema, "notes"));
    base.nodes
        .insert(Nid(5), link_artifact(&base.schema, "notes", origin));

    let mut moved = base.clone();
    let dir = link_move("notes", "reference/", "catalog/", 20, MoveClass::Explicit);
    moved.nodes.get_mut(&Nid(4)).unwrap().set_field(
        &moved.schema,
        "path_moves",
        Value::set(vec![dir.clone()]),
    );
    let artifact = moved.nodes.get_mut(&Nid(5)).unwrap();
    artifact.set_field(
        &moved.schema,
        "path",
        Some(Value::Path(link_path("notes", "catalog/overview.md"))),
    );
    artifact.set_field(
        &moved.schema,
        "aliases",
        Value::set(vec![Value::Path(link_path("notes", origin))]),
    );
    artifact.set_field(
        &moved.schema,
        "relink",
        Some(Value::Text("explicit/intent".into())),
    );

    let mut edited = base.clone();
    edited.nodes.get_mut(&Nid(3)).unwrap().set_field(
        &edited.schema,
        "files_owned",
        Value::set(vec![
            Value::Text("src/*.rs".into()),
            Value::Text("reference/*.md".into()),
        ]),
    );

    assert_link_merge_outputs(
        &base,
        &moved,
        &edited,
        &[
            (
                Key::Node(Nid(3), Aspect::Field("files_owned".into())),
                Some("LM-016"),
                Value::set(vec![
                    Value::Text("reference/*.md".into()),
                    Value::Text("src/*.rs".into()),
                ])
                .map(KVal::Value),
                "project glob scope",
            ),
            (
                Key::Node(Nid(4), Aspect::Field("path_moves".into())),
                Some("LM-017"),
                Value::set(vec![dir]).map(KVal::Value),
                "merged named-root moves",
            ),
            (
                Key::Node(Nid(2), Aspect::Field("path_moves".into())),
                None,
                None,
                "absent project moves",
            ),
        ],
    );
}

/// LM-006 and [F12 §§6.1–6.3]: different paths with no gained move land as one typed observation conflict.
#[test]
fn different_artifact_paths_make_one_observation_conflict() {
    let id = Nid(1);
    let key = Key::Node(id, Aspect::Observation);
    let artifact_uid = uid_file("project", "docs/origin.md", None);
    let path_value = |text: &str| {
        Value::Path(PathVal {
            root: "project".into(),
            text: text.into(),
        })
    };
    let [base, dst, src] = [
        ("docs/origin.md", 10),
        ("docs/ours.md", 20),
        ("docs/theirs.md", 30),
    ]
    .map(|(path, bytes)| {
        let mut state = State::default();
        let mut artifact = Node::new(artifact_uid, "artifact", &state.schema, Creator::default());
        artifact.status = "planned".into();
        artifact.fields.extend([
            ("root".into(), Value::Text("project".into())),
            ("origin_path".into(), path_value("docs/origin.md")),
            ("path".into(), path_value(path)),
            ("bytes".into(), Value::Int(bytes)),
        ]);
        state.nodes.insert(id, artifact);
        state
    });

    let expected_base = Some(KVal::Observation(vec![
        Some(Value::Path(PathVal {
            root: "project".into(),
            text: "docs/origin.md".into(),
        })),
        None,
        Some(Value::Int(10)),
        None,
        None,
        None,
    ]));
    let expected_ours = Some(KVal::Observation(vec![
        Some(Value::Path(PathVal {
            root: "project".into(),
            text: "docs/ours.md".into(),
        })),
        None,
        Some(Value::Int(20)),
        None,
        None,
        None,
    ]));
    let expected_theirs = Some(KVal::Observation(vec![
        Some(Value::Path(PathVal {
            root: "project".into(),
            text: "docs/theirs.md".into(),
        })),
        None,
        Some(Value::Int(30)),
        None,
        None,
        None,
    ]));
    for (side, state, expected) in [
        ("base", &base, &expected_base),
        ("dst", &dst, &expected_ours),
        ("src", &src, &expected_theirs),
    ] {
        assert_eq!(
            state.kstate(&key),
            KState::Plain(expected.clone()),
            "LM-006 {side} observation"
        );
        assert_eq!(
            crate::inv::i11_schema_conformance(state),
            Ok(()),
            "LM-006 {side} I11"
        );
    }

    let merged = run(&base, &dst, &src, Op::Merge);
    assert_eq!(
        merged.rows.get(&key).map(String::as_str),
        Some("LM-006"),
        "observation row"
    );
    assert_eq!(
        merged.st.kstate(&key),
        KState::Conflict(Box::new(Conflict {
            class: "FieldEdit".into(),
            base: expected_base,
            ours: expected_ours,
            theirs: expected_theirs,
            prov: None,
            images: [None, None, None],
        })),
        "LM-006 typed observation conflict"
    );
    assert_eq!(merged.conflicts, [(key, "FieldEdit".into())]);
    assert_eq!(merged.violations, []);
    assert_eq!(crate::inv::i11_schema_conformance(&merged.st), Ok(()));
    assert_eq!(
        land_or_stage(merged.violations.len(), merged.conflicts.len(), false),
        "land-conflicted",
        "LM-006 disposition"
    );
}

const ANCHOR_TASK: Nid = Nid(1);
const ANCHOR_FILE: Nid = Nid(2);
const ANCHOR_CONTENT: &[u8] =
    b"New citation.\nRemoved citation.\nOriginal citation.\nNorth citation.\nSouth citation.\n";
const ANCHOR_ALGO: Algo = Algo::Sha256;

fn anchor_merge_base() -> State {
    let mut state = State::default();
    let schema = &state.schema;
    let mut task = Node::new(uid(ANCHOR_TASK), "task", schema, Creator::default());
    task.set_field(
        schema,
        "title",
        Some(Value::Text("Review citations".into())),
    );
    let mut artifact = link_artifact(schema, "project", "docs/anchor-merge.md");
    artifact.set_field(
        schema,
        "oid",
        Some(Value::Oid(oid(ANCHOR_ALGO, ANCHOR_CONTENT))),
    );
    artifact.set_field(
        schema,
        "bytes",
        Some(Value::Int(ANCHOR_CONTENT.len() as i64)),
    );
    state.nodes.insert(ANCHOR_TASK, task);
    state.nodes.insert(ANCHOR_FILE, artifact);
    state
}

fn capture_test_anchor(
    state: &State,
    line: u32,
    watch: Option<Watch>,
    existing: &[EdgeAnchor],
) -> Anchor {
    let task = &state.nodes[&ANCHOR_TASK];
    let file = &state.nodes[&ANCHOR_FILE];
    assert!(task.live() && file.live());
    assert_eq!(file.status, "present");
    let (anchor, identity) = capture(
        task.uid,
        file.uid,
        &Form::Lines(line, line),
        Some(ANCHOR_CONTENT),
        watch,
        None,
        ANCHOR_ALGO,
        existing,
        &Consts::DRAFT,
    )
    .expect("ordinary line capture");
    assert!(matches!(identity, CaptureId::New { .. }));
    assert_ne!(anchor.uid, Uid::ZERO);
    let record = anchor.to_canon();
    assert_eq!(
        (&*record.kind, &*record.mode, &*record.watch),
        ("quote", "live", "span")
    );
    assert_eq!(record.hint, Some((line, line)));
    assert!(!record.window.is_empty());
    assert!(record.span_hash.is_some());
    assert_eq!(record.blob.map(Value::Oid).as_ref(), file.fields.get("oid"));
    assert_eq!(
        record.text.expect("held selector text").quote,
        ANCHOR_CONTENT
            .split(|&byte| byte == b'\n')
            .nth(line as usize - 1)
            .unwrap(),
        "line {line} quote"
    );
    anchor
}

fn repin_test_anchor(state: &State, old: &Anchor, line: u32) -> Anchor {
    // Explicit --at repin recaptures the selector and retains the original identity fields.
    let mut repinned = capture_test_anchor(state, line, Some(old.watch), &[]);
    repinned.uid = old.uid;
    repinned.captured = old.captured;
    repinned.pred = old.pred;
    repinned
}

fn anchor_edge(anchor: &Anchor) -> (EdgeKey, EdgeProps) {
    (
        EdgeKey {
            kind: "at".into(),
            dst: ANCHOR_FILE,
            disc: Some(anchor.uid),
        },
        EdgeProps {
            flagged: false,
            pinned: None,
            anchor: Some(Box::new(anchor.to_canon())),
        },
    )
}

fn with_anchors(state: &State, edges: &[(EdgeKey, EdgeProps)]) -> State {
    let mut state = state.clone();
    state
        .nodes
        .get_mut(&ANCHOR_TASK)
        .unwrap()
        .out
        .extend(edges.iter().cloned());
    state
}

fn anchor_value(props: Option<&EdgeProps>) -> KState {
    KState::Plain(props.cloned().map(KVal::Edge))
}

fn anchor_key(edge: &EdgeKey) -> Key {
    Key::Node(ANCHOR_TASK, Aspect::Edge(edge.clone()))
}

fn merge_anchors(base: &State, dst: &State, src: &State, label: &str) -> Merged {
    for (side, state) in [("base", base), ("dst", dst), ("src", src)] {
        assert_eq!(
            crate::inv::i11_schema_conformance(state),
            Ok(()),
            "{label} {side} I11"
        );
        assert_eq!(
            state.nodes[&ANCHOR_FILE], base.nodes[&ANCHOR_FILE],
            "{label} {side} artifact"
        );
    }
    let merged = run(base, dst, src, Op::Merge);
    assert_eq!(
        crate::inv::i11_schema_conformance(&merged.st),
        Ok(()),
        "{label} merged I11"
    );
    assert_eq!(
        merged.st.nodes[&ANCHOR_FILE], base.nodes[&ANCHOR_FILE],
        "{label} merged artifact"
    );
    assert_eq!(merged.violations, [], "{label} violations");
    merged
}

fn assert_anchor_output(merged: &Merged, key: &Key, row: &str, action: &str, expected: KState) {
    assert_eq!(
        merged.rows.get(key).map(String::as_str),
        Some(row),
        "{row} {action} row"
    );
    assert_eq!(
        merged.st.kstate(key),
        expected,
        "{row} {action} keyed value"
    );
}

/// LM-018: two independent ordinary captures from an absent base land once.
#[test]
fn same_anchor_capture_from_both_tips_lands_once() {
    let base = anchor_merge_base();
    let ours = anchor_edge(&capture_test_anchor(&base, 1, None, &[]));
    let theirs = anchor_edge(&capture_test_anchor(&base, 1, None, &[]));
    assert_eq!(
        ours, theirs,
        "LM-018 same capture key and complete properties"
    );
    let key = anchor_key(&ours.0);
    let expected = anchor_value(Some(&ours.1));
    let dst = with_anchors(&base, std::slice::from_ref(&ours));
    let src = with_anchors(&base, &[theirs]);
    assert_eq!(base.kstate(&key), KState::ABSENT, "LM-018 absent base");
    assert_eq!(dst.kstate(&key), expected, "LM-018 dst capture");
    assert_eq!(src.kstate(&key), expected, "LM-018 src capture");

    let merged = merge_anchors(&base, &dst, &src, "LM-018");
    assert_anchor_output(&merged, &key, "LM-018", "equal captures", expected);
    assert_eq!(
        merged.st.nodes[&ANCHOR_TASK].out,
        BTreeMap::from([ours]),
        "LM-018 raw edges"
    );
    assert_eq!(merged.conflicts, [], "LM-018 conflicts");
    assert_eq!(
        land_or_stage(merged.violations.len(), merged.conflicts.len(), false),
        "land",
        "LM-018 disposition"
    );
}

/// LM-019 and LM-020: add, remove and repin land when either tip made the changes.
#[test]
fn one_sided_anchor_changes_land_in_either_orientation() {
    let empty = anchor_merge_base();
    let removed = capture_test_anchor(&empty, 2, None, &[]);
    let original = capture_test_anchor(&empty, 3, None, &[removed.edge_anchor()]);
    let repin = repin_test_anchor(&empty, &original, 4);
    let added = anchor_edge(&capture_test_anchor(
        &empty,
        1,
        None,
        &[repin.edge_anchor()],
    ));
    let removed = anchor_edge(&removed);
    let original = anchor_edge(&original);
    let repin = anchor_edge(&repin);
    assert_ne!(removed.0, original.0);
    assert_ne!(added.0, removed.0);
    assert_ne!(added.0, original.0);
    assert_eq!(original.0, repin.0);
    assert_ne!(canon::edge_value(&original.1), canon::edge_value(&repin.1));
    let base = with_anchors(&empty, &[removed.clone(), original.clone()]);
    let changed = with_anchors(&empty, &[added.clone(), repin.clone()]);
    let cases = [
        ("add", anchor_key(&added.0), None, Some(&added.1)),
        ("remove", anchor_key(&removed.0), Some(&removed.1), None),
        (
            "repin",
            anchor_key(&original.0),
            Some(&original.1),
            Some(&repin.1),
        ),
    ];
    for (action, key, before, after) in &cases {
        assert_eq!(
            base.kstate(key),
            anchor_value(*before),
            "{action} base value"
        );
        assert_eq!(
            changed.kstate(key),
            anchor_value(*after),
            "{action} changed tip value"
        );
    }

    let expected_edges = BTreeMap::from([added.clone(), repin.clone()]);
    for (dst, src, row) in [(&changed, &base, "LM-019"), (&base, &changed, "LM-020")] {
        let merged = merge_anchors(&base, dst, src, row);
        for (action, key, _, after) in &cases {
            assert_anchor_output(&merged, key, row, action, anchor_value(*after));
        }
        assert_eq!(
            merged.st.nodes[&ANCHOR_TASK].out, expected_edges,
            "{row} raw edges"
        );
        assert_eq!(merged.conflicts, [], "{row} conflicts");
        assert_eq!(
            land_or_stage(merged.violations.len(), merged.conflicts.len(), false),
            "land",
            "{row} disposition"
        );
    }
}

/// LM-021: two different repins produce one ordered FieldEdit over a single raw anchor.
#[test]
fn differing_repins_make_one_anchor_field_edit() {
    let empty = anchor_merge_base();
    let capture = capture_test_anchor(&empty, 3, None, &[]);
    let original = anchor_edge(&capture);
    let ours = anchor_edge(&repin_test_anchor(&empty, &capture, 4));
    let theirs = anchor_edge(&repin_test_anchor(&empty, &capture, 5));
    assert_eq!(original.0, ours.0);
    assert_eq!(original.0, theirs.0);
    let identities = [&original.1, &ours.1, &theirs.1].map(|props| {
        let anchor = props.anchor.as_ref().unwrap();
        (anchor.captured, anchor.pred)
    });
    assert_eq!(
        identities,
        [(capture.captured, capture.pred.map(|p| p.0)); 3]
    );
    let [base_value, dst_value, src_value] =
        [&original.1, &ours.1, &theirs.1].map(canon::edge_value);
    assert_ne!(base_value, dst_value);
    assert_ne!(base_value, src_value);
    assert_ne!(dst_value, src_value);
    let key = anchor_key(&original.0);
    let [base, dst, src] =
        [&original, &ours, &theirs].map(|edge| with_anchors(&empty, std::slice::from_ref(edge)));
    for (side, state, props) in [
        ("base", &base, &original.1),
        ("dst", &dst, &ours.1),
        ("src", &src, &theirs.1),
    ] {
        assert_eq!(
            state.kstate(&key),
            anchor_value(Some(props)),
            "LM-021 {side} value"
        );
    }

    let merged = merge_anchors(&base, &dst, &src, "LM-021");
    assert_anchor_output(
        &merged,
        &key,
        "LM-021",
        "differing repins",
        KState::Conflict(Box::new(Conflict {
            class: "FieldEdit".into(),
            base: Some(KVal::Edge(original.1)),
            ours: Some(KVal::Edge(ours.1.clone())),
            theirs: Some(KVal::Edge(theirs.1)),
            prov: None,
            images: [None, None, None],
        })),
    );
    assert_eq!(
        merged.st.nodes[&ANCHOR_TASK].out,
        BTreeMap::from([ours]),
        "LM-021 provisional raw edge"
    );
    assert_eq!(
        merged.conflicts,
        [(key, "FieldEdit".into())],
        "LM-021 conflicts"
    );
    assert_eq!(
        land_or_stage(merged.violations.len(), merged.conflicts.len(), false),
        "land-conflicted",
        "LM-021 disposition"
    );
}

/// One edit a side makes to the base.
#[derive(Clone, Debug)]
enum Edit {
    Priority(u32, u8),
    Title(u32, u8),
    Status(u32, bool),
    Counter(u32, i64),
    Body(u32, u8),
    Edge(u32, u32, bool),
    Labels(u32, u8),
    Delete(u32),
    /// Moves a node under another, or to the root with `None`; skipped when it would close a cycle.
    Move(u32, Option<u32>),
}

impl Edit {
    fn owner(&self) -> u32 {
        match self {
            Edit::Priority(n, _)
            | Edit::Title(n, _)
            | Edit::Status(n, _)
            | Edit::Counter(n, _)
            | Edit::Body(n, _)
            | Edit::Edge(n, _, _)
            | Edit::Labels(n, _)
            | Edit::Delete(n)
            | Edit::Move(n, _) => *n,
        }
    }

    /// The other node the edit names: an edge's destination or the new parent.
    fn other(&self) -> Option<u32> {
        match self {
            Edit::Edge(_, d, _) => Some(*d),
            Edit::Move(_, p) => *p,
            _ => None,
        }
    }
}

/// The operations the properties run: a virtual merge (no validators) and a real one (the validators of [F13 §5]).
const OPS: [Op; 2] = [Op::Virtual, Op::Merge];

fn edit() -> impl Strategy<Value = Edit> {
    let n = 1u32..5;
    prop_oneof![
        (n.clone(), 0u8..4).prop_map(|(a, b)| Edit::Priority(a, b)),
        (n.clone(), 0u8..3).prop_map(|(a, b)| Edit::Title(a, b)),
        (n.clone(), any::<bool>()).prop_map(|(a, b)| Edit::Status(a, b)),
        (n.clone(), 1i64..3).prop_map(|(a, b)| Edit::Counter(a, b)),
        (n.clone(), 0u8..3).prop_map(|(a, b)| Edit::Body(a, b)),
        (n.clone(), 1u32..6, any::<bool>()).prop_map(|(a, b, c)| Edit::Edge(a, b, c)),
        (n.clone(), 0u8..4).prop_map(|(a, b)| Edit::Labels(a, b)),
        n.clone().prop_map(Edit::Delete),
        (n, proptest::option::of(1u32..5)).prop_map(|(a, p)| Edit::Move(a, p)),
    ]
}

/// A forest over the five nodes: each node's parent, index 0 for #1. It is drawn as an order of the nodes and, for each
/// node, the root or a node before it in the order, so that every forest can come out.
fn forest() -> impl Strategy<Value = [Option<u32>; 5]> {
    (
        Just(vec![1u32, 2, 3, 4, 5]).prop_shuffle(),
        proptest::collection::vec(0usize..6, 5),
    )
        .prop_map(|(order, picks)| {
            let mut parent = [None; 5];
            for (i, n) in order.iter().enumerate() {
                let pick = picks[i] % (i + 1);
                parent[*n as usize - 1] = (pick > 0).then(|| order[pick - 1]);
            }
            parent
        })
}

/// A state with the parents of a forest.
fn with_forest(st: &State, f: &[Option<u32>; 5]) -> State {
    let mut s = st.clone();
    for (i, p) in f.iter().enumerate() {
        s.nodes
            .get_mut(&Nid(i as u32 + 1))
            .expect("a base node")
            .parent = p.map(Nid);
    }
    s
}

/// Whether `n` is `p` or an ancestor of `p` in a state's parent forest.
fn above(st: &State, n: Nid, p: Nid) -> bool {
    let mut x = Some(p);
    for _ in 0..=st.nodes.len() {
        match x {
            None => return false,
            Some(y) if y == n => return true,
            Some(y) => x = st.nodes.get(&y).and_then(|z| z.parent),
        }
    }
    true
}

fn apply(st: &mut State, edits: &[Edit]) {
    let s = Schema::default();
    for e in edits {
        let n = Nid(e.owner());
        match e {
            // A move under a live node that would not close a cycle, so each side's state stays a forest.
            Edit::Move(_, Some(p)) if st.live(Nid(*p)).is_none() || above(st, n, Nid(*p)) => {
                continue;
            }
            // A node with a live child is not deleted, so no live node is left under a tombstone.
            Edit::Delete(_) if st.nodes.values().any(|y| y.live() && y.parent == Some(n)) => {
                continue;
            }
            _ => {}
        }
        let Some(x) = st.nodes.get_mut(&n).filter(|x| x.live()) else {
            continue;
        };
        match e {
            Edit::Priority(_, p) => x.set_field(&s, "priority", Some(Value::Enum(format!("P{p}")))),
            Edit::Title(_, t) => x.set_field(&s, "title", Some(Value::Text(format!("title {t}")))),
            Edit::Status(_, d) => {
                x.status = if *d { "done" } else { "in_progress" }.into();
                x.resolution = if *d { "completed" } else { "none" }.into();
            }
            Edit::Counter(_, d) => {
                let c = match x.fields.get("reopen_count") {
                    Some(Value::Counter(c)) => *c,
                    _ => 0,
                };
                x.set_field(&s, "reopen_count", Some(Value::Counter(c + d)));
            }
            Edit::Body(_, b) => x.body = Some(Body::Text(format!("line a\nline {b}\nline c\n"))),
            Edit::Edge(_, d, on) => {
                let k = EdgeKey {
                    kind: "relates".into(),
                    dst: Nid(*d),
                    disc: None,
                };
                if *on && Nid(*d) != n {
                    x.out.insert(k, EdgeProps::default());
                } else {
                    x.out.remove(&k);
                }
            }
            Edit::Labels(_, l) => {
                let mut v: Vec<Value> = x
                    .fields
                    .get("labels")
                    .map(|v| v.elems().to_vec())
                    .unwrap_or_default();
                v.push(Value::Text(format!("l{l}")));
                x.set_field(&s, "labels", Value::set(v));
            }
            Edit::Delete(_) => {
                x.tomb = Some(Tomb {
                    reason: Some("gone".into()),
                    replaced_by: None,
                });
                x.fields.retain(|f, _| f == "title");
                x.body = None;
                x.parent = None;
                x.out.clear();
            }
            Edit::Move(_, p) => x.parent = p.map(Nid),
        }
    }
}

proptest! {
    /// A side that did not move gives the other side's state ([RULES/merge-table] ours-only, theirs-only rows), its
    /// hierarchy moves included (every hierarchy key is one-sided, RS-007) and with no violation of a real merge; two
    /// equal sides give that state (`same`).
    #[test]
    fn one_sided_and_equal_merges_take_the_changed_side(es in proptest::collection::vec(edit(), 0..12)) {
        let b = base();
        let mut x = b.clone();
        apply(&mut x, &es);
        for op in OPS {
            for (o, t) in [(&b, &x), (&x, &b)] {
                let m = run(&b, o, t, op);
                prop_assert!(canon::entries(&cs(&m.st), &cs(&x)).is_empty(), "{op:?} {:?}", m.rows);
                prop_assert!(m.conflicts.is_empty());
                prop_assert!(
                    !m.violations.iter().any(|v| v.class == "HierarchyCycle"),
                    "{op:?} {:?}",
                    m.violations
                );
            }
            // Equal sides: every key but a counter, whose two deltas both count (RS-004).
            let m = run(&b, &x, &x, op);
            let no_counters = |c: canon::Cs| -> canon::Cs {
                c.into_iter().filter(|(k, _)| !matches!(k, canon::CKey::Node { class: 6, .. })).collect()
            };
            prop_assert!(canon::entries(&no_counters(cs(&m.st)), &no_counters(cs(&x))).is_empty());
            prop_assert!(m.conflicts.is_empty());
        }
    }

    /// Changes to disjoint nodes commute: the merge holds both ([RULES/merge-table] PR-008, PR-017). Each side's edges
    /// and moves stay among its own nodes.
    #[test]
    fn disjoint_changes_commute(eo in proptest::collection::vec(edit(), 0..10), et in proptest::collection::vec(edit(), 0..10)) {
        let b = base();
        let eo: Vec<Edit> = eo
            .into_iter()
            .filter(|e| e.owner() <= 2 && e.other().is_none_or(|d| d <= 2))
            .collect();
        let et: Vec<Edit> = et
            .into_iter()
            .filter(|e| e.owner() >= 3 && e.other().is_none_or(|d| d >= 3))
            .collect();
        let (mut o, mut t, mut both) = (b.clone(), b.clone(), b.clone());
        apply(&mut o, &eo);
        apply(&mut t, &et);
        apply(&mut both, &eo);
        apply(&mut both, &et);
        for op in OPS {
            let m = run(&b, &o, &t, op);
            prop_assert!(canon::entries(&cs(&m.st), &cs(&both)).is_empty(), "{op:?}");
        }
    }

    /// A merge is a function of its inputs, and exchanging the sides exchanges each value conflict's sides on the keys
    /// no directional row decides ([F12 §7.7]).
    #[test]
    fn exchanging_the_sides_exchanges_the_conflicts(eo in proptest::collection::vec(edit(), 0..8), et in proptest::collection::vec(edit(), 0..8)) {
        let b = base();
        let (mut o, mut t) = (b.clone(), b.clone());
        apply(&mut o, &eo);
        apply(&mut t, &et);
        for op in OPS {
            let m1 = run(&b, &o, &t, op);
            let m1b = run(&b, &o, &t, op);
            prop_assert_eq!(&m1.st, &m1b.st);
            prop_assert_eq!(&m1.violations, &m1b.violations);
            let m2 = run(&b, &t, &o, op);
            exchanged(&m1, &m2)?;
        }
    }
}

/// The conflict keys of two merges with exchanged sides are equal, and each value conflict's sides are exchanged.
fn exchanged(m1: &Merged, m2: &Merged) -> Result<(), TestCaseError> {
    let k1: BTreeSet<Key> = m1.conflicts.iter().map(|c| c.0.clone()).collect();
    let k2: BTreeSet<Key> = m2.conflicts.iter().map(|c| c.0.clone()).collect();
    prop_assert_eq!(&k1, &k2);
    for (n, x) in &m1.st.nodes {
        let Some(y) = m2.st.nodes.get(n) else {
            continue;
        };
        for (a, c) in &x.conflicts {
            if *a == Aspect::Existence {
                continue;
            }
            let d = &y.conflicts[a];
            prop_assert_eq!(&c.class, &d.class);
            prop_assert_eq!(&c.ours, &d.theirs);
            prop_assert_eq!(&c.theirs, &d.ours);
        }
    }
    Ok(())
}

/// [F12 §5.4]: over a conflict-valued base, equal sides are clean (RVB-1), one untouched side takes the other's value
/// (RVB-2, RVB-3), and two sides that changed it differently conflict with the inner base (RVB-4).
#[test]
fn keys_over_a_conflict_valued_base_follow_rvb_1_to_4() {
    let s = Schema::default();
    let k = Aspect::Field("priority".into());
    let p = |x: &str| Some(KVal::Value(Value::Enum(x.into())));
    let mut b = base();
    let c = Conflict {
        class: "FieldEdit".into(),
        base: p("P3"),
        ours: p("P0"),
        theirs: p("P1"),
        prov: None,
        images: [None, None, None],
    };
    b.nodes
        .get_mut(&Nid(1))
        .unwrap()
        .set_kstate(&s, &k, KState::Conflict(Box::new(c)));
    let with = |v: Option<KVal>| {
        let mut x = b.clone();
        x.nodes
            .get_mut(&Nid(1))
            .unwrap()
            .set_kstate(&s, &k, KState::Plain(v));
        x
    };
    let key = Key::Node(Nid(1), k.clone());
    let get = |m: &Merged| m.st.kstate(&key);
    // RVB-1: both resolved to P0.
    let m = run(&b, &with(p("P0")), &with(p("P0")), Op::Merge);
    assert_eq!(get(&m), KState::Plain(p("P0")));
    assert!(m.conflicts.is_empty());
    // RVB-2: dst untouched, src resolved.
    let m = run(&b, &b, &with(p("P1")), Op::Merge);
    assert_eq!(get(&m), KState::Plain(p("P1")));
    // RVB-3: src untouched, dst resolved.
    let m = run(&b, &with(p("P0")), &b, Op::Merge);
    assert_eq!(get(&m), KState::Plain(p("P0")));
    // RVB-4: resolved differently: FieldEdit over the inner base.
    let m = run(&b, &with(p("P0")), &with(p("P1")), Op::Merge);
    match get(&m) {
        KState::Conflict(c) => {
            assert_eq!(c.class, "FieldEdit");
            assert_eq!(c.base, p("P3"));
            assert_eq!((c.ours, c.theirs), (p("P0"), p("P1")));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(m.rows[&key], "MR-002");
}

/// Text edited in different lines merges by diff3 (MR-031), in one line conflicts (MR-032); a counter sums (MR-026); a
/// set is `union3` (MR-027).
#[test]
fn typed_rules_merge_text_counters_and_sets() {
    let b = {
        let mut b = base();
        let x = b.nodes.get_mut(&Nid(1)).unwrap();
        x.body = Some(Body::Text("a\nb\nc\n".into()));
        x.fields.insert("reopen_count".into(), Value::Counter(2));
        x.fields.insert(
            "labels".into(),
            Value::set(vec![Value::Text("k".into()), Value::Text("r".into())]).unwrap(),
        );
        b
    };
    let side = |body: &str, count: i64, labels: &[&str]| {
        let mut s = b.clone();
        let x = s.nodes.get_mut(&Nid(1)).unwrap();
        x.body = Some(Body::Text(body.into()));
        x.fields
            .insert("reopen_count".into(), Value::Counter(count));
        x.fields.insert(
            "labels".into(),
            Value::set(labels.iter().map(|l| Value::Text(l.to_string())).collect()).unwrap(),
        );
        s
    };
    let o = side("A\nb\nc\n", 3, &["k", "o"]);
    let t = side("a\nb\nC\n", 5, &["k", "r", "t"]);
    let m = run(&b, &o, &t, Op::Merge);
    let x = &m.st.nodes[&Nid(1)];
    assert_eq!(x.body.as_ref().map(Body::text), Some("A\nb\nC\n"));
    assert_eq!(x.fields["reopen_count"], Value::Counter(6));
    assert_eq!(
        x.fields["labels"],
        Value::set(vec![
            Value::Text("k".into()),
            Value::Text("o".into()),
            Value::Text("t".into())
        ])
        .unwrap()
    );
    let t2 = side("a\nX\nc\n", 2, &["k", "r"]);
    let o2 = side("a\nY\nc\n", 2, &["k", "r"]);
    let m = run(&b, &o2, &t2, Op::Merge);
    assert_eq!(
        m.conflicts,
        vec![(Key::Node(Nid(1), Aspect::Body), "TextHunk".to_string())]
    );
}

/// RS-007's cycle repair ([RULES/merge-table] RS-007, MR-039, CS-013): ours puts #1 under #2 (origin 10), theirs #2
/// under #1 (origin 20). Both keys are one-sided and together close a cycle, so the repair resets the one whose value
/// has the later origin, theirs' #2, which stages as `HierarchyCycle` (MR-039, V01), silently inside a virtual merge
/// (VBC-10).
#[test]
fn a_cycle_closing_move_is_skipped() {
    let b = base();
    let under = |st: &State, c: u32, p: u32| {
        let mut s = st.clone();
        s.nodes.get_mut(&Nid(c)).unwrap().parent = Some(Nid(p));
        s
    };
    let o = under(&b, 1, 2);
    let t = under(&b, 2, 1);
    let auto = BTreeMap::new();
    let og = |side: usize, _: Nid, _: bool, _: &Option<KVal>| {
        if side == 1 {
            (10, [1; 32])
        } else {
            (20, [2; 32])
        }
    };
    let mut cx = ctx(&auto, Op::Merge);
    cx.origin = Some(&og);
    let m = merge(&b, &o, &t, &cx, &mut Fresh::default());
    assert_eq!(m.st.nodes[&Nid(1)].parent, Some(Nid(2)));
    assert_eq!(m.st.nodes[&Nid(2)].parent, None, "the later move is reset");
    assert_eq!(m.violations.len(), 1);
    assert_eq!(m.violations[0].class, "HierarchyCycle");
    assert_eq!(
        m.violations[0].key,
        Some(Key::Node(Nid(2), Aspect::Hierarchy))
    );
    cx.op = Op::Virtual;
    let m = merge(&b, &o, &t, &cx, &mut Fresh::default());
    assert!(m.violations.is_empty());
    assert_eq!(m.st.nodes[&Nid(2)].parent, None);
}

/// V01 repairs the candidate first, then V03 attaches its implied cycle witness to the stored blocker that generates it.
#[test]
fn i37p_validator_order_uses_the_repaired_hierarchy_and_exogenous_witness() {
    let [x, p, q, d] = [Nid(1), Nid(2), Nid(3), Nid(4)];
    let blocks = |dst| EdgeKey {
        kind: "blocks".into(),
        dst,
        disc: None,
    };
    let mut b = base();
    b.nodes.remove(&Nid(5)).unwrap();
    b.nodes.get_mut(&x).unwrap().parent = Some(p);
    b.nodes.get_mut(&q).unwrap().parent = Some(p);

    let mut o = b.clone();
    o.nodes.get_mut(&p).unwrap().parent = Some(d);
    let out = &mut o.nodes.get_mut(&x).unwrap().out;
    out.insert(blocks(p), EdgeProps::default());
    out.insert(blocks(q), EdgeProps::default());

    let mut t = b.clone();
    t.nodes.get_mut(&d).unwrap().parent = Some(q);
    t.nodes
        .get_mut(&d)
        .unwrap()
        .out
        .insert(blocks(x), EdgeProps::default());

    for (st, order, expected_edges) in [
        (&b, [x, q, p, d], &[(x, p, "parent"), (q, p, "parent")][..]),
        (
            &o,
            [x, q, p, d],
            &[
                (x, p, "parent"),
                (x, p, "blocks"),
                (x, q, "blocks"),
                (p, d, "parent"),
                (q, p, "parent"),
            ],
        ),
        (
            &t,
            [d, x, q, p],
            &[
                (x, p, "parent"),
                (q, p, "parent"),
                (d, q, "parent"),
                (d, x, "blocks"),
            ],
        ),
    ] {
        let edges = crate::derived::precedence_edges(&crate::derived::Index::new(st));
        assert_eq!(edges.len(), expected_edges.len());
        assert_eq!(
            edges.iter().copied().collect::<BTreeSet<_>>(),
            expected_edges.iter().copied().collect()
        );
        for (src, dst, kind) in edges {
            let from = st.live(src).unwrap();
            let to = st.live(dst).unwrap();
            let edge = st.schema.edge(kind).unwrap();
            assert!(edge.src.allows(&from.kind) && edge.dst.allows(&to.kind));
            let position = |n| order.iter().position(|&id| id == n).unwrap();
            assert!(position(src) < position(dst));
        }
    }

    let auto = BTreeMap::new();
    let origin = |side: usize, n: Nid, _: bool, _: &Option<KVal>| match (side, n) {
        (1, n) if n == p => (20, [2; 32]),
        (2, n) if n == d => (10, [1; 32]),
        _ => (0, [0; 32]),
    };
    let mut cx = ctx(&auto, Op::Merge);
    cx.origin = Some(&origin);
    let carrier = Key::Node(x, Aspect::Edge(blocks(q)));

    for (removed, label) in [
        (Some(q), "endogenous blocker only"),
        (Some(p), "exogenous blocker only"),
        (None, "both blockers"),
    ] {
        let mut dst = o.clone();
        if let Some(target) = removed {
            dst.nodes
                .get_mut(&x)
                .unwrap()
                .out
                .remove(&blocks(target))
                .unwrap();
        }
        let m = merge(&b, &dst, &t, &cx, &mut Fresh::default());
        assert_eq!(m.st.nodes.len(), 4, "{label}");
        assert_eq!(
            [x, p, q, d].map(|n| m.st.live(n).unwrap().parent),
            [Some(p), None, Some(p), Some(q)],
            "{label}"
        );
        assert!(m.conflicts.is_empty() && m.hints.is_empty(), "{label}");
        let mut expected = vec![(64, "HierarchyCycle")];
        if removed != Some(q) {
            expected.push((65, "Cycle"));
        }
        let classes: Vec<_> = m.violations.iter().map(|v| (v.code, v.class)).collect();
        assert_eq!(classes, expected, "{label}");
        let hierarchy = &m.violations[0];
        assert_eq!(hierarchy.key, Some(Key::Node(p, Aspect::Hierarchy)));
        assert_eq!(
            hierarchy.description,
            "moving #2 would make it its own ancestor; the move was skipped"
        );
        assert_eq!(
            hierarchy.suggested,
            "moirai resolve '#2.parent' --take ours"
        );
        if let Some(cycle) = m.violations.get(1) {
            assert_eq!(
                cycle.description, "#1 implied #4 closes a cycle of the precedence graph (I5')",
                "{label}"
            );
            assert_eq!(cycle.suggested, "moirai resolve the edge with --take ours");
            assert_eq!(
                cycle.key.as_ref(),
                Some(&carrier),
                "{label}: V03 key {}",
                cycle
                    .key
                    .as_ref()
                    .map(|k| key_text(k, &uid))
                    .unwrap_or_default()
            );
        }
    }
}

/// V03 reports the selected stored project edge even when a synthetic precedence arc has the same spelling and ends.
#[test]
fn a_project_dag_named_implied_reports_its_stored_cycle_edge() {
    use crate::schema::{Acyclic, Card, EdgeClass, EdgeItem, Ends, Item, Props};

    let [one, two, three] = [Nid(1), Nid(2), Nid(3)];
    let implied = |dst| EdgeKey {
        kind: "implied".into(),
        dst,
        disc: None,
    };
    let declaration = Item::Edge(EdgeItem {
        id: 64,
        name: "implied".into(),
        lq_name: "PROJECT_IMPLIES".into(),
        reverse: Vec::new(),
        class: EdgeClass::Historical,
        on_dst: "tombstone",
        on_src: "retain",
        acyclic: Acyclic::Dag,
        card: Card::Many,
        max_depth: 0,
        props: Props::None,
        symmetric: false,
        same_kind: false,
        src: Ends::Kinds(vec!["task".into()]),
        dst: Ends::Kinds(vec!["task".into()]),
        reading: "{a} implies {b}".into(),
        retired: false,
    });
    let mut shared = base();
    shared.nodes.retain(|n, _| *n <= three);
    shared.schema.check_item(&declaration).unwrap();
    assert!(
        shared
            .schema
            .items
            .insert(declaration.key(), declaration)
            .is_none()
    );

    let mut bare = shared.clone();
    bare.nodes.remove(&three).unwrap();
    shared.nodes.get_mut(&one).unwrap().parent = Some(three);
    shared.nodes.get_mut(&two).unwrap().out.insert(
        EdgeKey {
            kind: "blocks".into(),
            dst: three,
            disc: None,
        },
        EdgeProps::default(),
    );
    let precedence = [
        (one, three, "parent"),
        (two, three, "blocks"),
        (two, one, "implied"),
    ];
    let order = [two, one, three];
    let position = |n| order.iter().position(|&id| id == n).unwrap();
    let added_ours = [(one, two)];
    let added_theirs = [(two, one)];
    let added_both = [(one, two), (two, one)];

    for (leg, b, expected_precedence) in [
        ("bare", &bare, &[][..]),
        ("shared carrier", &shared, &precedence[..]),
    ] {
        let check_state = |st: &State, expected_project: &[(Nid, Nid)]| {
            assert_eq!(crate::inv::i11_schema_conformance(st), Ok(()), "{leg}");
            let mut project = Vec::new();
            for (src, node) in &st.nodes {
                for (key, props) in node.out.iter().filter(|(k, _)| k.kind == "implied") {
                    assert_eq!(key.disc, None, "{leg}");
                    assert_eq!(*props, EdgeProps::default(), "{leg}");
                    project.push((*src, key.dst));
                }
            }
            assert_eq!(project, expected_project, "{leg}");
            let actual_precedence =
                crate::derived::precedence_edges(&crate::derived::Index::new(st));
            assert_eq!(actual_precedence.len(), expected_precedence.len(), "{leg}");
            assert_eq!(
                actual_precedence.iter().copied().collect::<BTreeSet<_>>(),
                expected_precedence.iter().copied().collect(),
                "{leg}"
            );
            assert!(
                actual_precedence
                    .iter()
                    .all(|&(a, b, _)| position(a) < position(b)),
                "{leg}"
            );
        };
        let mut o = b.clone();
        o.nodes
            .get_mut(&one)
            .unwrap()
            .out
            .insert(implied(two), EdgeProps::default());
        let mut t = b.clone();
        t.nodes
            .get_mut(&two)
            .unwrap()
            .out
            .insert(implied(one), EdgeProps::default());
        check_state(b, &[]);
        check_state(&o, &added_ours);
        check_state(&t, &added_theirs);

        for (dst, src, expected) in [(&o, b, &added_ours), (b, &t, &added_theirs)] {
            let single = run(b, dst, src, Op::Merge);
            check_state(&single.st, expected);
            assert!(single.conflicts.is_empty(), "{leg}: {:?}", single.conflicts);
            assert!(
                single.violations.is_empty(),
                "{leg}: {:?}",
                single.violations
            );
            assert!(single.hints.is_empty(), "{leg}: {:?}", single.hints);
        }

        let m = run(b, &o, &t, Op::Merge);
        check_state(&m.st, &added_both);
        assert_eq!(
            m.rows[&Key::Node(one, Aspect::Edge(implied(two)))],
            "MR-048",
            "{leg}"
        );
        assert_eq!(
            m.rows[&Key::Node(two, Aspect::Edge(implied(one)))],
            "MR-049",
            "{leg}"
        );
        assert!(m.conflicts.is_empty(), "{leg}: {:?}", m.conflicts);
        assert!(m.hints.is_empty(), "{leg}: {:?}", m.hints);
        let [cycle] = m.violations.as_slice() else {
            panic!("{leg}: expected one violation, got {:?}", m.violations);
        };
        let actual_key = cycle
            .key
            .as_ref()
            .map(|k| key_text(k, &uid))
            .unwrap_or_default();
        let expected_key = Key::Node(
            Nid(2),
            Aspect::Edge(EdgeKey {
                kind: "implied".into(),
                dst: Nid(1),
                disc: None,
            }),
        );
        assert_eq!((cycle.class, cycle.code), ("Cycle", 65), "{leg}");
        assert_eq!(
            cycle.description, "#2 implied #1 closes a cycle of implied edges",
            "{leg}: V03 key {actual_key}"
        );
        assert_eq!(
            cycle.suggested, "moirai resolve the edge with --take ours",
            "{leg}"
        );
        assert_eq!(
            cycle.key.as_ref(),
            Some(&expected_key),
            "{leg}: V03 key {actual_key}"
        );
        assert_eq!(actual_key, "edge:#2:implied:#1", "{leg}");
    }
}

/// RS-007's step (1) resets a one-sided key before a key both sides set alike ([RULES/merge-table] RS-007, MR-039,
/// MR-040, CS-013). Ours puts #3 under #2 and #1 under #3; theirs puts #1 under #3 too and #2 under #1. #1 is
/// both-same, #2 one-sided (theirs) and #3 one-sided (ours), and they close the cycle #2 → #1 → #3 → #2. Ours' values
/// have the origin 10, theirs' #2 20 and #1 30, so the both-same #1 has the latest origin (30), and only the tie-break
/// "a one-sided key before a both-same one" resets #2 (20, later than #3's 10): `#2.parent` stages, the sides' real
/// disagreement, and `#1.parent` is clean (MR-040). When ours then puts #2 under #4 at a still later origin (40), #2 is
/// two-sided and takes ours' later value, and the merge lands with no hint.
#[test]
fn a_cycle_repair_resets_a_one_sided_key_before_a_both_same_one() {
    let b = base();
    let mut o = b.clone();
    o.nodes.get_mut(&Nid(3)).unwrap().parent = Some(Nid(2));
    o.nodes.get_mut(&Nid(1)).unwrap().parent = Some(Nid(3));
    let mut t = b.clone();
    t.nodes.get_mut(&Nid(1)).unwrap().parent = Some(Nid(3));
    t.nodes.get_mut(&Nid(2)).unwrap().parent = Some(Nid(1));
    let auto = BTreeMap::new();
    let og = |side: usize, n: Nid, _: bool, _: &Option<KVal>| match (side, n.0) {
        (1, 2) => (40, [4; 32]),
        (1, _) => (10, [1; 32]),
        (_, 1) => (30, [3; 32]),
        _ => (20, [2; 32]),
    };
    let mut cx = ctx(&auto, Op::Merge);
    cx.origin = Some(&og);
    let m = merge(&b, &o, &t, &cx, &mut Fresh::default());
    let parent = |n: u32| m.st.nodes[&Nid(n)].parent;
    assert_eq!(
        (parent(1), parent(2), parent(3)),
        (Some(Nid(3)), None, Some(Nid(2)))
    );
    let hc = |n: u32| Key::Node(Nid(n), Aspect::Hierarchy);
    assert_eq!(
        m.violations
            .iter()
            .map(|v| (v.class, v.key.clone()))
            .collect::<Vec<_>>(),
        vec![("HierarchyCycle", Some(hc(2)))]
    );
    assert_eq!(
        (
            m.rows[&hc(1)].as_str(),
            m.rows[&hc(2)].as_str(),
            m.rows[&hc(3)].as_str()
        ),
        ("MR-040", "MR-039", "MR-040")
    );
    // Inside a virtual merge the same reset is silent (VBC-10).
    cx.op = Op::Virtual;
    let m = merge(&b, &o, &t, &cx, &mut Fresh::default());
    assert!(m.violations.is_empty());
    assert_eq!(m.st.nodes[&Nid(2)].parent, None);
    // Ours' later move of #2 (origin 40) wins the two-sided key: nothing stages.
    let mut o2 = o.clone();
    o2.nodes.get_mut(&Nid(2)).unwrap().parent = Some(Nid(4));
    let mut cx = ctx(&auto, Op::Merge);
    cx.origin = Some(&og);
    let m = merge(&b, &o2, &t, &cx, &mut Fresh::default());
    let parent = |n: u32| m.st.nodes[&Nid(n)].parent;
    assert_eq!(
        (parent(1), parent(2), parent(3)),
        (Some(Nid(3)), Some(Nid(4)), Some(Nid(2)))
    );
    assert!(
        m.violations.is_empty() && m.hints.is_empty(),
        "{:?} {:?}",
        m.violations,
        m.hints
    );
    assert!(
        [1, 2, 3].iter().all(|n| m.rows[&hc(*n)] == "MR-040"),
        "{:?}",
        m.rows
    );
}

/// RS-007's cycle repair never resets an order-only key ([RULES/merge-table] RS-007, MR-039, CS-013; [AR §11] OQ-A-11
/// 11.2, OQ-A-13). The base has #1 under #3. Ours puts #3 under #2 (origin 10); theirs gives #1 a new order under #3
/// and puts #2 under #1 (origin 20). The result closes the cycle #2 → #1 → #3 → #2. #1 has the least uid on the cycle,
/// but its value keeps its parent and closes no cycle, so it never takes part in the repair: #2, the later of the two
/// one-sided keys that change a parent, is reset. `#2.parent` stages, the sides' real disagreement, and #1 takes
/// theirs' order. (`merge::threeway::tests::an_order_only_key_is_never_reset` pins the same rule on a cycle no other
/// key can break.)
#[test]
fn a_cycle_repair_never_resets_an_order_only_key() {
    let mut b = base();
    b.nodes.get_mut(&Nid(1)).unwrap().parent = Some(Nid(3));
    let mut o = b.clone();
    o.nodes.get_mut(&Nid(3)).unwrap().parent = Some(Nid(2));
    let mut t = b.clone();
    t.nodes.get_mut(&Nid(1)).unwrap().order = Some("V".into());
    t.nodes.get_mut(&Nid(2)).unwrap().parent = Some(Nid(1));
    assert!(uid(Nid(1)) < uid(Nid(2)), "#1 has the lower uid");
    let auto = BTreeMap::new();
    let og = |side: usize, _: Nid, _: bool, _: &Option<KVal>| {
        if side == 1 {
            (10, [1; 32])
        } else {
            (20, [2; 32])
        }
    };
    let mut cx = ctx(&auto, Op::Merge);
    cx.origin = Some(&og);
    let m = merge(&b, &o, &t, &cx, &mut Fresh::default());
    let node = |n: u32| &m.st.nodes[&Nid(n)];
    assert_eq!(
        (node(1).parent, node(2).parent, node(3).parent),
        (Some(Nid(3)), None, Some(Nid(2)))
    );
    assert_eq!(node(1).order.as_deref(), Some("V"), "#1's reorder stands");
    let hc = |n: u32| Key::Node(Nid(n), Aspect::Hierarchy);
    assert_eq!(
        m.violations
            .iter()
            .map(|v| (v.class, v.key.clone()))
            .collect::<Vec<_>>(),
        vec![("HierarchyCycle", Some(hc(2)))]
    );
    assert_eq!(
        (
            m.rows[&hc(1)].as_str(),
            m.rows[&hc(2)].as_str(),
            m.rows[&hc(3)].as_str()
        ),
        ("MR-040", "MR-039", "MR-040")
    );
}

/// A revert or a cherry-pick keeps dst's hierarchy where C moved nothing, and its cycle repair resets C's key first
/// ([RULES/merge-table] RS-007, DM-003 to DM-005; [AR §11] OQ-A-13). The base b (state(p₁(C)) for the pick, state(C)
/// for the revert) has #1 under #2; dst moved #2 under #1 and then #1 under #3 (origin 20); C changes #4's priority
/// only (origin 5). The pick and the revert land dst's hierarchy with C's priority. A move of C's that closes a cycle
/// on dst's hierarchy is reset and stages its own key, although dst's keys have the later origin: for a revert or a
/// cherry-pick the tie-breaks reset a key only C changed first. A move of C's that closes no cycle lands.
#[test]
fn a_revert_or_cherry_pick_keeps_dsts_hierarchy_and_resets_cs_key_first() {
    let mv = |st: &State, c: u32, p: Option<u32>| {
        let mut s = st.clone();
        s.nodes.get_mut(&Nid(c)).unwrap().parent = p.map(Nid);
        s
    };
    let b = mv(&base(), 1, Some(2));
    let o1 = mv(&mv(&b, 1, None), 2, Some(1));
    let o = mv(&o1, 1, Some(3));
    let mut t = b.clone();
    apply(&mut t, &[Edit::Priority(4, 0)]);
    let auto = BTreeMap::new();
    let og = |side: usize, _: Nid, _: bool, _: &Option<KVal>| {
        if side == 1 {
            (20, [2; 32])
        } else {
            (5, [9; 32])
        }
    };
    for op in [Op::CherryPick, Op::Revert] {
        let mut cx = ctx(&auto, op);
        cx.origin = Some(&og);
        let m = merge(&b, &o, &t, &cx, &mut Fresh::default());
        let parent = |n: u32| m.st.nodes[&Nid(n)].parent;
        assert_eq!(
            (parent(1), parent(2)),
            (Some(Nid(3)), Some(Nid(1))),
            "{op:?}"
        );
        assert!(m.violations.is_empty(), "{op:?}: {:?}", m.violations);
        assert_eq!(
            m.st.nodes[&Nid(4)].fields.get("priority"),
            Some(&Value::Enum("P0".into())),
            "{op:?}"
        );
        // C's move of #3 under #2 closes the cycle #3 → #2 → #1 → #3 on dst's hierarchy: reset, and `#3.parent`
        // stages.
        let t3 = mv(&t, 3, Some(2));
        let m = merge(&b, &o, &t3, &cx, &mut Fresh::default());
        assert_eq!(m.st.nodes[&Nid(3)].parent, None, "{op:?}");
        assert_eq!(
            m.violations
                .iter()
                .map(|v| (v.class, v.key.clone()))
                .collect::<Vec<_>>(),
            vec![("HierarchyCycle", Some(Key::Node(Nid(3), Aspect::Hierarchy)))],
            "{op:?}"
        );
        // C's move of #4 under #2 lands on dst's hierarchy.
        let t4 = mv(&t, 4, Some(2));
        let m = merge(&b, &o, &t4, &cx, &mut Fresh::default());
        let parent = |n: u32| m.st.nodes[&Nid(n)].parent;
        assert_eq!(
            (parent(1), parent(2), parent(4)),
            (Some(Nid(3)), Some(Nid(1)), Some(Nid(2))),
            "{op:?}"
        );
        assert!(m.violations.is_empty(), "{op:?}: {:?}", m.violations);
    }
}

/// A dead-parent hierarchy key whose other value would close a cycle keeps its three-way value and stages, also
/// outside strict ([RULES/merge-table] RS-007, VA-004, HT-004; [RULES/delete-policy-matrix] XB-004). Ours puts #1 under
/// #2 and deletes #3; theirs puts #2 under #1 and #1 under #3. #1 is two-sided and takes theirs' value, #3, on equal
/// origins (MR-040). The result deletes #3, and ours' value, #2, has a live parent, so outside strict #1 tries ours'
/// value first. Ours' value closes #1 ↔ #2 with theirs' one-sided #2, so #1 keeps its value under #3, with no hint and
/// no reset, and V04 stages `#1.parent` as `DanglingEdge`. Under strict, where the preference is off, the outcome is
/// the same. Without theirs' move of #2, ours' value lands with a `dead-parent` hint and nothing stages.
#[test]
fn a_dead_parent_key_whose_other_value_closes_a_cycle_stages_outside_strict() {
    let b = base();
    let mut o = b.clone();
    apply(&mut o, &[Edit::Move(1, Some(2)), Edit::Delete(3)]);
    let mut t = b.clone();
    apply(&mut t, &[Edit::Move(2, Some(1)), Edit::Move(1, Some(3))]);
    let hk = Key::Node(Nid(1), Aspect::Hierarchy);
    let auto = BTreeMap::new();
    for strict in [false, true] {
        let mut cx = ctx(&auto, Op::Merge);
        cx.strict = strict;
        let m = merge(&b, &o, &t, &cx, &mut Fresh::default());
        let parent = |n: u32| m.st.nodes[&Nid(n)].parent;
        assert_eq!(
            (parent(1), parent(2)),
            (Some(Nid(3)), Some(Nid(1))),
            "strict {strict}"
        );
        assert!(
            !m.st.nodes[&Nid(3)].live(),
            "strict {strict}: the result deletes #3"
        );
        assert_eq!(
            m.violations
                .iter()
                .map(|v| (v.class, v.key.clone()))
                .collect::<Vec<_>>(),
            vec![("DanglingEdge", Some(hk.clone()))],
            "strict {strict}"
        );
        assert!(m.hints.is_empty(), "strict {strict}: {:?}", m.hints);
        assert_eq!(m.rows[&hk], "MR-040", "strict {strict}");
    }
    // Without theirs' move of #2, ours' value closes no cycle: it lands with a `dead-parent` hint.
    let mut t1 = b.clone();
    apply(&mut t1, &[Edit::Move(1, Some(3))]);
    let m = run(&b, &o, &t1, Op::Merge);
    assert_eq!(m.st.nodes[&Nid(1)].parent, Some(Nid(2)));
    assert!(m.violations.is_empty(), "{:?}", m.violations);
    assert_eq!(
        m.hints,
        vec![Hint {
            class: "MoveSkipped",
            text: "#1.parent took ours; theirs skipped (dead-parent)".into(),
        }]
    );
}

/// A two-sided hierarchy key both of whose values are under deleted parents keeps its three-way value and stages, also
/// outside strict ([RULES/merge-table] RS-007, VA-004, open point 15; [RULES/delete-policy-matrix] XB-004). Ours puts
/// #1 under #3 and deletes #4; theirs puts #1 under #4 and deletes #3. The result deletes #3 and #4. #1 takes theirs'
/// value, #4, on equal origins (MR-040). Ours' value, #3, has no live parent either, so the dead-parent preference does
/// not apply: #1 stays under #4, with no hint, and V04 stages `#1.parent` as `DanglingEdge`, under both values of
/// strict. When theirs keeps #3, ours' value lands with a `dead-parent` hint and nothing stages.
#[test]
fn a_two_sided_key_with_both_values_under_deleted_parents_stages_outside_strict() {
    let b = base();
    let mut o = b.clone();
    apply(&mut o, &[Edit::Move(1, Some(3)), Edit::Delete(4)]);
    let mut t = b.clone();
    apply(&mut t, &[Edit::Move(1, Some(4)), Edit::Delete(3)]);
    let hk = Key::Node(Nid(1), Aspect::Hierarchy);
    let auto = BTreeMap::new();
    for strict in [false, true] {
        let mut cx = ctx(&auto, Op::Merge);
        cx.strict = strict;
        let m = merge(&b, &o, &t, &cx, &mut Fresh::default());
        assert_eq!(m.st.nodes[&Nid(1)].parent, Some(Nid(4)), "strict {strict}");
        assert!(
            !m.st.nodes[&Nid(3)].live() && !m.st.nodes[&Nid(4)].live(),
            "strict {strict}: the result deletes #3 and #4"
        );
        assert_eq!(
            m.violations
                .iter()
                .map(|v| (v.class, v.key.clone()))
                .collect::<Vec<_>>(),
            vec![("DanglingEdge", Some(hk.clone()))],
            "strict {strict}"
        );
        assert!(m.hints.is_empty(), "strict {strict}: {:?}", m.hints);
        assert_eq!(m.rows[&hk], "MR-040", "strict {strict}");
    }
    // When theirs keeps #3, ours' value has a live parent: #1 tries it first and lands there with a `dead-parent` hint.
    let mut t1 = b.clone();
    apply(&mut t1, &[Edit::Move(1, Some(4))]);
    let m = run(&b, &o, &t1, Op::Merge);
    assert_eq!(m.st.nodes[&Nid(1)].parent, Some(Nid(3)));
    assert!(m.violations.is_empty(), "{:?}", m.violations);
    assert_eq!(
        m.hints,
        vec![Hint {
            class: "MoveSkipped",
            text: "#1.parent took ours; theirs skipped (dead-parent)".into(),
        }]
    );
}

proptest! {
    /// Two sides that each pass through several forests, merged at their last forests with no history: the
    /// candidate's parents are a forest, and in a real merge the `HierarchyCycle` keys are exactly the keys MR-039
    /// decided (V01).
    #[test]
    fn two_sides_of_several_commits_merge_to_a_forest(
        base_forest in forest(),
        fo in proptest::collection::vec(forest(), 0..4),
        ft in proptest::collection::vec(forest(), 0..4),
    ) {
        let b = with_forest(&base(), &base_forest);
        let side = |fs: &[[Option<u32>; 5]]| -> Vec<State> {
            std::iter::once(b.clone()).chain(fs.iter().map(|f| with_forest(&b, f))).collect()
        };
        let (so, st) = (side(&fo), side(&ft));
        let auto = BTreeMap::new();
        for op in OPS {
            let cx = ctx(&auto, op);
            let m = merge(&b, so.last().expect("ours"), st.last().expect("theirs"), &cx, &mut Fresh::default());
            for (n, x) in &m.st.nodes {
                if let Some(p) = x.parent {
                    prop_assert!(!above(&m.st, *n, p), "{:?}: {} is its own ancestor", op, n);
                }
            }
            if op == Op::Merge {
                let hc: BTreeSet<Key> = m
                    .violations
                    .iter()
                    .filter(|v| v.class == "HierarchyCycle")
                    .filter_map(|v| v.key.clone())
                    .collect();
                let skipped: BTreeSet<Key> = m
                    .rows
                    .iter()
                    .filter(|(_, r)| r.as_str() == "MR-039")
                    .map(|(k, _)| k.clone())
                    .collect();
                prop_assert_eq!(hc, skipped);
            }
        }
    }
}

#[test]
fn core_existence_policy_rows_select_declared_defaults() {
    let table = rules().table("existence-policy");
    let auto = BTreeMap::new();
    let cx = ctx(&auto, Op::Merge);
    let id = Nid(1);

    for (row_id, kind_key, policy) in [
        ("EP-002", "doc", "resurrect"),
        ("EP-004", "rule", "resurrect"),
        ("EP-005", "decision", "resurrect"),
        ("EP-006", "question", "resurrect"),
        ("EP-007", "finding", "resurrect"),
        ("EP-008", "verdict", "resurrect"),
        ("EP-009", "measurement", "resurrect"),
        ("EP-010", "run", "resurrect"),
        ("EP-011", "lane", "resurrect"),
        ("EP-012", "area", "resurrect"),
        ("EP-013", "area/root", "none"),
        ("EP-014", "artifact", "none"),
    ] {
        let mut st = State::default();
        let kind = if kind_key == "area/root" {
            "area"
        } else {
            kind_key
        };
        let mut node = Node::new(uid(id), kind, &st.schema, Creator::default());
        if kind_key == "area/root" {
            node.set_field(&st.schema, "root", Some(Value::Text("project".into())));
        }
        st.nodes.insert(id, node);
        let engine = Engine {
            s: [Cow::Borrowed(&st), Cow::Borrowed(&st), Cow::Borrowed(&st)],
            cx: &cx,
            fresh: &mut Fresh::default(),
            out: run(&st, &st, &st, Op::Virtual),
            precomp: BTreeMap::new(),
            skipped: BTreeSet::new(),
            hinted: Vec::new(),
        };

        assert_eq!(
            engine.existence_policy(id),
            policy,
            "{row_id} ({kind_key}): existence policy selector"
        );
        let mut rows = table.rows.iter().filter(|row| row.tok("kind") == kind_key);
        let row = rows
            .next()
            .expect("expected an exact existence policy kind");
        assert!(
            rows.next().is_none(),
            "{row_id} ({kind_key}): duplicate policy kind"
        );
        assert_eq!(row.id, row_id, "{kind_key}: policy row ID");
        assert_eq!(row.tok("policy"), policy, "{row_id}: parsed policy");
    }
}

/// `DeleteVsModify`: a task (EP-001 `delete-wins`) is provisionally deleted, a note (EP-003 `resurrect`) stays live
/// with the modifying side's keys; the live side carries its node image (MR-042, RS-008); `merge.policy.task =
/// theirs` resolves it with no conflict (AP-003).
#[test]
fn delete_versus_modify_follows_the_existence_policy() {
    let b = base();
    let mut o = b.clone();
    apply(&mut o, &[Edit::Priority(1, 0)]);
    o.nodes.get_mut(&Nid(5)).unwrap().body = Some(Body::Text("edited".into()));
    let mut t = b.clone();
    for n in [1u32, 5] {
        let x = t.nodes.get_mut(&Nid(n)).unwrap();
        x.tomb = Some(Tomb {
            reason: Some("gone".into()),
            replaced_by: None,
        });
    }
    let m = run(&b, &o, &t, Op::Merge);
    let task = &m.st.nodes[&Nid(1)];
    assert!(!task.live());
    let c = &task.conflicts[&Aspect::Existence];
    assert_eq!(
        (c.class.as_str(), c.prov),
        ("DeleteVsModify", Some(Side::Theirs))
    );
    assert!(
        c.images[1]
            .as_ref()
            .is_some_and(|i| i.contains_key(&Aspect::Field("priority".into())))
    );
    let note = &m.st.nodes[&Nid(5)];
    assert!(note.live());
    assert_eq!(note.conflicts[&Aspect::Existence].prov, Some(Side::Ours));
    assert_eq!(note.body.as_ref().map(Body::text), Some("edited"));
    let auto: BTreeMap<String, String> = [("task".to_string(), "theirs".to_string())]
        .into_iter()
        .collect();
    let m = merge(&b, &o, &t, &ctx(&auto, Op::Merge), &mut Fresh::default());
    assert!(!m.st.nodes[&Nid(1)].live() && m.st.nodes[&Nid(1)].conflicts.is_empty());
}

/// A narrowed destination declaration and an ordinary source write merge independently ([F12 §7.3],
/// MR-053 and MR-008). The resulting stored value must fit the effective interval (I11, V09).
#[test]
fn a_source_integer_outside_the_merged_field_range_stages() {
    use crate::schema::{FieldItem, Item, ItemKey, Storage, Ty};

    let mut b = base();
    let item_key = ItemKey::Field("task".into(), "effort".into());
    let last_decl = crate::schema::core()
        .fields
        .iter()
        .map(|field| field.decl)
        .chain(b.schema.items.values().filter_map(|item| match item {
            Item::Field(field) => Some(field.decl),
            _ => None,
        }))
        .max()
        .unwrap_or(0);
    b.schema.items.insert(
        item_key.clone(),
        Item::Field(FieldItem {
            kind: Some("task".into()),
            name: "effort".into(),
            ty: Ty::Int,
            class: "scalar",
            storage: Storage::Field,
            decl: last_decl + 1,
            optional: true,
            default: None,
            range: Some((0, 10)),
            one_line: false,
            ascii: false,
            shape: Shape::Plain,
            index: "none",
            coerce: "none",
            retired: false,
        }),
    );
    let mut dst = b.clone();
    let Some(Item::Field(field)) = dst.schema.items.get_mut(&item_key) else {
        panic!("missing effort declaration");
    };
    field.range = Some((2, 5));

    for input in [&b, &dst] {
        assert!(
            input
                .nodes
                .values()
                .all(|node| !node.fields.contains_key("effort"))
        );
        assert_eq!(crate::inv::i11_schema_conformance(input), Ok(()));
    }

    let node_id = Nid(1);
    let schema_key = Key::Schema(item_key);
    let field_key = Key::Node(node_id, Aspect::Field("effort".into()));
    let mut observations = Vec::new();
    let mut all_match = true;
    for (integer, fits) in [(1, false), (8, false), (2, true), (5, true)] {
        let value = Value::Int(integer);
        let mut src = b.clone();
        src.nodes
            .get_mut(&node_id)
            .unwrap()
            .set_field(&src.schema, "effort", Some(value.clone()));
        assert_eq!(src.nodes[&node_id].fields.get("effort"), Some(&value));
        assert_eq!(crate::inv::i11_schema_conformance(&src), Ok(()));

        let m = run(&b, &dst, &src, Op::Merge);
        assert_eq!(m.rows[&schema_key], "MR-053", "value {integer}");
        assert_eq!(m.rows[&field_key], "MR-008", "value {integer}");
        assert_eq!(
            m.st.schema.field("task", "effort").unwrap().range,
            Some((2, 5)),
            "value {integer}"
        );
        assert_eq!(
            m.st.nodes[&node_id].fields.get("effort"),
            Some(&value),
            "value {integer}"
        );
        assert!(m.conflicts.is_empty(), "value {integer}: {:?}", m.conflicts);

        let conformance = crate::inv::i11_schema_conformance(&m.st);
        let decision = land_or_stage(m.violations.len(), m.conflicts.len(), false);
        let integer_detail = format!("integer {integer} ");
        let describes_range =
            |text: &str| text.contains(&integer_detail) && text.contains("[2, 5]");
        let matches = if fits {
            conformance.is_ok() && m.violations.is_empty() && decision == "land"
        } else {
            conformance
                .as_ref()
                .is_err_and(|text| describes_range(text))
                && matches!(m.violations.as_slice(), [violation]
                    if violation.class == "SchemaConflict"
                        && violation.key.as_ref() == Some(&field_key)
                        && describes_range(&violation.description))
                && decision == "stage"
        };
        all_match &= matches;
        observations.push(format!(
            "value {integer}: matches={matches}, I11={conformance:?}, V09={:?}, decision={decision}",
            m.violations
        ));
    }
    assert!(all_match, "{}", observations.join("\n"));
}

/// Equal additions of an unused optional field land with the complete definition (MR-052).
#[test]
fn equal_new_schema_field_definitions_merge_cleanly() {
    use crate::schema::{FieldItem, Item, ItemKey, Storage, Ty};

    let base = base();
    let name = "review_effort";
    let item_key = ItemKey::Field("task".into(), name.into());
    assert!(base.schema.field("task", name).is_none());
    assert!(!base.schema.items.contains_key(&item_key));
    assert!(!base.schema_conflicts.contains_key(&item_key));
    assert!(
        base.nodes
            .values()
            .all(|node| !node.fields.contains_key(name))
    );
    assert_eq!(crate::inv::i11_schema_conformance(&base), Ok(()));

    let decl = crate::schema::core()
        .fields
        .iter()
        .map(|field| field.decl)
        .chain(base.schema.items.values().filter_map(|item| match item {
            Item::Field(field) => Some(field.decl),
            _ => None,
        }))
        .max()
        .unwrap_or(0)
        + 1;
    let definition = |range| {
        Item::Field(FieldItem {
            kind: Some("task".into()),
            name: name.into(),
            ty: Ty::Int,
            class: "scalar",
            storage: Storage::Field,
            decl,
            optional: true,
            default: None,
            range: Some(range),
            one_line: false,
            ascii: false,
            shape: Shape::Plain,
            index: "none",
            coerce: "none",
            retired: false,
        })
    };
    let tip = |range| {
        let item = definition(range);
        base.schema.check_item(&item).unwrap();
        let mut tip = base.clone();
        tip.schema.items.insert(item_key.clone(), item);
        assert_eq!(crate::inv::i11_schema_conformance(&tip), Ok(()));
        tip
    };
    let dst = tip((0, 10));
    let src = tip((0, 10));

    let merged = run(&base, &dst, &src, Op::Merge);
    assert_eq!(merged.rows[&Key::Schema(item_key.clone())], "MR-052");
    assert!(merged.conflicts.is_empty());
    assert!(merged.violations.is_empty());
    assert!(merged.st.schema_conflicts.is_empty());
    assert_eq!(
        land_or_stage(merged.violations.len(), merged.conflicts.len(), false),
        "land"
    );
    assert_eq!(merged.st.nodes, base.nodes);
    assert_eq!(
        merged.st.schema.items.get(&item_key),
        Some(&definition((0, 10))),
        "MR-052 must retain the complete field definition"
    );
}

/// Different additions of an unused optional field stage with the destination definition (MR-056).
#[test]
fn different_new_schema_field_definitions_stage_with_destination() {
    use crate::schema::{FieldItem, Item, ItemKey, Storage, Ty};

    let base = base();
    let name = "planning_effort";
    let item_key = ItemKey::Field("task".into(), name.into());
    assert!(base.schema.field("task", name).is_none());
    assert!(!base.schema.items.contains_key(&item_key));
    assert!(!base.schema_conflicts.contains_key(&item_key));
    assert!(
        base.nodes
            .values()
            .all(|node| !node.fields.contains_key(name))
    );
    assert_eq!(crate::inv::i11_schema_conformance(&base), Ok(()));

    let decl = crate::schema::core()
        .fields
        .iter()
        .map(|field| field.decl)
        .chain(base.schema.items.values().filter_map(|item| match item {
            Item::Field(field) => Some(field.decl),
            _ => None,
        }))
        .max()
        .unwrap_or(0)
        + 1;
    let definition = |range| {
        Item::Field(FieldItem {
            kind: Some("task".into()),
            name: name.into(),
            ty: Ty::Int,
            class: "scalar",
            storage: Storage::Field,
            decl,
            optional: true,
            default: None,
            range: Some(range),
            one_line: false,
            ascii: false,
            shape: Shape::Plain,
            index: "none",
            coerce: "none",
            retired: false,
        })
    };
    let tip = |range| {
        let item = definition(range);
        base.schema.check_item(&item).unwrap();
        let mut tip = base.clone();
        tip.schema.items.insert(item_key.clone(), item);
        assert_eq!(crate::inv::i11_schema_conformance(&tip), Ok(()));
        tip
    };
    let first = tip((0, 10));
    let second = tip((2, 5));
    let key = Key::Schema(item_key.clone());

    for (dst, src, expected_range) in [(&first, &second, (0, 10)), (&second, &first, (2, 5))] {
        let merged = run(&base, dst, src, Op::Merge);
        assert_eq!(merged.rows[&key], "MR-056");
        assert!(
            matches!(merged.violations.as_slice(), [violation]
                if violation.class == "SchemaConflict" && violation.key.as_ref() == Some(&key)),
            "{:?}",
            merged.violations
        );
        assert!(merged.conflicts.is_empty());
        assert!(merged.st.schema_conflicts.is_empty());
        assert_eq!(
            land_or_stage(merged.violations.len(), merged.conflicts.len(), false),
            "stage"
        );
        assert_eq!(merged.st.nodes, base.nodes);
        assert_eq!(
            merged.st.schema.items.get(&item_key),
            Some(&definition(expected_range)),
            "MR-056 must retain the complete destination field definition"
        );
    }
}

#[test]
fn land_or_stage_reads_its_table() {
    assert_eq!(land_or_stage(1, 0, false), "stage");
    assert_eq!(land_or_stage(0, 2, true), "stage");
    assert_eq!(land_or_stage(0, 2, false), "land-conflicted");
    assert_eq!(land_or_stage(0, 0, true), "land");
}

/// A kept case of [F12 §6.3] "The node's other keys" (RS-008; PR-007): the existence policy's `DeleteVsModify` over two
/// plain sides (MR-042) fixes the node to RS-008's provisional state. Under `--policy resurrect` the modifying side is
/// provisional and the node is live "with that side's keys": b's #1 holds a priority, o retitles #1 and leaves the
/// priority, t deletes #1. The priority stays, where a key-by-key merge would take the tombstone's `absent`.
#[test]
fn a_policy_delete_versus_modify_under_resurrect_keeps_an_untouched_key() {
    let mut b = base();
    apply(&mut b, &[Edit::Priority(1, 1)]);
    let mut o = b.clone();
    apply(&mut o, &[Edit::Title(1, 1)]);
    let mut t = b.clone();
    apply(&mut t, &[Edit::Delete(1)]);
    let auto = BTreeMap::new();
    let mut cx = ctx(&auto, Op::Merge);
    cx.policy = Some("resurrect");
    let m = merge(&b, &o, &t, &cx, &mut Fresh::default());
    assert_eq!(
        m.rows
            .get(&Key::Node(Nid(1), Aspect::Existence))
            .map(String::as_str),
        Some("MR-042")
    );
    let x = &m.st.nodes[&Nid(1)];
    let c = &x.conflicts[&Aspect::Existence];
    assert_eq!(
        (c.class.as_str(), c.prov, x.live()),
        ("DeleteVsModify", Some(Side::Ours), true)
    );
    assert_eq!(x.text("title"), Some("title 1"));
    assert_eq!(
        x.fields.get("priority"),
        Some(&Value::Enum("P1".into())),
        "RS-008: live with the modifying side's keys"
    );
}

/// The other kept case of [F12 §6.3] "The node's other keys" (RS-015; RS-008): a new `DeleteVsModify` whose flat sides
/// are one live and one deleted takes RS-008's provisional state. b's #1 holds a priority; o holds #1 with its own
/// `DeleteVsModify` value provisional on the live side, retitled, its priority untouched; t deletes #1. MR-005 makes a
/// new `DeleteVsModify` over a live and a deleted flat side, provisional on ours under `--policy resurrect`, so #1 is
/// live with o's keys and keeps the priority a key-by-key merge would drop.
#[test]
fn a_new_one_live_delete_versus_modify_under_resurrect_keeps_rs008s_state() {
    let s = Schema::default();
    let mut b = base();
    apply(&mut b, &[Edit::Priority(1, 1)]);
    let mut o = b.clone();
    apply(&mut o, &[Edit::Title(1, 2)]);
    let gone = KVal::Deleted {
        kind: "task".into(),
        reason: Some("gone".into()),
        replaced_by: None,
    };
    let image = |st: &State| canon::node_image(&s, &st.nodes[&Nid(1)]);
    let held = Conflict {
        class: "DeleteVsModify".into(),
        base: Some(KVal::Live("task".into())),
        ours: Some(KVal::Live("task".into())),
        theirs: Some(gone),
        prov: Some(Side::Ours),
        images: [Some(image(&b)), Some(image(&o)), None],
    };
    o.nodes
        .get_mut(&Nid(1))
        .unwrap()
        .conflicts
        .insert(Aspect::Existence, held);
    let mut t = b.clone();
    apply(&mut t, &[Edit::Delete(1)]);
    let auto = BTreeMap::new();
    let mut cx = ctx(&auto, Op::Merge);
    cx.policy = Some("resurrect");
    let m = merge(&b, &o, &t, &cx, &mut Fresh::default());
    assert_eq!(
        m.rows
            .get(&Key::Node(Nid(1), Aspect::Existence))
            .map(String::as_str),
        Some("MR-005")
    );
    let x = &m.st.nodes[&Nid(1)];
    let c = &x.conflicts[&Aspect::Existence];
    assert_eq!(
        (c.class.as_str(), c.prov, x.live()),
        ("DeleteVsModify", Some(Side::Ours), true)
    );
    assert!(
        matches!(c.ours, Some(KVal::Live(_))) && matches!(c.theirs, Some(KVal::Deleted { .. }))
    );
    assert_eq!(x.text("title"), Some("title 2"));
    assert_eq!(
        x.fields.get("priority"),
        Some(&Value::Enum("P1".into())),
        "RS-008: live with the modifying side's keys"
    );
}

/// The tombstone value of a task deleted for the reason `gone`.
fn gone() -> KVal {
    KVal::Deleted {
        kind: "task".into(),
        reason: Some("gone".into()),
        replaced_by: None,
    }
}

/// #1's node image on a state.
fn img(st: &State) -> Image {
    canon::node_image(&Schema::default(), &st.nodes[&Nid(1)])
}

/// A `DeleteVsModify` value of #1 over a live base: ours live and theirs `gone` when `ours_live`, else the reverse.
fn dvm(ours_live: bool, prov: Side, images: [Option<Image>; 3]) -> Conflict {
    let (ours, theirs) = if ours_live {
        (Some(KVal::Live("task".into())), Some(gone()))
    } else {
        (Some(gone()), Some(KVal::Live("task".into())))
    };
    Conflict {
        class: "DeleteVsModify".into(),
        base: Some(KVal::Live("task".into())),
        ours,
        theirs,
        prov: Some(prov),
        images,
    }
}

/// Sets #1's existence key on a state to a conflict value.
fn hold(st: &mut State, c: Conflict) {
    st.nodes
        .get_mut(&Nid(1))
        .unwrap()
        .conflicts
        .insert(Aspect::Existence, c);
}

/// A real merge under `merge.policy.task` = `side`.
fn run_auto(b: &State, o: &State, t: &State, side: &str) -> Merged {
    let auto: BTreeMap<String, String> = [("task".to_string(), side.to_string())]
        .into_iter()
        .collect();
    merge(b, o, t, &ctx(&auto, Op::Merge), &mut Fresh::default())
}

/// The row that decided #1's existence key.
fn existence_row(m: &Merged) -> Option<&str> {
    m.rows
        .get(&Key::Node(Nid(1), Aspect::Existence))
        .map(String::as_str)
}

#[test]
fn ordinary_citation_edges_select_equal_values_and_field_conflict() {
    let task = Nid(1);
    let edge = EdgeKey {
        kind: "cites".into(),
        dst: Nid(5),
        disc: None,
    };
    let aspect = Aspect::Edge(edge.clone());
    let key = Key::Node(task, aspect.clone());
    let [base_props, dst_props, src_props] = [0x11, 0x22, 0x33].map(|pin| EdgeProps {
        pinned: Some([pin; 32]),
        ..EdgeProps::default()
    });
    let with_props = |mut st: State, props: &EdgeProps| {
        st.nodes
            .get_mut(&task)
            .unwrap()
            .out
            .insert(edge.clone(), props.clone());
        st
    };
    let b = with_props(base(), &base_props);
    let dst = with_props(b.clone(), &dst_props);
    let outgoing = BTreeMap::from([(edge.clone(), dst_props.clone())]);

    for (source_props, row, expected, conflicts) in [
        (
            &dst_props,
            "MR-047",
            KState::Plain(Some(KVal::Edge(dst_props.clone()))),
            vec![],
        ),
        (
            &src_props,
            "MR-050",
            KState::Conflict(Box::new(Conflict {
                class: "FieldEdit".into(),
                base: Some(KVal::Edge(base_props.clone())),
                ours: Some(KVal::Edge(dst_props.clone())),
                theirs: Some(KVal::Edge(src_props.clone())),
                prov: None,
                images: [None, None, None],
            })),
            vec![(key.clone(), "FieldEdit".into())],
        ),
    ] {
        let src = with_props(b.clone(), source_props);
        let merged = run(&b, &dst, &src, Op::Merge);
        assert_eq!(merged.rows.get(&key).map(String::as_str), Some(row));
        assert_eq!(
            cval(&merged.st, task, &aspect),
            expected,
            "{row}: typed citation edge"
        );
        assert_eq!(merged.st.nodes[&task].out, outgoing, "{row}");
        assert_eq!(merged.conflicts, conflicts, "{row}");
        assert!(
            merged.violations.is_empty(),
            "{row}: {:?}",
            merged.violations
        );
    }
}

#[test]
fn equal_and_one_sided_deletions_select_plain_existence_rows() {
    struct Case<'a> {
        name: &'static str,
        dst: &'a State,
        src: &'a State,
        row: &'static str,
    }

    let live = base();
    let mut deleted = live.clone();
    apply(&mut deleted, &[Edit::Delete(1)]);
    let task = Nid(1);
    let tombstone = KState::Plain(Some(gone()));

    assert!(live.nodes[&task].parent.is_none());
    assert_eq!(
        cval(&live, task, &Aspect::Existence),
        KState::Plain(Some(KVal::Live("task".into()))),
        "live base and surviving tip"
    );
    assert_eq!(cval(&deleted, task, &Aspect::Existence), tombstone);

    for case in [
        Case {
            name: "equal deletions",
            dst: &deleted,
            src: &deleted,
            row: "MR-041",
        },
        Case {
            name: "destination-only deletion",
            dst: &deleted,
            src: &live,
            row: "MR-043",
        },
        Case {
            name: "source-only deletion",
            dst: &live,
            src: &deleted,
            row: "MR-044",
        },
    ] {
        let merged = run(&live, case.dst, case.src, Op::Merge);
        assert_eq!(existence_row(&merged), Some(case.row), "{}", case.name);
        assert_eq!(
            cval(&merged.st, task, &Aspect::Existence),
            tombstone,
            "{} ({}): typed Existence",
            case.name,
            case.row
        );
        assert!(
            merged.conflicts.is_empty(),
            "{}: {:?}",
            case.name,
            merged.conflicts
        );
        assert!(
            merged.violations.is_empty(),
            "{}: {:?}",
            case.name,
            merged.violations
        );
    }
}

#[test]
fn two_distinct_tombstones_keep_destination_reason_and_replacement() {
    let task = Nid(1);
    let mut live = base();
    live.nodes.retain(|id, _| *id <= Nid(3));
    let mut left = live.clone();
    left.nodes.get_mut(&task).unwrap().tomb = Some(Tomb {
        reason: Some("left deletion".into()),
        replaced_by: Some(Nid(2)),
    });
    let mut right = live.clone();
    right.nodes.get_mut(&task).unwrap().tomb = Some(Tomb {
        reason: Some("right deletion".into()),
        replaced_by: Some(Nid(3)),
    });
    let live_task = KState::Plain(Some(KVal::Live("task".into())));
    let left_tombstone = KState::Plain(Some(KVal::Deleted {
        kind: "task".into(),
        reason: Some("left deletion".into()),
        replaced_by: Some(Nid(2)),
    }));
    let right_tombstone = KState::Plain(Some(KVal::Deleted {
        kind: "task".into(),
        reason: Some("right deletion".into()),
        replaced_by: Some(Nid(3)),
    }));

    assert_eq!(cval(&live, task, &Aspect::Existence), live_task, "base");
    assert_eq!(
        cval(&left, task, &Aspect::Existence),
        left_tombstone,
        "left tip"
    );
    assert_eq!(
        cval(&right, task, &Aspect::Existence),
        right_tombstone,
        "right tip"
    );
    for (name, state) in [("base", &live), ("left tip", &left), ("right tip", &right)] {
        for replacement in [Nid(2), Nid(3)] {
            assert_eq!(
                cval(state, replacement, &Aspect::Existence),
                live_task,
                "{name}: live replacement {replacement:?}"
            );
        }
    }

    for (name, dst, src, expected) in [
        ("left destination", &left, &right, left_tombstone),
        ("right destination", &right, &left, right_tombstone),
    ] {
        let merged = run(&live, dst, src, Op::Merge);
        assert_eq!(existence_row(&merged), Some("MR-046"), "{name}");
        assert_eq!(
            cval(&merged.st, task, &Aspect::Existence),
            expected,
            "{name} (MR-046): typed Existence"
        );
        assert!(
            merged.conflicts.is_empty(),
            "{name}: {:?}",
            merged.conflicts
        );
        assert!(
            merged.violations.is_empty(),
            "{name}: {:?}",
            merged.violations
        );
    }
}

/// An automatic side's existence value whose flat sides are one live and one deleted ([RULES/merge-table] PR-007,
/// AP-002; RS-007's scope): the node is taken whole from that side, live with its keys, and counts as a node an
/// existence policy fixed. b's #1 holds a priority; o holds #1 with its own `DeleteVsModify` value provisional on the
/// live side, retitled, its priority untouched; t deletes #1. Under `ours` MR-005 takes o's value: #1 is o's node,
/// title and priority included, where a key-by-key merge would take the tombstone's `absent` priority.
#[test]
fn an_automatic_ours_keeps_its_live_conflicted_node_whole_against_a_deleted_side() {
    let mut b = base();
    apply(&mut b, &[Edit::Priority(1, 1)]);
    let mut o = b.clone();
    apply(&mut o, &[Edit::Title(1, 2)]);
    let held = dvm(true, Side::Ours, [Some(img(&b)), Some(img(&o)), None]);
    hold(&mut o, held.clone());
    let mut t = b.clone();
    apply(&mut t, &[Edit::Delete(1)]);
    let m = run_auto(&b, &o, &t, "ours");
    assert_eq!(existence_row(&m), Some("MR-005+AP-002"));
    let x = &m.st.nodes[&Nid(1)];
    assert!(x.live());
    assert_eq!(x.text("title"), Some("title 2"));
    assert_eq!(
        x.fields.get("priority"),
        Some(&Value::Enum("P1".into())),
        "taken whole from the automatic side, live with its keys"
    );
    assert_eq!(x.conflicts.get(&Aspect::Existence), Some(&held));
    assert!(m.conflicts.is_empty());
}

/// As the case above with o's value provisional on `theirs` ([RULES/merge-table] PR-007, AP-002; RS-007's scope): the
/// node is taken whole from the automatic side, not from the side the value's `prov` names, so #1 is o's live node.
#[test]
fn an_automatic_ours_keeps_its_node_whole_when_its_values_prov_names_theirs() {
    let mut b = base();
    apply(&mut b, &[Edit::Priority(1, 1)]);
    let mut o = b.clone();
    apply(&mut o, &[Edit::Title(1, 2)]);
    let held = dvm(false, Side::Theirs, [Some(img(&b)), None, Some(img(&o))]);
    hold(&mut o, held.clone());
    let mut t = b.clone();
    apply(&mut t, &[Edit::Delete(1)]);
    let m = run_auto(&b, &o, &t, "ours");
    assert_eq!(existence_row(&m), Some("MR-005+AP-002"));
    let x = &m.st.nodes[&Nid(1)];
    assert!(x.live());
    assert_eq!(x.text("title"), Some("title 2"));
    assert_eq!(x.fields.get("priority"), Some(&Value::Enum("P1".into())));
    assert_eq!(x.conflicts.get(&Aspect::Existence), Some(&held));
}

/// An automatic `theirs` over flat sides one live and one deleted ([RULES/merge-table] PR-007, AP-003; RS-007's
/// scope): o holds #1 retitled with a `DeleteVsModify` value provisional on the live side, t deletes #1. MR-005 takes
/// t's plain tombstone, and the node is t's tombstone whole: its title is t's `t1`, where a tombstone merge would take
/// o's retitle.
#[test]
fn an_automatic_theirs_keeps_its_tombstone_whole_against_a_live_conflicted_side() {
    let mut b = base();
    apply(&mut b, &[Edit::Priority(1, 1)]);
    let mut o = b.clone();
    apply(&mut o, &[Edit::Title(1, 2)]);
    let held = dvm(true, Side::Ours, [Some(img(&b)), Some(img(&o)), None]);
    hold(&mut o, held);
    let mut t = b.clone();
    apply(&mut t, &[Edit::Delete(1)]);
    let m = run_auto(&b, &o, &t, "theirs");
    assert_eq!(existence_row(&m), Some("MR-005+AP-003"));
    let x = &m.st.nodes[&Nid(1)];
    assert!(!x.live());
    assert_eq!(x.text("title"), Some("t1"), "t's tombstone whole");
    assert!(!x.conflicts.contains_key(&Aspect::Existence));
    assert!(m.conflicts.is_empty());
}

/// An automatic `ours` whose side holds a `DeleteVsModify` value provisionally deleted, against a live side
/// ([RULES/merge-table] PR-007, AP-002; RS-007's scope): o deleted #1 and holds such a value, its title left at b's;
/// t retitled #1 and holds its own value provisional on the live side, so its existence changed since b too. The node
/// is o's tombstone whole, with o's value: its title stays `t1`, where a tombstone merge would take t's retitle.
#[test]
fn an_automatic_ours_keeps_its_deleted_conflicted_node_whole_against_a_live_side() {
    let b = base();
    let mut o = b.clone();
    apply(&mut o, &[Edit::Delete(1)]);
    let held = dvm(true, Side::Theirs, [Some(img(&b)), Some(img(&b)), None]);
    hold(&mut o, held.clone());
    let mut t = b.clone();
    apply(&mut t, &[Edit::Title(1, 3)]);
    let other = dvm(true, Side::Ours, [Some(img(&b)), Some(img(&t)), None]);
    hold(&mut t, other);
    let m = run_auto(&b, &o, &t, "ours");
    assert_eq!(existence_row(&m), Some("MR-005+AP-002"));
    let x = &m.st.nodes[&Nid(1)];
    assert!(!x.live());
    assert_eq!(x.text("title"), Some("t1"), "o's tombstone whole");
    assert_eq!(x.conflicts.get(&Aspect::Existence), Some(&held));
}

/// An automatic `ours` whose side resolved a conflicted base live, against a side whose value is provisionally deleted
/// ([RULES/merge-table] MR-002, PR-007, AP-002; RS-007's scope): b's #1 holds a priority and a `DeleteVsModify` value
/// provisional on the live side; o resolved it, plain live; t deleted #1 and holds the value provisional on the deleted
/// side. The node is o's whole: it keeps b's priority, where a key-by-key merge would take the tombstone's `absent`.
#[test]
fn an_automatic_ours_keeps_its_plain_live_node_whole_against_a_deleted_conflicted_side() {
    let mut b = base();
    apply(&mut b, &[Edit::Priority(1, 1)]);
    let base_value = dvm(true, Side::Ours, [Some(img(&b)), Some(img(&b)), None]);
    let o = b.clone();
    hold(&mut b, base_value.clone());
    let mut t = b.clone();
    apply(&mut t, &[Edit::Delete(1)]);
    hold(
        &mut t,
        Conflict {
            prov: Some(Side::Theirs),
            ..base_value
        },
    );
    let m = run_auto(&b, &o, &t, "ours");
    assert_eq!(existence_row(&m), Some("MR-002+AP-002"));
    let x = &m.st.nodes[&Nid(1)];
    assert!(x.live());
    assert_eq!(
        x.fields.get("priority"),
        Some(&Value::Enum("P1".into())),
        "taken whole from the automatic side, live with its keys"
    );
    assert!(!x.conflicts.contains_key(&Aspect::Existence));
}

/// MR-042 under an automatic side ([RULES/merge-table] MR-042, PR-007, AP-002, AP-003): the value that side takes fixes
/// the node, which takes that side's state whole. b's #1 holds a priority; one side retitles #1, the other deletes it.
/// With the automatic side on the retitling side, #1 is that side's node and keeps the priority, where a key-by-key
/// merge would take the tombstone's `absent`.
#[test]
fn an_automatic_side_keeps_the_modified_node_whole_over_a_delete_versus_modify() {
    let mut b = base();
    apply(&mut b, &[Edit::Priority(1, 1)]);
    let mut edited = b.clone();
    apply(&mut edited, &[Edit::Title(1, 1)]);
    let mut deleted = b.clone();
    apply(&mut deleted, &[Edit::Delete(1)]);
    for (o, t, side, row) in [
        (&edited, &deleted, "ours", "MR-042+AP-002"),
        (&deleted, &edited, "theirs", "MR-042+AP-003"),
    ] {
        let m = run_auto(&b, o, t, side);
        assert_eq!(existence_row(&m), Some(row));
        let x = &m.st.nodes[&Nid(1)];
        assert!(x.live(), "{side}");
        assert_eq!(x.text("title"), Some("title 1"), "{side}");
        assert_eq!(
            x.fields.get("priority"),
            Some(&Value::Enum("P1".into())),
            "{side}: the side's state whole"
        );
        assert!(!x.conflicts.contains_key(&Aspect::Existence), "{side}");
        assert!(m.conflicts.is_empty(), "{side}");
    }
}

/// An automatic side's plain live value over two live flat sides ([RULES/merge-table] MR-002, PR-007, AP-002;
/// [F12 §6.3]): b's #1 holds a priority and a `DeleteVsModify` value provisional on the live side; o resolved it, plain
/// live; t set another priority and holds another value provisional on the live side. MR-002 takes o's value, which
/// fixes none of #1's other keys: they merge key by key, so t's one-sided priority lands.
#[test]
fn an_automatic_ours_plain_live_value_over_a_live_conflicted_side_merges_key_by_key() {
    let mut b = base();
    apply(&mut b, &[Edit::Priority(1, 1)]);
    let base_value = dvm(true, Side::Ours, [Some(img(&b)), Some(img(&b)), None]);
    let o = b.clone();
    hold(&mut b, base_value.clone());
    let mut t = b.clone();
    apply(&mut t, &[Edit::Priority(1, 3)]);
    let mut images = base_value.images.clone();
    images[1] = Some(img(&t));
    hold(
        &mut t,
        Conflict {
            images,
            ..base_value
        },
    );
    let m = run_auto(&b, &o, &t, "ours");
    assert_eq!(existence_row(&m), Some("MR-002+AP-002"));
    let x = &m.st.nodes[&Nid(1)];
    assert!(x.live());
    assert_eq!(
        x.fields.get("priority"),
        Some(&Value::Enum("P3".into())),
        "theirs' one-sided priority lands"
    );
    assert!(!x.conflicts.contains_key(&Aspect::Existence));
}

/// An automatic side's plain tombstone over two deleted flat sides ([RULES/merge-table] MR-005, PR-007, AP-002;
/// [F12 §6.3]; [AR §3.4] I39′): o deleted #1; t retitled #1, then deleted it, and holds a `DeleteVsModify` value
/// provisional on the deleted side. MR-005 takes o's tombstone, which fixes none of #1's other keys: the tombstone
/// merges key by key, so t's one-sided retitle lands.
#[test]
fn an_automatic_ours_plain_tombstone_over_a_deleted_conflicted_side_merges_the_tombstone() {
    let b = base();
    let mut o = b.clone();
    apply(&mut o, &[Edit::Delete(1)]);
    let mut t = b.clone();
    apply(&mut t, &[Edit::Title(1, 9)]);
    let retitled = img(&t);
    apply(&mut t, &[Edit::Delete(1)]);
    hold(
        &mut t,
        dvm(true, Side::Theirs, [Some(img(&b)), Some(retitled), None]),
    );
    let m = run_auto(&b, &o, &t, "ours");
    assert_eq!(existence_row(&m), Some("MR-005+AP-002"));
    let x = &m.st.nodes[&Nid(1)];
    assert!(!x.live());
    assert_eq!(
        x.text("title"),
        Some("title 9"),
        "the tombstone's title merges key by key"
    );
    assert!(!x.conflicts.contains_key(&Aspect::Existence));
}

/// b, o and t of a dropped-body case: #1, a task, holds a `text` body key and #6, a `doc` section, a `section-text`
/// one ([RULES/merge-table] MR-032, MR-038). Each side's body of both nodes is `side(i, base)`.
fn dropped_body_states(side: impl Fn(usize, &str) -> Body) -> [State; 3] {
    let s = Schema::default();
    let mut b = base();
    let mut doc = Node::new(uid(Nid(6)), "doc", &s, Creator::default());
    doc.set_field(&s, "title", Some(Value::Text("t6".into())));
    doc.fields
        .insert("doc_kind".into(), Value::Enum("section".into()));
    b.nodes.insert(Nid(6), doc);
    [0, 1, 2].map(|i| {
        let mut st = b.clone();
        for n in [1, 6] {
            st.nodes.get_mut(&Nid(n)).unwrap().body = Some(side(i, "a\nb\nc\n"));
        }
        st
    })
}

/// The merge of b, o and t with `dropped` as the store's dropped set.
fn merge_dropping(st: &[State; 3], dropped: &BTreeSet<[u8; 16]>) -> Merged {
    let auto = BTreeMap::new();
    let mut cx = ctx(&auto, Op::Merge);
    cx.dropped = dropped;
    merge(&st[0], &st[1], &st[2], &cx, &mut Fresh::default())
}

/// The body key of `n` holds a `TextHunk` (MR-032 for #1's `text`, MR-038 for #6's `section-text`) whose base, ours
/// and theirs are canonically the three bodies, compared by their hashes ([F07 §7.3]).
fn assert_text_hunk(m: &Merged, n: u32, want: [[u8; 16]; 3]) {
    let row = if n == 1 { "MR-032" } else { "MR-038" };
    let key = Key::Node(Nid(n), Aspect::Body);
    assert_eq!(m.rows.get(&key).map(String::as_str), Some(row), "#{n}");
    let c = &m.st.nodes[&Nid(n)].conflicts[&Aspect::Body];
    let hash = |v: &Option<KVal>| match v {
        Some(KVal::Body(x)) => canon::body_hash(x),
        other => panic!("#{n}: not a body: {other:?}"),
    };
    assert_eq!(c.class, "TextHunk", "#{n}");
    assert_eq!(
        [hash(&c.base), hash(&c.ours), hash(&c.theirs)],
        want,
        "#{n}"
    );
}

/// S3-M-9 ([RULES/merge-table] CS-011, PR-016; [F12 §7.5] "A dropped body"): a two-sided body key one of whose sides
/// is a body known only by a hash in the store's dropped set runs no diff3, which would read its text, and takes the
/// class's `both` row: a `TextHunk` whose sides are the three bodies' hashes, under `text` (MR-032) and `section-text`
/// (MR-038). With an empty dropped set the same bodies merge by diff3.
#[test]
fn a_body_key_with_a_dropped_hash_side_takes_a_text_hunk_of_the_three_hashes() {
    let ours = "A\nb\nc\n";
    let h = canon::body_hash(&Body::Text(ours.into()));
    let st = dropped_body_states(|i, b| match i {
        0 => Body::Text(b.into()),
        1 => Body::Hash(h),
        _ => Body::Text("a\nb\nC\n".into()),
    });
    let m = merge_dropping(&st, &BTreeSet::from([h]));
    let want = [
        canon::body_hash(&Body::Text("a\nb\nc\n".into())),
        h,
        canon::body_hash(&Body::Text("a\nb\nC\n".into())),
    ];
    for n in [1, 6] {
        assert_text_hunk(&m, n, want);
    }
}

/// S3-M-9's membership by hash ([RULES/merge-table] CS-011: "a hash in the store's dropped set"; [F07 §7.3]): a side
/// that holds the dropped body as its text counts as a hash-only side does, so edits diff3 would merge cleanly still
/// take a `TextHunk` of the three hashes. The rows that compare hashes and read no dropped set (`same`, `ours-only`,
/// `theirs-only`) give the same result with the body dropped as with an empty dropped set.
#[test]
fn a_dropped_body_held_as_text_counts_by_its_hash() {
    let (b, ours, theirs) = ("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n");
    let hash = |x: &str| canon::body_hash(&Body::Text(x.into()));
    let text = |x: &str| Body::Text(x.into());
    let st = dropped_body_states(|i, _| text([b, ours, theirs][i]));
    let clean = merge_dropping(&st, &NO_DROPPED);
    assert_eq!(
        clean.st.nodes[&Nid(1)].body,
        Some(text("A\nb\nC\n")),
        "an empty dropped set: diff3 (MR-031)"
    );
    let m = merge_dropping(&st, &BTreeSet::from([hash(ours)]));
    for n in [1, 6] {
        assert_text_hunk(&m, n, [hash(b), hash(ours), hash(theirs)]);
    }
    // `same`, `ours-only` and `theirs-only` of the dropped body.
    for sides in [[b, ours, ours], [b, ours, b], [b, b, ours]] {
        let st = dropped_body_states(|i, _| text(sides[i]));
        let dropped = merge_dropping(&st, &BTreeSet::from([hash(ours)]));
        let kept = merge_dropping(&st, &NO_DROPPED);
        assert_eq!(cs(&dropped.st), cs(&kept.st), "{sides:?}");
        assert_eq!(dropped.rows, kept.rows, "{sides:?}");
        assert_eq!(
            dropped.st.nodes[&Nid(1)].body,
            Some(text(ours)),
            "{sides:?}"
        );
    }
}

#[test]
fn i41p_staging_per_pair_rejects_misdirected_refusal() {
    use crate::api::{Cmd, Ctx, Data, Outcome};
    use crate::lq::ctx::Value as P;
    use crate::suite::{S, orch_on, set, task, tx};
    use crate::tx::{Stmt, Target};

    let mut s = S::base();
    let x = "lane/x";
    let y = "lane/y";
    let fresh_on = |branch| Ctx {
        no_dedupe: true,
        ..orch_on(branch)
    };
    let strict_merge = |src: &str, dst: &str| Cmd::Merge {
        src: src.into(),
        into: Some(dst.into()),
        policy: None,
        strict: Some(true),
        base: None,
        message: String::new(),
    };
    let sync_x = || Cmd::Sync {
        lane: Some(x.into()),
        check: false,
    };
    let move_under = |node, parent| Stmt::Move {
        target: Target::Id(Nid(node)),
        under: Some(Target::Id(Nid(parent))),
        position: None,
    };
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        fresh_on("main"),
    );
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(2))])]),
        fresh_on("main"),
    );
    for lane in ["x", "y"] {
        s.ok(
            Cmd::BranchCreate {
                name: lane.into(),
                from: Some("main".into()),
                kind: None,
            },
            fresh_on("main"),
        );
    }
    let mut step0 = S { st: s.st.clone() };
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(3))]), move_under(2, 3)]),
        fresh_on(x),
    );
    s.ok(tx(vec![set(1, &[("priority", P::Int(4))])]), fresh_on(y));
    s.ok(tx(vec![move_under(3, 2)]), fresh_on("main"));

    let merge_y = I41pAttempt::Merge { dst: x, src: y };
    let sync = I41pAttempt::Sync { lane: x };
    let merge_main = I41pAttempt::Merge {
        dst: "main",
        src: x,
    };
    let y_stage = "merge/lane/x/from/lane/y";
    let main_stage = "merge/lane/x/from/main";

    let mut stage = |cmd, attempt, name| {
        let before = s.st.dag.clone();
        let reply = s.run(cmd, fresh_on(x));
        assert_eq!(
            (reply.outcome, reply.exit),
            (Outcome::Staged, 6),
            "{:?}",
            reply.error
        );
        let Data::Merge(data) = &reply.data else {
            panic!("expected typed staging data");
        };
        assert_eq!(data.staging_ref.as_deref(), Some(name));
        let commit = reply.commit.expect("a new staged commit");
        assert_eq!(
            s.st.dag.live(name).expect("a new staging ref").tip,
            Some(commit)
        );
        i41p_staging_per_pair(&before, &s.st.dag, attempt, &reply).unwrap();
        commit
    };
    let y_commit = stage(strict_merge(y, x), merge_y, y_stage);
    let main_commit = stage(sync_x(), sync, main_stage);
    assert_ne!(y_commit, main_commit);
    assert_eq!(s.st.dag.live(y_stage).unwrap().tip, Some(y_commit));

    let before = s.st.dag.clone();
    let mut retry = |cmd, ctx, attempt, name| {
        let reply = s.refused(cmd, ctx, "staging_exists");
        assert_eq!(reply.exit, 6);
        assert_eq!(
            reply.error.as_ref().unwrap().get_str("staging_ref"),
            Some(name)
        );
        i41p_staging_per_pair(&before, &s.st.dag, attempt, &reply).unwrap();
        reply
    };
    let y_refusal = retry(strict_merge(y, x), fresh_on(x), merge_y, y_stage);
    retry(sync_x(), fresh_on(x), sync, main_stage);
    retry(
        strict_merge(x, "main"),
        fresh_on("main"),
        merge_main,
        main_stage,
    );

    assert_eq!(
        i41p_staging_per_pair(&before, &s.st.dag, sync, &y_refusal),
        Err("staging_exists names the wrong pair".into()),
        "a genuine refusal for another source must fail the pair check"
    );

    let base = step0.st.dag.live("main").unwrap().tip.unwrap();
    let priority = |task, value| tx(vec![set(task, &[("priority", P::Int(value))])]);
    step0.ok(priority(1, 1), fresh_on("main"));
    let historical = step0
        .ok(sync_x(), fresh_on(x))
        .commit
        .expect("the earlier sync landed");
    step0.ok(priority(1, 3), fresh_on(x));
    step0.ok(priority(2, 4), fresh_on("main"));

    // The automatic base gives a clean step 0. The forced older base makes the outer merge stage.
    let before = step0.st.dag.clone();
    let reply = step0.run(
        Cmd::Merge {
            src: x.into(),
            into: Some("main".into()),
            policy: None,
            strict: Some(true),
            base: Some(format!("s{base}")),
            message: String::new(),
        },
        fresh_on("main"),
    );
    assert_eq!(reply.outcome, Outcome::Staged, "{:?}", reply.error);
    let Data::Merge(data) = &reply.data else {
        panic!("expected typed staging data after step 0");
    };
    assert_eq!(data.staging_ref.as_deref(), Some("merge/main/from/lane/x"));
    let landed = data.sync.as_ref().expect("step 0 ran");
    assert_eq!(landed.outcome, "landed");
    let fresh = landed.commit.expect("step 0 landed");
    assert_eq!(step0.st.dag.live(x).unwrap().tip, Some(fresh));
    assert!(!before.commits.contains_key(&fresh));
    i41p_staging_per_pair(&before, &step0.st.dag, merge_main, &reply).unwrap();

    // Make the outer stage and the reply agree with a rewind to the earlier sync.
    let mut rewound = step0.st.dag.clone();
    rewound.live_mut(x).unwrap().tip = Some(historical);
    rewound.commits.remove(&fresh).unwrap();
    let outer = rewound.commits.get_mut(&reply.commit.unwrap()).unwrap();
    outer.parents[1] = historical;
    let mut rewound_reply = reply.clone();
    let Data::Merge(data) = &mut rewound_reply.data else {
        unreachable!("cloned the merge reply");
    };
    data.sync.as_mut().unwrap().commit = Some(historical);
    assert_eq!(
        i41p_staging_per_pair(&before, &rewound, merge_main, &rewound_reply),
        Err("merge staged after step 0 without a landed sync".into()),
        "a prior sync cannot be the landed step 0 of this attempt"
    );

    let mut missing_sync = reply;
    let Data::Merge(data) = &mut missing_sync.data else {
        unreachable!("already checked the merge reply");
    };
    data.sync = None;
    assert_eq!(
        i41p_staging_per_pair(&before, &step0.st.dag, merge_main, &missing_sync),
        Err("merge staged after step 0 without a landed sync".into()),
        "a fresh source tip needs a matching landed step 0 in the reply"
    );
}

fn i8_pair(status: &str, resolution: &str) -> KVal {
    KVal::Status {
        status: status.into(),
        resolution: resolution.into(),
    }
}

fn i8_set_pair(st: &mut State, status: &str, resolution: &str) {
    let n = st.nodes.get_mut(&Nid(1)).unwrap();
    n.status = status.into();
    n.resolution = resolution.into();
}

#[test]
fn i8_open_task_base_forks_reopened_and_done() {
    let n = Nid(1);
    let status_key = Key::Node(n, Aspect::Status);
    let b = base();
    let mut o = b.clone();
    let mut t = b.clone();
    i8_set_pair(&mut o, "reopened", "none");
    i8_set_pair(&mut t, "done", "rework");
    assert_eq!(cval(&b, n, &Aspect::Status), KState::ABSENT);
    for (ours, theirs) in [(&o, &t), (&t, &o)] {
        let merged = run(&b, ours, theirs, Op::Merge);
        assert_eq!(merged.rows[&status_key], "MR-025");
        let KState::Conflict(c) = cval(&merged.st, n, &Aspect::Status) else {
            panic!("two changed sides from live open must fork");
        };
        assert_eq!(c.class, "StatusFork");
        assert_eq!(c.base, None);
        assert_eq!(c.ours, ours.nodes[&n].get(&ours.schema, &Aspect::Status));
        assert_eq!(
            c.theirs,
            theirs.nodes[&n].get(&theirs.schema, &Aspect::Status)
        );
    }

    // Existence handling may supersede this comparison in a full merge.
    let mut missing = b.clone();
    missing.nodes.remove(&n);
    let mut deleted = b.clone();
    deleted.nodes.get_mut(&n).unwrap().tomb = Some(Tomb::default());
    let auto = BTreeMap::new();
    let cx = ctx(&auto, Op::Merge);
    for absent in [&missing, &deleted] {
        let comparator = Engine {
            s: [Cow::Borrowed(absent), Cow::Borrowed(&o), Cow::Borrowed(&t)],
            cx: &cx,
            fresh: &mut Fresh::default(),
            out: run(&b, &b, &b, Op::Virtual),
            precomp: BTreeMap::new(),
            skipped: BTreeSet::new(),
            hinted: Vec::new(),
        };
        let b_status = cval(absent, n, &Aspect::Status);
        assert_eq!(b_status, KState::ABSENT);
        assert!(comparator.forward_comparable(
            &status_key,
            &b_status,
            &cval(&o, n, &Aspect::Status),
            &cval(&t, n, &Aspect::Status),
        ));
    }
}

#[test]
fn i8_reopened_status_uses_normal_merge_minima() {
    let n = Nid(1);
    let key = Key::Node(n, Aspect::Status);
    let counter = Aspect::Counter("reopen_count".into());
    let with_count = |st: &mut State, count| {
        st.nodes.get_mut(&n).unwrap().set_field(
            &st.schema,
            "reopen_count",
            Some(Value::Counter(count)),
        );
    };
    let mut b = base();
    i8_set_pair(&mut b, "reopened", "none");
    with_count(&mut b, 1);
    let mut o = b.clone();
    let mut t = b.clone();
    i8_set_pair(&mut o, "in_progress", "none");
    i8_set_pair(&mut t, "done", "rework");
    with_count(&mut o, 3);
    with_count(&mut t, 4);

    for (ours, theirs) in [(&o, &t), (&t, &o)] {
        let merged = run(&b, ours, theirs, Op::Merge);
        assert_eq!(merged.rows[&key], "MR-024");
        assert_eq!(
            cval(&merged.st, n, &Aspect::Status),
            KState::Plain(Some(i8_pair("done", "rework")))
        );
        assert_eq!(merged.rows[&Key::Node(n, counter.clone())], "MR-026");
        assert_eq!(
            cval(&merged.st, n, &counter),
            KState::Plain(Some(KVal::Value(Value::Counter(6))))
        );
    }

    let mut closed = b.clone();
    i8_set_pair(&mut closed, "done", "rework");
    for (ours, theirs, row) in [(&b, &closed, "MR-022"), (&closed, &b, "MR-023")] {
        let merged = run(&closed, ours, theirs, Op::Merge);
        assert_eq!(merged.rows[&key], row);
        assert_eq!(
            cval(&merged.st, n, &Aspect::Status),
            KState::Plain(Some(i8_pair("reopened", "none")))
        );
    }

    i8_set_pair(&mut o, "done", "completed");
    for (ours, theirs) in [(&o, &t), (&t, &o)] {
        let merged = run(&b, ours, theirs, Op::Merge);
        assert_eq!(merged.rows[&key], "MR-025");
        let KState::Conflict(c) = cval(&merged.st, n, &Aspect::Status) else {
            panic!("different resolutions of two changed tips must fork");
        };
        assert_eq!(c.class, "StatusFork");
        assert_eq!(c.base, Some(i8_pair("reopened", "none")));
        assert_eq!(c.ours, ours.nodes[&n].get(&ours.schema, &Aspect::Status));
        assert_eq!(
            c.theirs,
            theirs.nodes[&n].get(&theirs.schema, &Aspect::Status)
        );
    }
}

fn project_forest(max_depth: u8) -> crate::schema::EdgeItem {
    use crate::schema::{Acyclic, Card, EdgeClass, EdgeItem, Ends, Props};

    EdgeItem {
        name: "test_forest".into(),
        id: 64,
        class: EdgeClass::Historical,
        on_dst: "tombstone",
        on_src: "retain",
        acyclic: Acyclic::Forest,
        card: Card::Many,
        max_depth,
        props: Props::None,
        symmetric: false,
        same_kind: false,
        lq_name: "TEST_FOREST".into(),
        src: Ends::Any,
        dst: Ends::Any,
        reverse: Vec::new(),
        reading: "{a} belongs to {b}".into(),
        retired: false,
    }
}

fn set_project_forest(st: &mut State, e: &crate::schema::EdgeItem) {
    let item = crate::schema::Item::Edge(e.clone());
    st.schema.items.insert(item.key(), item);
}

fn set_test_uids(st: &mut State, order: [u32; 4]) {
    for (n, rank) in (1..=4).zip(order) {
        st.nodes.get_mut(&Nid(n)).unwrap().uid = uid(Nid(rank));
    }
}

fn run_project_candidate(b: &State, o: &State, t: &State, op: Op) -> Merged {
    let lookup = |n| b.nodes.get(&n).map_or_else(|| uid(n), |node| node.uid);
    let auto = BTreeMap::new();
    merge(
        b,
        o,
        t,
        &Ctx {
            uid: &lookup,
            ..ctx(&auto, op)
        },
        &mut Fresh::default(),
    )
}

type ProjectRow = (Nid, EdgeKey, EdgeProps);

fn forest_row(src: u32, dst: u32) -> ProjectRow {
    (
        Nid(src),
        EdgeKey {
            kind: "test_forest".into(),
            dst: Nid(dst),
            disc: None,
        },
        EdgeProps::default(),
    )
}

fn with_project_rows(base: &State, rows: &[ProjectRow]) -> State {
    let mut st = base.clone();
    for (src, key, props) in rows {
        st.nodes
            .get_mut(src)
            .unwrap()
            .out
            .insert(key.clone(), props.clone());
    }
    st
}

fn assert_project_rows(st: &State, declaration: &crate::schema::EdgeItem, expected: &[ProjectRow]) {
    let item = crate::schema::Item::Edge(declaration.clone());
    assert_eq!(st.schema.items.get(&item.key()), Some(&item));
    assert_eq!(
        st.schema.edge(&declaration.name),
        (!declaration.retired).then_some(declaration)
    );
    let actual: BTreeMap<_, _> = st
        .nodes
        .iter()
        .flat_map(|(&src, node)| {
            node.out
                .iter()
                .filter(|(key, _)| key.kind == declaration.name)
                .map(move |(key, props)| ((src, key.clone()), props.clone()))
        })
        .collect();
    let expected = expected
        .iter()
        .filter(|(_, key, _)| key.kind == declaration.name)
        .map(|(src, key, props)| ((*src, key.clone()), props.clone()))
        .collect();
    assert_eq!(actual, expected);
}

fn project_key(row: &ProjectRow) -> Key {
    Key::Node(row.0, Aspect::Edge(row.1.clone()))
}

fn schema_violation(key: Key, description: impl Into<String>) -> Violation {
    let suggested = format!("moirai resolve '{}' --take ours", key_text(&key, &uid));
    Violation {
        class: "SchemaConflict",
        code: 69,
        key: Some(key),
        description: description.into(),
        suggested,
    }
}

fn forest_violation(row: &ProjectRow, detail: &str) -> Violation {
    let key = project_key(row);
    let description = format!("{} {detail}", key_text(&key, &uid));
    schema_violation(key, description)
}

fn project_cardinality(row: &ProjectRow) -> Violation {
    let key = project_key(row);
    let text = key_text(&key, &uid);
    Violation {
        class: "Cardinality",
        code: 68,
        key: Some(key),
        description: format!("{text} breaks its edge kind's cardinality"),
        suggested: format!("moirai resolve '{text}' --take ours"),
    }
}

fn project_v07_fresh(branch: &str) -> crate::api::Ctx {
    crate::api::Ctx {
        no_dedupe: true,
        ..crate::suite::orch_on(branch)
    }
}

fn project_v07_committed(s: &crate::suite::S, branch: &str, tip: u64) -> std::rc::Rc<State> {
    assert_eq!(s.st.dag.live(branch).and_then(|r| r.tip), Some(tip));
    s.st.dag.state_at(Some(tip), &s.st.alloc)
}

fn project_v07_command_fork(
    card: crate::schema::Card,
) -> (crate::suite::S, std::rc::Rc<State>, crate::schema::EdgeItem) {
    use crate::api::Cmd;
    use crate::schema::Item;
    use crate::suite::{S, task, tx};

    let mut declaration = project_forest(2);
    declaration.card = card;
    let mut s = S::base();
    let schema = s.ok(
        Cmd::Schema {
            items: vec![Item::Edge(declaration.clone())],
            message: String::new(),
        },
        project_v07_fresh("main"),
    );
    let schema_tip = schema.commit.expect("forest declaration committed");
    let schema_state = project_v07_committed(&s, "main", schema_tip);
    assert_project_rows(&schema_state, &declaration, &[]);

    let tasks = s.ok(
        tx(vec![
            task("a", "task A"),
            task("b", "task B"),
            task("c", "task C"),
        ]),
        project_v07_fresh("main"),
    );
    let base_tip = tasks.commit.expect("three Tasks committed");
    assert_ne!(base_tip, schema_tip);
    let base = project_v07_committed(&s, "main", base_tip);
    assert_project_rows(&base, &declaration, &[]);
    for n in 1..=3 {
        let task = base.live(Nid(n)).expect("base Task is live");
        assert_eq!((task.kind.as_str(), task.status.as_str()), ("task", "open"));
        assert_eq!(task.resolution, "none");
    }

    s.ok(
        Cmd::BranchCreate {
            name: "x".into(),
            from: Some("main".into()),
            kind: None,
        },
        project_v07_fresh("main"),
    );
    assert_eq!(s.st.dag.live("lane/x").and_then(|r| r.tip), Some(base_tip));
    (s, base, declaration)
}

fn project_v07_assert_candidate(
    merged: &Merged,
    declaration: &crate::schema::EdgeItem,
    rows: &[ProjectRow],
) {
    assert_project_rows(&merged.st, declaration, rows);
    assert!(merged.conflicts.is_empty(), "{:?}", merged.conflicts);
}

#[test]
fn project_forest_v07_retained_chain_first_parent() {
    use crate::schema::Card;
    use crate::suite::{link, tx};
    use crate::tx::{Stmt, Target};

    let (mut s, base, declaration) = project_v07_command_fork(Card::Chain1);
    let [ab, bc] = [forest_row(1, 2), forest_row(2, 3)];
    let linked = s.ok(
        tx(vec![link(1, &declaration.name, 2)]),
        project_v07_fresh("main"),
    );
    let linked_tip = linked.commit.expect("A to B committed");
    let linked = project_v07_committed(&s, "main", linked_tip);
    assert!(linked.live(ab.0).is_some());
    assert_project_rows(&linked, &declaration, std::slice::from_ref(&ab));

    let removed = s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(ab.0),
            policy: None,
            replaced_by: None,
            release: false,
            reason: Some("gone".into()),
        }]),
        project_v07_fresh("main"),
    );
    let removed_tip = removed.commit.expect("ordinary DELETE A committed");
    assert_ne!(removed_tip, linked_tip);
    let ours = project_v07_committed(&s, "main", removed_tip);
    assert!(!ours.nodes[&ab.0].live());
    assert!(ours.live(ab.1.dst).is_some());
    assert_project_rows(&ours, &declaration, std::slice::from_ref(&ab));
    assert_eq!(ours.nodes[&ab.0].out[&ab.1], linked.nodes[&ab.0].out[&ab.1]);

    let linked = s.ok(
        tx(vec![link(2, &declaration.name, 3)]),
        project_v07_fresh("lane/x"),
    );
    let theirs = project_v07_committed(&s, "lane/x", linked.commit.expect("B to C committed"));
    assert!(theirs.live(ab.0).is_some());
    assert!(theirs.live(bc.0).is_some());
    assert!(theirs.live(bc.1.dst).is_some());
    assert_project_rows(&theirs, &declaration, std::slice::from_ref(&bc));
    assert_eq!(s.st.dag.live("main").and_then(|r| r.tip), Some(removed_tip));

    let ours_only = run_project_candidate(&base, &ours, &base, Op::Merge);
    project_v07_assert_candidate(&ours_only, &declaration, std::slice::from_ref(&ab));
    assert_project_lands(&ours_only);
    let theirs_only = run_project_candidate(&base, &base, &theirs, Op::Merge);
    project_v07_assert_candidate(&theirs_only, &declaration, std::slice::from_ref(&bc));
    assert_project_lands(&theirs_only);

    let merged = run_project_candidate(&base, &ours, &theirs, Op::Merge);
    project_v07_assert_candidate(&merged, &declaration, &[ab.clone(), bc.clone()]);
    assert!(!merged.st.nodes[&ab.0].live());
    assert!(merged.st.live(bc.0).is_some());
    assert!(merged.st.live(bc.1.dst).is_some());
    assert_eq!(
        merged.st.nodes[&ab.0].out[&ab.1],
        ours.nodes[&ab.0].out[&ab.1]
    );
    assert_eq!(
        merged.violations,
        [project_cardinality(&ab)],
        "V07 at the untouched command-retained A to B"
    );
}

fn project_v07_retained_base(card: crate::schema::Card) -> (State, crate::schema::EdgeItem) {
    let mut b = base();
    b.nodes.get_mut(&Nid(1)).unwrap().tomb = Some(Tomb::default());
    let mut declaration = project_forest(2);
    declaration.card = card;
    set_project_forest(&mut b, &declaration);
    (b, declaration)
}

#[test]
fn project_forest_v07_chain_through_tombstone_destination() {
    let (b, declaration) = project_v07_retained_base(crate::schema::Card::Chain1);
    let [ab, ca] = [forest_row(1, 2), forest_row(3, 1)];
    let o = with_project_rows(&b, std::slice::from_ref(&ca));
    let t = with_project_rows(&b, std::slice::from_ref(&ab));
    let lone = run_project_candidate(&b, &o, &b, Op::Merge);
    project_v07_assert_candidate(&lone, &declaration, std::slice::from_ref(&ca));
    assert_project_lands(&lone);
    let merged = run_project_candidate(&b, &o, &t, Op::Merge);
    project_v07_assert_candidate(&merged, &declaration, &[ab.clone(), ca.clone()]);
    assert!(!merged.st.nodes[&ca.1.dst].live());
    assert!(merged.st.live(ca.0).is_some());
    assert!(merged.st.live(ab.1.dst).is_some());
    assert_eq!(
        merged.violations,
        [project_cardinality(&ca)],
        "V07 at C to A with admitted continuation out of tombstone A"
    );
}

fn project_v07_fault_shapes(row: &ProjectRow) -> [Vec<Violation>; 2] {
    let (b, declaration) = project_v07_retained_base(crate::schema::Card::Chain1);
    let o = with_project_rows(&b, std::slice::from_ref(row));

    [forest_row(3, 1), forest_row(2, 3)].map(|other| {
        let t = with_project_rows(&b, std::slice::from_ref(&other));
        let merged = run_project_candidate(&b, &o, &t, Op::Merge);
        project_v07_assert_candidate(&merged, &declaration, &[row.clone(), other.clone()]);
        assert!(!merged.st.nodes[&row.0].live());
        assert!(merged.st.live(row.1.dst).is_some());
        assert!(merged.st.live(other.0).is_some());
        merged.violations
    })
}

#[test]
fn project_forest_v07_cardinality_includes_eligible_local_fault() {
    let mut ab = forest_row(1, 2);
    ab.2.flagged = true;
    let actual = project_v07_fault_shapes(&ab);
    let property_issue = forest_violation(&ab, "carries a property its kind does not admit");
    assert_eq!(
        actual,
        [
            vec![
                project_cardinality(&forest_row(3, 1)),
                property_issue.clone()
            ],
            vec![project_cardinality(&ab), property_issue],
        ],
        "V07 at both admitted chain positions before the independent V09 property result"
    );
}

#[test]
fn project_forest_v07_cardinality_excludes_ineligible_retained_key() {
    let mut ab = forest_row(1, 2);
    ab.1.disc = Some(uid(Nid(10)));
    let actual = project_v07_fault_shapes(&ab);
    let key_issue = forest_violation(&ab, INVALID_PROJECT_KEY);
    assert_eq!(
        actual,
        [vec![key_issue.clone()], vec![key_issue]],
        "ineligible retained key reports V09 without joining either V07 chain"
    );
}

#[test]
fn project_forest_v07_retained_max_one_per_source_precedes_v09() {
    let (mut b, declaration) = project_v07_retained_base(crate::schema::Card::Max1PerSrc);
    let [ab, ac] = [forest_row(1, 2), forest_row(1, 3)];
    let actual = [[1, 3, 2, 4], [1, 2, 3, 4]].map(|ranks| {
        set_test_uids(&mut b, ranks);
        let o = with_project_rows(&b, std::slice::from_ref(&ab));
        let t = with_project_rows(&b, std::slice::from_ref(&ac));
        let ours = run_project_candidate(&b, &o, &b, Op::Merge);
        project_v07_assert_candidate(&ours, &declaration, std::slice::from_ref(&ab));
        assert_project_lands(&ours);
        let theirs = run_project_candidate(&b, &b, &t, Op::Merge);
        project_v07_assert_candidate(&theirs, &declaration, std::slice::from_ref(&ac));
        assert_project_lands(&theirs);
        let merged = run_project_candidate(&b, &o, &t, Op::Merge);
        project_v07_assert_candidate(&merged, &declaration, &[ab.clone(), ac.clone()]);
        assert!(!merged.st.nodes[&ab.0].live());
        assert_eq!(merged.st.nodes[&ab.1.dst].uid, uid(Nid(ranks[1])));
        assert_eq!(merged.st.nodes[&ac.1.dst].uid, uid(Nid(ranks[2])));
        merged.violations
    });
    let parent_issue = "gives its child more than one parent";
    assert_eq!(
        actual,
        [
            vec![
                project_cardinality(&ab),
                forest_violation(&ac, parent_issue)
            ],
            vec![
                project_cardinality(&ac),
                forest_violation(&ab, parent_issue)
            ],
        ],
        "V07 picks the greatest retained outgoing key before the distinct V09 minimum"
    );
}

#[test]
fn project_forest_v07_chain_same_source_group_and_dedup() {
    let (mut b, declaration) = project_v07_retained_base(crate::schema::Card::Chain1);
    set_test_uids(&mut b, [1, 3, 2, 4]);
    let [ab, ac, bd] = [forest_row(1, 2), forest_row(1, 3), forest_row(2, 4)];
    let o = with_project_rows(&b, std::slice::from_ref(&ab));
    let ours = run_project_candidate(&b, &o, &b, Op::Merge);
    project_v07_assert_candidate(&ours, &declaration, std::slice::from_ref(&ab));
    assert_project_lands(&ours);

    let actual = [vec![ac.clone()], vec![ac.clone(), bd]].map(|rows| {
        let t = with_project_rows(&b, &rows);
        let theirs = run_project_candidate(&b, &b, &t, Op::Merge);
        project_v07_assert_candidate(&theirs, &declaration, &rows);
        assert_project_lands(&theirs);
        let merged = run_project_candidate(&b, &o, &t, Op::Merge);
        let mut expected = rows;
        expected.push(ab.clone());
        project_v07_assert_candidate(&merged, &declaration, &expected);
        assert!(!merged.st.nodes[&ab.0].live());
        merged.violations
    });
    let expected = vec![
        project_cardinality(&ab),
        forest_violation(&ac, "gives its child more than one parent"),
    ];
    assert_eq!(
        actual,
        [expected.clone(), expected],
        "V07 reports the outgoing maximum once, even when it is also a chain singleton"
    );
}

#[test]
fn project_forest_v07_chain_under_retired_declaration() {
    let (mut b, mut declaration) = project_v07_retained_base(crate::schema::Card::Chain1);
    declaration.retired = true;
    set_project_forest(&mut b, &declaration);
    b.nodes.get_mut(&Nid(2)).unwrap().tomb = Some(Tomb::default());
    let [ab, bc] = [forest_row(1, 2), forest_row(2, 3)];

    let lone = with_project_rows(&b, std::slice::from_ref(&ab));
    let control = run_project_candidate(&lone, &lone, &lone, Op::Merge);
    project_v07_assert_candidate(&control, &declaration, std::slice::from_ref(&ab));
    assert_project_lands(&control);

    let both = with_project_rows(&b, &[ab.clone(), bc.clone()]);
    let merged = run_project_candidate(&both, &both, &both, Op::Merge);
    project_v07_assert_candidate(&merged, &declaration, &[ab.clone(), bc.clone()]);
    assert!(merged.st.schema.edge(&declaration.name).is_none());
    assert_eq!(
        merged.st.schema.retained_edge(&declaration.name),
        Some(&declaration)
    );
    assert!(!merged.st.nodes[&ab.0].live());
    assert!(!merged.st.nodes[&bc.0].live());
    assert!(merged.st.live(bc.1.dst).is_some());
    assert_eq!(
        merged.violations,
        [project_cardinality(&ab)],
        "V07 at A to B under the held retired declaration"
    );
}

#[test]
fn project_forest_v07_incoming_counts_only_live_active_sources() {
    use crate::schema::Card;
    use crate::suite::{link, set, t, tx};

    let mut declaration = project_forest(2);
    declaration.card = Card::Max1ActivePerDst;
    let mut b = base();
    set_test_uids(&mut b, [2, 1, 3, 4]);
    set_project_forest(&mut b, &declaration);
    let [ac, bc] = [forest_row(1, 3), forest_row(2, 3)];
    let active_or_retained = [false, true].map(|retained| {
        let mut b = b.clone();
        if retained {
            b.nodes.get_mut(&bc.0).unwrap().tomb = Some(Tomb::default());
        }
        let o = with_project_rows(&b, std::slice::from_ref(&ac));
        let s = with_project_rows(&b, std::slice::from_ref(&bc));
        let merged = run_project_candidate(&b, &o, &s, Op::Merge);
        project_v07_assert_candidate(&merged, &declaration, &[ac.clone(), bc.clone()]);
        assert_eq!(merged.st.nodes[&bc.0].live(), !retained);
        assert_eq!(merged.st.nodes[&ac.0].status, "open");
        assert_eq!(merged.st.nodes[&bc.0].status, "open");
        merged.violations
    });

    let (mut s, command_base, declaration) = project_v07_command_fork(Card::Max1ActivePerDst);
    let main = s.ok(
        tx(vec![link(1, &declaration.name, 3)]),
        project_v07_fresh("main"),
    );
    let ours = project_v07_committed(&s, "main", main.commit.expect("A to C committed"));
    assert_project_rows(&ours, &declaration, std::slice::from_ref(&ac));
    let linked = s.ok(
        tx(vec![link(2, &declaration.name, 3)]),
        project_v07_fresh("lane/x"),
    );
    let linked_tip = linked.commit.expect("B to C committed");
    let side = project_v07_committed(&s, "lane/x", linked_tip);
    assert_eq!(side.live(bc.0).unwrap().status, "open");
    assert_project_rows(&side, &declaration, std::slice::from_ref(&bc));
    let deferred = s.ok(
        tx(vec![set(2, &[("status", t("deferred"))])]),
        project_v07_fresh("lane/x"),
    );
    let deferred_tip = deferred
        .commit
        .expect("ordinary SET B to deferred committed");
    assert_ne!(deferred_tip, linked_tip);
    let theirs = project_v07_committed(&s, "lane/x", deferred_tip);
    let live_b = theirs.live(bc.0).expect("deferred B stays live");
    assert_eq!(
        (live_b.status.as_str(), live_b.resolution.as_str()),
        ("deferred", "none")
    );
    assert_project_rows(&theirs, &declaration, std::slice::from_ref(&bc));

    let merged = run_project_candidate(&command_base, &ours, &theirs, Op::Merge);
    project_v07_assert_candidate(&merged, &declaration, &[ac.clone(), bc.clone()]);
    let live_b = merged.st.live(bc.0).expect("merged deferred B stays live");
    assert_eq!(
        (live_b.status.as_str(), live_b.resolution.as_str()),
        ("deferred", "none")
    );
    assert_project_lands(&merged);
    assert_eq!(
        active_or_retained,
        [vec![project_cardinality(&ac)], vec![]],
        "incoming V07 counts two active sources but omits the retained source"
    );
}

#[test]
fn project_forest_v07_preserves_nonforest_chain() {
    use crate::schema::{Acyclic, Card};

    let mut b = base();
    let mut declaration = project_forest(0);
    declaration.name = "test_v07_nonforest".into();
    declaration.lq_name = "TEST_V07_NONFOREST".into();
    declaration.acyclic = Acyclic::None;
    declaration.card = Card::Chain1;
    set_project_forest(&mut b, &declaration);
    let [mut ab, mut bc] = [forest_row(1, 2), forest_row(2, 3)];
    ab.1.kind.clone_from(&declaration.name);
    bc.1.kind.clone_from(&declaration.name);
    let o = with_project_rows(&b, std::slice::from_ref(&ab));
    let t = with_project_rows(&b, std::slice::from_ref(&bc));
    let merged = run_project_candidate(&b, &o, &t, Op::Merge);
    project_v07_assert_candidate(&merged, &declaration, &[ab.clone(), bc]);
    assert_eq!(merged.violations, [project_cardinality(&ab)]);
}

const FOREST_CYCLE: &str = "lies on a directed cycle";
fn r1059_schema_violation(name: &str, description: impl Into<String>) -> Violation {
    Violation {
        class: "SchemaConflict",
        code: 69,
        key: Some(Key::Schema(crate::schema::ItemKey::Edge(name.into()))),
        description: description.into(),
        suggested: String::new(),
    }
}

fn r1059_held_edge(name: &str, id: u8, token: &str) -> crate::schema::EdgeItem {
    let mut edge = project_forest(2);
    edge.name = name.into();
    edge.id = id;
    edge.lq_name = token.into();
    edge.acyclic = crate::schema::Acyclic::None;
    edge.max_depth = 0;
    edge
}

#[test]
fn r1059_ordinary_display_groups_and_reason_order() {
    use crate::schema::Acyclic;

    let mut b = base();
    let core = b.schema.edge("parent").unwrap().clone();
    assert!(core.id < 64);
    assert!(
        !b.schema
            .items
            .contains_key(&crate::schema::ItemKey::Edge(core.name.clone()))
    );

    let mut alpha = r1059_held_edge("r1059_alpha", 74, "r1059_sharED");
    alpha.acyclic = Acyclic::Forest;
    alpha.symmetric = true;
    let mut retired = r1059_held_edge("r1059_aaa_retired", 64, "R1059_SHARED");
    retired.retired = true;
    let mut alias = r1059_held_edge("r1059_alias_owner", 69, "R1059_ALIAS_OWNER");
    alias.reverse.push("R1059_ALIAS_ONLY".into());
    let mut unused = r1059_held_edge("r1059_unused", 73, "R1059_UNUSED");
    unused.acyclic = Acyclic::Forest;
    let mut instance = project_forest(0);
    instance.id = 72;
    let held = [
        alpha,
        retired,
        r1059_held_edge("r1059_beta", 65, "R1059_SHARED"),
        r1059_held_edge("r1059_gamma", 66, "R1059_SHARED"),
        r1059_held_edge("r1059_core_peer", 67, &core.lq_name),
        r1059_held_edge("r1059_alias_peer", 68, "R1059_ALIAS_ONLY"),
        alias,
        r1059_held_edge("r1059_spelling", 70, "R1059_ALPHA"),
        r1059_held_edge("r1059_instance_peer", 71, &instance.lq_name),
        unused,
        instance,
    ];
    for edge in &held {
        set_project_forest(&mut b, edge);
    }
    let instance_row = forest_row(1, 2);
    let b = with_project_rows(&b, std::slice::from_ref(&instance_row));
    let merged = run_project_candidate(&b, &b, &b, Op::Merge);
    for edge in &held {
        assert_project_rows(
            &merged.st,
            edge,
            if edge.name == "test_forest" {
                std::slice::from_ref(&instance_row)
            } else {
                &[]
            },
        );
    }
    let effective = merged.st.schema.edges();
    assert!(effective.contains(&&core));
    let active_tokens = |token: &str| {
        effective
            .iter()
            .filter(|edge| edge.lq_name.eq_ignore_ascii_case(token))
            .map(|edge| (edge.name.as_str(), edge.id))
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(
        active_tokens("R1059_SHARED"),
        BTreeMap::from([("r1059_alpha", 74), ("r1059_beta", 65), ("r1059_gamma", 66)])
    );
    assert_eq!(
        active_tokens(&core.lq_name),
        BTreeMap::from([(core.name.as_str(), core.id), ("r1059_core_peer", 67)])
    );
    assert_eq!(
        active_tokens("R1059_ALIAS_ONLY"),
        BTreeMap::from([("r1059_alias_peer", 68)])
    );
    assert_eq!(
        active_tokens("R1059_ALPHA"),
        BTreeMap::from([("r1059_spelling", 70)])
    );
    assert_eq!(
        active_tokens("TEST_FOREST"),
        BTreeMap::from([("r1059_instance_peer", 71), ("test_forest", 72)])
    );
    let mut expected = [
        r1059_schema_violation(
            "r1059_alpha",
            "active edge declarations share display name `R1059_SHARED`. active project forest is symmetric and has max_depth 0",
        ),
        r1059_schema_violation(
            &core.name,
            format!(
                "active edge declarations share display name `{}`",
                core.lq_name.to_ascii_uppercase()
            ),
        ),
        r1059_schema_violation(
            "r1059_instance_peer",
            "active edge declarations share display name `TEST_FOREST`",
        ),
        r1059_schema_violation("r1059_unused", "active project forest has max_depth 0"),
        forest_violation(&instance_row, FOREST_QUALIFIERS),
    ];
    expected
        .sort_by_cached_key(|v| canonical_key(v.key.as_ref().unwrap(), &uid, &merged.st.schema));
    assert_eq!(
        merged.violations, expected,
        "R-1059: missing canonical declaration reports after held active population and instance row admission"
    );
}

#[test]
fn r1059_ordinary_unused_forest_final_population() {
    let ab = forest_row(1, 2);
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    for (symmetric, depth, retired, source_retained, target_retained, sides, rule) in [
        (
            true,
            2,
            false,
            false,
            false,
            0,
            Some("active project forest is symmetric"),
        ),
        (
            false,
            0,
            false,
            false,
            false,
            0,
            Some("active project forest has max_depth 0"),
        ),
        (
            true,
            0,
            false,
            false,
            false,
            0,
            Some("active project forest is symmetric and has max_depth 0"),
        ),
        (false, 2, false, false, false, 0, None),
        (false, 0, true, true, false, 0, None),
        (false, 0, false, false, false, 1, None),
        (false, 0, false, false, false, 2, None),
        (false, 0, false, true, true, 1, None),
        (false, 0, true, true, false, 1, None),
        (
            false,
            0,
            false,
            false,
            false,
            3,
            Some("active project forest has max_depth 0"),
        ),
    ] {
        let mut declaration = project_forest(depth);
        declaration.symmetric = symmetric;
        declaration.retired = retired;
        let mut empty = base();
        if source_retained {
            empty.nodes.get_mut(&Nid(1)).unwrap().tomb = Some(Tomb::default());
        }
        if target_retained {
            empty.nodes.get_mut(&Nid(2)).unwrap().tomb = Some(Tomb::default());
        }
        set_project_forest(&mut empty, &declaration);
        let occupied = with_project_rows(&empty, std::slice::from_ref(&ab));
        let (b, o, t) = match sides {
            0 => (&empty, &empty, &empty),
            1 => (&occupied, &occupied, &occupied),
            2 => (&empty, &empty, &occupied),
            3 => (&occupied, &occupied, &empty),
            _ => unreachable!(),
        };
        let merged = run_project_candidate(b, o, t, Op::Merge);
        let has_row = sides == 1 || sides == 2;
        assert_project_rows(
            &merged.st,
            &declaration,
            if has_row {
                std::slice::from_ref(&ab)
            } else {
                &[]
            },
        );
        assert_eq!(merged.st.nodes[&Nid(1)].live(), !source_retained);
        assert_eq!(merged.st.nodes[&Nid(2)].live(), !target_retained);
        let want = if has_row {
            vec![forest_violation(&ab, FOREST_QUALIFIERS)]
        } else {
            rule.into_iter()
                .map(|rule| r1059_schema_violation(&declaration.name, rule))
                .collect()
        };
        actual.push(
            merged
                .violations
                .into_iter()
                .filter(|v| v.code == 69)
                .collect::<Vec<_>>(),
        );
        expected.push(want);
    }

    let mut declaration = project_forest(0);
    declaration.symmetric = true;
    let mut b = base();
    set_project_forest(&mut b, &declaration);
    let mut local = ab.clone();
    local.2.flagged = true;
    let mut bad_key = ab.clone();
    bad_key.1.disc = Some(uid(Nid(90)));
    let mut absent_endpoint = ab.clone();
    absent_endpoint.1.dst = Nid(90);
    let reverse_only = forest_row(2, 1);
    for (row, detail, usable) in [
        (local, "carries a property its kind does not admit", true),
        (bad_key, "has an invalid project edge key", false),
        (
            absent_endpoint,
            "has no destination in the written view",
            false,
        ),
        (reverse_only, "has an invalid project edge key", false),
    ] {
        let occupied = with_project_rows(&b, std::slice::from_ref(&row));
        let merged = run_project_candidate(&occupied, &occupied, &occupied, Op::Merge);
        assert_project_rows(&merged.st, &declaration, std::slice::from_ref(&row));
        let instance = if usable {
            schema_violation(
                project_key(&row),
                "test_forest carries a property its kind does not admit",
            )
        } else {
            forest_violation(&row, detail)
        };
        let mut want = vec![instance];
        if !usable {
            want.push(r1059_schema_violation(
                &declaration.name,
                "active project forest is symmetric and has max_depth 0",
            ));
        }
        want.sort_by_cached_key(|v| {
            canonical_key(v.key.as_ref().unwrap(), &uid, &merged.st.schema)
        });
        actual.push(
            merged
                .violations
                .into_iter()
                .filter(|v| v.code == 69)
                .collect::<Vec<_>>(),
        );
        expected.push(want);
    }
    assert_eq!(
        actual, expected,
        "R-1059: missing declaration only for the active invalid forest without an eligible forward row"
    );
}

const FOREST_QUALIFIERS: &str = "requires directed edges and a positive depth bound";
const INVALID_PROJECT_KEY: &str = "has an invalid project edge key";

fn assert_project_lands(merged: &Merged) {
    assert!(merged.conflicts.is_empty(), "{:?}", merged.conflicts);
    assert!(merged.violations.is_empty(), "{:?}", merged.violations);
    assert_eq!(land_or_stage(0, 0, false), "land");
}

fn r1059_origin_held() -> (State, [crate::schema::EdgeItem; 2], Violation) {
    let both = [
        r1059_held_edge("r1059_alpha", 64, "R1059_SHARED"),
        r1059_held_edge("r1059_beta", 65, "R1059_SHARED"),
    ];
    let mut held = base();
    for edge in &both {
        set_project_forest(&mut held, edge);
        assert_project_rows(&held, edge, &[]);
    }
    let report = r1059_schema_violation(
        &both[0].name,
        "active edge declarations share display name `R1059_SHARED`",
    );
    (held, both, report)
}

#[test]
fn r1059_ordinary_declarations_follow_validator_scope() {
    let (held, both, report) = r1059_origin_held();
    let names = both.each_ref().map(|edge| edge.name.as_str());
    let (ordinary, ordinary_frames, ordinary_trace) =
        i25p::capture_r1059(&names, &[], false, || {
            run_project_candidate(&held, &held, &held, Op::Merge)
        });
    let mut per_node_state = held.clone();
    let (per_node, per_node_frames, per_node_trace) =
        i25p::capture_r1059(&names, &[], false, || {
            crate::mvalid::validate_foreign_removal(&mut per_node_state, &held, &uid)
        });
    let (virtual_merge, virtual_frames, virtual_trace) =
        i25p::capture_r1059(&names, &[], false, || {
            run_project_candidate(&held, &held, &held, Op::Virtual)
        });
    let [ordinary_frame] = ordinary_frames.as_slice() else {
        panic!("one ordinary held frame");
    };
    let [virtual_frame] = virtual_frames.as_slice() else {
        panic!("one virtual held frame");
    };
    for (frame, op) in [(ordinary_frame, Op::Merge), (virtual_frame, Op::Virtual)] {
        assert_eq!(frame.context.op, op);
        let typed = frame.typed.as_ref().unwrap();
        let entry = frame.validation_entry.as_ref().unwrap();
        assert_eq!(typed.declarations, entry.declarations);
        assert_eq!(
            typed
                .declarations
                .iter()
                .map(|fact| fact.active.as_ref().unwrap())
                .collect::<Vec<_>>(),
            both.each_ref(),
        );
        assert!(typed.r1059_events.is_empty() && entry.r1059_events.is_empty());
    }
    assert!(per_node_frames.is_empty());
    for candidate in [&ordinary.st, &per_node_state, &virtual_merge.st] {
        for edge in &both {
            assert_project_rows(candidate, edge, &[]);
        }
    }
    assert!(per_node.violations.is_empty());
    assert!(virtual_merge.violations.is_empty());
    assert!(virtual_trace.events.is_empty());
    assert_eq!(per_node_trace.events, ["V08", "V09", "V10", "V11"]);
    assert_eq!(
        ordinary.violations,
        [report],
        "missing ordinary declaration"
    );
    assert_eq!(
        ordinary_trace.events,
        ["V08", "V09", "ordinary-declarations", "V10", "V11"],
    );
}

#[test]
fn r1059_ordinary_declarations_keep_equal_shape_earlier_origin() {
    let (held, both, expected) = r1059_origin_held();
    let names = both.each_ref().map(|edge| edge.name.as_str());
    let control = r1059_schema_violation(names[0], "independent earlier equal-key order control");
    let auto = BTreeMap::new();
    let cx = ctx(&auto, Op::Merge);
    let ((merged, provisional, earlier_ids), frames, trace) =
        i25p::capture_r1059(&names, &[], true, || {
            let mut fresh = Fresh::default();
            let mut pending = typed(&held, &held, &held, &cx, &mut fresh);
            assert!(pending.m.violations.is_empty());
            pending
                .m
                .violations
                .extend([expected.clone(), control.clone()]);
            let earlier_ids = pending
                .m
                .violations
                .iter()
                .map(|v| v.description.as_ptr() as usize)
                .collect::<Vec<_>>();
            let provisional_state = held.clone();
            let provisional = crate::mvalid::r1059_provisional(&provisional_state, &uid);
            pending.settle(&|_| false);
            (pending.validate(&cx), provisional, earlier_ids)
        });

    assert_eq!(
        provisional.as_slice(),
        std::slice::from_ref(&expected),
        "missing separate provisional declaration"
    );
    assert_eq!(
        merged.violations,
        [expected.clone(), control.clone(), expected],
        "missing fresh declaration or changed complete tuple order",
    );
    let [frame] = frames.as_slice() else {
        panic!("one actual Pending");
    };
    assert!(frame.typed.as_ref().unwrap().r1059_events.is_empty());
    let entry = frame.validation_entry.as_ref().unwrap();
    assert_eq!(entry.r1059_events, ["test-provisional-declarations"]);
    assert_eq!(
        entry.violations.iter().map(|(_, v)| v).collect::<Vec<_>>(),
        [&merged.violations[0], &control],
    );
    assert_eq!(
        trace.events,
        [
            "test-provisional-declarations",
            "V08",
            "V09",
            "ordinary-declarations",
            "V10",
            "V11"
        ],
    );
    let provisional_id = provisional[0].description.as_ptr() as usize;
    let final_ids = merged
        .violations
        .iter()
        .map(|v| v.description.as_ptr() as usize)
        .collect::<Vec<_>>();
    let [settled, before_append, fresh, after_append, exit] = trace.allocations.as_slice() else {
        panic!("settled, pre-append, fresh, post-append and validation-exit");
    };
    assert_eq!(settled, &("settled", earlier_ids.clone()));
    assert_eq!(before_append, &("pre-append", earlier_ids.clone()));
    assert_eq!(fresh, &("fresh", vec![final_ids[2]]));
    assert_ne!(earlier_ids[0], provisional_id);
    assert_ne!(final_ids[2], earlier_ids[0]);
    assert_ne!(final_ids[2], provisional_id);
    assert_eq!(
        after_append,
        &(
            "post-append",
            vec![earlier_ids[0], earlier_ids[1], final_ids[2]]
        ),
        "earlier allocation must survive the real append",
    );
    assert_eq!(exit, &("validation-exit", final_ids.clone()));
    assert_eq!(&final_ids[..2], &earlier_ids);
}

#[test]
fn project_forest_cycle_stages_on_ordinary_typed_routes() {
    let declaration = project_forest(2);
    let mut b = base();
    set_test_uids(&mut b, [2, 1, 3, 4]);
    set_project_forest(&mut b, &declaration);
    let [ab, ba] = [forest_row(1, 2), forest_row(2, 1)];
    let o = with_project_rows(&b, std::slice::from_ref(&ab));
    let t = with_project_rows(&b, std::slice::from_ref(&ba));

    let mut other = declaration.clone();
    other.name = "other_forest".into();
    other.id = 65;
    other.lq_name = "OTHER_FOREST".into();
    let mut shared = b.clone();
    set_project_forest(&mut shared, &other);
    let mut other_ba = ba.clone();
    other_ba.1.kind.clone_from(&other.name);
    let independent_dst = with_project_rows(&shared, std::slice::from_ref(&ab));
    let independent_src = with_project_rows(&shared, std::slice::from_ref(&other_ba));
    let independent = run_project_candidate(&shared, &independent_dst, &independent_src, Op::Merge);
    assert_project_rows(&independent.st, &declaration, std::slice::from_ref(&ab));
    assert_project_rows(&independent.st, &other, &[other_ba]);
    assert_project_lands(&independent);

    let mut results = Vec::new();
    for op in [Op::Merge, Op::Sync, Op::Revert, Op::CherryPick] {
        let ours = run_project_candidate(&b, &o, &b, op);
        assert_project_rows(&ours.st, &declaration, std::slice::from_ref(&ab));
        assert_project_lands(&ours);
        let theirs = run_project_candidate(&b, &b, &t, op);
        assert_project_rows(&theirs.st, &declaration, std::slice::from_ref(&ba));
        assert_project_lands(&theirs);

        let merged = run_project_candidate(&b, &o, &t, op);
        assert_project_rows(&merged.st, &declaration, &[ab.clone(), ba.clone()]);
        assert_eq!(merged.st.nodes[&Nid(1)].uid, uid(Nid(2)));
        assert_eq!(merged.st.nodes[&Nid(2)].uid, uid(Nid(1)));
        assert!(
            merged.conflicts.is_empty(),
            "{op:?}: {:?}",
            merged.conflicts
        );
        let decision = land_or_stage(merged.violations.len(), merged.conflicts.len(), false);
        results.push((op, merged.violations, decision));
    }
    let expected = [Op::Merge, Op::Sync, Op::Revert, Op::CherryPick]
        .map(|op| (op, vec![forest_violation(&ba, FOREST_CYCLE)], "stage"));
    assert_eq!(results, expected, "ordinary typed route cycle results");
}

#[test]
fn project_forest_multiple_parents_and_branching_cycle_stage() {
    let declaration = project_forest(2);
    let mut b = base();
    set_test_uids(&mut b, [1, 3, 2, 4]);
    set_project_forest(&mut b, &declaration);
    let [ab, ac, bc, ba] = [
        forest_row(1, 2),
        forest_row(1, 3),
        forest_row(2, 3),
        forest_row(2, 1),
    ];
    let o = with_project_rows(&b, std::slice::from_ref(&ab));
    let t = with_project_rows(&b, std::slice::from_ref(&ac));
    let both = run_project_candidate(&b, &o, &t, Op::Merge);
    assert_project_rows(&both.st, &declaration, &[ab.clone(), ac.clone()]);
    assert_project_lands(&run_project_candidate(&b, &o, &b, Op::Merge));
    assert_project_lands(&run_project_candidate(&b, &b, &t, Op::Merge));

    let siblings = with_project_rows(&b, std::slice::from_ref(&bc));
    let shared_parent = run_project_candidate(&b, &siblings, &t, Op::Merge);
    assert_project_rows(&shared_parent.st, &declaration, &[bc, ac.clone()]);
    assert_project_lands(&shared_parent);

    set_test_uids(&mut b, [3, 1, 2, 4]);
    let o = with_project_rows(&b, std::slice::from_ref(&ab));
    let t = with_project_rows(&b, &[ac.clone(), ba.clone()]);
    assert_project_lands(&run_project_candidate(&b, &o, &b, Op::Merge));
    assert_project_lands(&run_project_candidate(&b, &b, &t, Op::Merge));
    let branching = run_project_candidate(&b, &o, &t, Op::Merge);
    assert_project_rows(&branching.st, &declaration, &[ab, ac.clone(), ba.clone()]);
    assert_eq!(
        [both.violations, branching.violations],
        [
            vec![forest_violation(
                &ac,
                "gives its child more than one parent"
            )],
            vec![forest_violation(&ba, FOREST_CYCLE)],
        ],
        "first outgoing key and the branching cycle's least-UID source",
    );
}

#[test]
fn project_forest_depth_stages_above_bound() {
    let [ab, bc, cd] = [forest_row(1, 2), forest_row(2, 3), forest_row(3, 4)];
    let mut results = Vec::new();
    for bound in [2, 3] {
        let declaration = project_forest(bound);
        let mut b = base();
        set_project_forest(&mut b, &declaration);
        let o = with_project_rows(&b, &[ab.clone(), bc.clone()]);
        let t = with_project_rows(&b, std::slice::from_ref(&cd));
        let one = run_project_candidate(&b, &o, &b, Op::Merge);
        assert_project_rows(&one.st, &declaration, &[ab.clone(), bc.clone()]);
        assert_project_lands(&one);
        let both = run_project_candidate(&b, &o, &t, Op::Merge);
        assert_project_rows(
            &both.st,
            &declaration,
            &[ab.clone(), bc.clone(), cd.clone()],
        );
        results.push(both.violations);
    }
    assert_eq!(
        results,
        [
            vec![forest_violation(
                &ab,
                "gives its child more ancestors than the forest bound"
            )],
            vec![],
        ],
        "three hops at bounds two and three",
    );
}

#[test]
fn project_forest_chain_cardinality_precedes_cycle() {
    let mut declaration = project_forest(2);
    declaration.card = crate::schema::Card::Chain1;
    let mut b = base();
    set_test_uids(&mut b, [2, 1, 3, 4]);
    set_project_forest(&mut b, &declaration);
    let [ab, ba] = [forest_row(1, 2), forest_row(2, 1)];
    let o = with_project_rows(&b, std::slice::from_ref(&ab));
    let t = with_project_rows(&b, std::slice::from_ref(&ba));
    assert_project_lands(&run_project_candidate(&b, &o, &b, Op::Merge));
    assert_project_lands(&run_project_candidate(&b, &b, &t, Op::Merge));
    let both = run_project_candidate(&b, &o, &t, Op::Merge);
    assert_project_rows(&both.st, &declaration, &[ab.clone(), ba.clone()]);
    let cardinality = |row: &ProjectRow| {
        let key = project_key(row);
        let text = key_text(&key, &uid);
        Violation {
            class: "Cardinality",
            code: 68,
            key: Some(key),
            description: format!("{text} breaks its edge kind's cardinality"),
            suggested: format!("moirai resolve '{text}' --take ours"),
        }
    };
    assert_eq!(both.violations[..2], [cardinality(&ba), cardinality(&ab)]);
    assert_eq!(
        both.violations[2..],
        [forest_violation(&ba, FOREST_CYCLE)],
        "V09 after two V07 cardinality entries",
    );
}

#[test]
fn project_forest_retention_and_bad_keys_are_distinct() {
    let mut declaration = project_forest(2);
    let mut b = base();
    set_project_forest(&mut b, &declaration);
    b.nodes.get_mut(&Nid(1)).unwrap().tomb = Some(Tomb::default());
    let [ab, ba] = [forest_row(1, 2), forest_row(2, 1)];
    let o = with_project_rows(&b, std::slice::from_ref(&ab));
    let t = with_project_rows(&b, std::slice::from_ref(&ba));
    let active = run_project_candidate(&b, &o, &t, Op::Merge);
    assert_project_rows(&active.st, &declaration, &[ab.clone(), ba.clone()]);
    assert!(!active.st.nodes[&Nid(1)].live());
    assert!(active.st.nodes[&Nid(2)].live());

    let mut retired = active.st.clone();
    declaration.retired = true;
    set_project_forest(&mut retired, &declaration);
    let retired_merge = run_project_candidate(&retired, &retired, &retired, Op::Merge);
    assert_project_rows(&retired_merge.st, &declaration, &[ab.clone(), ba.clone()]);
    assert!(!retired_merge.st.nodes[&Nid(1)].live());
    assert!(retired_merge.st.nodes[&Nid(2)].live());

    let mut live = base();
    declaration.retired = false;
    set_project_forest(&mut live, &declaration);
    let mut malformed = ba;
    malformed.1.disc = Some(uid(Nid(10)));
    let o = with_project_rows(&live, std::slice::from_ref(&ab));
    let t = with_project_rows(&live, std::slice::from_ref(&malformed));
    let bad_key = run_project_candidate(&live, &o, &t, Op::Merge);
    assert_project_rows(&bad_key.st, &declaration, &[ab, malformed.clone()]);

    let missing = forest_row(2, 9);
    let t = with_project_rows(&live, std::slice::from_ref(&missing));
    let bad_dst = run_project_candidate(&live, &live, &t, Op::Merge);
    assert_project_rows(&bad_dst.st, &declaration, std::slice::from_ref(&missing));
    assert!(!bad_dst.st.nodes.contains_key(&Nid(9)));

    assert_eq!(
        [
            active.violations,
            retired_merge.violations,
            bad_key.violations,
            bad_dst.violations,
        ],
        [
            vec![forest_violation(&forest_row(1, 2), FOREST_CYCLE)],
            vec![schema_violation(
                project_key(&forest_row(2, 1)),
                "edge kind test_forest is not in the schema"
            )],
            vec![forest_violation(&malformed, INVALID_PROJECT_KEY)],
            vec![forest_violation(
                &missing,
                "has no destination in the written view"
            )],
        ],
        "active retained cycle, retired live-source exclusion, invalid key, missing destination",
    );
}

#[test]
fn project_forest_local_defects_preserve_eligibility() {
    use crate::schema::Ends;

    let [ab, ba] = [forest_row(1, 5), forest_row(5, 1)];
    let mut results = Vec::new();
    let mut expected = Vec::new();
    for property_only in [true, false] {
        let mut declaration = project_forest(2);
        let mut b = base();
        let mut bad = ba.clone();
        let description = if property_only {
            bad.2.pinned = Some([1; 32]);
            "test_forest carries a property its kind does not admit"
        } else {
            declaration.src = Ends::Kinds(vec!["task".into()]);
            "test_forest joins note to task"
        };
        set_project_forest(&mut b, &declaration);
        let o = with_project_rows(&b, std::slice::from_ref(&ab));
        let t = with_project_rows(&b, std::slice::from_ref(&bad));
        let both = run_project_candidate(&b, &o, &t, Op::Merge);
        assert_project_rows(&both.st, &declaration, &[ab.clone(), bad.clone()]);
        let alone = run_project_candidate(&b, &b, &t, Op::Merge);
        assert_project_rows(&alone.st, &declaration, std::slice::from_ref(&bad));
        results.push((both.violations, alone.violations));
        expected.push((
            vec![forest_violation(&ab, FOREST_CYCLE)],
            vec![schema_violation(project_key(&bad), description)],
        ));
    }
    assert_eq!(
        results, expected,
        "mixed cycles and isolated ordinary row details"
    );
}

#[test]
fn project_forest_in_use_qualifiers_precede_graph() {
    let [ab, ba] = [forest_row(1, 2), forest_row(2, 1)];
    let mut results = Vec::new();
    let mut expected = Vec::new();
    for (symmetric, retired, tombstone, rows) in [
        (false, false, false, vec![ab.clone(), ba.clone()]),
        (true, false, false, vec![ab.clone()]),
        (false, true, true, vec![ab.clone()]),
        (false, true, true, vec![ba.clone()]),
        (false, true, true, Vec::new()),
    ] {
        let mut declaration = project_forest(if symmetric { 2 } else { 0 });
        declaration.symmetric = symmetric;
        declaration.retired = retired;
        let mut b = base();
        if tombstone {
            b.nodes.get_mut(&Nid(1)).unwrap().tomb = Some(Tomb::default());
        }
        set_project_forest(&mut b, &declaration);
        let shared = with_project_rows(&b, &rows);
        let merged = run_project_candidate(&shared, &shared, &shared, Op::Merge);
        assert_project_rows(&merged.st, &declaration, &rows);
        assert_eq!(merged.st.nodes[&Nid(1)].live(), !tombstone);
        let want = match rows.first() {
            Some(row) if row == &ba => vec![schema_violation(
                project_key(&ba),
                "edge kind test_forest is not in the schema",
            )],
            Some(row) => vec![forest_violation(row, FOREST_QUALIFIERS)],
            None => Vec::new(),
        };
        results.push(merged.violations);
        expected.push(want);
    }
    assert_eq!(results, expected, "active and retired qualifier witnesses");
}

fn with_effort() -> State {
    use crate::schema::{FieldItem, Item, Storage, Ty};

    let mut b = base();
    let item = Item::Field(FieldItem {
        kind: Some("task".into()),
        name: "effort".into(),
        ty: Ty::Int,
        class: "scalar",
        storage: Storage::Field,
        decl: crate::schema::core()
            .fields
            .iter()
            .map(|f| f.decl)
            .max()
            .unwrap()
            + 1,
        optional: true,
        default: None,
        range: Some((0, 10)),
        one_line: false,
        ascii: false,
        shape: Shape::Plain,
        index: "none",
        coerce: "none",
        retired: false,
    });
    b.schema.items.insert(item.key(), item);
    b
}

fn narrowed_effort(side: &State) -> State {
    use crate::schema::{Item, ItemKey};

    let mut narrowed = side.clone();
    let key = ItemKey::Field("task".into(), "effort".into());
    let Some(Item::Field(field)) = narrowed.schema.items.get_mut(&key) else {
        panic!("missing effort declaration");
    };
    field.range = Some((2, 5));
    narrowed
}

fn add_effort(st: &mut State, n: Nid) {
    st.nodes
        .get_mut(&n)
        .unwrap()
        .set_field(&st.schema, "effort", Some(Value::Int(8)));
}

fn assert_effort(st: &State, n: Nid) {
    assert_eq!(
        st.schema.field("task", "effort").unwrap().range,
        Some((2, 5))
    );
    assert_eq!(st.nodes[&n].fields.get("effort"), Some(&Value::Int(8)));
}

fn effort_violation(n: Nid) -> Violation {
    schema_violation(
        Key::Node(n, Aspect::Field("effort".into())),
        "task.effort holds integer 8 is outside [2, 5]",
    )
}

#[test]
fn ordinary_v09_selects_least_uid_across_bad_nodes_without_forest() {
    let mut b = with_effort();
    set_test_uids(&mut b, [2, 1, 3, 4]);
    let o = narrowed_effort(&b);
    let mut t = b.clone();
    add_effort(&mut t, Nid(1));
    add_effort(&mut t, Nid(2));
    assert_project_lands(&run_project_candidate(&b, &o, &b, Op::Merge));
    assert_project_lands(&run_project_candidate(&b, &b, &t, Op::Merge));
    let both = run_project_candidate(&b, &o, &t, Op::Merge);
    assert_effort(&both.st, Nid(1));
    assert_effort(&both.st, Nid(2));
    assert_eq!(both.st.schema.project_forests().count(), 0);
    assert_eq!(both.st.nodes[&Nid(1)].uid, uid(Nid(2)));
    assert_eq!(both.st.nodes[&Nid(2)].uid, uid(Nid(1)));
    assert_eq!(
        both.violations,
        [effort_violation(Nid(2))],
        "forest-free least UID and multiplicity"
    );
}

#[test]
fn ordinary_v09_keeps_endpoint_detail_on_equal_edge_key() {
    use crate::schema::Ends;

    let mut declaration = project_forest(2);
    declaration.src = Ends::Kinds(vec!["task".into()]);
    let mut b = base();
    set_project_forest(&mut b, &declaration);
    let mut bad = forest_row(5, 1);
    bad.2.pinned = Some([1; 32]);
    let t = with_project_rows(&b, std::slice::from_ref(&bad));
    let merged = run_project_candidate(&b, &b, &t, Op::Merge);
    assert_project_rows(&merged.st, &declaration, std::slice::from_ref(&bad));
    assert_eq!(
        merged.violations,
        [Violation {
            class: "SchemaConflict",
            code: 69,
            key: Some(project_key(&bad)),
            description: "test_forest joins note to task".into(),
            suggested: "moirai resolve 'edge:#5:test_forest:#1' --take ours".into(),
        }],
    );

    let mut rule = Node::new(uid(Nid(5)), "rule", &b.schema, Creator::default());
    rule.set_field(
        &b.schema,
        "title",
        Some(Value::Text("synthetic rule".into())),
    );
    let rule_b = {
        let mut rule_b = b;
        rule_b.nodes.insert(Nid(5), rule);
        rule_b
    };
    let mut owner = rule_b.clone();
    owner.nodes.get_mut(&Nid(5)).unwrap().set_field(
        &owner.schema,
        "authority",
        Some(Value::Enum("owner".into())),
    );
    let missing_quote = run_project_candidate(&rule_b, &rule_b, &owner, Op::Merge);
    assert_eq!(
        missing_quote.st.nodes[&Nid(5)].fields.get("authority"),
        Some(&Value::Enum("owner".into())),
    );
    assert!(
        !missing_quote.st.nodes[&Nid(5)]
            .fields
            .contains_key("owner_quote")
    );
    assert_eq!(
        missing_quote.violations,
        [schema_violation(
            Key::Node(Nid(5), Aspect::Field("owner_quote".into())),
            "a rule with authority owner needs owner_quote",
        )],
    );
}

#[test]
fn ordinary_v09_selects_canonical_key_across_field_and_forest() {
    let [ab, ba] = [forest_row(1, 2), forest_row(2, 1)];
    let declaration = project_forest(2);
    let mut results = Vec::new();
    for (ranks, field_node) in [
        ([1, 3, 2, 4], Nid(3)),
        ([2, 3, 1, 4], Nid(3)),
        ([1, 3, 2, 4], Nid(1)),
    ] {
        let mut b = with_effort();
        set_test_uids(&mut b, ranks);
        set_project_forest(&mut b, &declaration);
        let o = with_project_rows(&narrowed_effort(&b), std::slice::from_ref(&ab));
        let mut t = with_project_rows(&b, std::slice::from_ref(&ba));
        add_effort(&mut t, field_node);
        let both = run_project_candidate(&b, &o, &t, Op::Merge);
        assert_project_rows(&both.st, &declaration, &[ab.clone(), ba.clone()]);
        assert_effort(&both.st, field_node);
        results.push(both.violations);
    }
    assert_eq!(
        results,
        [
            vec![forest_violation(&ab, FOREST_CYCLE)],
            vec![effort_violation(Nid(3))],
            vec![effort_violation(Nid(1))],
        ],
        "field and forest in both UID orders and at the same source",
    );
}

#[test]
fn ordinary_v09_selects_stored_source_before_symmetric_key_order() {
    let mut declaration = project_forest(2);
    declaration.symmetric = true;
    let mut b = with_effort();
    set_test_uids(&mut b, [3, 2, 1, 4]);
    set_project_forest(&mut b, &declaration);
    let [al, ah] = [forest_row(1, 3), forest_row(1, 4)];
    let o = with_project_rows(&narrowed_effort(&b), &[al.clone(), ah.clone()]);
    let mut t = b.clone();
    add_effort(&mut t, Nid(2));
    let mixed = run_project_candidate(&b, &o, &t, Op::Merge);
    assert_project_rows(&mixed.st, &declaration, &[al.clone(), ah.clone()]);
    assert_effort(&mixed.st, Nid(2));
    for (n, rank) in [(1, 3), (2, 2), (3, 1), (4, 4)] {
        assert_eq!(mixed.st.nodes[&Nid(n)].uid, uid(Nid(rank)));
    }
    let edge_only = run_project_candidate(&b, &o, &b, Op::Merge);
    assert_project_rows(&edge_only.st, &declaration, &[al.clone(), ah]);
    assert_eq!(
        [mixed.violations, edge_only.violations],
        [
            vec![effort_violation(Nid(2))],
            vec![forest_violation(&al, INVALID_PROJECT_KEY)],
        ],
        "stored source winner before symmetric key order",
    );
}
