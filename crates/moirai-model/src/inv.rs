//! Invariant predicates over one view's state ([F13 §3]; [F13 §1.4]: pure functions over the materialised state),
//! each tagged with its invariant; the write path's deferred validators ([F13 §5]) run them on the candidate, and the
//! model's suites run them on every head.

use crate::api::AllocTable;
use crate::clock::Hlc;
use crate::derived::Index;
use crate::idem::{self, Lookup};
use crate::lq::cast::{BindingId, CEdgeP, CNode, CPath, CStep};
use crate::lq::eval::{V, expr::Row, val::EdgeV, view::Ev};
use crate::schema::{Card, EdgeClass, EdgeItem, Elem, FieldItem, Props, Ty};
use crate::state::{EdgeKey, EdgeProps, Node, State};
use crate::value::{Nid, Uid, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// I1: a `#N` is unique and never reused, and a uid is unique: the allocation is a bijection between the allocated
/// `#N`s (1 … `next_id` − 1, holes excepted) and their uids.
// spec: [F13 §3.1] I1
pub fn i1_ids_unique(a: &AllocTable, next_id: u32) -> Result<(), String> {
    if a.rows.len() != a.uidx.len() {
        return Err("two #N share a uid".into());
    }
    for (n, (u, ..)) in &a.rows {
        if n.0 == 0 || n.0 >= next_id {
            return Err(format!("{n} lies outside 1..next_id"));
        }
        if a.uidx.get(u) != Some(n) || *u == crate::value::Uid::ZERO {
            return Err(format!("{n}'s uid does not map back to it"));
        }
    }
    Ok(())
}

/// I35′: a `#N` is bound to at most one uid over the store's life: every uid a state holds for a `#N` is the
/// allocation's.
// spec: [F13 §3.1] I35′
pub fn i35p_id_binds_one_uid(a: &AllocTable, st: &State) -> Result<(), String> {
    for (n, x) in &st.nodes {
        match a.rows.get(n) {
            Some((u, ..)) if *u == x.uid => {}
            _ => return Err(format!("{n} holds a uid its allocation does not bind")),
        }
    }
    Ok(())
}

/// I2 on a state: every structural edge has live endpoints, except a flagged `blocks` or `gates` edge whose source is a
/// tombstone (FL-004).
// spec: [F13 §3.2] I2
// rule: FL-004
pub fn i2_structural_edges_live(st: &State) -> Result<(), String> {
    for (n, x) in &st.nodes {
        for (k, p) in &x.out {
            let structural = st
                .schema
                .edge(&k.kind)
                .is_some_and(|e| e.class == EdgeClass::Structural);
            if !structural {
                continue;
            }
            let src_ok = x.live() || (p.flagged && (k.kind == "blocks" || k.kind == "gates"));
            let dst_ok = st.live(k.dst).is_some();
            if !(src_ok && dst_ok) {
                return Err(format!("edge:{n}:{}:{} has a dead endpoint", k.kind, k.dst));
            }
        }
        if x.live()
            && let Some(p) = x.parent
            && st.live(p).is_none()
        {
            return Err(format!("{n}'s parent {p} is not live"));
        }
    }
    Ok(())
}

/// The expected state of one original endpoint of a historical edge in a selected view.
#[derive(Clone, Copy, Debug)]
pub enum I3Endpoint<'a> {
    /// A live node of the given kind.
    Live(&'a str),
    /// A tombstone, with its original kind and deletion arguments.
    Tombstone {
        /// The original node kind.
        kind: &'a str,
        /// The deletion reason, if set.
        reason: Option<&'a str>,
        /// The replacement, if set.
        replaced_by: Option<Nid>,
    },
    /// A store-wide allocated id with no row in this view.
    Absent,
}

/// I3: verify an independently expected historical key and its endpoint bindings in the selected view.
/// The matcher must bind the original ids, with DELETED at each tombstone end, and must leave an absent id unbound.
// spec: [F13 §3.2] I3
pub fn i3_historical_edges_resolve(
    ev: &Ev<'_>,
    edge: &EdgeV,
    endpoints: [I3Endpoint<'_>; 2],
) -> Result<(), String> {
    let st = ev.st();
    let def = st
        .schema
        .edge(&edge.kind)
        .filter(|def| def.class == EdgeClass::Historical)
        .ok_or_else(|| format!("{} is not a historical edge kind in this view", edge.kind))?;
    let key = EdgeKey {
        kind: edge.kind.clone(),
        dst: edge.dst,
        disc: edge.disc,
    };
    if !st
        .nodes
        .get(&edge.src)
        .is_some_and(|n| n.out.contains_key(&key))
    {
        return Err(format!(
            "selected view does not retain historical edge {edge:?}"
        ));
    }

    let ids = [edge.src, edge.dst];
    let mut visible = true;
    for (id, expected) in ids.into_iter().zip(endpoints) {
        let observed = st.nodes.get(&id);
        let kind = match expected {
            I3Endpoint::Live(kind) if observed.is_some_and(|n| n.live()) => kind,
            I3Endpoint::Tombstone {
                kind,
                reason,
                replaced_by,
            } if observed.is_some_and(|n| !n.live()) => {
                for (field, value) in [
                    ("deleted_reason", reason.map_or(V::Absent, V::text)),
                    ("replaced_by", replaced_by.map_or(V::Absent, V::Node)),
                ] {
                    if ev.prop(id, field).map_err(|e| e.to_string())? != value {
                        return Err(format!("{id}: wrong {field} in the tombstone view"));
                    }
                }
                kind
            }
            I3Endpoint::Absent if observed.is_none() && ev.store().alloc.rows.contains_key(&id) => {
                visible = false;
                continue;
            }
            _ => return Err(format!("{id}: expected {expected:?} in the selected view")),
        };
        if ev.prop(id, "kind").map_err(|e| e.to_string())? != V::text(kind) {
            return Err(format!("{id}: expected kind {kind} in the selected view"));
        }
    }

    const SRC: BindingId = 0;
    const EDGE: BindingId = 1;
    const DST: BindingId = 2;
    let node = |var, admit_deleted| CNode {
        var: Some(var),
        labels: if admit_deleted {
            vec!["DELETED".into()]
        } else {
            Vec::new()
        },
        props: Vec::new(),
        where_: None,
    };
    let src = node(SRC, !matches!(endpoints[0], I3Endpoint::Live(_)));
    let dst = node(DST, !matches!(endpoints[1], I3Endpoint::Live(_)));
    let hop = CEdgeP {
        var: Some(EDGE),
        dir: 0,
        types: vec![(def.lq_name.clone(), if def.symmetric { 3 } else { 1 })],
        quant: None,
        props: Vec::new(),
        where_: None,
    };
    let mut base = Row::default();
    base.set(SRC, V::Node(edge.src));
    let expected_edge = V::Edge(Box::new(edge.clone()));
    let bindings = |src: &CNode, dst: &CNode| {
        let path = CPath {
            start: src.clone(),
            steps: vec![CStep::Edge(hop.clone(), dst.clone())],
        };
        let mut rows = Vec::new();
        ev.match_paths(&base, &[path], None, &[], &mut rows, false)
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(
            rows.into_iter()
                .filter(|row| row.get(EDGE) == &expected_edge)
                .map(|row| [row.get(SRC).clone(), row.get(DST).clone()])
                .collect::<Vec<_>>(),
        )
    };

    let expected = if visible {
        vec![ids.map(V::Node)]
    } else {
        Vec::new()
    };
    if bindings(&src, &dst)? != expected {
        return Err(format!(
            "{edge:?}: unexpected endpoint bindings in selected view"
        ));
    }
    if !src.labels.is_empty() && !bindings(&node(SRC, false), &dst)?.is_empty() {
        return Err(format!("{edge:?}: source bound without DELETED"));
    }
    if !dst.labels.is_empty() && !bindings(&src, &node(DST, false))?.is_empty() {
        return Err(format!("{edge:?}: destination bound without DELETED"));
    }
    Ok(())
}

/// I-P3: the observed reverse adjacency is exactly the inverse of the forward data in this view.
/// Parent links use their own relation. The ordinary relation follows F09's adjacency triples, so multiple
/// anchors at one source and destination contribute one triple. Retained edges are included as stored.
// spec: [F13 §3.2] I-P3
pub fn ip3_reverse_is_inverse(ix: &Index<'_>) -> Result<(), String> {
    let forward: BTreeSet<_> = ix
        .st
        .nodes
        .iter()
        .flat_map(|(&src, node)| {
            node.out
                .keys()
                .map(move |key| (src, key.kind.as_str(), key.dst))
        })
        .collect();
    let mut reverse = BTreeSet::new();
    for (&dst, entries) in &ix.inn {
        for &(src, key, _) in entries {
            if key.dst != dst {
                return Err(format!(
                    "I-P3 ordinary adjacency: {src} -{}-> {} appears in {dst}'s reverse bucket",
                    key.kind, key.dst
                ));
            }
            reverse.insert((src, key.kind.as_str(), dst));
        }
    }
    if forward != reverse {
        return Err(format!(
            "I-P3 ordinary adjacency: missing {:?}, surplus {:?}",
            forward.difference(&reverse).next(),
            reverse.difference(&forward).next()
        ));
    }

    let parents: BTreeSet<_> = ix
        .st
        .nodes
        .iter()
        .filter(|(_, node)| node.live())
        .filter_map(|(&child, node)| node.parent.map(|parent| (child, parent)))
        .collect();
    let children: BTreeSet<_> = ix
        .children
        .iter()
        .flat_map(|(&parent, children)| children.iter().map(move |&child| (child, parent)))
        .collect();
    if parents != children {
        return Err(format!(
            "I-P3 parent adjacency: missing {:?}, surplus {:?}",
            parents.difference(&children).next(),
            children.difference(&parents).next()
        ));
    }
    Ok(())
}

/// I4: `parent` is a forest of depth ≤ 12.
// spec: [F13 §3.2] I4
pub fn i4_parent_forest(st: &State) -> Result<(), String> {
    for (n, x) in &st.nodes {
        if !x.live() {
            continue;
        }
        let mut cur = x.parent;
        let mut depth = 0;
        while let Some(p) = cur {
            depth += 1;
            if p == *n || depth > 12 {
                return Err(format!("{n}: parent cycle or depth above 12"));
            }
            cur = st.live(p).and_then(|y| y.parent);
        }
    }
    Ok(())
}

/// I5′: the combined precedence graph is acyclic (DFS, [`crate::derived::i5p_cycle_witness`]).
// spec: [F13 §3.2] I5′
pub fn i5p_precedence_acyclic(st: &State) -> Result<(), String> {
    match crate::derived::i5p_cycle_witness(st) {
        None => Ok(()),
        Some((a, k, b)) => Err(format!("{a} {k} {b} lies on a cycle")),
    }
}

/// Whether a node is **active**: live, with a status that is not a side state ([F08 §8.4.6] `max-1-active-per-dst`).
fn active(st: &State, n: Nid) -> bool {
    st.live(n).is_some_and(|x| {
        st.schema
            .value(&x.kind, "status", &x.status)
            .is_some_and(|v| !v.side)
    })
}

/// I6: `supersedes(new, old)` implies `old.status = superseded`, and a target has at most one active superseder.
// spec: [F13 §3.2] I6
pub fn i6_supersedes(st: &State) -> Result<(), String> {
    let mut by_dst: BTreeMap<Nid, Vec<Nid>> = BTreeMap::new();
    for (n, x) in &st.nodes {
        for k in x.out.keys().filter(|k| k.kind == "supersedes") {
            by_dst.entry(k.dst).or_default().push(*n);
            if x.live()
                && let Some(old) = st.live(k.dst)
                && old.status != "superseded"
            {
                return Err(format!(
                    "{n} supersedes {} whose status is {}",
                    k.dst, old.status
                ));
            }
        }
    }
    for (d, srcs) in by_dst {
        if srcs.iter().filter(|s| active(st, **s)).count() > 1 {
            return Err(format!("{d} has more than one active superseder"));
        }
    }
    Ok(())
}

/// The first V07 failure, with edge evidence when I7 can identify a duplicate target.
pub(crate) enum CardinalityFailure {
    MultipleDuplicateTargets { source: Nid, has_self_edge: bool },
    NoncanonicalDuplicateTarget { source: Nid, target: Nid },
    Other(String),
}

impl CardinalityFailure {
    /// The offending edge for the deferred I7 write refusal.
    pub(crate) fn duplicate_witness(&self) -> Option<(Nid, Nid)> {
        match *self {
            Self::NoncanonicalDuplicateTarget { source, target } => Some((source, target)),
            Self::MultipleDuplicateTargets {
                source,
                has_self_edge: true,
            } => Some((source, source)),
            _ => None,
        }
    }
}

impl fmt::Display for CardinalityFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MultipleDuplicateTargets { source, .. } => {
                write!(f, "{source} is a duplicate of more than one node")
            }
            Self::NoncanonicalDuplicateTarget { source, target } => {
                write!(
                    f,
                    "{source} duplicates {target}, which is itself a duplicate"
                )
            }
            Self::Other(detail) => f.write_str(detail),
        }
    }
}

