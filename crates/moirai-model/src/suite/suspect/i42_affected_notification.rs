//! Ordinary writes at the inclusive P23 boundary ([F13 §6.3], [F17 §8.2]).

use super::{delete, fresh, id, pin_link};
use crate::api::{Cmd, Ctx, Data, Outcome, Reply, SnapNode, Snapshot, Store};
use crate::clock::EnvSlots;
use crate::derived::Row;
use crate::state::{EdgeKey, EdgeProps};
use crate::suite::{S, node, t, tx};
use crate::value::{Nid, Uid};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

const FIXTURE: &str = "fixtures/canonical/i42-affected-notification-v1.cases";
const LIMIT: usize = 768;
const MAIN: &str = "main";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Role {
    Citer(u8),
    Notified,
    Target,
}

impl Role {
    fn title(self) -> String {
        match self {
            Self::Citer(n) => format!("I42 citer {n}"),
            Self::Notified => "I42 notified source".into(),
            Self::Target => "I42 target".into(),
        }
    }

    fn kind_and_status(self) -> (&'static str, &'static str) {
        match self {
            Self::Citer(_) => ("note", "active"),
            Self::Notified | Self::Target => ("doc", "draft"),
        }
    }
}

struct Fixture {
    budget: u8,
    boundary: Case,
    above: Case,
}

struct Case {
    citers: u8,
    parent: View,
    landed: View,
    suspect_changed: Vec<Role>,
    other_changed: Vec<Role>,
    notified: Vec<Role>,
    exit: u8,
    hint: Option<u8>,
    complete: bool,
    affected: Vec<Role>,
}

struct View {
    target_live: bool,
    dependency: bool,
    notified_suspect: bool,
    citation: bool,
    citer_suspect: bool,
}

type Parsed<T> = Result<T, &'static str>;

fn fixture() -> Fixture {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(FIXTURE);
    let file = File::open(path).unwrap_or_else(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            panic!("{FIXTURE}: ErrorKind::NotFound ({error})");
        }
        panic!("{FIXTURE}: open failed: {error}");
    });
    let mut bytes = Vec::new();
    file.take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("{FIXTURE}: read failed: {error}"));
    parse(&bytes).unwrap_or_else(|error| panic!("{FIXTURE}: {error}"))
}

fn parse(bytes: &[u8]) -> Parsed<Fixture> {
    if bytes.len() > LIMIT {
        return Err("byte limit");
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "non-ASCII record")?;
    let body = text.strip_suffix('\n').ok_or("missing final LF")?;
    let records: Vec<_> = body.split('\n').collect();
    if records.len() != 18 {
        return Err("record count");
    }
    for record in &records {
        if record.is_empty() || record.len() > 64 {
            return Err("record width");
        }
        if !record.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
            return Err("non-ASCII record");
        }
        if record.starts_with(' ') || record.ends_with(' ') || record.contains("  ") {
            return Err("record spacing");
        }
    }
    if records[0] != "i42-affected-notification-v1" {
        return Err("fixture header");
    }
    let budget = decimal(records[1].strip_prefix("p23 ").ok_or("budget header")?)?;
    if budget != 4 {
        return Err("budget value");
    }
    Ok(Fixture {
        budget,
        boundary: parse_case(&records[2..10], "boundary", 4)?,
        above: parse_case(&records[10..], "above", 5)?,
    })
}

fn parse_case(records: &[&str], prefix: &str, citers: u8) -> Parsed<Case> {
    let value = |index: usize, key: &str| {
        records[index]
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix(' '))
            .and_then(|rest| rest.strip_prefix(key))
            .and_then(|rest| rest.strip_prefix(' '))
            .ok_or("record order or kind")
    };
    if decimal(value(0, "setup")?)? != citers {
        return Err("citer count");
    }
    let parent = parse_view(value(1, "parent")?)?;
    let landed = parse_view(value(2, "landed")?)?;
    let suspect_changed = role_set(value(3, "suspect-changed")?, citers)?;
    let other_changed = role_set(value(4, "other-changed")?, citers)?;
    let notified = role_set(value(5, "notified")?, citers)?;
    let reply: Vec<_> = value(6, "reply")?.split(' ').collect();
    let ["ok", "ordinary", exit, hint] = reply.as_slice() else {
        return Err("reply fields");
    };
    let (complete, affected) = value(7, "history")?
        .split_once(' ')
        .ok_or("history fields")?;
    Ok(Case {
        citers,
        parent,
        landed,
        suspect_changed,
        other_changed,
        notified,
        exit: decimal(exit)?,
        hint: if *hint == "-" {
            None
        } else {
            Some(decimal(hint)?)
        },
        complete: boolean(complete)?,
        affected: role_set(affected, citers)?,
    })
}

