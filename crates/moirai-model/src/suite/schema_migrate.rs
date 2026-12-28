//! Runtime consumer for the ordinary logical Migrate admission fixture.

use super::{S, set};
use crate::api::{Cmd, Ctx, Data, Outcome, Reply, SnapNode, Snapshot, Store};
use crate::clock::EnvSlots;
use crate::dag::{Commit, Provenance, RefMove};
use crate::lq::ctx::Value as P;
use crate::schema::{
    FieldFlags, FieldItem, FieldPatch, FieldType, Item, ItemEdit, ItemKey, Patch, Shape, Storage,
    Ty,
};
use crate::state::Node;
use crate::tx::MigrationStmt;
use crate::value::{Nid, Uid, Value};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

const HELD: &str = "story_points";
const FRESH: &str = "review_points";
const TITLE: &str = "Migration sample";

struct Fixture {
    entry: Entry,
    edit: Migration,
    retire: Migration,
    mixed: Mixed,
    schema: SchemaControl,
}

struct Entry {
    item: &'static str,
    field: FieldObservation,
    fresh_present: bool,
}

struct Migration {
    result: Outcome,
    item: &'static str,
    migrated: NodeRole,
    field: FieldObservation,
    commits: usize,
}

enum NodeRole {
    Target,
}

impl NodeRole {
    fn resolve(&self, target: Nid) -> Nid {
        match self {
            Self::Target => target,
        }
    }
}

struct Mixed {
    result: Outcome,
    commits: usize,
    fresh_present: bool,
}

struct SchemaControl {
    result: Outcome,
    item: &'static str,
    field: FieldObservation,
    commits: usize,
}

struct FieldObservation {
    range: (i64, i64),
    retired: bool,
    stored: Option<Value>,
}

impl FieldObservation {
    fn parse(record: &str, min: &str, max: &str, state: &str, stored: Option<Value>) -> Self {
        Self {
            range: (
                decimal(record, "min", min, 100),
                decimal(record, "max", max, 100),
            ),
            retired: match state {
                "active" => false,
                "retired" => true,
                _ => panic!("{record}.state: invalid declaration state {state:?}"),
            },
            stored,
        }
    }

    fn check(&self, record: &str, field: &FieldItem, node: &Node) {
        assert_eq!(field.range, Some(self.range), "{record}.range");
        assert_eq!(field.retired, self.retired, "{record}.state");
        assert_eq!(
            node.fields.get(&field.name),
            self.stored.as_ref(),
            "{record}.stored"
        );
    }
}

fn decimal(record: &str, column: &str, token: &str, max: i64) -> i64 {
    assert!(
        !token.is_empty()
            && token.bytes().all(|byte| byte.is_ascii_digit())
            && (token == "0" || !token.starts_with('0')),
        "{record}.{column}: invalid decimal {token:?}"
    );
    token
        .parse::<i64>()
        .ok()
        .filter(|&value| value <= max)
        .unwrap_or_else(|| panic!("{record}.{column}: decimal outside 0..={max}: {token:?}"))
}

fn item_key(record: &str, token: &str) -> &'static str {
    match token {
        "schema:field:task.story_points" => "schema:field:task.story_points",
        "schema:field:task.review_points" => "schema:field:task.review_points",
        _ => panic!("{record}.item: invalid field key {token:?}"),
    }
}

fn result(record: &str, token: &str) -> Outcome {
    match token {
        "ok" => Outcome::Ok,
        "refused" => Outcome::Refused,
        _ => panic!("{record}.result: invalid outcome {token:?}"),
    }
}

fn stored(record: &str, token: &str) -> Option<Value> {
    (token != "absent").then(|| Value::Int(decimal(record, "stored", token, 100)))
}

fn fresh_presence(record: &str, token: &str) -> bool {
    assert_eq!(token, "absent", "{record}.fresh: invalid presence token");
    false
}

fn migration(record: &str, line: &str) -> Migration {
    let parts: Vec<_> = line.split(' ').collect();
    let [name, outcome, item, target, min, max, state, value, count] = parts.as_slice() else {
        panic!("{record}: invalid record arity");
    };
    assert_eq!(*name, record, "{record}: invalid record name");
    Migration {
        result: result(record, outcome),
        item: item_key(record, item),
        migrated: match *target {
            "T" => NodeRole::Target,
            _ => panic!("{record}.migrated: invalid node role {target:?}"),
        },
        field: FieldObservation::parse(record, min, max, state, stored(record, value)),
        commits: decimal(record, "commits", count, 9) as usize,
    }
}