/// I7: the target of `duplicate_of` is canonical (the chain has length 1).
// spec: [F13 §3.2] I7
pub fn i7_duplicate_canonical(st: &State) -> Result<(), String> {
    check_duplicate_canonical(st).map_err(|failure| failure.to_string())
}

fn check_duplicate_canonical(st: &State) -> Result<(), CardinalityFailure> {
    for (n, x) in &st.nodes {
        if !x.live() {
            continue;
        }
        let outs: Vec<Nid> = x
            .out
            .keys()
            .filter(|k| k.kind == "duplicate_of")
            .map(|k| k.dst)
            .collect();
        if outs.len() > 1 {
            return Err(CardinalityFailure::MultipleDuplicateTargets {
                source: *n,
                has_self_edge: outs.contains(n),
            });
        }
        for d in outs {
            if st
                .live(d)
                .is_some_and(|y| y.out.keys().any(|k| k.kind == "duplicate_of"))
            {
                return Err(CardinalityFailure::NoncanonicalDuplicateTarget {
                    source: *n,
                    target: d,
                });
            }
        }
    }
    Ok(())
}

/// V07: the cardinalities other than I6's ([F13 §5]; [F08 §8.4.6] `card`): `duplicate_of` chain length 1 (I7),
/// `max-1-per-src` (`runs_in`), `max-1-active-per-dst` (`answers`).
// spec: [F13 §5] V07
pub fn cardinalities(st: &State) -> Result<(), String> {
    check_cardinalities(st).map_err(|failure| failure.to_string())
}