fn parse_view(text: &str) -> Parsed<View> {
    let fields: Vec<_> = text.split(' ').collect();
    let [target, dependency, notified, citation, citer] = fields.as_slice() else {
        return Err("view fields");
    };
    Ok(View {
        target_live: match *target {
            "live" => true,
            "deleted" => false,
            _ => return Err("target status"),
        },
        dependency: presence(dependency)?,
        notified_suspect: boolean(notified)?,
        citation: presence(citation)?,
        citer_suspect: boolean(citer)?,
    })
}

fn boolean(text: &str) -> Parsed<bool> {
    match text {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err("boolean token"),
    }
}

fn presence(text: &str) -> Parsed<bool> {
    match text {
        "present" => Ok(true),
        "absent" => Ok(false),
        _ => Err("presence token"),
    }
}

fn decimal(text: &str) -> Parsed<u8> {
    if (text.starts_with('0') && text.len() != 1) || !text.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err("decimal token");
    }
    text.parse().map_err(|_| "decimal range")
}

fn role_set(text: &str, citers: u8) -> Parsed<Vec<Role>> {
    if text == "-" {
        return Ok(Vec::new());
    }
    let mut roles = Vec::new();
    for token in text.split(' ') {
        let role = match token.as_bytes() {
            b"N" => Role::Notified,
            b"T" => Role::Target,
            [b'C', digit @ b'1'..=b'5'] if *digit - b'0' <= citers => Role::Citer(*digit - b'0'),
            _ => return Err("role token"),
        };
        if roles.last().is_some_and(|last| *last >= role) {
            return Err("role order or duplicate");
        }
        roles.push(role);
    }
    Ok(roles)
}

#[test]
fn fixture_rejects_malformed_input() {
    // Independent grammar sample. These expectations need only be well formed.
    let mut good = String::from("i42-affected-notification-v1\np23 4\n");
    for (arm, count) in [("boundary", 4), ("above", 5)] {
        for record in [
            format!("setup {count}"),
            "parent live absent true absent true".into(),
            "landed live absent true absent true".into(),
            "suspect-changed -".into(),
            "other-changed -".into(),
            "notified N T".into(),
            "reply ok ordinary 7 9".into(),
            "history true -".into(),
        ] {
            good.push_str(&format!("{arm} {record}\n"));
        }
    }
    let parsed = parse(good.as_bytes()).expect("well-formed synthetic expectations");
    assert_eq!(parsed.boundary.notified, [Role::Notified, Role::Target]);
    assert_eq!(parsed.above.hint, Some(9));
    assert!(parsed.above.landed.citer_suspect);

    let rejected = |bytes: &[u8], reason| assert_eq!(parse(bytes).err(), Some(reason));
    rejected(&[b'x'; LIMIT + 1], "byte limit");
    rejected(&good.as_bytes()[..good.len() - 1], "missing final LF");
    rejected(format!("\u{feff}{good}").as_bytes(), "non-ASCII record");
    rejected(format!("{good}surplus\n").as_bytes(), "record count");
    rejected(
        good.replacen("p23 4", &"x".repeat(65), 1).as_bytes(),
        "record width",
    );
    for (valid, invalid, reason) in [
        ("p23 4", "p23 4\r", "non-ASCII record"),
        ("p23 4", "p23 ৪", "non-ASCII record"),
        ("p23 4", "p23  4", "record spacing"),
        ("p23 4", "p23 4 ", "record spacing"),
        ("p23 4", "", "record width"),
        ("boundary parent", "boundary landed", "record order or kind"),
        (
            "boundary notified N T",
            "boundary notified C5",
            "role token",
        ),
        (
            "boundary notified N T",
            "boundary notified N N",
            "role order or duplicate",
        ),
        (
            "boundary notified N T",
            "boundary notified T N",
            "role order or duplicate",
        ),
        (
            "boundary notified N T",
            "boundary notified - T",
            "role token",
        ),
        ("ordinary 7 9", "ordinary 07 9", "decimal token"),
        ("ordinary 7 9", "ordinary 7 256", "decimal range"),
    ] {
        rejected(good.replacen(valid, invalid, 1).as_bytes(), reason);
    }
}