fn load_fixture() -> Fixture {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/canonical/schema-migrate-v1.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!(
                "missing schema-migrate-v1 fixture input at {} ({:?}): {error}",
                path.display(),
                error.kind()
            );
        }
        panic!(
            "cannot open schema-migrate-v1 fixture at {} ({:?}): {error}",
            path.display(),
            error.kind()
        );
    });
    let mut bytes = Vec::new();
    file.take(513)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| {
            panic!(
                "cannot read schema-migrate-v1 fixture at {} ({:?}): {error}",
                path.display(),
                error.kind()
            );
        });
    assert!(
        bytes.len() <= 512,
        "schema-migrate-v1 fixture exceeds 512 bytes"
    );
    let input = std::str::from_utf8(&bytes).expect("schema-migrate-v1 syntax: expected ASCII");
    let lines: Vec<_> = input
        .strip_suffix('\n')
        .expect("schema-migrate-v1 syntax: missing final LF")
        .split('\n')
        .collect();
    let [start, entry, edit, retire, mixed, schema, end] = lines.as_slice() else {
        panic!("schema-migrate-v1 syntax: expected seven lines");
    };
    for (index, line) in lines.iter().enumerate() {
        assert!(
            line.len() <= 128
                && line.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
                && line.split(' ').all(|token| !token.is_empty()),
            "schema-migrate-v1 syntax: invalid ASCII, spacing or length at line {}",
            index + 1,
        );
    }
    assert_eq!(*start, "%% case schema-migrate-v1", "fixture opening frame");
    assert_eq!(*end, "%% end", "fixture closing frame");

    let entry_parts: Vec<_> = entry.split(' ').collect();
    let ["entry", held, min, max, state, value, fresh] = entry_parts.as_slice() else {
        panic!("entry: invalid record name or arity");
    };
    let entry = Entry {
        item: item_key("entry", held),
        field: FieldObservation::parse(
            "entry",
            min,
            max,
            state,
            Some(Value::Int(decimal("entry", "stored", value, 100))),
        ),
        fresh_present: fresh_presence("entry", fresh),
    };
    let mixed_parts: Vec<_> = mixed.split(' ').collect();
    let ["add-via-migrate", outcome, count, fresh] = mixed_parts.as_slice() else {
        panic!("add-via-migrate: invalid record name or arity");
    };
    let mixed = Mixed {
        result: result("add-via-migrate", outcome),
        commits: decimal("add-via-migrate", "commits", count, 9) as usize,
        fresh_present: fresh_presence("add-via-migrate", fresh),
    };
    let schema_parts: Vec<_> = schema.split(' ').collect();
    let [
        "add-via-schema",
        outcome,
        item,
        min,
        max,
        state,
        value,
        count,
    ] = schema_parts.as_slice()
    else {
        panic!("add-via-schema: invalid record name or arity");
    };
    let schema = SchemaControl {
        result: result("add-via-schema", outcome),
        item: item_key("add-via-schema", item),
        field: FieldObservation::parse(
            "add-via-schema",
            min,
            max,
            state,
            stored("add-via-schema", value),
        ),
        commits: decimal("add-via-schema", "commits", count, 9) as usize,
    };
    Fixture {
        entry,
        edit: migration("edit", edit),
        retire: migration("retire", retire),
        mixed,
        schema,
    }
}

fn live(reply: &Reply, record: &str) {
    assert_eq!(reply.outcome, Outcome::Ok, "{record}: {:?}", reply.error);
}