pub(crate) fn check_cardinalities(st: &State) -> Result<(), CardinalityFailure> {
    check_duplicate_canonical(st)?;
    declared_cardinality(st, CardinalityScope::Live, |n, edge, inbound| {
        let detail = if inbound {
            format!("{n} has more than one active {} in-edge", edge.name)
        } else {
            format!("{n} has more than one {} edge", edge.name)
        };
        Err(CardinalityFailure::Other(detail))
    })
}

pub(crate) fn check_migration_duplicates(st: &State) -> Result<(), CardinalityFailure> {
    check_duplicate_canonical(st)
}

#[derive(Clone, Copy)]
enum CardinalityScope<'a> {
    Live,
    Migration,
    ProjectForest(&'a BTreeSet<&'a str>),
}

// The same V07 observation supplies the ordinary first error and the migration's node witnesses.
fn declared_cardinality<E>(
    st: &State,
    scope: CardinalityScope<'_>,
    mut observe: impl FnMut(Nid, &EdgeItem, bool) -> Result<(), E>,
) -> Result<(), E> {
    let mut per_dst: BTreeMap<(&str, Nid), usize> = BTreeMap::new();
    for (n, x) in &st.nodes {
        if matches!(scope, CardinalityScope::Live) && !x.live() {
            continue;
        }
        let mut per_src: BTreeMap<&str, usize> = BTreeMap::new();
        for (k, p) in &x.out {
            if let CardinalityScope::ProjectForest(names) = scope
                && !names.contains(k.kind.as_str())
            {
                continue;
            }
            let Some(e) = conforming_edge(st, x, k, p) else {
                continue;
            };
            match e.card {
                Card::Max1PerSrc => {
                    let c = per_src.entry(&k.kind).or_default();
                    *c += 1;
                    if *c > 1 {
                        observe(*n, e, false)?;
                    }
                }
                Card::Chain1
                    if !matches!(scope, CardinalityScope::Live) && k.kind != "duplicate_of" =>
                {
                    let c = per_src.entry(&k.kind).or_default();
                    *c += 1;
                    let continuing = st
                        .nodes
                        .get(&k.dst)
                        .is_some_and(|d| d.out.keys().any(|out| out.kind == k.kind));
                    if *c > 1 || continuing {
                        observe(*n, e, false)?;
                    }
                }
                Card::Max1ActivePerDst if k.kind != "supersedes" && active(st, *n) => {
                    let c = per_dst.entry((&k.kind, k.dst)).or_default();
                    *c += 1;
                    if *c > 1 {
                        observe(k.dst, e, true)?;
                    }
                }
                Card::AnchorsMin1
                    if matches!(scope, CardinalityScope::ProjectForest(_))
                        && (k.disc.is_none() || p.anchor.is_none()) =>
                {
                    observe(*n, e, false)?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Whether a stored value is of a field type ([F08 §5.1]): the value's variant is the type's, and a set's elements
/// are of its element type.
pub fn value_fits(ty: Ty, v: &Value) -> bool {
    match (ty, v) {
        (Ty::Bool, Value::Bool(_))
        | (Ty::Int, Value::Int(_))
        | (Ty::Counter, Value::Counter(_))
        | (Ty::F64, Value::F64(_))
        | (Ty::Enum, Value::Enum(_))
        | (Ty::Text | Ty::Sym, Value::Text(_))
        | (Ty::Ref, Value::Ref(_))
        | (Ty::Commit, Value::Commit(_))
        | (Ty::Path, Value::Path(_))
        | (Ty::Oid, Value::Oid(_))
        | (Ty::PathMove, Value::PathMove(_)) => true,
        (Ty::Set(e), Value::Set(items)) => {
            let et = match e {
                Elem::Sym => Ty::Sym,
                Elem::Path => Ty::Path,
                Elem::Int => Ty::Int,
                Elem::PathMove => Ty::PathMove,
            };
            items.iter().all(|x| value_fits(et, x))
        }
        _ => false,
    }
}

/// Describes a stored scalar integer outside its declared inclusive interval.
pub(crate) fn int_range_violation(range: Option<(i64, i64)>, value: &Value) -> Option<String> {
    if let (Some((min, max)), Value::Int(integer)) = (range, value)
        && (*integer < min || *integer > max)
    {
        Some(format!("integer {integer} is outside [{min}, {max}]"))
    } else {
        None
    }
}

/// I11: schema conformance at write time ([F08 §8.6] rules 1, 2's kinds, 4 and 5): a live node's kind, header values
/// and fields conform to the effective schema's types and integer ranges. Required fields are present (the title of a
/// kind whose title is derived is not stored, [F08 §9.2]), a rule with `authority = owner` has an `owner_quote`, and
/// every edge meets its kind's endpoint kinds, `same_kind` and properties.
// spec: [F13 §3.3] I11
pub fn i11_schema_conformance(st: &State) -> Result<(), String> {
    let mut required = BTreeMap::new();
    for (n, x) in &st.nodes {
        check_node(st, *n, x, &mut required, None)?;
    }
    Ok(())
}

/// Finds at most ten distinct owners of deferred I11 violations of the edited view.
pub(crate) fn migration_offenders(st: &State, uid: &dyn Fn(Nid) -> Option<Uid>) -> BTreeSet<Nid> {
    let mut offenders = BTreeSet::new();
    let _ = declared_cardinality(st, CardinalityScope::Migration, |n, _, _| {
        offenders.insert(n);
        if offenders.len() >= 10 {
            Err(())
        } else {
            Ok(())
        }
    });
    let mut required = BTreeMap::new();
    for (n, x) in &st.nodes {
        if offenders.len() >= 10 {
            break;
        }
        if check_node(st, *n, x, &mut required, Some(uid)).is_err() {
            offenders.insert(*n);
        }
    }
    offenders
}

// F08 §3.5 retains historical rows under the source policy, or flagged structural rows.
fn conforming_edge<'a>(
    st: &'a State,
    source: &Node,
    k: &EdgeKey,
    p: &EdgeProps,
) -> Option<&'a EdgeItem> {
    let active = st.schema.edge(&k.kind);
    if active.is_some() || source.live() {
        return active;
    }
    st.schema
        .retained_edge(&k.kind)
        .filter(|e| retains_source_edge(st, k, p, e))
}

fn retains_source_edge(st: &State, k: &EdgeKey, p: &EdgeProps, e: &EdgeItem) -> bool {
    (e.class == EdgeClass::Structural && p.flagged && e.on_src == "repoint-or-flag")
        || (e.class == EdgeClass::Historical
            && (matches!(e.on_src, "retain" | "retain-warn" | "retain-anchors")
                || st.nodes.get(&k.dst).is_some_and(|d| !d.live())))
}

/// A forward project-forest row kept for ordinary diagnostics or graph witnesses.
pub(crate) type ForestRow<'a> = (Nid, &'a EdgeKey);

#[derive(Default)]
pub(crate) struct ProjectForestIssues<'a> {
    /// Ordinary row defects. Merge may still use a row with an endpoint-kind or property defect.
    pub(crate) ordinary: Vec<(ForestRow<'a>, &'static str)>,
    /// Failures of the declaration or its graph, independent of ordinary conformance.
    pub(crate) forest: Vec<ForestFailure<'a>>,
}

pub(crate) struct ForestFailure<'a> {
    pub(crate) declaration: &'a EdgeItem,
    detail: &'static str,
    /// The supporting forward rows. An empty set attributes the failure to the declaration.
    pub(crate) rows: Vec<ForestRow<'a>>,
}