fn store(budget: u8) -> S {
    let mut s = S { st: Store::new() };
    s.ok(
        Cmd::EnvSlots(EnvSlots {
            hold: vec!["claude:s1".into()],
            ..Default::default()
        }),
        Ctx::default(),
    );
    let initialized = s.ok(
        Cmd::Init {
            seed: 42,
            params: vec![format!("store.suspect-budget={budget}")],
            default_branch: None,
            tree: None,
        },
        Ctx::default(),
    );
    let Data::Init(_, _, config) = initialized.data else {
        panic!("expected Init configuration");
    };
    assert_eq!(config["store.suspect-budget"], budget.to_string());
    assert_eq!(s.st.cfg.suspect_budget, u32::from(budget));

    let mut ctx = Ctx {
        agent: Some("orch".into()),
        ..Default::default()
    };
    ctx.env.insert("CLAUDECODE".into(), "1".into());
    ctx.env.insert("CLAUDE_CODE_SESSION_ID".into(), "s1".into());
    s.ok(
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
    s
}

fn view(s: &mut S, at: Option<u64>) -> Snapshot {
    let r = s.ok(
        Cmd::State {
            ref_: at.is_none().then(|| MAIN.into()),
            at,
            parts: None,
        },
        fresh(MAIN),
    );
    let Data::State(snapshot) = r.data else {
        panic!("expected State snapshot");
    };
    assert_eq!(snapshot.ref_.as_deref(), at.is_none().then_some(MAIN));
    if let Some(at) = at {
        assert_eq!(snapshot.commit, Some(at));
    }
    assert_eq!(r.rev, snapshot.commit);
    assert_eq!(snapshot.parts, [true; 3]);
    *snapshot
}

fn named_nodes<'a>(
    snapshot: &'a Snapshot,
    ids: &BTreeMap<Role, Nid>,
) -> BTreeMap<Role, &'a SnapNode> {
    assert_eq!(snapshot.nodes.len(), ids.len(), "exact State node count");
    ids.iter()
        .map(|(&role, id)| {
            let snap = snapshot
                .nodes
                .iter()
                .find(|row| row.id == *id)
                .unwrap_or_else(|| panic!("missing State row for {role:?} with id {id}"));
            let (kind, status) = role.kind_and_status();
            assert_eq!(snap.node.kind, kind, "kind of {role:?}");
            assert_eq!(snap.node.status, status, "status of {role:?}");
            assert_eq!(
                snap.node.text("title"),
                Some(role.title().as_str()),
                "title of {role:?}"
            );
            assert_eq!(snap.node.parent, None, "parent of {role:?}");
            (role, snap)
        })
        .collect()
}

fn ordinary_commit(reply: &Reply, parent: Option<u64>) -> u64 {
    assert_eq!(reply.outcome, Outcome::Ok);
    assert_eq!(reply.branch.as_deref(), Some(MAIN));
    if let Some(parent) = parent {
        assert_eq!(reply.rev, Some(parent));
    }
    let seq = reply.commit.expect("ordinary write commits");
    assert_eq!(reply.rev_new, Some(seq));
    assert!(parent.is_none_or(|parent| seq > parent));
    seq
}

fn edge(kind: &str, dst: Nid) -> EdgeKey {
    EdgeKey {
        kind: kind.into(),
        dst,
        disc: None,
    }
}