fn bootstrap() -> (S, Ctx) {
    let mut store = S { st: Store::new() };
    let reply = store.run(
        Cmd::EnvSlots(EnvSlots {
            hold: vec!["claude:s1".into()],
            ..Default::default()
        }),
        Ctx::default(),
    );
    live(&reply, "bootstrap EnvSlots");
    let reply = store.run(
        Cmd::Init {
            seed: 42,
            params: vec![
                "store.log-extent-bytes=64KiB".into(),
                "store.hist-frame-commits=4".into(),
                "store.hist-frame-bytes=4KiB".into(),
                "store.commit.inline-max-bytes=4KiB".into(),
            ],
            default_branch: None,
            tree: None,
        },
        Ctx::default(),
    );
    live(&reply, "bootstrap Init");
    let mut ctx = Ctx {
        agent: Some("orch".into()),
        env: BTreeMap::from([
            ("CLAUDECODE".into(), "1".into()),
            ("CLAUDE_CODE_SESSION_ID".into(), "s1".into()),
        ]),
        ..Default::default()
    };
    let reply = store.run(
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
        ctx.clone(),
    );
    live(&reply, "bootstrap Claim");
    let [grant] = reply.yields.as_slice() else {
        panic!("bootstrap Claim: expected one yield");
    };
    assert_eq!(grant.proc, "tx.claim", "bootstrap Claim yield procedure");
    let [row] = grant.rows.as_slice() else {
        panic!("bootstrap Claim: expected one grant");
    };
    let leases: Vec<_> = row.iter().filter(|(key, _)| key == "lease").collect();
    let [(_, lease)] = leases.as_slice() else {
        panic!("bootstrap Claim: expected one lease member");
    };
    ctx.lease = Some(lease.clone());
    ctx.branch = Some("main".into());
    ctx.no_dedupe = true;
    (store, ctx)
}

fn field_key(name: &str) -> ItemKey {
    ItemKey::Field("task".into(), name.into())
}

fn definition(name: &str) -> FieldItem {
    FieldItem {
        kind: Some("task".into()),
        name: name.into(),
        ty: Ty::Int,
        class: "scalar",
        storage: Storage::Field,
        decl: 0,
        optional: true,
        default: None,
        range: Some((0, 100)),
        index: "none",
        coerce: "none",
        one_line: false,
        ascii: false,
        shape: Shape::Plain,
        retired: false,
    }
}

fn schema_request(field: FieldItem) -> Cmd {
    Cmd::Schema {
        items: vec![Item::Field(field)],
        message: String::new(),
    }
}

fn migrate_request(target: Nid, patch: Patch<FieldPatch>, value: P) -> Cmd {
    Cmd::Migrate {
        items: vec![ItemEdit::Field("task".into(), HELD.into(), patch)],
        stmts: vec![MigrationStmt::Graph(set(target.0, &[(HELD, value)]))],
        message: String::new(),
    }
}

fn edit_request(target: Nid) -> Cmd {
    migrate_request(
        target,
        Patch::Edit(FieldPatch {
            range_min: Some(Some(0)),
            range_max: Some(Some(13)),
            ..Default::default()
        }),
        P::Int(13),
    )
}

fn fresh_edit(field: &FieldItem) -> ItemEdit {
    let (min, max) = field.range.expect("fresh field has an integer range");
    ItemEdit::Field(
        "task".into(),
        field.name.clone(),
        Patch::Edit(FieldPatch {
            ty: Some(FieldType::Scalar(field.ty)),
            elem: Some(None),
            class: Some(field.class),
            storage: Some(field.storage),
            optional: Some(field.optional),
            index: Some(field.index),
            coerce: Some(field.coerce),
            flags: Some(FieldFlags {
                one_line: field.one_line,
                ascii: field.ascii,
            }),
            default: None,
            range_min: Some(Some(min)),
            range_max: Some(Some(max)),
        }),
    )
}

struct Observation {
    snapshot: Box<Snapshot>,
    commits: Vec<Commit>,
    moves: Vec<(String, RefMove, u64)>,
}

fn observe(store: &mut S, ctx: &Ctx, record: &str) -> Observation {
    let state = store.run(
        Cmd::State {
            ref_: Some("main".into()),
            at: None,
            parts: Some(vec!["content".into(), "local".into()]),
        },
        ctx.clone(),
    );
    live(&state, record);
    let Data::State(snapshot) = state.data else {
        panic!("{record}: expected State data");
    };
    assert_eq!(
        state.branch.as_deref(),
        Some("main"),
        "{record}: State branch"
    );
    assert_eq!(
        snapshot.ref_.as_deref(),
        Some("main"),
        "{record}: State ref"
    );
    assert_eq!(snapshot.parts, [true, true, false], "{record}: State parts");
    assert_eq!(
        state.rev,
        Some(snapshot.commit.unwrap_or(0)),
        "{record}: State revision"
    );

    let history = store.run(
        Cmd::History {
            ref_: None,
            since_seq: 0,
        },
        ctx.clone(),
    );
    live(&history, record);
    let Data::History(commits, moves) = history.data else {
        panic!("{record}: expected History data");
    };
    Observation {
        snapshot,
        commits,
        moves,
    }
}