impl ForestFailure<'_> {
    pub(crate) fn detail(&self) -> &'static str {
        self.detail
    }
}

impl ProjectForestIssues<'_> {
    pub(crate) fn ordinary_issue(&self) -> Option<String> {
        self.ordinary
            .first()
            .map(|&((src, key), detail)| format!("edge:{src}:{}:{} {detail}", key.kind, key.dst))
    }

    pub(crate) fn has_forest_failure(&self) -> bool {
        !self.forest.is_empty()
    }

    pub(crate) fn witnesses(&self) -> impl Iterator<Item = Nid> + '_ {
        self.forest
            .iter()
            .flat_map(|failure| failure.rows.iter().map(|(src, _)| *src))
    }

    fn forest_detail(&self) -> Option<String> {
        let failure = self.forest.first()?;
        let name = &failure.declaration.name;
        let detail = failure.detail;
        Some(match failure.rows.first() {
            Some((src, key)) => format!("edge:{src}:{name}:{} {detail}", key.dst),
            None => format!("project forest {name} {detail}"),
        })
    }
}

/// Observes only forward rows under held project forest declarations ([F08 §§8.4.6, 8.6]).
pub(crate) fn project_forest_issues(st: &State) -> ProjectForestIssues<'_> {
    collect_project_forest_issues(st, ForestRows::Conforming)
}