fn observe_view(
    label: &str,
    nodes: &BTreeMap<Role, &SnapNode>,
    bindings: &BTreeMap<Role, Uid>,
    expected: &View,
    dependency: &EdgeKey,
    citation: &EdgeKey,
) {
    for (&role, snap) in nodes {
        assert_eq!(snap.node.uid, bindings[&role], "{label} {role:?} UID");
        let live = role != Role::Target || expected.target_live;
        assert_eq!(snap.node.live(), live, "{label} {role:?} content liveness");
        assert_eq!(
            snap.derived.is_some(),
            live,
            "{label} {role:?} derived liveness"
        );
        if let Some(row) = &snap.derived {
            let suspect = match role {
                Role::Target => false,
                Role::Notified => expected.notified_suspect,
                Role::Citer(_) => expected.citer_suspect,
            };
            assert_eq!(row.suspect, suspect, "{label} {role:?} State suspect");
            assert!(!row.gated, "{label} {role:?} State gated");
        }
        let expected_edge = match role {
            Role::Notified if expected.dependency => Some(dependency),
            Role::Citer(_) if expected.citation => Some(citation),
            _ => None,
        };
        // The entire out-edge set also excludes pinning, flags, and unrelated gates edges.
        assert_eq!(
            snap.node.out.len(),
            usize::from(expected_edge.is_some()),
            "{label} {role:?} edges"
        );
        if let Some(expected_edge) = expected_edge {
            assert_eq!(
                snap.node.out.get(expected_edge),
                Some(&EdgeProps::default()),
                "{label} {role:?} edge key and properties"
            );
        }
    }
}

fn without_suspect(row: &Row) -> Row {
    Row {
        suspect: false,
        ..row.clone()
    }
}