impl Observation {
    fn commit(&self, seq: u64, record: &str) -> &Commit {
        let mut rows = self.commits.iter().filter(|row| row.seq == seq);
        let row = rows
            .next()
            .unwrap_or_else(|| panic!("{record}: no History row for {seq}"));
        assert!(
            rows.next().is_none(),
            "{record}: duplicate History row for {seq}"
        );
        row
    }

    fn field(&self, name: &str, record: &str) -> (&ItemKey, &FieldItem) {
        let key = field_key(name);
        let Some((observed_key, Item::Field(field))) = self
            .snapshot
            .schema
            .iter()
            .find(|(candidate, _)| *candidate == key)
        else {
            panic!("{record}: missing visible field {name}");
        };
        (observed_key, field)
    }

    fn fresh_present(&self) -> bool {
        let fresh = field_key(FRESH);
        self.snapshot.schema.iter().any(|(key, _)| *key == fresh)
    }

    fn target(&self, uid: Uid, id: Nid, record: &str) -> &SnapNode {
        let mut matches = self.snapshot.nodes.iter().filter(|row| row.node.uid == uid);
        let row = matches
            .next()
            .unwrap_or_else(|| panic!("{record}: missing target UID {uid:?}"));
        assert!(
            matches.next().is_none(),
            "{record}: duplicate target UID {uid:?}"
        );
        assert_eq!(row.id, id, "{record}: target local ID");
        row
    }

    fn content(&self) -> Content {
        let mut schema = BTreeMap::new();
        for (key, item) in &self.snapshot.schema {
            let item = match item {
                Item::Field(field) => Item::Field(visible(field)),
                other => other.clone(),
            };
            assert!(
                schema.insert(key.clone(), item).is_none(),
                "duplicate State schema key {key:?}"
            );
        }
        let mut nodes = BTreeMap::new();
        for row in &self.snapshot.nodes {
            assert!(
                nodes
                    .insert(row.node.uid, (row.id, row.node.clone()))
                    .is_none(),
                "duplicate State node UID {:?}",
                row.node.uid
            );
        }
        Content { schema, nodes }
    }
}

#[derive(Debug, PartialEq)]
struct Content {
    schema: BTreeMap<ItemKey, Item>,
    nodes: BTreeMap<Uid, (Nid, Node)>,
}

fn visible(field: &FieldItem) -> FieldItem {
    FieldItem {
        decl: 0,
        ..field.clone()
    }
}

fn commit_delta(before: &Observation, after: &Observation, record: &str) -> usize {
    after
        .commits
        .len()
        .checked_sub(before.commits.len())
        .unwrap_or_else(|| panic!("{record}.commits: History lost commits"))
}

fn check_publication(reply: &Reply, before: &Observation, after: &Observation, record: &str) {
    live(reply, record);
    assert_eq!(
        reply.branch.as_deref(),
        Some("main"),
        "{record}: reply branch"
    );
    let entry = before.snapshot.commit;
    assert_eq!(
        reply.rev,
        Some(entry.unwrap_or(0)),
        "{record}: reply entry revision"
    );
    let landed = after.snapshot.commit.expect("new main tip");
    assert_eq!(reply.commit, Some(landed), "{record}: reply commit");
    assert_eq!(reply.rev_new, Some(landed), "{record}: reply new revision");
    assert_eq!(
        commit_delta(before, after, record),
        1,
        "{record}: one publication"
    );
    assert_eq!(
        &after.commits[..before.commits.len()],
        before.commits.as_slice(),
        "{record}: earlier History"
    );
    assert_eq!(after.moves, before.moves, "{record}: non-commit ref moves");
    let row = after.commit(landed, record);
    assert_eq!(
        row.seq,
        after.commits.last().expect("new History row").seq,
        "{record}: tip is appended row"
    );
    assert_eq!(row.kind, "ordinary", "{record}: commit kind");
    assert_eq!(
        row.provenance,
        Provenance::Local,
        "{record}: commit provenance"
    );
    let expected_parents: Vec<_> = entry.into_iter().collect();
    assert_eq!(row.parents, expected_parents, "{record}: parent sequences");
    if let Some(entry) = entry {
        let entry_row = before.commit(entry, record);
        let parent = after.commit(row.parents[0], record);
        assert_eq!(parent.id, entry_row.id, "{record}: parent canonical ID");
        assert_eq!(row.ref_id, entry_row.ref_id, "{record}: landing ref ID");
    }
}