/// Ordinary merge V09 keeps eligible rows in the graph despite independent local defects.
pub(crate) fn merge_project_forest_issues(st: &State) -> ProjectForestIssues<'_> {
    collect_project_forest_issues(st, ForestRows::Eligible)
}

enum ForestRows {
    Conforming,
    Eligible,
}

fn collect_project_forest_issues(st: &State, scope: ForestRows) -> ProjectForestIssues<'_> {
    let mut issues = ProjectForestIssues::default();
    let mut kinds: BTreeMap<_, _> = st
        .schema
        .project_forests()
        .map(|edge| (edge.name.as_str(), (edge, Vec::new())))
        .collect();
    if kinds.is_empty() {
        return issues;
    }
    for (&src, node) in &st.nodes {
        for (key, props) in &node.out {
            if let Some((kind, rows)) = kinds.get_mut(key.kind.as_str()) {
                let row = (src, key);
                let dst = match eligible_forest_destination(st, node, row, props, kind) {
                    Ok(dst) => dst,
                    Err(detail) => {
                        issues.ordinary.push((row, detail));
                        continue;
                    }
                };
                if let Some(detail) = project_forest_local_issue(node, dst, props, kind) {
                    issues.ordinary.push((row, detail));
                    if matches!(scope, ForestRows::Conforming) {
                        continue;
                    }
                }
                rows.push(row);
            }
        }
    }
    for (_, (kind, rows)) in kinds {
        if !kind.valid_forest_qualifiers() {
            if !kind.retired || !rows.is_empty() {
                issues.forest.push(ForestFailure {
                    declaration: kind,
                    detail: "requires directed edges and a positive depth bound",
                    rows,
                });
            }
        } else if !rows.is_empty() {
            check_forest_graph(kind, rows, &mut issues.forest);
        }
    }
    issues
}

/// The destination of an admitted forward forest row, before independent local conformance checks.
pub(crate) fn eligible_forest_destination<'a>(
    st: &'a State,
    source: &Node,
    (src, key): ForestRow<'_>,
    props: &EdgeProps,
    kind: &EdgeItem,
) -> Result<&'a Node, &'static str> {
    let dst = st
        .nodes
        .get(&key.dst)
        .ok_or("has no destination in the written view")?;
    if conforming_edge(st, source, key, props).is_none()
        || !source.live() && !retains_source_edge(st, key, props, kind)
        || !dst.live() && (kind.class != EdgeClass::Historical || kind.on_dst != "tombstone")
    {
        return Err("is ineligible for retention");
    }
    if key.dst == src || key.disc.is_some() || kind.symmetric && dst.uid < source.uid {
        return Err("has an invalid project edge key");
    }
    Ok(dst)
}

fn project_forest_local_issue(
    source: &Node,
    dst: &Node,
    props: &EdgeProps,
    kind: &EdgeItem,
) -> Option<&'static str> {
    if (props.flagged && kind.props != Props::Flagged)
        || (props.pinned.is_some() && kind.props != Props::Pinned)
        || props.anchor.is_some()
    {
        return Some("carries a property its kind does not admit");
    }
    if !kind.src.allows(&source.kind)
        || !kind.dst.allows(&dst.kind)
        || kind.same_kind && source.kind != dst.kind
    {
        return Some("does not join permitted endpoint kinds");
    }
    None
}