fn replay(case: Case, budget: u8) {
    let mut s = store(budget);
    let roles: Vec<_> = [Role::Target, Role::Notified]
        .into_iter()
        .chain((1..=case.citers).map(Role::Citer))
        .collect();
    let creates = roles
        .iter()
        .enumerate()
        .map(|(index, role)| {
            let title = role.title();
            node(
                &format!("v{index}"),
                role.kind_and_status().0,
                &[("title", t(&title))],
            )
        })
        .collect();
    let created = s.ok(tx(creates), fresh(MAIN));
    let create_seq = ordinary_commit(&created, None);
    assert_eq!(created.statements.len(), roles.len());
    let ids: BTreeMap<_, _> = roles
        .iter()
        .copied()
        .zip(&created.statements)
        .enumerate()
        .map(|(index, (role, result))| {
            assert_eq!(result.index, index + 1);
            let [id] = result.targets.as_slice() else {
                panic!("expected one creation target for {role:?}");
            };
            (role, *id)
        })
        .collect();
    assert_eq!(ids.values().collect::<BTreeSet<_>>().len(), roles.len());
    let created_view = view(&mut s, Some(create_seq));
    let bindings: BTreeMap<_, _> = named_nodes(&created_view, &ids)
        .into_iter()
        .map(|(role, snap)| (role, snap.node.uid))
        .collect();
    assert_eq!(
        bindings.values().collect::<BTreeSet<_>>().len(),
        roles.len()
    );

    let target = ids[&Role::Target];
    let notified = ids[&Role::Notified];
    let dependency = edge("depends_on", target);
    let citation = edge("derived_from", target);
    let mut links = vec![pin_link(notified, "depends_on", target, None)];
    links.extend(
        (1..=case.citers).map(|n| pin_link(ids[&Role::Citer(n)], "derived_from", target, None)),
    );
    let setup_reply = s.ok(tx(links), fresh(MAIN));
    let setup = ordinary_commit(&setup_reply, Some(create_seq));
    let main_id = s.st.dag.live(MAIN).expect("ordinary main ref").id;

    let reply = s.ok(tx(vec![delete(target)]), fresh(MAIN));
    let landed = ordinary_commit(&reply, Some(setup));
    let stored_id = id(&s, landed);
    assert_eq!(reply.exit, case.exit, "ordinary delete reply exit");
    assert_eq!(reply.statements.len(), 1);
    assert_eq!(reply.statements[0].index, 1);
    assert!(reply.statements[0].targets.contains(&target));
    assert_eq!(
        view(&mut s, None).commit,
        Some(landed),
        "main tip after delete"
    );

    let parent_view = view(&mut s, Some(setup));
    let landed_view = view(&mut s, Some(landed));
    let before = named_nodes(&parent_view, &ids);
    let after = named_nodes(&landed_view, &ids);
    observe_view(
        "parent",
        &before,
        &bindings,
        &case.parent,
        &dependency,
        &citation,
    );
    observe_view(
        "landed",
        &after,
        &bindings,
        &case.landed,
        &dependency,
        &citation,
    );

    let mut suspect_changed = Vec::new();
    let mut other_changed = Vec::new();
    let mut notifications = Vec::new();
    assert!(
        after[&Role::Target].node.tomb.is_some(),
        "target is a landed tombstone"
    );
    for (&role, before_node) in &before {
        let after_node = after[&role];
        let previous = before_node.derived.as_ref().expect("all parent nodes live");
        assert!(!previous.suspect, "{role:?} starts non-suspect");
        let current = after_node.derived.as_ref();
        if previous.suspect != current.is_some_and(|row| row.suspect) {
            suspect_changed.push(role);
        }
        if Some(without_suspect(previous)) != current.map(without_suspect) {
            other_changed.push(role);
        }
        if before_node.node.out.contains_key(&dependency)
            && !after_node.node.out.contains_key(&dependency)
            && before[&Role::Target].node.live()
            && !after[&Role::Target].node.live()
        {
            notifications.push(role);
        }
        match role {
            Role::Target => assert!(current.is_none(), "target leaves the live predicate rows"),
            Role::Notified => assert_eq!(
                current,
                Some(previous),
                "notified source's entire derived row"
            ),
            Role::Citer(_) => {
                let current = current.expect("citer remains live");
                assert_eq!(
                    before_node.node.out, after_node.node.out,
                    "{role:?} historical edge is unchanged"
                );
                assert_eq!(
                    without_suspect(previous),
                    without_suspect(current),
                    "{role:?} non-suspect fields"
                );
            }
        }
    }
    assert_eq!(
        suspect_changed, case.suspect_changed,
        "observed suspect changes"
    );
    assert_eq!(
        other_changed, case.other_changed,
        "observed non-suspect changes"
    );
    assert_eq!(
        notifications, case.notified,
        "observed qualifying notifications"
    );

    let history = s.ok(
        Cmd::History {
            ref_: Some(MAIN.into()),
            since_seq: setup,
        },
        fresh(MAIN),
    );
    let Data::History(commits, _) = history.data else {
        panic!("expected typed History");
    };
    let [commit] = commits.as_slice() else {
        panic!(
            "expected exactly one History commit after the setup, got {}",
            commits.len()
        );
    };
    assert_eq!(commit.seq, landed);
    assert_eq!(commit.id, stored_id);
    assert_eq!(commit.kind, "ordinary");
    assert_eq!(commit.ref_id, main_id);
    assert_eq!(commit.parents, [setup]);
    assert_eq!(
        commit.affected_complete, case.complete,
        "stored affected completeness"
    );
    let mut expected_affected: Vec<_> = case.affected.iter().map(|role| ids[role]).collect();
    expected_affected.sort_unstable();
    assert_eq!(commit.affected, expected_affected, "stored affected vector");

    let hints: Vec<_> = reply
        .hints
        .iter()
        .filter(|(class, _)| class == "SuspectBudget")
        .collect();
    let hint = match hints.as_slice() {
        [] => None,
        [(_, text)] => {
            assert_eq!(
                text,
                &format!(
                    "suspect changed on {} nodes, above store.suspect-budget ({budget}); affected is incomplete and past views recompute derived state",
                    suspect_changed.len(),
                )
            );
            // F19 §12.3 maps the observed typed class to the documented code.
            Some(131)
        }
        _ => panic!("expected at most one SuspectBudget hint"),
    };
    assert_eq!(hint, case.hint, "reply SuspectBudget presence and F19 code");
}

#[test]
fn ordinary_delete_at_p23_keeps_notification_in_complete_history() {
    let input = fixture();
    replay(input.boundary, input.budget);
}

#[test]
fn ordinary_delete_above_p23_keeps_notification_in_incomplete_history() {
    let input = fixture();
    replay(input.above, input.budget);
}