fn schema_items(reply: &Reply, expected: &str, record: &str) {
    let Data::Schema(items) = &reply.data else {
        panic!("{record}: expected Schema data");
    };
    assert_eq!(items, &[expected], "{record}.items");
}

fn checkpoint(entry: &Entry) -> (S, Ctx, Observation, Nid, Uid) {
    let (mut store, ctx) = bootstrap();
    let empty = observe(&mut store, &ctx, "before setup Schema");
    assert_eq!(empty.snapshot.commit, None, "bootstrap main tip");
    let reply = store.run(schema_request(definition(HELD)), ctx.clone());
    live(&reply, "setup Schema");
    schema_items(&reply, &field_key(HELD).text(), "setup Schema");
    let root = observe(&mut store, &ctx, "after setup Schema");
    check_publication(&reply, &empty, &root, "setup Schema");

    let reply = store.run(
        Cmd::Mutation {
            name: "tx.add".into(),
            params: vec![
                ("kind".into(), P::Text("task".into())),
                ("title".into(), P::Text(TITLE.into())),
                (
                    "fields".into(),
                    P::List(vec![P::Text("story_points=40".into())]),
                ),
            ],
            message: String::new(),
            move_lease: None,
        },
        ctx.clone(),
    );
    live(&reply, "checkpoint tx.add");
    let after = observe(&mut store, &ctx, "after checkpoint tx.add");
    check_publication(&reply, &root, &after, "checkpoint tx.add");
    let [statement] = reply.statements.as_slice() else {
        panic!("checkpoint tx.add: expected one create statement");
    };
    assert_eq!(statement.index, 1, "checkpoint tx.add: statement index");
    let is_new = |uid| root.snapshot.nodes.iter().all(|row| row.node.uid != uid);
    let title = Value::Text(TITLE.into());
    let mut targets = after.snapshot.nodes.iter().filter(|row| {
        is_new(row.node.uid)
            && row.node.live()
            && row.node.parent.is_none()
            && row.node.kind == "task"
            && row.node.fields.get("title") == Some(&title)
    });
    let target = targets.next().expect("checkpoint: new live root task");
    assert!(
        targets.next().is_none(),
        "checkpoint: more than one new matching root task"
    );
    assert_eq!(
        statement.targets,
        [target.id],
        "checkpoint tx.add: create target"
    );
    let (key, field) = after.field(HELD, "entry");
    assert_eq!(key.text(), entry.item, "entry.item");
    entry.field.check("entry", field, &target.node);
    assert_eq!(after.fresh_present(), entry.fresh_present, "entry.fresh");
    assert_eq!(
        visible(field),
        definition(HELD),
        "entry: held field definition"
    );
    let (id, uid) = (target.id, target.node.uid);
    (store, ctx, after, id, uid)
}

fn check_migration(
    entry: &Entry,
    expected: &Migration,
    record: &str,
    build: impl FnOnce(Nid) -> Cmd,
    change: impl FnOnce(&mut FieldItem, &mut Node),
) {
    let (mut store, ctx, before, id, uid) = checkpoint(entry);
    let reply = store.run(build(id), ctx.clone());
    assert_eq!(
        reply.outcome, expected.result,
        "{record}.result: {:?}",
        reply.error
    );
    live(&reply, record);
    let Data::Migrate { items, migrated } = &reply.data else {
        panic!("{record}: expected Migrate data");
    };
    assert_eq!(items, &[expected.item], "{record}.items");
    assert_eq!(
        migrated,
        &[expected.migrated.resolve(id)],
        "{record}.migrated"
    );
    let after = observe(&mut store, &ctx, record);
    let (_, field) = after.field(HELD, record);
    expected
        .field
        .check(record, field, &after.target(uid, id, record).node);
    assert_eq!(
        commit_delta(&before, &after, record),
        expected.commits,
        "{record}.commits"
    );
    check_publication(&reply, &before, &after, record);

    let mut content = before.content();
    let Some(Item::Field(field)) = content.schema.get_mut(&field_key(HELD)) else {
        panic!("{record}: expected entry declaration");
    };
    let (_, target) = content.nodes.get_mut(&uid).expect("entry target");
    change(field, target);
    assert_eq!(
        after.content(),
        content,
        "{record}: visible schema and node content"
    );
}