fn check_forest_graph<'a>(
    declaration: &'a EdgeItem,
    rows: Vec<ForestRow<'a>>,
    failures: &mut Vec<ForestFailure<'a>>,
) {
    // Eligibility admitted one key per child/parent pair. The reverse map is only for traversal.
    let mut outgoing: BTreeMap<Nid, Vec<&EdgeKey>> = BTreeMap::new();
    let mut incoming: BTreeMap<Nid, Vec<Nid>> = BTreeMap::new();
    for (child, key) in rows {
        outgoing.entry(child).or_default().push(key);
        incoming.entry(key.dst).or_default().push(child);
    }
    let mut report = |detail, rows: Vec<_>| {
        if !rows.is_empty() {
            failures.push(ForestFailure {
                declaration,
                detail,
                rows,
            });
        }
    };

    report(
        "gives its child more than one parent",
        outgoing
            .iter()
            .filter(|(_, parents)| parents.len() > 1)
            .flat_map(|(&child, parents)| parents.iter().map(move |&key| (child, key)))
            .collect(),
    );

    // A reverse walk from each root reaches only children with a unique, rooted parent walk.
    // It stops at branching children and never enters a cycle.
    let mut rooted: Vec<_> = incoming
        .keys()
        .filter(|n| !outgoing.contains_key(n))
        .map(|&n| (n, 0_usize))
        .collect();
    let mut deep = Vec::new();
    let mut rooted_children = 0;
    while let Some((parent, depth)) = rooted.pop() {
        if let Some(children) = incoming.get(&parent) {
            for &child in children {
                if let [key] = outgoing[&child].as_slice() {
                    let hops = depth + 1;
                    if hops > usize::from(declaration.max_depth) {
                        deep.push((child, *key));
                    }
                    rooted_children += 1;
                    rooted.push((child, hops));
                }
            }
        }
    }
    report("gives its child more ancestors than the forest bound", deep);
    if rooted_children == outgoing.len() {
        return;
    }

    // Every edge within a nontrivial strongly connected component lies on a cycle.
    // A branching child can participate, so follow all eligible parents in both passes.
    report(
        "lies on a directed cycle",
        cyclic_forest_rows(&outgoing, &incoming),
    );
}

fn cyclic_forest_rows<'a>(
    outgoing: &BTreeMap<Nid, Vec<&'a EdgeKey>>,
    incoming: &BTreeMap<Nid, Vec<Nid>>,
) -> Vec<ForestRow<'a>> {
    let mut order = Vec::new();
    let mut seen = BTreeSet::new();
    for &start in outgoing.keys() {
        let mut walk = vec![(start, false)];
        while let Some((node, finished)) = walk.pop() {
            if finished {
                order.push(node);
            } else if seen.insert(node) {
                walk.push((node, true));
                if let Some(parents) = outgoing.get(&node) {
                    walk.extend(parents.iter().map(|key| (key.dst, false)));
                }
            }
        }
    }

    let mut cycles = Vec::new();
    seen.clear();
    for start in order.into_iter().rev() {
        let mut walk = vec![start];
        let mut component = BTreeSet::new();
        while let Some(node) = walk.pop() {
            if seen.insert(node) {
                component.insert(node);
                if let Some(children) = incoming.get(&node) {
                    walk.extend(children);
                }
            }
        }
        if component.len() > 1 {
            for &child in &component {
                cycles.extend(
                    outgoing[&child]
                        .iter()
                        .filter(|key| component.contains(&key.dst))
                        .map(|&key| (child, key)),
                );
            }
        }
    }
    cycles
}

/// The scoped ordinary I11 check used by the direct Schema and non-staged data paths.
pub(crate) fn project_forest_conformance(st: &State) -> Result<(), String> {
    let issues = project_forest_issues(st);
    if let Some(detail) = issues.ordinary_issue() {
        return Err(detail);
    }
    let names = st
        .schema
        .project_forests()
        .map(|edge| edge.name.as_str())
        .collect::<BTreeSet<_>>();
    if !names.is_empty() {
        declared_cardinality(st, CardinalityScope::ProjectForest(&names), |n, edge, _| {
            Err(format!(
                "{n}: {} violates its declared cardinality",
                edge.name
            ))
        })?;
    }
    if let Some(detail) = issues.forest_detail() {
        return Err(detail);
    }
    Ok(())
}

pub(crate) fn text_constraint(f: &FieldItem, value: &Value) -> Option<String> {
    crate::tx::stored_text_constraint(f, value)
        .err()
        .map(|e| e.detail)
}

fn check_node<'a>(
    st: &'a State,
    n: Nid,
    x: &'a Node,
    required: &mut BTreeMap<&'a str, Vec<String>>,
    migration_uids: Option<&dyn Fn(Nid) -> Option<Uid>>,
) -> Result<(), String> {
    let migration = migration_uids.is_some();
    let s = &st.schema;
    if x.live() {
        let Some(k) = s.kind(&x.kind) else {
            return Err(format!("{n}: kind {} is not in the schema", x.kind));
        };
        if s.value(&x.kind, "status", &x.status).is_none() {
            return Err(format!("{n}: {} is not a status of {}", x.status, x.kind));
        }
        if migration && s.value(&x.kind, "resolution", &x.resolution).is_none() {
            return Err(format!(
                "{n}: {} is not a resolution of {}",
                x.resolution, x.kind
            ));
        }
        for (f, v) in &x.fields {
            let Some(fi) = s.field(&x.kind, f) else {
                return Err(format!("{n}: {} has no field {f}", x.kind));
            };
            if !value_fits(fi.ty, v) {
                return Err(format!("{n}: {}.{f} holds a value of another type", x.kind));
            }
            if let Some(detail) = int_range_violation(fi.range, v) {
                return Err(format!("{n}: {}.{f} holds {detail}", x.kind));
            }
            if let Value::Enum(name) = v
                && s.value(&x.kind, f, name).is_none_or(|e| e.retired)
            {
                return Err(format!("{n}: {name} is not a value of {}.{f}", x.kind));
            }
            if migration {
                if fi.default.as_ref() == Some(v) {
                    return Err(format!("{n}: {}.{f} stores its default", x.kind));
                }
                if let Some(detail) = text_constraint(fi, v) {
                    return Err(format!("{n}: {detail}"));
                }
            }
        }
        let req = required.entry(x.kind.as_str()).or_insert_with(|| {
            s.fields_of(&x.kind)
                .into_iter()
                .filter(|fi| {
                    !fi.optional
                        && fi.default.is_none()
                        && fi.name != "status"
                        && !(fi.name == "title" && k.title_derived)
                        && !(fi.name == "root" && x.kind == "area")
                })
                .map(|fi| fi.name.clone())
                .collect()
        });
        if let Some(f) = req.iter().find(|f| !x.fields.contains_key(*f)) {
            return Err(format!("{n}: the required field {f} is absent"));
        }
        if x.kind == "rule"
            && matches!(x.fields.get("authority"), Some(Value::Enum(a)) if a == "owner")
            && !x.fields.contains_key("owner_quote")
        {
            return Err(format!(
                "{n}: a rule with authority owner needs owner_quote"
            ));
        }
    }
    for (k, p) in &x.out {
        let Some(e) = conforming_edge(st, x, k, p) else {
            return Err(format!("{n}: edge kind {} is not in the schema", k.kind));
        };
        if let Some(d) = st.nodes.get(&k.dst)
            && (migration || !x.live() || d.live() || e.class != EdgeClass::Historical)
        {
            if !e.dst.allows(&d.kind) || !e.src.allows(&x.kind) {
                return Err(format!(
                    "edge:{n}:{}:{} joins {} to {}",
                    k.kind, k.dst, x.kind, d.kind
                ));
            }
            if e.same_kind && x.kind != d.kind {
                return Err(format!("edge:{n}:{}:{} joins two kinds", k.kind, k.dst));
            }
        }
        if e.symmetric
            && migration_uids
                .and_then(|uid| uid(k.dst))
                .is_some_and(|dst| dst < x.uid)
        {
            return Err(format!(
                "edge:{n}:{}:{} has noncanonical orientation",
                k.kind, k.dst
            ));
        }
        if (p.flagged && e.props != Props::Flagged)
            || (p.pinned.is_some() && e.props != Props::Pinned)
            || (migration
                && ((k.disc.is_some() || p.anchor.is_some()) && e.props != Props::Anchor
                    || e.card == Card::AnchorsMin1 && (k.disc.is_none() || p.anchor.is_none())))
        {
            return Err(format!(
                "edge:{n}:{}:{} carries a property its kind does not admit",
                k.kind, k.dst
            ));
        }
    }
    Ok(())
}

/// I12 at one head: I2, I4, I5′, I6, I7, I8 and I11 hold ([F13 §3.3]).
// spec: [F13 §3.3] I12
pub fn i12_heads_valid(st: &State) -> Result<(), String> {
    i2_structural_edges_live(st)?;
    i4_parent_forest(st)?;
    i5p_precedence_acyclic(st)?;
    i6_supersedes(st)?;
    cardinalities(st)?;
    crate::status::i8_status_machine(st)?;
    i11_schema_conformance(st)
}

/// I42′: a commit's stored `affected` list names every node whose value of some `P_F15` predicate changed
/// between its first parent's state and its own state (`D(c)`, §6.3), and `affected_complete` is `0` only
/// when the `suspect` membership changes `|S(c)|` exceed `store.suspect-budget`; otherwise it is `1`.
/// The stored `affected` is compared as a set (stored order is [F06]'s concern); every node required by the
/// from-scratch recomputation must be named, and extra names a legal `notified` node adds are allowed.
// spec: [F13 §3.6] I42′
pub fn i42p_affected(
    affected: &[Nid],
    affected_complete: bool,
    parent: &State,
    child: &State,
    budget: u32,
) -> Result<(), String> {
    let (expected, complete) = crate::derived::affected_with_budget(parent, child, budget);
    if affected_complete != complete {
        return Err(format!(
            "affected_complete is {affected_complete}, but the recomputation under budget {budget} is complete={complete}"
        ));
    }
    let named: BTreeSet<Nid> = affected.iter().copied().collect();
    let missing: Vec<Nid> = expected
        .into_iter()
        .filter(|n| !named.contains(n))
        .collect();
    if !missing.is_empty() {
        let names: Vec<String> = missing.iter().map(|n| n.to_string()).collect();
        return Err(format!(
            "affected misses {} changed node(s): {}",
            missing.len(),
            names.join(", ")
        ));
    }
    Ok(())
}