fn check_mixed(fixture: &Fixture) {
    let record = "add-via-migrate";
    let (mut store, ctx, before, id, _) = checkpoint(&fixture.entry);
    let mut request = edit_request(id);
    let Cmd::Migrate { items, .. } = &mut request else {
        unreachable!("edit builds a Migrate command");
    };
    items.push(fresh_edit(&definition(FRESH)));
    let reply = store.run(request, ctx.clone());
    assert_eq!(reply.outcome, fixture.mixed.result, "{record}.result");
    assert_eq!(reply.outcome, Outcome::Refused, "{record}: native refusal");
    assert!(reply.error.is_some(), "{record}: refusal entry");

    let after = observe(&mut store, &ctx, record);
    assert_eq!(
        commit_delta(&before, &after, record),
        fixture.mixed.commits,
        "{record}.commits"
    );
    assert_eq!(
        after.fresh_present(),
        fixture.mixed.fresh_present,
        "{record}.fresh"
    );
    let entry = before.snapshot.commit.expect("entry main tip");
    assert_eq!(after.snapshot.commit, Some(entry), "{record}: main tip");
    assert_eq!(
        after.commit(entry, record).id,
        before.commit(entry, record).id,
        "{record}: canonical tip ID"
    );
    assert_eq!(
        after.content(),
        before.content(),
        "{record}: visible schema and node content"
    );
    let local = |observation: &Observation| {
        observation
            .snapshot
            .nodes
            .iter()
            .map(|row| (row.node.uid, row.local))
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(
        local(&after),
        local(&before),
        "{record}: State local values"
    );
    assert_eq!(after.commits, before.commits, "{record}: History commits");
    assert_eq!(after.moves, before.moves, "{record}: non-commit ref moves");
}

fn check_schema(fixture: &Fixture) {
    let record = "add-via-schema";
    let (mut store, ctx, before, id, uid) = checkpoint(&fixture.entry);
    let fresh = definition(FRESH);
    let reply = store.run(schema_request(fresh.clone()), ctx.clone());
    assert_eq!(
        reply.outcome, fixture.schema.result,
        "{record}.result: {:?}",
        reply.error
    );
    live(&reply, record);
    schema_items(&reply, fixture.schema.item, record);

    let after = observe(&mut store, &ctx, record);
    let (_, field) = after.field(FRESH, record);
    fixture
        .schema
        .field
        .check(record, field, &after.target(uid, id, record).node);
    assert_eq!(
        commit_delta(&before, &after, record),
        fixture.schema.commits,
        "{record}.commits"
    );
    check_publication(&reply, &before, &after, record);
    let mut content = before.content();
    assert!(
        content
            .schema
            .insert(field_key(FRESH), Item::Field(fresh))
            .is_none(),
        "{record}: new declaration key"
    );
    assert_eq!(
        after.content(),
        content,
        "{record}: visible schema and node content"
    );
}

#[test]
fn schema_migrate_v1_ordinary_admission() {
    let fixture = load_fixture();
    check_migration(
        &fixture.entry,
        &fixture.edit,
        "edit",
        edit_request,
        |field, target| {
            field.range = Some((0, 13));
            target.fields.insert(HELD.into(), Value::Int(13));
        },
    );
    check_migration(
        &fixture.entry,
        &fixture.retire,
        "retire",
        |target| migrate_request(target, Patch::Retire, P::Null),
        |field, target| {
            field.retired = true;
            target.fields.remove(HELD);
        },
    );
    check_mixed(&fixture);
    check_schema(&fixture);
}