/// I14′: an idempotency key is bound to the payload hash and the branch of the entry it hits. A hit with a
/// different payload is E408 at exit 9; a hit on another branch is E408 at exit 9 unless the caller's branch has
/// absorbed the entry's `(ref_id, ref_seq)`, in which case the recorded result is replayed. A hit outside the
/// entry's window ([F17 §11.1]: the retention, or for a default key the default window within it) is not a hit.
/// The decision is the one `idem::Table::lookup` computes; this predicate checks it against the stored entry and
/// does not derive keys ([API §7.2] stays in `idem::default_key` and the write path).
// spec: [F13 §3.4] I14′
#[allow(clippy::too_many_arguments)]
pub fn i14p_key_binding(
    table: &idem::Table,
    key: &[u8; 16],
    payload: &[u8; 16],
    ref_id: Option<u32>,
    wall_ms: i64,
    hlc: &Hlc,
    windows: idem::Windows,
    absorbed: &dyn Fn(u32, u64) -> bool,
) -> Result<(), String> {
    let live = table
        .entries
        .get(key)
        .filter(|e| hlc.within(wall_ms, e.append_hlc, windows.of(e)));
    let decision = table.lookup(key, payload, ref_id, wall_ms, hlc, windows, absorbed);
    let Some(e) = live else {
        return match &decision {
            Lookup::Execute => Ok(()),
            _ => Err(
                "I14′: the lookup did not execute although no live entry exists at the key".into(),
            ),
        };
    };
    let same_branch = ref_id == Some(e.ref_id);
    let absorbed_hit = e.commit.is_some_and(|(_, rs)| absorbed(e.ref_id, rs));
    let bound_replay = &e.payload == payload && (same_branch || absorbed_hit);
    match &decision {
        Lookup::Replay(hit) if bound_replay && hit.as_ref() == e => Ok(()),
        Lookup::Replay(_) => {
            Err("I14′: a replay does not bind the key to the request's payload and branch".into())
        }
        Lookup::Mismatch(r) if !bound_replay && r.code == "E408" && r.exit == 9 => Ok(()),
        Lookup::Mismatch(r) if !bound_replay => Err(format!(
            "I14′: a binding mismatch refused with {} at exit {}, not E408 at exit 9",
            r.code, r.exit
        )),
        Lookup::Mismatch(_) => {
            Err("I14′: a hit bound to the request's payload and branch was refused".into())
        }
        Lookup::Execute => {
            Err("I14′: the lookup executed although a live entry exists at the key".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::Schema;
    use crate::state::{Creator, EdgeKey, EdgeProps, Node};
    use crate::value::Uid;

    fn node(n: u8, kind: &str, title: Option<&str>) -> Node {
        let s = Schema::default();
        let mut x = Node::new(Uid([n; 16]), kind, &s, Creator::default());
        if let Some(t) = title {
            x.set_field(&s, "title", Some(Value::Text(t.into())));
        }
        x
    }

    #[test]
    fn i11_checks_required_fields_and_value_types() {
        let mut st = State::default();
        st.nodes.insert(Nid(1), node(1, "task", Some("a")));
        assert!(i11_schema_conformance(&st).is_ok());
        // An artifact's title is derived, not stored ([F08 §9.2]); its other required fields still bind.
        let mut a = node(2, "artifact", None);
        for (f, v) in [
            ("root", Value::Text("project".into())),
            (
                "origin_path",
                Value::Path(crate::value::PathVal {
                    root: "project".into(),
                    text: "a.rs".into(),
                }),
            ),
            (
                "path",
                Value::Path(crate::value::PathVal {
                    root: "project".into(),
                    text: "a.rs".into(),
                }),
            ),
        ] {
            a.fields.insert(f.into(), v);
        }
        st.nodes.insert(Nid(2), a);
        assert!(
            i11_schema_conformance(&st).is_ok(),
            "{:?}",
            i11_schema_conformance(&st)
        );
        // A task without a title fails.
        st.nodes.insert(Nid(3), node(3, "task", None));
        assert!(i11_schema_conformance(&st).unwrap_err().contains("title"));
        st.nodes.remove(&Nid(3));
        // A value of another type fails.
        st.nodes
            .get_mut(&Nid(1))
            .unwrap()
            .fields
            .insert("estimate".into(), Value::Text("3".into()));
        assert!(
            i11_schema_conformance(&st)
                .unwrap_err()
                .contains("another type")
        );
        assert!(value_fits(
            Ty::Set(Elem::Sym),
            &Value::Set(vec![Value::Text("x".into())])
        ));
        assert!(!value_fits(
            Ty::Set(Elem::Int),
            &Value::Set(vec![Value::Text("x".into())])
        ));
    }

    #[test]
    fn structural_edges_need_live_ends_and_the_forest_its_depth() {
        let mut st = State::default();
        for n in 1..=14u8 {
            let mut x = node(n, "task", Some("t"));
            if n > 1 {
                x.parent = Some(Nid(u32::from(n) - 1));
            }
            st.nodes.insert(Nid(u32::from(n)), x);
        }
        assert!(i4_parent_forest(&st).is_err(), "depth 13");
        st.nodes.get_mut(&Nid(14)).unwrap().parent = None;
        assert!(i4_parent_forest(&st).is_ok());
        st.nodes.get_mut(&Nid(1)).unwrap().out.insert(
            EdgeKey {
                kind: "blocks".into(),
                dst: Nid(99),
                disc: None,
            },
            EdgeProps::default(),
        );
        assert!(i2_structural_edges_live(&st).is_err());
    }
}
