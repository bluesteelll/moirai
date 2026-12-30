//! The typed three-way merge of the reference model ([F12 §7]; [RULES/merge-table]; [RULES/link-merge-rules];
//! [60 §4.2] "Merge / sync"): three materialised states — the base b, ours o (dst) and theirs t (src) — and every key
//! decided by the rule tables read as data, first matching row wins ([RULES/merge-table] §2). The procedure is
//! [RULES/merge-table] §10: the re-key (RK rows) on the side that holds a file node the other side ended, then every
//! existence key, then every other key, the hierarchy keys by RS-007's three-way rule with its cycle repair
//! ([`threeway`]), then the validators of [F13 §5] in their order ([`crate::mvalid`]) unless the merge is a virtual one
//! (VM-3). The typed part
//! ([`typed`]) and the validators ([`Pending::validate`]) are two steps, so that `merge --continue` can overlay the
//! staged resolutions on the recomputed candidate between them ([F12 §9.4] steps 1–3). The three input states are
//! borrowed; only the side the re-key rewrites is copied.
//!
//! Values are compared by their canonical encodings ([F07 §7.3]; [F12 §7.3]): the model's key values are read in
//! canonical form ([`cval`]) — a tombstone holds only its existence, its title and its retained out-edges, a derived title
//! is no key — and two values are equal when their canonical bytes are.

use crate::api::{Data, Outcome, Reply};
use crate::canon;
use crate::dag::{Dag, Ref, RefKind, check_branch_name};
use crate::rules::{Row, rules};
use crate::schema::{Schema, Shape, UidDerivation};
use crate::state::{Aspect, Conflict, EdgeKey, Image, KState, KVal, Key, Node, Side, State};
use crate::text3;
use crate::value::{Nid, PathMove, PathVal, Uid, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// The three-way operation a merge realises ([RULES/merge-table] `derived-merges`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    /// DM-001: `merge SRC --into DST`.
    Merge,
    /// DM-002: `sync`, a merge of `main` into the lane.
    Sync,
    /// DM-004, DM-005: `revert`.
    Revert,
    /// DM-003: `cherry-pick`.
    CherryPick,
    /// DM-009: a merge inside the recursive virtual base.
    Virtual,
}

/// The origin of a hierarchy value: the canonical `hlc` and the id of the commit that produced it (RS-007; [F12 §7.4];
/// [AR §11] OQ-A-13 13.4 (a)).
pub type MoveKey = (u64, [u8; 32]);

/// A structural violation ([F12 §7.9]; [F19 §12.2]), recorded as one `Violation` op of a staged commit.
#[derive(Clone, PartialEq, Debug)]
pub struct Violation {
    /// The class name.
    pub class: &'static str,
    /// Its code ([F19 §12.2]).
    pub code: u8,
    /// The key ([F12 §7.9]); `None` for `-`.
    pub key: Option<Key>,
    /// `description`.
    pub description: String,
    /// `suggested`.
    pub suggested: String,
}

/// A hint ([F19 §12.3]): a log line, never stored.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Hint {
    /// The class name.
    pub class: &'static str,
    /// The text after `hint[<name>]: `.
    pub text: String,
}

/// The code of a structural class ([F19 §12.2]).
pub fn violation_code(class: &str) -> u8 {
    match class {
        "HierarchyCycle" => 64,
        "Cycle" => 65,
        "DanglingEdge" => 66,
        "DepthExceeded" => 67,
        "Cardinality" => 68,
        "SchemaConflict" => 69,
        "QueryInvalid" => 70,
        "QueryCycle" => 71,
        "PlanMask" => 72,
        "RemovedTextNotInBase" => 73,
        "IdCollision" => 74,
        "ImageParse" => 75,
        "NotFound" => 76,
        "TombstoneRemoved" => 77,
        other => panic!("{other} is not a structural class"),
    }
}

/// The `#N`s a merge gives uids new to the store — a re-keyed file node's uid′ ([RULES/link-merge-rules] RK-008) — kept
/// from the top of the id space down until the landing renumbers them in ascending uid order ([API §9.6] item 2).
#[derive(Clone, Debug, Default)]
pub struct Fresh {
    /// uid → provisional `#N`.
    pub by_uid: BTreeMap<Uid, Nid>,
    /// provisional `#N` → uid.
    pub uid: BTreeMap<Nid, Uid>,
}

impl Fresh {
    /// The provisional `#N` of a new uid.
    pub fn nid(&mut self, u: Uid) -> Nid {
        if let Some(n) = self.by_uid.get(&u) {
            return *n;
        }
        let n = Nid(u32::MAX - self.by_uid.len() as u32);
        self.by_uid.insert(u, n);
        self.uid.insert(n, u);
        n
    }
}

/// Everything a merge reads besides its three states ([F12 §7.1]).
pub struct Ctx<'a> {
    /// The operation.
    pub op: Op,
    /// dst is the ref `main` (never inside a virtual merge, VB-007).
    pub dst_main: bool,
    /// dst is a `plan/*` ref (V12).
    pub dst_plan: bool,
    /// Explicit `--policy` (`delete-wins` or `resurrect`, AP-004, AP-005). In ordinary artifact LM-010 it takes
    /// priority over the destination policy, including automatic sides (R-1061).
    pub policy: Option<&'a str>,
    /// Destination `merge.policy.<kind>` values (AP-001 to AP-005).
    pub auto: &'a BTreeMap<String, String>,
    /// The store's uid of a `#N` (a node none of the three states holds: a tombstone reference).
    pub uid: &'a dyn Fn(Nid) -> Uid,
    /// The store's `#N` of a uid it knows (`UIDX`).
    pub nid: &'a dyn Fn(Uid) -> Option<Nid>,
    /// The origin of a side's hierarchy value (side 1: dst, 2: src), when the caller knows the sides' histories: the
    /// (hlc, commit id) of the commit that produced the value ([`crate::dag::Dag::origin`]), which RS-007 reads for
    /// every key it decides; `None` for a merge with no history (a hand-built one, a fixture), where every origin is
    /// (0, 0).
    pub origin: Option<Origin<'a>>,
    /// The merge's effective `strict` (`--strict` or `merge.strict`, [RULES/policy-keys] KF-031): a merge's, a `sync`'s,
    /// a step-0 sync's, or the staged group's of a `merge --continue`; `false` for a revert and a cherry-pick (which
    /// record no strict group) and a virtual merge (VB-019). RS-007 reads it (13.3 (b)); the landing takes it from its
    /// caller ([`land_or_stage`]).
    pub strict: bool,
    /// The store's set of dropped bodies, by body hash ([F06 §8.1] DB-1), which a merge reads and only the text rule
    /// reads ([RULES/merge-table] PR-016, CS-011); empty until a command fills it, and no model command does before
    /// `BodyDrop`. A virtual merge reads the same set ([F12 §5.6]).
    pub dropped: &'a BTreeSet<[u8; 16]>,
}

/// An empty dropped set ([`Ctx::dropped`]): the input of a merge whose store has dropped no body, a hand-built merge's
/// and a fixture's.
pub static NO_DROPPED: BTreeSet<[u8; 16]> = BTreeSet::new();

/// The origin of a side's hierarchy value of a node ([`Ctx::origin`]): side 1 is dst, 2 is src; the flag says whether
/// the node is live on the side (a flat value reads `None` for `absent` and for a live root with no order).
pub type Origin<'a> = &'a dyn Fn(usize, Nid, bool, &Option<KVal>) -> MoveKey;

/// A merge's result: the candidate state and what it records ([RULES/merge-table] PR-009 to PR-011).
#[derive(Clone, Debug)]
pub struct Merged {
    /// The candidate state on dst's view.
    pub st: State,
    /// The value conflicts landed, (key, class), in emission order ([F13 §5] VO-2).
    pub conflicts: Vec<(Key, String)>,
    /// The structural violations, in emission order.
    pub violations: Vec<Violation>,
    /// The hints.
    pub hints: Vec<Hint>,
    /// The row of the tables that decided each key the three states do not agree on (the fixtures' `merge-rows`).
    pub rows: BTreeMap<Key, String>,
}

/// Whether a field of a node is a canonical key ([F07 §6.2]).
fn hashed(schema: &Schema, x: &Node, f: &str) -> bool {
    if f == "title" && x.live() && schema.kind(&x.kind).is_some_and(|k| k.title_derived) {
        return false;
    }
    !schema
        .field(&x.kind, f)
        .is_some_and(|fi| fi.class == "none" || fi.class == "derived")
}

/// A key's value in canonical form on a state ([F07 §6.3]–§6.5): a tombstone holds its existence, its title and its
/// retained out-edges only; a derived title and a field of merge class `none` or `derived` hold nothing.
pub fn cval(st: &State, n: Nid, a: &Aspect) -> KState {
    let Some(x) = st.nodes.get(&n) else {
        return KState::ABSENT;
    };
    if let Some(c) = x.conflicts.get(a) {
        return KState::Conflict(Box::new(c.clone()));
    }
    let plain = || KState::Plain(x.get(&st.schema, a));
    match a {
        Aspect::Existence => plain(),
        _ if !x.live() => match a {
            Aspect::Field(f) if f == "title" => plain(),
            Aspect::Edge(_) => plain(),
            _ => KState::ABSENT,
        },
        Aspect::Field(f) | Aspect::Counter(f) if !hashed(&st.schema, x, f) => KState::ABSENT,
        // A value equal to the field's default in this state's schema is absent ([F07 §6.3]), also when it was written
        // under an older default.
        Aspect::Field(f)
            if x.fields
                .get(f)
                .is_some_and(|v| st.schema.default_of(&x.kind, f).as_ref() == Some(v)) =>
        {
            KState::ABSENT
        }
        _ => plain(),
    }
}

/// The canonical keys of a node other than its existence ([F07 §6.1]).
pub fn aspects(st: &State, n: Nid) -> BTreeSet<Aspect> {
    let mut s = BTreeSet::new();
    let Some(x) = st.nodes.get(&n) else { return s };
    if x.live() {
        for a in x.aspects(x.kind == "artifact") {
            match &a {
                Aspect::Field(f) | Aspect::Counter(f) if !hashed(&st.schema, x, f) => {}
                _ => {
                    s.insert(a);
                }
            }
        }
    } else {
        if x.fields.contains_key("title") {
            s.insert(Aspect::Field("title".into()));
        }
        for k in x.out.keys() {
            s.insert(Aspect::Edge(k.clone()));
        }
    }
    s.extend(x.conflicts.keys().cloned());
    s.remove(&Aspect::Existence);
    s
}

/// The provisional value of a key state ([F12 §6.3]): a plain value itself; of a conflict value, the side `prov` names
/// on an existence key and otherwise `ours`, or `theirs` when `ours` is absent. `flat` of [F12 §6.4].
pub fn flat(v: &KState) -> Option<KVal> {
    match v {
        KState::Plain(p) => p.clone(),
        KState::Conflict(c) => match (c.prov, &c.ours, &c.theirs) {
            (Some(Side::Theirs), _, t) => t.clone(),
            (Some(Side::Ours), o, _) => o.clone(),
            (None, None, t) => t.clone(),
            (None, o, _) => o.clone(),
        },
    }
}

/// The node image that goes with [`flat`]'s value of an existence key state.
fn flat_image(v: &KState, own: Option<Image>) -> Option<Image> {
    match v {
        KState::Plain(_) => own,
        KState::Conflict(c) => match (c.prov, &c.ours) {
            (Some(Side::Theirs), _) | (None, None) => c.images[2].clone(),
            _ => c.images[1].clone(),
        },
    }
}

fn is_live(v: &Option<KVal>) -> bool {
    matches!(v, Some(KVal::Live(_)))
}

fn is_deleted(v: &Option<KVal>) -> bool {
    matches!(v, Some(KVal::Deleted { .. }))
}

pub use crate::r4::uid::{uid_file, uid_root};

/// The disposition of a row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Disp {
    Clean,
    Value,
    Structural,
    Hint,
    None,
}

fn disp(r: &Row) -> Disp {
    match r.tok("disposition") {
        "clean" => Disp::Clean,
        "value" => Disp::Value,
        "structural" => Disp::Structural,
        "hint" => Disp::Hint,
        "none" => Disp::None,
        "gap" => panic!("SpecGap({})", r.id),
        o => panic!("disposition {o} of {} has no implementation", r.id),
    }
}

/// The rows of a merge class in table order: [RULES/merge-table] `merge-rules`, or [RULES/link-merge-rules]
/// `link-merge-rules` for the R4 classes.
fn class_rows(class: &str) -> Vec<&'static Row> {
    let r = rules();
    let file = r
        .table("merge-classes")
        .rows
        .iter()
        .find(|x| x.tok("class") == class)
        .unwrap_or_else(|| panic!("merge class {class} is not in merge-classes"))
        .tok("rules_file");
    let table = if file == "link-merge-rules" {
        "link-merge-rules"
    } else {
        "merge-rules"
    };
    r.table(table)
        .rows
        .iter()
        .filter(|x| x.tok("class") == class)
        .collect()
}

/// Which state a node of a fixed uid is copied from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum From {
    Base,
    Ours,
    Theirs,
}

/// How a uid's keys are decided after its existence key ([RULES/merge-table] PR-007; [F12 §6.3] "The node's other
/// keys").
#[derive(Clone, Debug)]
enum Mode {
    /// The node is absent from the result.
    Absent,
    /// The node is copied whole from a side, with this conflict value on its existence key: RS-008's provisional
    /// state, for the existence policy's `DeleteVsModify` (MR-042, LM-010) and for a new `DeleteVsModify` whose flat
    /// sides are one live and one deleted (RS-010, RS-015); a tombstone one side left while the other only read the
    /// node; the value an automatic side (AP-002, AP-003) takes on MR-042, and on MR-002 or MR-005 when the flat sides
    /// are one live and one deleted, where the node counts as a node an existence policy fixed (PR-007; RS-007's
    /// scope); a staged `IdCollision`.
    Fixed(From, Option<Box<Conflict>>),
    /// The node is a tombstone in the result: copied from the side whose node holds that tombstone, its title and
    /// retained out-edges merged key by key ([AR §3.4] I39′). With a conflict value: the value a `conflicted-key` row
    /// gave the existence key, or that an automatic side (AP-002, AP-003) took over two deleted flat sides (PR-007),
    /// whose provisional value is deleted; it stays on the tombstone ([F12 §6.3]). With none: a plain tombstone o and
    /// t both hold, or one an automatic side took over two deleted flat sides (PR-007).
    Tomb(From, Option<Box<Conflict>>),
    /// The node is live and every other key is merged by its own class. With a conflict value: the value a
    /// `conflicted-key` row gave the existence key, an automatic side's (AP-002, AP-003) over two live flat sides
    /// included, whose provisional value is live, attached ([F12 §6.3]: the value fixes none of the node's other keys;
    /// the owner's ruling R-43 of 2026-10-13, OI-1g).
    Merged(Option<Box<Conflict>>),
}

/// One key's decision.
struct Decided {
    value: KState,
    row: String,
    violation: Option<&'static str>,
    /// The side whose value the key takes as that side holds it: ours for `take-o` and `stage-take-o`, theirs for
    /// `take-t`, the side of an automatic policy (AP-002, AP-003), which on an existence key is also the side a node it
    /// fixes is copied from whole, or whose tombstone holds a tombstone merge (PR-007); `None` for a value the row
    /// computes.
    taken: Option<From>,
    /// The value is a conflict value this merge made that fixes the node to RS-008's provisional state: a `policy`
    /// row's (RS-008), or RS-010's or RS-015's `DeleteVsModify` whose flat sides are one live and one deleted
    /// ([F12 §5.4]; [F12 §6.3]).
    kept: bool,
}

/// The merge engine over three states: b, o and t borrowed, the side the re-key rewrites copied on its first change.
struct Engine<'s, 'c> {
    s: [Cow<'s, State>; 3],
    cx: &'c Ctx<'c>,
    fresh: &'c mut Fresh,
    out: Merged,
    /// The pre-composition paths of each node, for LR-004.
    precomp: BTreeMap<Nid, Vec<Value>>,
    /// The nodes whose hierarchy key RS-007's cycle repair reset or, under strict, skipped (MR-039).
    skipped: BTreeSet<Nid>,
    /// The typed step's hints, each with the key it names, in canonical key order ([F19 §12.3]).
    hinted: Vec<(Key, Hint)>,
}

impl Engine<'_, '_> {
    fn st(&self, i: usize) -> &State {
        &self.s[i]
    }

    fn uid(&self, n: Nid) -> Uid {
        for s in &self.s {
            if let Some(x) = s.nodes.get(&n) {
                return x.uid;
            }
        }
        if let Some(u) = self.fresh.uid.get(&n) {
            return *u;
        }
        (self.cx.uid)(n)
    }

    /// The `#N` of a uid any of the three states holds, the store knows, or the merge allocated.
    fn nid_of(&mut self, u: Uid) -> Nid {
        for s in &self.s {
            if let Some((n, _)) = s.nodes.iter().find(|(_, x)| x.uid == u) {
                return *n;
            }
        }
        if let Some(n) = (self.cx.nid)(u) {
            return n;
        }
        self.fresh.nid(u)
    }

    /// The canonical bytes of a key state, for equality ([F07 §7.3]).
    fn enc(&self, k: &Key, v: &KState) -> Vec<u8> {
        let uid = |n: Nid| self.uid(n);
        match k {
            Key::Node(_, a @ Aspect::Counter(_)) => match v {
                KState::Plain(Some(KVal::Value(Value::Counter(t)))) => t.to_le_bytes().to_vec(),
                KState::Plain(None) => 0i64.to_le_bytes().to_vec(),
                other => canon::cstate(canon::kstate_cval(a, other, &uid).as_ref()),
            },
            Key::Node(_, a) => canon::cstate(canon::kstate_cval(a, v, &uid).as_ref()),
            Key::Schema(_) => {
                let side = |x: &Option<KVal>| match x {
                    Some(KVal::Item(i)) => canon::item_value(i, &uid),
                    None => vec![0],
                    Some(o) => panic!("a schema key holds {o:?}"),
                };
                match v {
                    KState::Plain(p) => {
                        let mut b = vec![0];
                        b.extend(side(p));
                        b
                    }
                    KState::Conflict(c) => {
                        let mut b = vec![1];
                        crate::value::lp(&mut b, c.class.as_bytes());
                        b.extend(side(&c.base));
                        b.extend(side(&c.ours));
                        b.extend(side(&c.theirs));
                        b
                    }
                }
            }
        }
    }

    fn eq(&self, k: &Key, a: &KState, b: &KState) -> bool {
        a == b || self.enc(k, a) == self.enc(k, b)
    }

    /// [F12 §5.4]'s ≈: §7.3's equality, widened for two conflict values that have the same class and base and
    /// exchanged `ours` and `theirs` (on an existence key, the opposite `prov`, their node images exchanged with them):
    /// a side that left its own merge's conflict untouched holds it in its own orientation (RVB-1 to RVB-4; VBC-3).
    fn approx(&self, k: &Key, a: &KState, b: &KState) -> bool {
        if self.eq(k, a, b) {
            return true;
        }
        let (KState::Conflict(x), KState::Conflict(y)) = (a, b) else {
            return false;
        };
        if x.class != y.class {
            return false;
        }
        let exchanged = Conflict {
            class: y.class.clone(),
            base: y.base.clone(),
            ours: y.theirs.clone(),
            theirs: y.ours.clone(),
            prov: y.prov.map(|p| match p {
                Side::Ours => Side::Theirs,
                Side::Theirs => Side::Ours,
            }),
            images: [
                y.images[0].clone(),
                y.images[2].clone(),
                y.images[1].clone(),
            ],
        };
        self.eq(k, a, &KState::Conflict(Box::new(exchanged)))
    }

    fn val(&self, i: usize, k: &Key) -> KState {
        match k {
            Key::Node(n, a) => cval(self.st(i), *n, a),
            Key::Schema(s) => self.st(i).kstate(&Key::Schema(s.clone())),
        }
    }

    /// The kind of a node on the first state that holds it (ours, theirs, base).
    fn kind(&self, n: Nid) -> Option<String> {
        [1, 2, 0]
            .iter()
            .find_map(|i| self.st(*i).nodes.get(&n).map(|x| x.kind.clone()))
    }

    /// The merge class of a key ([RULES/merge-table] §3, §8): from the schema's field row, the edge kind, or the node's
    /// uid derivation for existence.
    fn class_of(&self, k: &Key) -> String {
        let Key::Node(n, a) = k else {
            return match k {
                Key::Schema(crate::schema::ItemKey::Query(_)) => "query".into(),
                _ => "schema-item".into(),
            };
        };
        let kind = self.kind(*n).unwrap_or_default();
        let schema = &self.st(1).schema;
        match a {
            Aspect::Existence => {
                let root_node = kind == "area"
                    && [1, 2, 0].iter().any(|i| {
                        self.st(*i)
                            .nodes
                            .get(n)
                            .is_some_and(|x| x.fields.contains_key("root"))
                    });
                let file_key = schema
                    .kind(&kind)
                    .or_else(|| self.st(2).schema.kind(&kind))
                    .is_some_and(|k| k.uid == UidDerivation::FileKey);
                if file_key || root_node {
                    "derived-existence".into()
                } else {
                    "existence".into()
                }
            }
            Aspect::Status => "status".into(),
            Aspect::Hierarchy => "hierarchy".into(),
            Aspect::Observation => "observation".into(),
            Aspect::Counter(_) => "counter".into(),
            Aspect::Edge(e) if e.kind == "at" => "anchor".into(),
            Aspect::Edge(_) => "edge".into(),
            Aspect::Body => {
                let section = [1, 2, 0].iter().any(|i| {
                    self.st(*i).nodes.get(n).is_some_and(|x| {
                        x.kind == "doc"
                            && matches!(x.fields.get("doc_kind"), Some(Value::Enum(d)) if d == "section")
                    })
                });
                if section {
                    "section-text".into()
                } else {
                    "text".into()
                }
            }
            Aspect::Field(f) => {
                let fi = schema
                    .field(&kind, f)
                    .or_else(|| self.st(2).schema.field(&kind, f))
                    .or_else(|| self.st(0).schema.field(&kind, f));
                // An `area` whose `root` field is present is a root node: its `root` is an identity input (FC-137).
                if f == "root" && kind == "area" {
                    return "identity".into();
                }
                fi.map_or("scalar", |fi| fi.class).to_string()
            }
        }
    }

    // ----------------------------------------------------------------------------------------------------------
    // Cases
    // ----------------------------------------------------------------------------------------------------------

    fn case(&self, case: &str, k: &Key, b: &KState, o: &KState, t: &KState) -> bool {
        // Over a conflict-valued base the `conflicted-key` rows compare by ≈ ([F12 §5.4]; MR-001, MR-003, MR-004).
        let cmp = |x: &KState, y: &KState| {
            if matches!(b, KState::Conflict(_)) {
                self.approx(k, x, y)
            } else {
                self.eq(k, x, y)
            }
        };
        let same = cmp(o, t);
        let ob = cmp(o, b);
        let tb = cmp(t, b);
        let both = !ob && !tb && !same;
        let pb = || flat(b);
        let (po, pt) = (flat(o), flat(t));
        match case {
            "same" => same,
            "ours-only" => !ob && tb,
            "theirs-only" => !tb && ob,
            "both" => both,
            "any" => true,
            "base-conflicted" => matches!(b, KState::Conflict(_)) && both,
            "both-forward-comparable" => both && self.forward_comparable(k, b, o, t),
            "dst-main-changed" => self.cx.dst_main && self.cx.op != Op::Virtual && !same,
            "dst-main-owner-involved" => {
                self.cx.dst_main
                    && self.cx.op != Op::Virtual
                    && !same
                    && [pb(), po.clone(), pt.clone()]
                        .iter()
                        .any(|v| matches!(v, Some(KVal::Value(Value::Enum(e))) if e == "owner"))
            }
            "both-owner-involved" => {
                both && [pb(), po, pt]
                    .iter()
                    .any(|v| matches!(v, Some(KVal::Value(Value::Enum(e))) if e == "owner"))
            }
            "both-diff3-clean" => both && self.diff3(k, b, o, t).is_some(),
            "both-guard-fail" => {
                both && self.diff3(k, b, o, t).is_some_and(|r| {
                    let (bt, ot, tt) = (text_of(b), text_of(o), text_of(t));
                    text3::guard_fails(&bt, &ot, &tt, &r)
                })
            }
            "threeway-skipped" => matches!(k, Key::Node(n, _) if self.skipped.contains(n)),
            "deleted-vs-modified" => {
                let Key::Node(n, _) = k else { return false };
                is_live(&pb())
                    && ((is_deleted(&po) && is_live(&pt) && self.modified(2, *n))
                        || (is_deleted(&pt) && is_live(&po) && self.modified(1, *n)))
            }
            "both-created" => pb().is_none() && is_live(&po) && is_live(&pt),
            "both-present" => both && po.is_some() && pt.is_some(),
            "both-strengthen" => {
                both && (strengthening(k, &pb(), &po) || strengthening(k, &pb(), &pt))
            }
            "dropped-vs-modified" => both && (po.is_none() != pt.is_none()),
            "both-same-ast" => both && self.same_ast(&po, &pt),
            // R4 ([RULES/link-merge-rules] §3).
            "both-same-path" => {
                both && matches!((&po, &pt), (Some(KVal::Observation(x)), Some(KVal::Observation(y))) if x[0] == y[0])
            }
            "both-compose" => both && self.composer(k, b, o, t).is_some(),
            "created-vs-dead" | "root-created-vs-dead" => {
                let Key::Node(n, _) = k else { return false };
                let rootish = case == "root-created-vs-dead";
                pb().is_none() && self.created_vs_dead(*n, rootish).is_some()
            }
            "created-both-live" => {
                let Key::Node(n, _) = k else { return false };
                pb().is_none()
                    && [1, 2].iter().all(|i| {
                        self.st(*i)
                            .nodes
                            .get(n)
                            .is_some_and(|x| x.live() && x.status != "removed")
                    })
            }
            other => panic!("case {other} has no implementation"),
        }
    }

    /// CS-014's "modified": side `i` changed a field, status, counter, body or hierarchy key of the uid, or an out-edge
    /// key whose source is the uid, since the base.
    fn modified(&self, i: usize, n: Nid) -> bool {
        let mut keys = aspects(self.st(0), n);
        keys.extend(aspects(self.st(i), n));
        keys.insert(Aspect::Hierarchy);
        keys.insert(Aspect::Status);
        keys.into_iter().any(|a| {
            let k = Key::Node(n, a);
            !self.eq(&k, &self.val(0, &k), &self.val(i, &k))
        })
    }

    /// CS-007 over the kind's merge order (the transitive closure of the SL `covers` relation, from the schema's
    /// status values): neither o nor t a side state, b absent or not a side state, b < o and b < t, o and t with
    /// different statuses that are comparable. A live task with the omitted default pair compares as open.
    fn forward_comparable(&self, k: &Key, b: &KState, o: &KState, t: &KState) -> bool {
        let Key::Node(n, Aspect::Status) = k else {
            return false;
        };
        let kind = self.kind(*n).unwrap_or_default();
        let schema = &self.st(1).schema;
        let st_of = |v: &KState| -> Option<String> {
            match flat(v) {
                Some(KVal::Status { status, .. }) => Some(status),
                _ => None,
            }
        };
        let side = |s: &str| schema.value(&kind, "status", s).is_some_and(|e| e.side);
        let below = |lo: Option<&str>, hi: &str| -> bool {
            // `absent` lies below every non-side state.
            let Some(lo) = lo else { return !side(hi) };
            let mut stack = vec![hi.to_string()];
            let mut seen = BTreeSet::new();
            while let Some(x) = stack.pop() {
                if !seen.insert(x.clone()) {
                    continue;
                }
                if let Some(e) = schema.value(&kind, "status", &x) {
                    for c in &e.covers {
                        if c == lo {
                            return true;
                        }
                        stack.push(c.clone());
                    }
                }
            }
            false
        };
        let (Some(so), Some(stt)) = (st_of(o), st_of(t)) else {
            return false;
        };
        let sb = st_of(b).or_else(|| {
            (b == &KState::ABSENT
                && self.st(0).live(*n).is_some_and(|x| {
                    x.kind == "task"
                        && x.status == "open"
                        && x.resolution == "none"
                        && !x.conflicts.contains_key(&Aspect::Status)
                }))
            .then(|| "open".to_string())
        });
        if side(&so) || side(&stt) || sb.as_deref().is_some_and(side) {
            return false;
        }
        so != stt
            && below(sb.as_deref(), &so)
            && below(sb.as_deref(), &stt)
            && (below(Some(&so), &stt) || below(Some(&stt), &so))
    }

    /// diff3 of (b, o, t) within the length bound (CS-011). On a body key, none if b, o or t is a dropped body: a
    /// dropped body has no readable lines, so diff3 is not run and the key falls to the class's `both` row, a `TextHunk`
    /// over the three bodies ([RULES/merge-table] CS-011, PR-016; [F12 §7.5] "A dropped body").
    fn diff3(&self, k: &Key, b: &KState, o: &KState, t: &KState) -> Option<String> {
        if matches!(k, Key::Node(_, Aspect::Body))
            && [b, o, t].into_iter().any(|v| self.dropped_body(v))
        {
            return None;
        }
        let r = text3::diff3(&text_of(b), &text_of(o), &text_of(t))?;
        (r.len() <= text3::MAX_TEXT).then_some(r)
    }

    /// Whether a key state's flat value is a body in the store's dropped set ([`Ctx::dropped`]). Membership is by the
    /// body's hash, so a body held as its text counts as a body known only by that hash does ([F07 §7.3]).
    fn dropped_body(&self, v: &KState) -> bool {
        !self.cx.dropped.is_empty()
            && matches!(flat(v), Some(KVal::Body(x)) if self.cx.dropped.contains(&canon::body_hash(&x)))
    }

    /// CS-019: both definitions bind and their canonical-AST encodings are equal ([50 §4.4]).
    fn same_ast(&self, o: &Option<KVal>, t: &Option<KVal>) -> bool {
        let ast = |v: &Option<KVal>, i: usize| -> Option<Vec<u8>> {
            let Some(KVal::Item(crate::schema::Item::Query(q))) = v else {
                return None;
            };
            let lq = crate::lqh::lq_schema(&self.st(i).schema);
            let nq = crate::lq::catalog::named_query_checked(&q.name, &q.text, &lq).ok()?;
            Some(crate::lq::cast::encode(crate::lq::cast::Root::Define(
                &nq.cast,
            )))
        };
        match (ast(o, 1), ast(t, 2)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    // ----------------------------------------------------------------------------------------------------------
    // Rows
    // ----------------------------------------------------------------------------------------------------------

    /// Decides one key by its class's rows, the `conflicted-key` rows first when b, o or t holds a conflict value
    /// ([RULES/merge-table] §2 "Evaluation"; PR-008).
    fn decide(&mut self, k: &Key, b: &KState, o: &KState, t: &KState) -> Decided {
        let conflicted = [b, o, t].iter().any(|v| matches!(v, KState::Conflict(_)));
        let class = if conflicted {
            "conflicted-key".to_string()
        } else {
            self.class_of(k)
        };
        for r in class_rows(&class) {
            if !self.case(r.tok("case"), k, b, o, t) {
                continue;
            }
            let d = disp(r);
            let value = self.result(r, k, b, o, t);
            let conflict = r.tok("conflict");
            let violation = match d {
                Disp::Structural if self.cx.op != Op::Virtual => Some(static_class(conflict)),
                _ => None,
            };
            // R-1061 keeps RS-008's conflict when an ordinary artifact merge supplies an explicit existence policy.
            let command_artifact_policy = self.cx.op == Op::Merge
                && self.cx.policy.is_some()
                && r.id == "LM-010"
                && matches!(k, Key::Node(n, Aspect::Existence) if self.kind(*n).as_deref() == Some("artifact"));
            // AP-002 and AP-003 take the configured side of an eligible value conflict (VB-019 excludes virtual merges).
            if d == Disp::Value
                && !command_artifact_policy
                && let Some(side) = self.auto_side(k)
            {
                let v = if side == Side::Ours {
                    o.clone()
                } else {
                    t.clone()
                };
                return Decided {
                    kept: false,
                    value: v,
                    row: format!(
                        "{}+{}",
                        r.id,
                        if side == Side::Ours {
                            "AP-002"
                        } else {
                            "AP-003"
                        }
                    ),
                    violation: None,
                    taken: Some(if side == Side::Ours {
                        From::Ours
                    } else {
                        From::Theirs
                    }),
                };
            }
            let taken = match r.tok("result") {
                "take-o" | "stage-take-o" => Some(From::Ours),
                "take-t" => Some(From::Theirs),
                _ => None,
            };
            let kept = match r.tok("result") {
                "policy" => true,
                "conflict-as-class" | "conflict-plain-base" => matches!(
                    &value,
                    KState::Conflict(c) if c.class == "DeleteVsModify"
                        && is_live(&c.ours) != is_live(&c.theirs)
                ),
                _ => false,
            };
            return Decided {
                value,
                row: r.id.clone(),
                violation,
                taken,
                kept,
            };
        }
        panic!("class {class} has no row for {k:?}: its rows are not exhaustive")
    }

    /// The automatic side `merge.policy.<kind>` names for the key's node (AP-002, AP-003).
    fn auto_side(&self, k: &Key) -> Option<Side> {
        if self.cx.op == Op::Virtual {
            return None;
        }
        let Key::Node(n, _) = k else { return None };
        let kind = self.kind(*n)?;
        match auto_policy(self.cx.auto, &kind) {
            Some("ours") => Some(Side::Ours),
            Some("theirs") => Some(Side::Theirs),
            _ => None,
        }
    }

    fn result(&mut self, r: &Row, k: &Key, b: &KState, o: &KState, t: &KState) -> KState {
        let conflict_cell = r.tok("conflict").to_string();
        match r.tok("result") {
            "take-o" | "stage-take-o" => o.clone(),
            "take-t" => t.clone(),
            "join" => self.join(k, o, t),
            "sum" => {
                let tot = |v: &KState| match flat(v) {
                    Some(KVal::Value(Value::Counter(c))) => i128::from(c),
                    _ => 0,
                };
                let s = tot(o) + tot(t) - tot(b);
                let s = i64::try_from(s).unwrap_or_else(|_| {
                    panic!(
                        "RS-004: the counter sum of {k:?} overflows i64 (a specification finding)"
                    )
                });
                KState::Plain((s != 0).then_some(KVal::Value(Value::Counter(s))))
            }
            "union3" => KState::Plain(union3(&flat(b), &flat(o), &flat(t))),
            "union3-aliases" => {
                let mut v = union3(&flat(b), &flat(o), &flat(t));
                if let Key::Node(n, _) = k
                    && let Some(extra) = self.precomp.get(n)
                {
                    let mut items: Vec<Value> = v
                        .map(|x| match x {
                            KVal::Value(Value::Set(s)) => s,
                            _ => Vec::new(),
                        })
                        .unwrap_or_default();
                    items.extend(extra.iter().cloned());
                    v = Value::set(items).map(KVal::Value);
                }
                KState::Plain(v)
            }
            "union3-compose" => KState::Plain(self.union3_compose(k, b, o, t)),
            "diff3" | "stage-diff3" => {
                let r = self
                    .diff3(k, b, o, t)
                    .expect("the row's case holds a clean diff3");
                KState::Plain(text_value(k, r))
            }
            "threeway" => o.clone(),
            "policy" => self.policy(k, b, o, t, &conflict_cell),
            "conflict-value" => {
                KState::Conflict(Box::new(self.conflict(k, &conflict_cell, flat(b), b, o, t)))
            }
            "conflict-as-class" => {
                let KState::Conflict(bc) = b else {
                    panic!("RS-010 needs a conflict-valued base")
                };
                let inner = KState::Plain(bc.base.clone());
                let class = self
                    .value_class(k, &inner, o, t)
                    .unwrap_or_else(|| bc.class.clone());
                let mut c = self.conflict(k, &class, bc.base.clone(), &inner, o, t);
                c.images[0] = bc.images[0].clone();
                KState::Conflict(Box::new(c))
            }
            "conflict-plain-base" => {
                let class = self
                    .value_class(k, b, o, t)
                    .unwrap_or_else(|| match (o, t) {
                        (KState::Conflict(c), _) | (KState::Plain(_), KState::Conflict(c)) => {
                            c.class.clone()
                        }
                        _ => panic!("RS-015 needs a conflict-valued side"),
                    });
                KState::Conflict(Box::new(self.conflict(k, &class, flat(b), b, o, t)))
            }
            "keep-defined" => {
                let mut c = self.conflict(k, &conflict_cell, flat(b), b, o, t);
                c.prov = None;
                KState::Conflict(Box::new(c))
            }
            "compose" => {
                let (from, rewritten) = self.composer(k, b, o, t).expect("LC-002 holds");
                let _ = from;
                KState::Plain(Some(rewritten))
            }
            "equal-existence" => o.clone(),
            "rekey" => o.clone(),
            "refuse-internal" => panic!(
                "internal error: {} failed ({k:?}: a root node dead on one side, which [F08 §11.3] makes unreachable)",
                r.id
            ),
            "gap" => panic!("SpecGap({})", r.id),
            other => panic!("result {other} of {} has no implementation", r.id),
        }
    }

    /// RS-010 and RS-015's class: the key's own rows evaluated on (b, flat(o), flat(t)), only rows whose disposition is
    /// `value`; the first match's `conflict` cell.
    fn value_class(&mut self, k: &Key, b: &KState, o: &KState, t: &KState) -> Option<String> {
        let (fb, fo, ft) = (
            KState::Plain(flat(b)),
            KState::Plain(flat(o)),
            KState::Plain(flat(t)),
        );
        let class = self.class_of(k);
        for r in class_rows(&class) {
            if r.tok("disposition") != "value" {
                continue;
            }
            if self.case(r.tok("case"), k, &fb, &fo, &ft) {
                return Some(r.tok("conflict").to_string());
            }
        }
        None
    }

    /// A conflict value {class, base, flat(o), flat(t)} with the images of its live existence sides and, on an
    /// existence key, the provisional side ([F12 §6.3]; RS-008, RS-010, RS-015).
    fn conflict(
        &self,
        k: &Key,
        class: &str,
        base: Option<KVal>,
        b: &KState,
        o: &KState,
        t: &KState,
    ) -> Conflict {
        let (fo, ft) = (flat(o), flat(t));
        let mut c = Conflict {
            class: class.to_string(),
            base,
            ours: fo.clone(),
            theirs: ft.clone(),
            prov: None,
            images: [None, None, None],
        };
        if let Key::Node(n, Aspect::Existence) = k {
            let image = |i: usize| -> Option<Image> {
                let x = self.st(i).nodes.get(n)?;
                x.live().then(|| canon::node_image(&self.st(i).schema, x))
            };
            c.images = [
                is_live(&c.base).then(|| flat_image(b, image(0))).flatten(),
                is_live(&fo).then(|| flat_image(o, image(1))).flatten(),
                is_live(&ft).then(|| flat_image(t, image(2))).flatten(),
            ];
            c.prov = Some(self.prov(*n, &fo, &ft));
        }
        c
    }

    /// The provisional side of a `DeleteVsModify` (RS-008): `delete-wins` the deleting side, `resurrect` the modifying
    /// side, `none` dst's; `--policy` overrides the kind's EP row outside a virtual merge (AP-004, AP-005, VB-019).
    /// When neither or both sides are live, dst's ([F12 §5.4]: `ours` outside the one-live case).
    fn prov(&self, n: Nid, fo: &Option<KVal>, ft: &Option<KVal>) -> Side {
        if is_live(fo) == is_live(ft) {
            return Side::Ours;
        }
        let kind = self.kind(n).unwrap_or_default();
        let auto =
            auto_policy(self.cx.auto, &kind).filter(|p| *p == "delete-wins" || *p == "resurrect");
        let policy = match (self.cx.op, self.cx.policy, auto) {
            (Op::Virtual, _, _) => self.existence_policy(n),
            (_, Some(p), _) => p.to_string(),
            (_, None, Some(p)) => p.to_string(),
            (_, None, None) => self.existence_policy(n),
        };
        let deleting = if is_live(fo) {
            Side::Theirs
        } else {
            Side::Ours
        };
        match policy.as_str() {
            "delete-wins" => deleting,
            "resurrect" => {
                if deleting == Side::Ours {
                    Side::Theirs
                } else {
                    Side::Ours
                }
            }
            _ => Side::Ours,
        }
    }

    /// The kind's existence policy: the most specific EP row (`area/root` over `area`), a project kind's schema row
    /// otherwise, from dst's schema ([RULES/merge-table] EP rows; VB-019).
    fn existence_policy(&self, n: Nid) -> String {
        let kind = self.kind(n).unwrap_or_default();
        let root_node = [1, 2, 0].iter().any(|i| {
            self.st(*i)
                .nodes
                .get(&n)
                .is_some_and(|x| x.kind == "area" && x.fields.contains_key("root"))
        });
        let t = rules().table("existence-policy");
        let want = if root_node {
            format!("{kind}/root")
        } else {
            kind.clone()
        };
        t.rows
            .iter()
            .find(|r| r.tok("kind") == want)
            .or_else(|| t.rows.iter().find(|r| r.tok("kind") == kind))
            .map(|r| r.tok("policy").to_string())
            .or_else(|| {
                self.st(1)
                    .schema
                    .kind(&kind)
                    .map(|k| k.existence_policy.to_string())
            })
            .unwrap_or_else(|| "none".into())
    }

    /// RS-008 `policy`: the `DeleteVsModify` conflict value; the provisional state is fixed by the node's mode.
    fn policy(&mut self, k: &Key, b: &KState, o: &KState, t: &KState, class: &str) -> KState {
        KState::Conflict(Box::new(self.conflict(k, class, flat(b), b, o, t)))
    }

    /// RS-003 `join`: the greater of o and t in the kind's merge order.
    fn join(&self, k: &Key, o: &KState, t: &KState) -> KState {
        let Key::Node(n, _) = k else { return o.clone() };
        let kind = self.kind(*n).unwrap_or_default();
        let schema = &self.st(1).schema;
        let st = |v: &KState| match flat(v) {
            Some(KVal::Status { status, .. }) => status,
            _ => String::new(),
        };
        let (so, stt) = (st(o), st(t));
        // o < t when o is covered, transitively, by t.
        let mut stack = vec![stt.clone()];
        let mut seen = BTreeSet::new();
        while let Some(x) = stack.pop() {
            if !seen.insert(x.clone()) {
                continue;
            }
            if let Some(e) = schema.value(&kind, "status", &x) {
                for c in &e.covers {
                    if *c == so {
                        return t.clone();
                    }
                    stack.push(c.clone());
                }
            }
        }
        o.clone()
    }

    /// LR-005 `union3-compose`: `union3`, then every glob a side added rewritten through the other side's gained
    /// directory moves of the `project` root node (CP-009 to CP-011).
    // rule: CP-009, CP-010, CP-011
    fn union3_compose(&self, k: &Key, b: &KState, o: &KState, t: &KState) -> Option<KVal> {
        let Key::Node(n, Aspect::Field(f)) = k else {
            return union3(&flat(b), &flat(o), &flat(t));
        };
        let elems = |v: &Option<KVal>| -> Vec<Value> {
            match v {
                Some(KVal::Value(Value::Set(s))) => s.clone(),
                _ => Vec::new(),
            }
        };
        let (eb, eo, et) = (elems(&flat(b)), elems(&flat(o)), elems(&flat(t)));
        let kind = self.kind(*n).unwrap_or_default();
        let shape = self
            .st(1)
            .schema
            .field(&kind, f)
            .map_or(Shape::Plain, |fi| fi.shape);
        let project = uid_root("project");
        let gained_by = |i: usize| self.gained_moves(i, project);
        // Each side's added elements are rewritten through the other side's gained entries.
        let rewrite = |added: Vec<Value>, entries: &[PathMove]| -> Vec<Value> {
            added
                .into_iter()
                .map(|v| match v {
                    Value::Text(s) => Value::Text(rewrite_glob(&s, shape, entries)),
                    other => other,
                })
                .collect()
        };
        let o_added: Vec<Value> = eo.iter().filter(|x| !eb.contains(x)).cloned().collect();
        let t_added: Vec<Value> = et.iter().filter(|x| !eb.contains(x)).cloned().collect();
        let kept: Vec<Value> = eb
            .iter()
            .filter(|x| eo.contains(x) && et.contains(x))
            .cloned()
            .collect();
        let mut all = kept;
        all.extend(rewrite(o_added, &gained_by(2)));
        all.extend(rewrite(t_added, &gained_by(1)));
        Value::set(all).map(KVal::Value)
    }

    /// CP-002, CP-003: the `path_moves` entries side `i`'s root node (uid `root`) holds and the base's does not, of class
    /// `explicit`, `confirmed` or `committed`, in (hlc, from, to) order.
    // rule: CP-001, CP-002, CP-003
    fn gained_moves(&self, i: usize, root: Uid) -> Vec<PathMove> {
        let moves_of = |s: &State| -> Vec<PathMove> {
            s.nodes
                .values()
                .find(|x| x.uid == root && x.live())
                .and_then(|x| x.fields.get("path_moves"))
                .map(|v| {
                    v.elems()
                        .iter()
                        .filter_map(|e| match e {
                            Value::PathMove(m) => Some((**m).clone()),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let base = moves_of(self.st(0));
        let mut out: Vec<PathMove> = moves_of(self.st(i))
            .into_iter()
            .filter(|m| !base.contains(m))
            .filter(|m| m.class != crate::value::MoveClass::Observed)
            .collect();
        out.sort_by(|a, b| {
            (a.hlc, &a.from.text, &a.to.text).cmp(&(b.hlc, &b.from.text, &b.to.text))
        });
        out
    }

    /// LC-002 and LR-001 `compose`: when exactly one side S′ gained on the file node's root node an entry whose `from`
    /// prefixes both b's `path` and the other side S's `path`, S's composite with `path` rewritten through S′'s gained
    /// entries and `relink` = `merge-compose/prefix` (CP-004 to CP-006). Returns S's pre-composition path and the
    /// composed value.
    // rule: CP-004, CP-005, CP-006, CP-007, CP-008
    fn composer(&self, k: &Key, b: &KState, o: &KState, t: &KState) -> Option<(PathVal, KVal)> {
        let Key::Node(n, Aspect::Observation) = k else {
            return None;
        };
        let path_of = |v: &Option<KVal>| -> Option<PathVal> {
            match v {
                Some(KVal::Observation(vs)) => match vs.first() {
                    Some(Some(Value::Path(p))) => Some(p.clone()),
                    _ => None,
                },
                _ => None,
            }
        };
        let (pb, po, pt) = (path_of(&flat(b))?, path_of(&flat(o))?, path_of(&flat(t))?);
        if po == pt {
            return None;
        }
        let root = [1, 2, 0].iter().find_map(|i| {
            self.st(*i)
                .nodes
                .get(n)
                .and_then(|x| x.text("root").map(str::to_string))
        })?;
        let ru = uid_root(&root);
        let covers = |i: usize, other: &PathVal| -> Vec<PathMove> {
            self.gained_moves(i, ru)
                .into_iter()
                .filter(|m| {
                    m.from.root == pb.root
                        && pb.text.starts_with(&m.from.text)
                        && m.from.root == other.root
                        && other.text.starts_with(&m.from.text)
                })
                .collect()
        };
        // S′ = ours (1) composes theirs' path, or S′ = theirs (2) composes ours'.
        let o_gains = !covers(1, &pt).is_empty();
        let t_gains = !covers(2, &po).is_empty();
        let (s, s_prime) = match (o_gains, t_gains) {
            (true, false) => (2, 1),
            (false, true) => (1, 2),
            _ => return None,
        };
        let sv = flat(if s == 1 { o } else { t })?;
        let KVal::Observation(mut vs) = sv else {
            return None;
        };
        let before = if s == 1 { po } else { pt };
        let mut p = before.clone();
        for m in self.gained_moves(s_prime, ru) {
            if m.from.root == p.root && p.text.starts_with(&m.from.text) {
                p.text = format!("{}{}", m.to.text, &p.text[m.from.text.len()..]);
                p.root = m.to.root.clone();
            }
        }
        vs[0] = Some(Value::Path(p));
        vs[5] = Some(Value::Text("merge-compose/prefix".into()));
        Some((before, KVal::Observation(vs)))
    }

    /// LC-003, LC-005: `Some(S)` when the uid is absent in the base, side S holds it live with a status other than
    /// `removed`, and the other side's final state is deleted or live `removed`; `rootish` selects root-key uids,
    /// otherwise file-key uids.
    fn created_vs_dead(&self, n: Nid, rootish: bool) -> Option<usize> {
        let kind = self.kind(n)?;
        let file_key = self
            .st(1)
            .schema
            .kind(&kind)
            .or_else(|| self.st(2).schema.kind(&kind))
            .is_some_and(|k| k.uid == UidDerivation::FileKey);
        let root_node = kind == "area"
            && [1, 2].iter().any(|i| {
                self.st(*i)
                    .nodes
                    .get(&n)
                    .is_some_and(|x| x.fields.contains_key("root"))
            });
        if (rootish && !root_node) || (!rootish && !file_key) {
            return None;
        }
        let alive = |i: usize| {
            self.st(i)
                .nodes
                .get(&n)
                .is_some_and(|x| x.live() && x.status != "removed")
        };
        let dead = |i: usize| {
            self.st(i)
                .nodes
                .get(&n)
                .is_some_and(|x| !x.live() || x.status == "removed")
        };
        if self.st(0).nodes.contains_key(&n) {
            return None;
        }
        if alive(1) && dead(2) {
            Some(1)
        } else if alive(2) && dead(1) {
            Some(2)
        } else {
            None
        }
    }

    // ----------------------------------------------------------------------------------------------------------
    // The procedure
    // ----------------------------------------------------------------------------------------------------------

    /// RK-001 to RK-011: every file-node uid created on one side while the other side ended it moves, on that side, to
    /// `uid_file(root, origin_path, U)` — re-derived while the result names a node of b, o or t — with every edge
    /// that side added to U re-pointed, and U keeps the other side's state ([F12 §7.6]).
    // spec: [F12 §7.6]
    // rule: RK-001, RK-002, RK-003, RK-004, RK-005, RK-006, RK-007, RK-008, RK-009, RK-010, RK-011
    fn rekey(&mut self) {
        let mut ids: BTreeSet<Nid> = self.st(1).nodes.keys().copied().collect();
        ids.extend(self.st(2).nodes.keys().copied());
        for u in ids {
            let Some(s) = self.created_vs_dead(u, false) else {
                continue;
            };
            let x = self.st(s).nodes[&u].clone();
            let root = x.text("root").unwrap_or_default().to_string();
            let path = match x.fields.get("origin_path") {
                Some(Value::Path(p)) => p.text.clone(),
                _ => String::new(),
            };
            // RK-003, RK-004: derive, re-deriving while the uid names a node of the three states.
            let names = |w: Uid| {
                self.s
                    .iter()
                    .any(|st| st.nodes.values().any(|y| y.uid == w))
            };
            let bound: usize = self
                .s
                .iter()
                .map(|st| st.nodes.values().filter(|y| y.kind == "artifact").count())
                .sum();
            let mut q = x.uid;
            let mut next = uid_file(&root, &path, Some(q));
            let mut loops = 0;
            while names(next) {
                loops += 1;
                assert!(
                    loops <= bound + 1,
                    "internal error: the re-key derivation loop exceeded its bound (RK-004)"
                );
                q = next;
                next = uid_file(&root, &path, Some(q));
            }
            let nu = self.nid_of(next);
            let q_nid = self.nid_of(q);
            // The base is read in place; the side is copied on its first change (the input states are borrowed).
            let [b0, s1, s2] = &mut self.s;
            let base: &State = b0;
            let st: &mut State = if s == 1 { s1.to_mut() } else { s2.to_mut() };
            // RK-005: every key U owns moves to uid′, with `origin_pred` = q.
            let mut moved = st.nodes.remove(&u).expect("the side holds U");
            moved.uid = next;
            moved.fields.insert("origin_pred".into(), Value::Ref(q_nid));
            // RK-007: U keeps the other side's state — here the base's, which does not hold it.
            if let Some(bx) = base.nodes.get(&u) {
                st.nodes.insert(u, bx.clone());
            }
            // RK-006: edges to U the side added since the base, and `replaced_by` and `ref` values equal to U it set.
            for (m, y) in st.nodes.iter_mut() {
                let by = base.nodes.get(m);
                let added: Vec<EdgeKey> = y
                    .out
                    .keys()
                    .filter(|k| k.dst == u && by.is_none_or(|b| !b.out.contains_key(*k)))
                    .cloned()
                    .collect();
                for k in added {
                    let p = y.out.remove(&k).expect("present");
                    y.out.insert(
                        EdgeKey {
                            kind: k.kind,
                            dst: nu,
                            disc: k.disc,
                        },
                        p,
                    );
                }
                for (f, v) in y.fields.iter_mut() {
                    if *v == Value::Ref(u)
                        && by.is_none_or(|b| b.fields.get(f) != Some(&Value::Ref(u)))
                    {
                        *v = Value::Ref(nu);
                    }
                }
                if y.parent == Some(u) && by.is_none_or(|b| b.parent != Some(u)) {
                    y.parent = Some(nu);
                }
                if let Some(t) = &mut y.tomb
                    && t.replaced_by == Some(u)
                    && by.is_none_or(|b| b.tomb.as_ref().is_none_or(|bt| bt.replaced_by != Some(u)))
                {
                    t.replaced_by = Some(nu);
                }
            }
            st.nodes.insert(nu, moved);
            self.out
                .rows
                .insert(Key::Node(u, Aspect::Existence), "LM-007".into());
        }
    }

    /// Decides every existence key and each uid's mode ([RULES/merge-table] PR-007).
    fn existence(&mut self) -> BTreeMap<Nid, Mode> {
        let mut ids: BTreeSet<Nid> = BTreeSet::new();
        for s in &self.s {
            ids.extend(s.nodes.keys().copied());
        }
        let mut modes = BTreeMap::new();
        for n in ids {
            let k = Key::Node(n, Aspect::Existence);
            let (b, o, t) = (self.val(0, &k), self.val(1, &k), self.val(2, &k));
            if self.eq(&k, &b, &o) && self.eq(&k, &o, &t) {
                modes.insert(
                    n,
                    self.mode_of(n, &o, None, &b, &o, &t, false, false, false),
                );
                continue;
            }
            let d = self.decide(&k, &b, &o, &t);
            if let Some(class) = d.violation {
                self.violation(class, Some(k.clone()));
            }
            // An automatic side's value fixes the node to that side only over flat sides one live and one deleted
            // (MR-042's plain sides always are), where the node counts as a node an existence policy fixed (PR-007;
            // RS-007's scope); over two live or two deleted flat sides it fixes none of the other keys (PR-007).
            let fixed_policy = d.row.contains("AP-00");
            let (fo, ft) = (flat(&o), flat(&t));
            let keyed = fixed_policy
                && ((is_live(&fo) && is_live(&ft)) || (is_deleted(&fo) && is_deleted(&ft)));
            let mode = self.mode_of(
                n,
                &d.value,
                d.taken,
                &b,
                &o,
                &t,
                (fixed_policy && !keyed) || d.violation.is_some(),
                d.kept,
                keyed,
            );
            if let KState::Conflict(c) = &d.value
                && !self.eq(&k, &d.value, &o)
            {
                self.out.conflicts.push((k.clone(), c.class.clone()));
            }
            self.out.rows.insert(k, d.row);
            modes.insert(n, mode);
        }
        modes
    }

    /// The mode of a uid from its existence result `r`; `taken` is the side whose value `r` is, as that side holds it,
    /// when the key takes a side's value. A conflict value fixes the node only in RS-008's kept cases ([F12 §6.3] "The
    /// node's other keys"; PR-007): `kept`, a value this merge made that takes RS-008's provisional state (the
    /// existence policy's `DeleteVsModify`, or a new `DeleteVsModify` whose flat sides are one live and one deleted),
    /// and `fixed`, a staged value, or an automatic side's value (AP-002, AP-003) on MR-042 or over flat sides one live
    /// and one deleted, where the node counts as a node an existence policy fixed (PR-007; RS-007's scope). Such a node
    /// is copied whole, with `r` on its existence key, from the side `taken` or `r`'s `prov` names. Any other conflict
    /// value a `conflicted-key` row gives (a side's, taken unchanged: MR-001, MR-003, MR-004 and the b ≈ o ≈ t
    /// short-cut; a new one over a conflicted base or side, MR-002 or MR-005, that is not one-live; or a side's value an
    /// automatic side takes on MR-002 or MR-005 over two live or two deleted flat sides) fixes none of the node's other
    /// keys: they merge key by key, with `r` attached when its provisional value P is live, and as a tombstone merge
    /// ([AR §3.4] I39′) when P is deleted (the owner's ruling R-43 of 2026-10-13, OI-1g). That tombstone is the one the
    /// side holding `r` holds: the side `taken` names, ours when o and t hold `r` alike, and for a new value the side its
    /// `prov` names (`ours` outside the one-live case). `keyed` is an automatic side's value over two live or two
    /// deleted flat sides: a plain tombstone it took is merged key by key from that side. A plain tombstone is merged key
    /// by key when o and t are tombstones or when `keyed`, and otherwise copied from the side that holds it; a staged
    /// value or an automatic side's live value under `fixed` fixes the node to that side; any other live result merges
    /// the other keys.
    // spec: [F12 §6.3]
    // spec: [RULES/merge-table] PR-007
    #[allow(clippy::too_many_arguments)]
    fn mode_of(
        &self,
        n: Nid,
        r: &KState,
        taken: Option<From>,
        b: &KState,
        o: &KState,
        t: &KState,
        fixed: bool,
        kept: bool,
        keyed: bool,
    ) -> Mode {
        let key = Key::Node(n, Aspect::Existence);
        let side_of = |v: &KState| -> From {
            if self.eq(&key, v, o) {
                From::Ours
            } else if self.eq(&key, v, t) {
                From::Theirs
            } else if self.eq(&key, v, b) {
                From::Base
            } else {
                From::Ours
            }
        };
        match r {
            KState::Conflict(c) => {
                let prov_side = match c.prov {
                    Some(Side::Theirs) => From::Theirs,
                    _ => From::Ours,
                };
                if fixed || kept {
                    return Mode::Fixed(taken.unwrap_or(prov_side), Some(c.clone()));
                }
                if is_live(&flat(r)) {
                    return Mode::Merged(Some(c.clone()));
                }
                let new = !self.eq(&key, r, o) && !self.eq(&key, r, t);
                let from = taken.unwrap_or(if new { prov_side } else { From::Ours });
                Mode::Tomb(from, Some(c.clone()))
            }
            KState::Plain(None) => Mode::Absent,
            KState::Plain(Some(KVal::Deleted { .. })) => {
                let tomb = |v: &KState| matches!(v, KState::Plain(Some(KVal::Deleted { .. })));
                if tomb(o) && tomb(t) {
                    Mode::Tomb(side_of(r), None)
                } else if keyed {
                    Mode::Tomb(taken.unwrap_or_else(|| side_of(r)), None)
                } else {
                    Mode::Fixed(side_of(r), None)
                }
            }
            KState::Plain(Some(_)) if fixed => Mode::Fixed(side_of(r), None),
            KState::Plain(Some(_)) => Mode::Merged(None),
        }
    }

    /// The row decisions of every other key of the merged uids, and the schema keys.
    fn keys(&mut self, modes: &BTreeMap<Nid, Mode>) -> BTreeMap<Key, KState> {
        let mut out = BTreeMap::new();
        // Schema keys first: a node's defaults depend on them.
        let mut sk: BTreeSet<crate::schema::ItemKey> = BTreeSet::new();
        for s in &self.s {
            sk.extend(s.schema.items.keys().cloned());
            sk.extend(s.schema_conflicts.keys().cloned());
        }
        for i in sk {
            let k = Key::Schema(i);
            let (b, o, t) = (self.val(0, &k), self.val(1, &k), self.val(2, &k));
            if self.eq(&k, &b, &o) && self.eq(&k, &o, &t) {
                out.insert(k, o);
                continue;
            }
            let d = self.decide(&k, &b, &o, &t);
            self.record(&k, &d, &o);
            out.insert(k, d.value);
        }
        for (n, m) in modes {
            let tomb = match m {
                Mode::Merged(_) => false,
                Mode::Tomb(..) => true,
                Mode::Fixed(from, None) => {
                    // A tombstone copied from one side: its title and retained edges are that side's; the rows that
                    // decide them are recorded for the record only.
                    let i = match from {
                        From::Base => 0,
                        From::Ours => 1,
                        From::Theirs => 2,
                    };
                    if self.st(i).nodes.get(n).is_some_and(|x| !x.live()) {
                        let mut asp = aspects(self.st(i), *n);
                        asp.retain(|a| {
                            matches!(a, Aspect::Edge(_)) || *a == Aspect::Field("title".into())
                        });
                        for a in asp {
                            let k = Key::Node(*n, a);
                            let (b, o, t) = (self.val(0, &k), self.val(1, &k), self.val(2, &k));
                            let row = [(o.clone(), "ours-only"), (t.clone(), "theirs-only")]
                                .into_iter()
                                .find(|(v, _)| {
                                    self.eq(&k, v, &self.val(i, &k)) && !self.eq(&k, v, &b)
                                })
                                .map(|(_, r)| r);
                            if let Some(r) = row {
                                self.out.rows.insert(k, r.into());
                            }
                        }
                    }
                    continue;
                }
                _ => continue,
            };
            let mut asp = aspects(self.st(0), *n);
            asp.extend(aspects(self.st(1), *n));
            asp.extend(aspects(self.st(2), *n));
            asp.remove(&Aspect::Hierarchy);
            if tomb {
                // A tombstone's keys are its title and its retained out-edges ([F07 §6.4]).
                asp.retain(|a| matches!(a, Aspect::Edge(_)) || *a == Aspect::Field("title".into()));
            }
            for a in asp {
                let k = Key::Node(*n, a);
                let (b, o, t) = (self.val(0, &k), self.val(1, &k), self.val(2, &k));
                if self.eq(&k, &b, &o) && self.eq(&k, &o, &t) {
                    out.insert(k, o);
                    continue;
                }
                let d = self.decide(&k, &b, &o, &t);
                // A tombstone merge over a conflict-valued existence key keeps only the retained out-edges ([AR §3.4]
                // I39′; [F12 §6.3]; PR-007): a decided edge that is neither flagged nor of a historical kind is no key
                // of the tombstone, so it is neither recorded nor kept.
                if let (Mode::Tomb(_, Some(_)), Key::Node(_, Aspect::Edge(e))) = (m, &k)
                    && let Some(KVal::Edge(p)) = flat(&d.value)
                    && !p.flagged
                    && !self.historical(&e.kind)
                {
                    continue;
                }
                // A composition's pre-composition path joins the node's aliases (CP-007, LR-004).
                if d.row == "LM-005"
                    && let Some((before, _)) = self.composer(&k, &b, &o, &t)
                {
                    self.precomp
                        .entry(*n)
                        .or_default()
                        .push(Value::Path(before));
                }
                self.record(&k, &d, &o);
                out.insert(k, d.value);
            }
        }
        // Aliases decided before a composition of the same node take its pre-composition path.
        let redo: Vec<Nid> = self.precomp.keys().copied().collect();
        for n in redo {
            let k = Key::Node(n, Aspect::Field("aliases".into()));
            let (b, o, t) = (self.val(0, &k), self.val(1, &k), self.val(2, &k));
            let d = self.decide(&k, &b, &o, &t);
            self.out.rows.insert(k.clone(), d.row);
            out.insert(k, d.value);
        }
        out
    }

    /// Whether an edge kind is historical in dst's schema, or in src's when dst's does not know it: a tombstone keeps its
    /// historical out-edges ([AR §3.4] I39′).
    fn historical(&self, kind: &str) -> bool {
        self.st(1)
            .schema
            .edge(kind)
            .or_else(|| self.st(2).schema.edge(kind))
            .is_some_and(|e| e.class == crate::schema::EdgeClass::Historical)
    }

    /// Records a key's decision: its violation, and its conflict value when the merge lands one dst did not hold
    /// ([F12 §6.3]: the commit that introduces a conflict value carries its `Conflict` op).
    fn record(&mut self, k: &Key, d: &Decided, o: &KState) {
        if let Some(class) = d.violation {
            self.violation(class, Some(k.clone()));
        }
        if let KState::Conflict(c) = &d.value
            && d.violation.is_none()
            && !self.eq(k, &d.value, o)
        {
            self.out.conflicts.push((k.clone(), c.class.clone()));
        }
        self.out.rows.insert(k.clone(), d.row.clone());
    }

    fn violation(&mut self, class: &'static str, key: Option<Key>) {
        if self.cx.op == Op::Virtual {
            return;
        }
        let description = match &key {
            Some(k) => format!("{class} on {}", key_text(k, &|n| self.uid(n))),
            None => class.to_string(),
        };
        self.out.violations.push(Violation {
            class,
            code: violation_code(class),
            key,
            description,
            suggested: "moirai resolve the key with --take ours|theirs|base".into(),
        });
    }

    /// RS-007 over the merged live nodes ([RULES/merge-table] RS-007, MR-039, MR-040, CS-013; [F12 §7.4]; [F12 §5.3]
    /// VM-7; [AR §11] OQ-A-13): each merged node's hierarchy key (parent, order) is decided three-way by state from b,
    /// o and t, a two-sided key by the later origin of its sides' values ([`Ctx::origin`]) unless one side's value is
    /// order-only (13.5 (b)), and the result is repaired into a forest ([`threeway`]). The nodes an existence policy
    /// fixed (PR-007) and the tombstones take part as copied, and the repair never moves them. A key the repair reset,
    /// or under strict skipped, is MR-039's (CS-013); a two-sided key that lands at the other side's value gets one
    /// `MoveSkipped` hint (HT-004, 13.3 (b)), in canonical key order, none inside a virtual merge (VB-019).
    // spec: [RULES/merge-table] results
    // spec: [F12 §7.4]
    // spec: [F12 §5.3]
    // rule: HT-004
    fn hierarchy(&mut self, modes: &BTreeMap<Nid, Mode>) -> BTreeMap<Nid, Option<KVal>> {
        let hk = |n: Nid| Key::Node(n, Aspect::Hierarchy);
        let get = |st: &State, n: Nid| -> Option<KVal> { flat(&cval(st, n, &Aspect::Hierarchy)) };
        let merged: BTreeSet<Nid> = modes
            .iter()
            .filter(|(_, m)| matches!(m, Mode::Merged(_)))
            .map(|(n, _)| *n)
            .collect();
        for n in &merged {
            let k = hk(*n);
            let (b, o, t) = (self.val(0, &k), self.val(1, &k), self.val(2, &k));
            if !self.eq(&k, &o, &b) || !self.eq(&k, &t, &b) {
                self.out.rows.insert(k, "MR-040".into());
            }
        }
        let out = {
            // The nodes an existence policy fixed and the tombstones, at their copied value: immovable context for the
            // cycle repair.
            let mut init: BTreeMap<Nid, Option<KVal>> = BTreeMap::new();
            for (n, m) in modes {
                let i = match m {
                    Mode::Fixed(From::Base, _) | Mode::Tomb(From::Base, _) => 0,
                    Mode::Fixed(From::Ours, _) | Mode::Tomb(From::Ours, _) => 1,
                    Mode::Fixed(From::Theirs, _) | Mode::Tomb(From::Theirs, _) => 2,
                    Mode::Merged(_) | Mode::Absent => continue,
                };
                init.insert(*n, get(self.st(i), *n));
            }
            let side = |i: usize| -> BTreeMap<Nid, Option<KVal>> {
                merged.iter().map(|n| (*n, get(self.st(i), *n))).collect()
            };
            let uid = |n: Nid| self.uid(n);
            #[cfg(test)]
            let observed_uid = &uid;
            #[cfg(test)]
            let observed_origin = self.cx.origin.map(|origin| {
                move |side, n, live, value: &Option<KVal>| {
                    let result = origin(side, n, live, value);
                    i25p::origin(side, observed_uid(n), result);
                    result
                }
            });
            #[cfg(test)]
            let origin = if i25p::active() {
                observed_origin.as_ref().map(|f| f as Origin<'_>)
            } else {
                self.cx.origin
            };
            #[cfg(not(test))]
            let origin = self.cx.origin;
            let x = HInput {
                op: self.cx.op,
                merged: &merged,
                b: side(0),
                o: side(1),
                t: side(2),
                init,
                uid: &uid,
                origin,
                live: modes
                    .iter()
                    .filter(|(n, m)| match m {
                        Mode::Merged(_) => true,
                        Mode::Fixed(f, _) => {
                            let i = match f {
                                From::Base => 0,
                                From::Ours => 1,
                                From::Theirs => 2,
                            };
                            self.st(i).live(**n).is_some()
                        }
                        Mode::Tomb(..) | Mode::Absent => false,
                    })
                    .map(|(n, _)| *n)
                    .collect(),
                dead: [0, 1, 2].map(|i| {
                    merged
                        .iter()
                        .copied()
                        .filter(|n| self.st(i).live(*n).is_none())
                        .collect()
                }),
                strict: self.cx.strict,
            };
            threeway::hierarchy(&x)
        };
        for n in &out.skipped {
            self.skipped.insert(*n);
            self.out.rows.insert(hk(*n), "MR-039".into());
        }
        // One `MoveSkipped` hint per two-sided key that landed at the other side's value (13.3 (b)), in canonical key
        // order; none inside a virtual merge, which has no reply (VB-019).
        if self.cx.op != Op::Virtual {
            let mut hinted: Vec<(Nid, (usize, &'static str))> =
                out.hinted.iter().map(|(n, x)| (*n, *x)).collect();
            hinted.sort_by_cached_key(|(n, _)| {
                canonical_key(&hk(*n), &|m: Nid| self.uid(m), &self.st(1).schema)
            });
            for (n, (side, reason)) in hinted {
                let (took, other) = if side == 1 {
                    ("ours", "theirs")
                } else {
                    ("theirs", "ours")
                };
                let text = format!(
                    "{} took {took}; {other} skipped ({reason})",
                    key_text(&hk(n), &|m: Nid| self.uid(m))
                );
                self.hinted.push((
                    hk(n),
                    Hint {
                        class: "MoveSkipped",
                        text,
                    },
                ));
            }
        }
        out.values
    }

    /// Builds the candidate state ([RULES/merge-table] PR-009).
    // spec: [F08 §4] Candidate assembly preserves the creator of the selected node or prototype.
    fn assemble(
        &mut self,
        modes: &BTreeMap<Nid, Mode>,
        keys: BTreeMap<Key, KState>,
        hier: BTreeMap<Nid, Option<KVal>>,
    ) -> State {
        let mut st = State::default();
        for (k, v) in &keys {
            if let Key::Schema(i) = k {
                match v {
                    KState::Plain(Some(KVal::Item(it))) => {
                        st.schema.items.insert(i.clone(), it.clone());
                    }
                    KState::Plain(_) => {}
                    KState::Conflict(c) => {
                        if let Some(KVal::Item(it)) = flat(v) {
                            st.schema.items.insert(i.clone(), it);
                        }
                        st.schema_conflicts.insert(i.clone(), (**c).clone());
                    }
                }
            }
        }
        for (n, m) in modes {
            match m {
                Mode::Absent => {}
                Mode::Fixed(from, c) => {
                    let i = match from {
                        From::Base => 0,
                        From::Ours => 1,
                        From::Theirs => 2,
                    };
                    let mut x = self.st(i).nodes[n].clone();
                    x.conflicts.remove(&Aspect::Existence);
                    if let Some(c) = c {
                        x.conflicts.insert(Aspect::Existence, (**c).clone());
                    }
                    st.nodes.insert(*n, x);
                }
                Mode::Tomb(from, c) => {
                    let i = match from {
                        From::Base => 0,
                        From::Ours => 1,
                        From::Theirs => 2,
                    };
                    let mut x = self.st(i).nodes[n].clone();
                    x.conflicts.clear();
                    x.out.clear();
                    x.fields.remove("title");
                    for (k, v) in keys.range(Key::Node(*n, Aspect::Existence)..) {
                        let Key::Node(m, a) = k else { break };
                        if m != n {
                            break;
                        }
                        x.set_kstate(&st.schema, a, v.clone());
                    }
                    // The existence key keeps its conflict value on the tombstone ([F12 §6.3]).
                    if let Some(c) = c {
                        x.conflicts.insert(Aspect::Existence, (**c).clone());
                    }
                    st.nodes.insert(*n, x);
                }
                Mode::Merged(c) => {
                    let proto = [1, 2, 0]
                        .iter()
                        .find_map(|i| self.st(*i).nodes.get(n).filter(|x| x.live()))
                        .or_else(|| [1, 2, 0].iter().find_map(|i| self.st(*i).nodes.get(n)))
                        .expect("a merged uid is on some side")
                        .clone();
                    let mut x =
                        Node::new(proto.uid, &proto.kind, &st.schema, proto.creator.clone());
                    for (k, v) in keys.range(Key::Node(*n, Aspect::Existence)..) {
                        let Key::Node(m, a) = k else { break };
                        if m != n {
                            break;
                        }
                        x.set_kstate(&st.schema, a, v.clone());
                    }
                    if let Some(h) = hier.get(n) {
                        x.set_kstate(&st.schema, &Aspect::Hierarchy, KState::Plain(h.clone()));
                    }
                    if let Some(c) = c {
                        x.conflicts.insert(Aspect::Existence, (**c).clone());
                    }
                    st.nodes.insert(*n, x);
                }
            }
        }
        st
    }
}

/// A kind's automatic merge policy ([RULES/merge-table] `auto-policy`; [RULES/policy-keys] KF-032, PV-011): the value
/// of the policy data `merge.policy.<kind>` — `ours` and `theirs` resolve that kind's value conflicts to a side
/// (AP-002, AP-003), `delete-wins` and `resurrect` set its existence policy (AP-004, AP-005) — or `None` for `none`
/// (AP-001), the default. A value outside the table is a model bug.
// rule: AP-001, AP-002, AP-003, AP-004, AP-005
pub fn auto_policy<'a>(policies: &'a BTreeMap<String, String>, kind: &str) -> Option<&'a str> {
    let v = policies.get(kind).map(String::as_str)?;
    let row = rules()
        .table("auto-policy")
        .rows
        .iter()
        .find(|r| r.tok("value") == v)
        .unwrap_or_else(|| panic!("merge.policy.{kind} = {v} is not an auto-policy value"));
    (row.tok("effect") != "no-auto-resolution").then_some(v)
}

/// The land-or-stage decision of a merge's step 8 ([RULES/merge-table] `land-or-stage`, read as data;
/// [RULES/policy-keys] KF-031): `stage`, `land-conflicted` or `land`, from the numbers of violations and conflicts
/// and `strict` (`--strict` or `merge.strict`).
// spec: [AR §5a.7] step 8
pub fn land_or_stage(violations: usize, conflicts: usize, strict: bool) -> &'static str {
    let count = |cell: &str, n: usize| match cell {
        "any" => true,
        ">=1" => n >= 1,
        "0" => n == 0,
        other => panic!("land-or-stage count {other} has no implementation"),
    };
    let r = rules()
        .table("land-or-stage")
        .rows
        .iter()
        .find(|r| {
            count(r.tok("violations"), violations)
                && count(r.tok("conflicts"), conflicts)
                && match r.tok("strict") {
                    "any" => true,
                    "yes" => strict,
                    "no" => !strict,
                    other => panic!("land-or-stage strict {other} has no implementation"),
                }
        })
        .expect("land-or-stage is exhaustive");
    match r.tok("outcome") {
        "stage" => "stage",
        "land-conflicted" => "land-conflicted",
        "land" => "land",
        other => panic!("land-or-stage outcome {other} has no implementation"),
    }
}

/// Whether b → x is a strengthening of a schema item (CS-017): any change other than adding a kind, a field, an
/// enumeration value or an edge kind ([AR §2.12]; [F08 §8.1]).
fn strengthening(k: &Key, b: &Option<KVal>, x: &Option<KVal>) -> bool {
    if b == x {
        return false;
    }
    match (b, k) {
        // A policy row's every change is a strengthening, its addition included ([RULES/merge-table] MC-013, MR-055;
        // [F08 §8.5.6]: one atomic merge value).
        (
            None,
            Key::Schema(crate::schema::ItemKey::Query(_) | crate::schema::ItemKey::Policy(_)),
        ) => true,
        (None, Key::Schema(_)) => false,
        _ => true,
    }
}

/// The parent of a hierarchy value; `None` for a root and for `absent`.
fn parent_of(v: &Option<KVal>) -> Option<Nid> {
    match v {
        Some(KVal::Hierarchy { parent, .. }) => *parent,
        _ => None,
    }
}

/// The inputs of RS-007's hierarchy decision for one merge, as [`Engine::hierarchy`] computes them: every value is a
/// flat (parent, order) hierarchy value ([`flat`] of the key's canonical state), `None` for a root with no order and
/// for `absent`.
pub(crate) struct HInput<'a> {
    /// The operation (a merge, a `sync`, a virtual merge, a revert or a cherry-pick).
    pub op: Op,
    /// The merged nodes, those whose keys the merge decides key by key (live in the result, no existence policy).
    pub merged: &'a BTreeSet<Nid>,
    /// Each merged node's value in b.
    pub b: BTreeMap<Nid, Option<KVal>>,
    /// Each merged node's value in o (dst).
    pub o: BTreeMap<Nid, Option<KVal>>,
    /// Each merged node's value in t (src).
    pub t: BTreeMap<Nid, Option<KVal>>,
    /// The nodes an existence policy fixed and the tombstones, each at its value as copied from its side (RS-007 never
    /// moves them).
    pub init: BTreeMap<Nid, Option<KVal>>,
    /// The uid of a `#N` (RS-007's last tie-break is the least uid).
    pub uid: &'a dyn Fn(Nid) -> Uid,
    /// The origin of a side's value ([`Ctx::origin`]); `None` for a merge with no history, where every origin is
    /// (0, 0).
    pub origin: Option<Origin<'a>>,
    /// The merged nodes that are not live (absent, or a tombstone) in b, o and t: a flat value reads `None` for them
    /// as for a live root with no order.
    pub dead: [BTreeSet<Nid>; 3],
    /// The nodes live in the result: the merged nodes and the live nodes an existence policy fixed (a parent outside
    /// it is a `DanglingEdge`, V04).
    pub live: BTreeSet<Nid>,
    /// The merge's effective strict ([`Ctx::strict`]; `false` in a virtual merge).
    pub strict: bool,
}

/// RS-007's hierarchy decision for one merge: every merged node's final value, and the nodes whose key the cycle repair
/// reset or, under strict, skipped (MR-039: a `HierarchyCycle` violation on the key, CS-013).
pub(crate) struct HOutput {
    /// Each merged node's final (parent, order).
    pub values: BTreeMap<Nid, Option<KVal>>,
    /// The MR-039 keys' nodes.
    pub skipped: BTreeSet<Nid>,
    /// The two-sided keys that landed at the other side's value, each with the side whose value landed (1 o, 2 t) and
    /// the reason the other side's value was skipped (`cycle` or `dead-parent`): one `MoveSkipped` hint each (13.3
    /// (b)).
    pub hinted: BTreeMap<Nid, (usize, &'static str)>,
}

/// The text a key state holds for the text rule: `absent` reads as the empty text ([F12 §7.5]).
fn text_of(v: &KState) -> String {
    match flat(v) {
        Some(KVal::Value(Value::Text(s))) => s,
        // A dropped body never reaches this arm: diff3 is not run over it (CS-011). A body known only by a hash outside
        // the dropped set reaches Body::text's unreachable arm (BODY_DROP).
        Some(KVal::Body(b)) => b.text().to_string(),
        _ => String::new(),
    }
}

/// A merged text as the key's value: an empty result is `absent` ([F12 §7.5] "Empty result").
fn text_value(k: &Key, r: String) -> Option<KVal> {
    if r.is_empty() {
        return None;
    }
    Some(match k {
        Key::Node(_, Aspect::Body) => KVal::Body(crate::state::Body::Text(r)),
        _ => KVal::Value(Value::Text(r)),
    })
}

/// RS-005 `union3`: (b ∩ o ∩ t) ∪ (o − b) ∪ (t − b), each `absent` read as the empty set; empty is `absent`.
fn union3(b: &Option<KVal>, o: &Option<KVal>, t: &Option<KVal>) -> Option<KVal> {
    let elems = |v: &Option<KVal>| -> Vec<Value> {
        match v {
            Some(KVal::Value(Value::Set(s))) => s.clone(),
            Some(KVal::Value(x)) => vec![x.clone()],
            _ => Vec::new(),
        }
    };
    let (eb, eo, et) = (elems(b), elems(o), elems(t));
    let mut out: Vec<Value> = eb
        .iter()
        .filter(|x| eo.contains(x) && et.contains(x))
        .cloned()
        .collect();
    out.extend(eo.iter().filter(|x| !eb.contains(x)).cloned());
    out.extend(et.iter().filter(|x| !eb.contains(x)).cloned());
    Value::set(out).map(KVal::Value)
}

/// CP-009, CP-010: a glob's literal prefix runs to the last `/` before its first wildcard (`*`, `?`, `[`); when it
/// starts with an entry's `from`, that leading `from` becomes the entry's `to`, for each entry in order. A tagged
/// `applies_to` element rewrites its `path:` component only.
fn rewrite_glob(s: &str, shape: Shape, entries: &[PathMove]) -> String {
    let (tag, glob) = match shape {
        Shape::Tagged => match s.strip_prefix("path:") {
            Some(g) => ("path:", g),
            None => return s.to_string(),
        },
        _ => ("", s),
    };
    let mut g = glob.to_string();
    for m in entries.iter().filter(|m| m.from.root == "project") {
        let wild = g.find(['*', '?', '[']).unwrap_or(g.len());
        let lit_end = g[..wild].rfind('/').map_or(0, |i| i + 1);
        if g[..lit_end].starts_with(&m.from.text) {
            g = format!("{}{}", m.to.text, &g[m.from.text.len()..]);
        }
    }
    format!("{tag}{g}")
}

/// The structural class of a `conflict` cell, as a static name.
fn static_class(c: &str) -> &'static str {
    [
        "HierarchyCycle",
        "Cycle",
        "DanglingEdge",
        "DepthExceeded",
        "Cardinality",
        "SchemaConflict",
        "QueryInvalid",
        "QueryCycle",
        "PlanMask",
        "RemovedTextNotInBase",
        "IdCollision",
        "ImageParse",
        "NotFound",
        "TombstoneRemoved",
    ]
    .into_iter()
    .find(|x| *x == c)
    .unwrap_or_else(|| panic!("{c} is not a structural class"))
}

/// The key text of [F12 §6.6] with `#N` for nodes (output form).
pub fn key_text(k: &Key, uid: &dyn Fn(Nid) -> Uid) -> String {
    let _ = uid;
    match k {
        Key::Schema(i) => i.text(),
        Key::Node(n, a) => match a {
            Aspect::Existence => format!("{n}.existence"),
            Aspect::Status => format!("{n}.status"),
            Aspect::Hierarchy => format!("{n}.parent"),
            Aspect::Observation => format!("{n}.observation"),
            Aspect::Body => format!("{n}.body"),
            Aspect::Field(f) | Aspect::Counter(f) => format!("{n}.{f}"),
            Aspect::Edge(e) => format!("edge:{n}:{}:{}", e.kind, e.dst),
        },
    }
}

/// The canonical order of keys for emission ([F13 §5] VO-2): by the canonical key of [F07 §10.3].
pub fn canonical_key(k: &Key, uid: &dyn Fn(Nid) -> Uid, schema: &Schema) -> canon::CKey {
    match k {
        Key::Schema(i) => canon::schema_ckey(i),
        Key::Node(n, a) => {
            let sym =
                matches!(a, Aspect::Edge(e) if schema.edge(&e.kind).is_some_and(|x| x.symmetric));
            canon::node_ckey(uid(*n), a, uid, sym)
        }
    }
}

/// A typed merge before its validators ([RULES/merge-table] PR-009): the candidate with the typed rules' conflicts and
/// violations in canonical key order ([F13 §5] VO-2), the keys RS-007's cycle repair reset or skipped, and the three
/// states the merge read (the re-keyed side as the re-key left it), which the validators read as the sides.
pub struct Pending<'a> {
    s: [Cow<'a, State>; 3],
    /// The candidate and the typed rules' records.
    pub m: Merged,
    /// The nodes whose hierarchy key RS-007's cycle repair reset or skipped (MR-039), which V01 reports.
    pub skipped: BTreeSet<Nid>,
    /// The uid of every `#N` the three states hold or the merge allocated.
    pub(crate) uids: BTreeMap<Nid, Uid>,
    /// The typed step's hints with the keys they name ([`Engine::hierarchy`]), listed before the validators' ones.
    hinted: Vec<(Key, Hint)>,
}

impl Pending<'_> {
    /// Drops the typed records of the keys `settled` names — keys a staged resolution set on the candidate
    /// ([F12 §9.4] step 2): their conflicts, their violations (DM-012 `NotFound` included) and, for a hierarchy key,
    /// the reset or skipped key V01 would report and its hint. The value such a key now holds is re-checked by the
    /// validators ([F12 §6.5] "On a violation's key").
    pub fn settle(&mut self, settled: &dyn Fn(&Key) -> bool) {
        self.m.conflicts.retain(|(k, _)| !settled(k));
        self.m
            .violations
            .retain(|v| v.key.as_ref().is_none_or(|k| !settled(k)));
        self.skipped
            .retain(|n| !settled(&Key::Node(*n, Aspect::Hierarchy)));
        self.hinted.retain(|(k, _)| !settled(k));
        #[cfg(test)]
        i25p::record_r1059_allocations("settled", &self.m.violations);
    }

    /// The validators V01–V13 of [F13 §5] on the candidate, in their order after the typed records, over the merge's
    /// own three states as the sides; none inside a virtual merge (VM-3).
    // spec: [F13 §5] I37′
    pub fn validate(mut self, cx: &Ctx<'_>) -> Merged {
        #[cfg(test)]
        i25p::validation_entry(&self, cx);
        let hinted = std::mem::take(&mut self.hinted);
        self.m.hints.extend(hinted.into_iter().map(|(_, h)| h));
        if cx.op != Op::Virtual {
            let uids = &self.uids;
            let uid = |n: Nid| uids.get(&n).copied().unwrap_or_else(|| (cx.uid)(n));
            let skipped: Vec<Nid> = self.skipped.iter().copied().collect();
            let v = crate::mvalid::validate(
                &mut self.m.st,
                [&self.s[0], &self.s[1], &self.s[2]],
                cx.op,
                cx.dst_plan,
                &skipped,
                &uid,
            );
            self.m.conflicts.extend(v.conflicts);
            #[cfg(test)]
            {
                i25p::record_r1059_allocations("pre-append", &self.m.violations);
                i25p::record_r1059_allocations("fresh", &v.violations);
            }
            self.m.violations.extend(v.violations);
            #[cfg(test)]
            i25p::record_r1059_allocations("post-append", &self.m.violations);
            // The typed step's hints first, then V13's ([F13 §5] VO-2).
            self.m.hints.extend(v.hints);
        }
        #[cfg(test)]
        {
            i25p::record_r1059_allocations("validation-exit", &self.m.violations);
            i25p::validation_exit(&self, cx);
        }
        self.m
    }
}

/// The typed part of the three-way merge of b (base), o (dst) and t (src) ([F12 §7]; [RULES/merge-table] §10 PR-004 to
/// PR-009): the re-key, the existence keys, every other key and the hierarchy keys (RS-007); the validators are
/// [`Pending::validate`]'s.
// spec: [F13 §3.3] I8
// rule: PR-005, PR-006, PR-007, PR-008, PR-009, PR-016, PR-017
// rule: VB-009, VB-010, VB-011, VB-012, VB-019
pub fn typed<'a>(
    b: &'a State,
    o: &'a State,
    t: &'a State,
    cx: &Ctx<'_>,
    fresh: &mut Fresh,
) -> Pending<'a> {
    #[cfg(test)]
    i25p::typed_entry([b, o, t], cx, fresh);
    let mut e = Engine {
        s: [Cow::Borrowed(b), Cow::Borrowed(o), Cow::Borrowed(t)],
        cx,
        fresh,
        out: Merged {
            st: State::default(),
            conflicts: Vec::new(),
            violations: Vec::new(),
            hints: Vec::new(),
            rows: BTreeMap::new(),
        },
        precomp: BTreeMap::new(),
        skipped: BTreeSet::new(),
        hinted: Vec::new(),
    };
    e.rekey();
    let modes = e.existence();
    let keys = e.keys(&modes);
    let hier = e.hierarchy(&modes);
    let st = e.assemble(&modes, keys, hier);
    let mut uids: BTreeMap<Nid, Uid> = e.fresh.uid.clone();
    for s in &e.s {
        for (n, x) in &s.nodes {
            uids.insert(*n, x.uid);
        }
    }
    let Engine {
        s,
        mut out,
        skipped,
        hinted,
        ..
    } = e;
    // Emission order ([F13 §5] VO-2): the typed rules' conflicts and violations in canonical key order; the
    // validators follow in their order.
    let uid = |n: Nid| uids.get(&n).copied().unwrap_or_else(|| (cx.uid)(n));
    out.conflicts
        .sort_by_cached_key(|(k, _)| canonical_key(k, &uid, &st.schema));
    out.violations
        .sort_by_cached_key(|v| v.key.as_ref().map(|k| canonical_key(k, &uid, &st.schema)));
    out.st = st;
    let pending = Pending {
        s,
        m: out,
        skipped,
        uids,
        hinted,
    };
    #[cfg(test)]
    i25p::typed_exit(&pending, cx);
    pending
}

/// The typed three-way merge of b (base), o (dst) and t (src) ([F12 §7]; [RULES/merge-table] §10 PR-004 to PR-010),
/// with the validators of [F13 §5] run on the candidate unless the merge is virtual.
// rule: PR-010
pub fn merge(b: &State, o: &State, t: &State, cx: &Ctx<'_>, fresh: &mut Fresh) -> Merged {
    typed(b, o, t, cx, fresh).validate(cx)
}

#[cfg(test)]
pub(crate) mod i25p {
    use super::*;
    use canon::{CKey, CVal, Cs};
    use std::cell::RefCell;

    #[derive(Debug, PartialEq, Eq)]
    pub(crate) struct NodeFact {
        pub kind: String,
        pub live: bool,
        pub parent: Option<Uid>,
        pub order: Option<String>,
    }

    #[derive(Debug, PartialEq, Eq)]
    pub(crate) struct Projection {
        pub values: Cs,
        pub nodes: BTreeMap<Uid, NodeFact>,
    }

    pub(crate) fn project(st: &State, fallback: &dyn Fn(Nid) -> Uid) -> Projection {
        let uid = |n| st.nodes.get(&n).map_or_else(|| fallback(n), |x| x.uid);
        let nodes: BTreeMap<_, _> = st
            .nodes
            .values()
            .map(|x| {
                (
                    x.uid,
                    NodeFact {
                        kind: x.kind.clone(),
                        live: x.live(),
                        parent: x.parent.map(uid),
                        order: x.order.clone(),
                    },
                )
            })
            .collect();
        assert_eq!(nodes.len(), st.nodes.len(), "duplicate canonical node UID");
        let mut values = canon::canonical_state(st, &uid);
        // Plain observations are separate fields in the durable projection and one key in EP-MG.
        for (&n, x) in &st.nodes {
            if x.kind != "artifact" {
                continue;
            }
            for f in crate::state::OBSERVATION {
                values.remove(&canon::node_ckey(
                    x.uid,
                    &Aspect::Field(f.into()),
                    &uid,
                    false,
                ));
            }
            let observation = cval(st, n, &Aspect::Observation);
            if let Some(value) = canon::kstate_cval(&Aspect::Observation, &observation, &uid) {
                values.insert(
                    canon::node_ckey(x.uid, &Aspect::Observation, &uid, false),
                    value,
                );
            }
        }
        Projection { values, nodes }
    }

    #[derive(Debug, PartialEq)]
    pub(crate) struct Result {
        pub state: Projection,
        pub conflicts: Vec<(CKey, Key, String)>,
        pub violations: Vec<(Option<CKey>, Violation)>,
        pub hints: Vec<Hint>,
        pub skipped: BTreeSet<Uid>,
        pub keyed_hints: Vec<(CKey, Hint)>,
        pub declarations: Vec<DeclarationFact>,
        pub r1059_rows: Vec<DeclarationRowFact>,
        pub r1059_events: Vec<&'static str>,
    }

    #[derive(Debug, PartialEq)]
    pub(crate) struct DeclarationFact {
        pub key: Key,
        pub value: KState,
        pub active: Option<crate::schema::EdgeItem>,
        pub decision: Option<String>,
    }

    #[derive(Debug, PartialEq)]
    pub(crate) struct DeclarationRowFact {
        pub row: crate::state::EdgeKey,
        pub source: Uid,
        pub destination: Uid,
        pub source_live: bool,
        pub destination_live: bool,
        pub properties: KState,
        pub declaration: Option<crate::schema::EdgeItem>,
    }

    #[derive(Debug, PartialEq)]
    pub(crate) struct DeclarationOverlay {
        pub total: usize,
        pub admitted: BTreeMap<Key, KState>,
    }

    #[derive(Debug, Default)]
    pub(crate) struct DeclarationTrace {
        pub events: Vec<&'static str>,
        pub overlay: Option<DeclarationOverlay>,
        pub allocations: Vec<(&'static str, Vec<usize>)>,
    }

    #[derive(Default)]
    struct DeclarationCapture {
        names: Vec<String>,
        rows: Vec<(Nid, crate::state::EdgeKey)>,
        live_origin: bool,
        trace: DeclarationTrace,
    }

    #[derive(Debug)]
    pub(crate) struct Context {
        pub op: Op,
        pub strict: bool,
        pub policy: Option<String>,
        pub dst_main: bool,
        pub dst_plan: bool,
        pub auto: BTreeMap<String, String>,
        pub dropped: BTreeSet<[u8; 16]>,
        pub seed: BTreeMap<Nid, Uid>,
        pub known: BTreeMap<Nid, (Uid, Option<Nid>)>,
    }

    #[derive(Debug)]
    pub(crate) struct Frame {
        pub context: Context,
        pub raw: [Projection; 3],
        pub effective: Option<[Projection; 3]>,
        pub uids: BTreeMap<Nid, Uid>,
        pub origins: BTreeMap<(usize, Uid), MoveKey>,
        pub typed: Option<Result>,
        pub validation_entry: Option<Result>,
        pub validated: Option<Result>,
    }

    thread_local! {
        static CAPTURE: RefCell<Option<Vec<Frame>>> = const { RefCell::new(None) };
        static DECLARATIONS: RefCell<Option<DeclarationCapture>> = const { RefCell::new(None) };
    }

    struct CaptureGuard;

    impl Drop for CaptureGuard {
        fn drop(&mut self) {
            CAPTURE.with_borrow_mut(|capture| {
                capture.take();
            });
            DECLARATIONS.with_borrow_mut(|capture| {
                capture.take();
            });
        }
    }

    pub(crate) fn capture<T>(run: impl FnOnce() -> T) -> (T, Vec<Frame>) {
        CAPTURE.with_borrow_mut(|capture| {
            assert!(capture.is_none(), "nested I25′ capture");
            *capture = Some(Vec::new());
        });
        let _guard = CaptureGuard;
        let result = run();
        let frames = CAPTURE.with_borrow_mut(|capture| capture.take().unwrap());
        (result, frames)
    }

    pub(crate) fn capture_r1059<T>(
        names: &[&str],
        rows: &[(Nid, crate::state::EdgeKey)],
        live_origin: bool,
        run: impl FnOnce() -> T,
    ) -> (T, Vec<Frame>, DeclarationTrace) {
        let ((answer, trace), frames) = capture(|| {
            DECLARATIONS.with_borrow_mut(|requested| {
                *requested = Some(DeclarationCapture {
                    names: names.iter().map(|name| (*name).to_owned()).collect(),
                    rows: rows.to_vec(),
                    live_origin,
                    trace: DeclarationTrace::default(),
                });
            });
            let answer = run();
            let trace = DECLARATIONS.with_borrow_mut(|capture| capture.take().unwrap().trace);
            (answer, trace)
        });
        (answer, frames, trace)
    }

    pub(crate) fn record_r1059_event(event: &'static str) {
        DECLARATIONS.with_borrow_mut(|capture| {
            if let Some(capture) = capture {
                capture.trace.events.push(event);
            }
        });
    }

    pub(crate) fn record_r1059_overlay(overlay: &BTreeMap<Key, KState>) {
        DECLARATIONS.with_borrow_mut(|capture| {
            let Some(capture) = capture else { return };
            let admitted = capture
                .names
                .iter()
                .filter_map(|name| {
                    let key = Key::Schema(crate::schema::ItemKey::Edge(name.clone()));
                    overlay.get(&key).map(|value| (key, value.clone()))
                })
                .collect();
            let actual = DeclarationOverlay {
                total: overlay.len(),
                admitted,
            };
            assert!(capture.trace.overlay.replace(actual).is_none());
        });
    }

    pub(super) fn record_r1059_allocations(where_: &'static str, reports: &[Violation]) {
        DECLARATIONS.with_borrow_mut(|capture| {
            if let Some(capture) = capture.as_mut().filter(|c| c.live_origin) {
                let actual = reports
                    .iter()
                    .map(|v| v.description.as_ptr() as usize)
                    .collect();
                capture.trace.allocations.push((where_, actual));
            }
        });
    }

    pub(crate) fn frame_count() -> Option<usize> {
        CAPTURE.with_borrow(|slot| slot.as_ref().map(Vec::len))
    }

    pub(super) fn active() -> bool {
        CAPTURE.with_borrow(Option::is_some)
    }

    pub(super) fn typed_entry(raw: [&State; 3], cx: &Ctx<'_>, fresh: &Fresh) {
        CAPTURE.with_borrow_mut(|capture| {
            let Some(frames) = capture else { return };
            assert!(frames.last().is_none_or(|f| f.validated.is_some()));
            let uid = |n| fresh.uid.get(&n).copied().unwrap_or_else(|| (cx.uid)(n));
            let known = raw
                .iter()
                .flat_map(|st| st.nodes.keys().copied())
                .map(|n| {
                    let u = (cx.uid)(n);
                    (n, (u, (cx.nid)(u)))
                })
                .collect();
            frames.push(Frame {
                context: Context {
                    op: cx.op,
                    strict: cx.strict,
                    policy: cx.policy.map(String::from),
                    dst_main: cx.dst_main,
                    dst_plan: cx.dst_plan,
                    auto: cx.auto.clone(),
                    dropped: cx.dropped.clone(),
                    seed: fresh.uid.clone(),
                    known,
                },
                raw: raw.map(|st| project(st, &uid)),
                effective: None,
                uids: BTreeMap::new(),
                origins: BTreeMap::new(),
                typed: None,
                validation_entry: None,
                validated: None,
            });
        });
    }

    pub(super) fn origin(side: usize, uid: Uid, order: MoveKey) {
        CAPTURE.with_borrow_mut(|capture| {
            let frame = capture.as_mut().unwrap().last_mut().unwrap();
            if let Some(previous) = frame.origins.insert((side, uid), order) {
                assert_eq!(previous, order, "different origins for one hierarchy value");
            }
        });
    }

    fn result(p: &Pending<'_>, uid: &dyn Fn(Nid) -> Uid) -> Result {
        let key = |k: &Key| canonical_key(k, uid, &p.m.st.schema);
        Result {
            state: project(&p.m.st, uid),
            conflicts: p
                .m
                .conflicts
                .iter()
                .map(|(k, class)| (key(k), k.clone(), class.clone()))
                .collect(),
            violations: p
                .m
                .violations
                .iter()
                .map(|v| (v.key.as_ref().map(key), v.clone()))
                .collect(),
            hints: p.m.hints.clone(),
            skipped: p.skipped.iter().copied().map(uid).collect(),
            keyed_hints: p.hinted.iter().map(|(k, h)| (key(k), h.clone())).collect(),
            declarations: DECLARATIONS.with_borrow(|capture| {
                capture
                    .iter()
                    .flat_map(|capture| &capture.names)
                    .map(|name| {
                        let key = Key::Schema(crate::schema::ItemKey::Edge(name.clone()));
                        DeclarationFact {
                            value: p.m.st.kstate(&key),
                            active: p.m.st.schema.edge(name).cloned(),
                            decision: p.m.rows.get(&key).cloned(),
                            key,
                        }
                    })
                    .collect()
            }),
            r1059_rows: DECLARATIONS.with_borrow(|capture| {
                capture
                    .iter()
                    .flat_map(|capture| &capture.rows)
                    .map(|(src, row)| {
                        let dst = row.dst;
                        DeclarationRowFact {
                            row: row.clone(),
                            source: uid(*src),
                            destination: uid(dst),
                            source_live: p.m.st.live(*src).is_some(),
                            destination_live: p.m.st.live(dst).is_some(),
                            properties: p.m.st.kstate(&Key::Node(*src, Aspect::Edge(row.clone()))),
                            declaration: p.m.st.schema.edge(&row.kind).cloned(),
                        }
                    })
                    .collect()
            }),
            r1059_events: DECLARATIONS.with_borrow(|capture| {
                capture
                    .as_ref()
                    .map_or_else(Vec::new, |capture| capture.trace.events.clone())
            }),
        }
    }

    fn record(
        p: &Pending<'_>,
        cx: &Ctx<'_>,
        snapshot: impl FnOnce(&mut Frame, &dyn Fn(Nid) -> Uid),
    ) {
        CAPTURE.with_borrow_mut(|capture| {
            let Some(frames) = capture else { return };
            let frame = frames.last_mut().expect("validate without a typed entry");
            assert_eq!(frame.context.op, cx.op, "typed/validation op");
            assert_eq!(frame.context.strict, cx.strict, "typed/validation strict");
            let uid = |n| p.uids.get(&n).copied().unwrap_or_else(|| (cx.uid)(n));
            snapshot(frame, &uid);
        });
    }

    pub(super) fn typed_exit(p: &Pending<'_>, cx: &Ctx<'_>) {
        record(p, cx, |frame, uid| {
            assert!(frame.typed.is_none());
            frame.effective = Some(std::array::from_fn(|i| project(&p.s[i], uid)));
            frame.uids.clone_from(&p.uids);
            frame.typed = Some(result(p, uid));
        });
    }

    pub(super) fn validation_entry(p: &Pending<'_>, cx: &Ctx<'_>) {
        record(p, cx, |frame, uid| {
            assert!(frame.typed.is_some() && frame.validation_entry.is_none());
            frame.validation_entry = Some(result(p, uid));
        });
    }

    pub(super) fn validation_exit(p: &Pending<'_>, cx: &Ctx<'_>) {
        record(p, cx, |frame, uid| {
            assert!(frame.validation_entry.is_some() && frame.validated.is_none());
            frame.validated = Some(result(p, uid));
        });
    }

    pub(crate) fn approximately(a: Option<&CVal>, b: Option<&CVal>) -> bool {
        if a == b {
            return true;
        }
        let (
            Some(CVal::Conflict {
                class: ac,
                base: ab,
                ours: ao,
                theirs: at,
                prov: ap,
            }),
            Some(CVal::Conflict {
                class: bc,
                base: bb,
                ours: bo,
                theirs: bt,
                prov: bp,
            }),
        ) = (a, b)
        else {
            return false;
        };
        let reflected = matches!(
            (ap, bp),
            (None, None)
                | (Some(Side::Ours), Some(Side::Theirs))
                | (Some(Side::Theirs), Some(Side::Ours))
        );
        ac == bc && ab == bb && ao == bt && at == bo && reflected
    }

    pub(crate) struct ExistenceException {
        pub key: CKey,
        pub value: CVal,
        pub kind: &'static str,
        pub policy: &'static str,
    }

    fn allowed_existence(
        e: &ExistenceException,
        context: &Context,
        input: &[Projection; 3],
        key: &CKey,
        value: &CVal,
    ) -> bool {
        let CKey::Node { uid, class: 1, .. } = key else {
            return false;
        };
        if &e.key != key || &e.value != value {
            return false;
        }
        let Some(b) = input[0].nodes.get(uid) else {
            return false;
        };
        if !b.live || b.kind != e.kind {
            return false;
        }
        let policy = context
            .policy
            .as_deref()
            .or_else(|| context.auto.get(e.kind).map(String::as_str))
            .unwrap_or(match e.kind {
                "task" | "finding" => "delete-wins",
                "note" | "doc" => "resurrect",
                _ => "none",
            });
        policy == e.policy
            && [(1, 2), (2, 1)].into_iter().any(|(live, deleted)| {
                input[live]
                    .nodes
                    .get(uid)
                    .is_some_and(|x| x.live && x.kind == e.kind)
                    && input[deleted]
                        .nodes
                        .get(uid)
                        .is_some_and(|x| !x.live && x.kind == e.kind)
                    && input[0]
                        .values
                        .keys()
                        .chain(input[live].values.keys())
                        .any(|owned| {
                            owned != key
                                && matches!(owned, CKey::Node { uid: owner, .. } if owner == uid)
                                && input[0].values.get(owned) != input[live].values.get(owned)
                        })
            })
    }

    // The focused negatives exercise the production equivalence relation directly.
    pub(crate) fn probe_approx(
        st: &State,
        cx: &Ctx<'_>,
        key: &Key,
        a: &KState,
        b: &KState,
    ) -> bool {
        let e = Engine {
            s: [Cow::Borrowed(st), Cow::Borrowed(st), Cow::Borrowed(st)],
            cx,
            fresh: &mut Fresh::default(),
            out: Merged {
                st: State::default(),
                conflicts: Vec::new(),
                violations: Vec::new(),
                hints: Vec::new(),
                rows: BTreeMap::new(),
            },
            precomp: BTreeMap::new(),
            skipped: BTreeSet::new(),
            hinted: Vec::new(),
        };
        e.approx(key, a, b)
    }

    pub(super) fn protected_conflicts(
        frame: &Frame,
        expected_base: &Projection,
        exceptions: &[ExistenceException],
    ) -> Vec<(CKey, &'static str)> {
        let input = frame.effective.as_ref().unwrap();
        let typed = frame.typed.as_ref().unwrap();
        let mut keys: BTreeSet<_> = input
            .iter()
            .flat_map(|p| p.values.keys())
            .chain(frame.raw[0].values.keys())
            .chain(expected_base.values.keys())
            .chain(typed.state.values.keys())
            .collect();
        keys.extend(typed.conflicts.iter().map(|(k, _, _)| k));
        let bad = |key: &CKey| {
            let mut errors = Vec::new();
            if frame.raw[0].values.get(key) != expected_base.values.get(key) {
                errors.push((
                    key.clone(),
                    "raw base does not match the independent witness",
                ));
            }
            let [b, o, t] = input.each_ref().map(|p| p.values.get(key));
            let untouched = |side| {
                if matches!(b, Some(CVal::Conflict { .. })) {
                    approximately(b, side)
                } else {
                    b == side
                }
            };
            let value = typed.state.values.get(key);
            let record_count = typed.conflicts.iter().filter(|(k, _, _)| k == key).count();
            if let Some(v @ CVal::Conflict { class, .. }) = value {
                let carried = [b, o, t].contains(&value);
                let applicable = exceptions
                    .iter()
                    .any(|e| allowed_existence(e, &frame.context, input, key, v));
                if (untouched(o) || untouched(t)) && !carried && !applicable {
                    errors.push((key.clone(), "new typed value on a protected key"));
                }
                if record_count > 1 || (record_count == 0 && value != o) {
                    errors.push((key.clone(), "missing or duplicate typed conflict record"));
                }
                if typed
                    .conflicts
                    .iter()
                    .any(|(k, _, c)| k == key && class != c)
                {
                    errors.push((key.clone(), "typed conflict record has the wrong class"));
                }
            } else if record_count != 0 {
                errors.push((key.clone(), "stray typed conflict record on a plain key"));
            }
            errors
        };
        keys.into_iter().flat_map(bad).collect()
    }
}

#[cfg(test)]
// spec: [F13 §3.5] I25′
pub(crate) fn i25p_untouched_no_conflict(
    frame: &i25p::Frame,
    expected_base: &i25p::Projection,
    exceptions: &[i25p::ExistenceException],
) -> Vec<(canon::CKey, &'static str)> {
    i25p::protected_conflicts(frame, expected_base, exceptions)
}

/// The canonical key order of a `#N` key set for tests and callers.
pub fn key_order(keys: &[Key], uid: &dyn Fn(Nid) -> Uid, schema: &Schema) -> Vec<Key> {
    let mut v = keys.to_vec();
    v.sort_by_cached_key(|k| canonical_key(k, uid, schema));
    v
}

impl Node {
    /// Sets one aspect's state as a merge result: a conflict value with its provisional member value, or a plain
    /// value ([F12 §6.3]).
    pub fn set_kstate(&mut self, schema: &Schema, a: &Aspect, v: KState) {
        self.conflicts.remove(a);
        let plain = match v {
            KState::Plain(p) => p,
            KState::Conflict(c) => {
                let p = flat(&KState::Conflict(c.clone()));
                self.conflicts.insert(a.clone(), *c);
                p
            }
        };
        self.put_value(schema, a, plain);
    }
}

/// Resolved operands of a fresh, authorized, non-preview staging attempt.
/// The caller establishes ordinary command eligibility, including the absence of a source
/// conflict refusal before step 0 of a merge into `main`, independently of the reply.
#[derive(Clone, Copy, Debug)]
pub enum I41pAttempt<'a> {
    /// A merge from `src` into `dst`.
    Merge {
        /// Full destination ref name.
        dst: &'a str,
        /// Full source ref name.
        src: &'a str,
    },
    /// A sync from `main` into `lane`.
    Sync {
        /// Full lane ref name.
        lane: &'a str,
    },
}

type StagePair<'a> = (&'a str, &'a str);

fn live_stages(dag: &Dag) -> Result<BTreeMap<StagePair<'_>, &Ref>, String> {
    let mut stages = BTreeMap::new();
    for row in dag.live_refs() {
        let name = row.name.strip_prefix("merge/");
        if name.is_some() != (row.kind == RefKind::Merge) {
            return Err(format!("invalid staging namespace for {}", row.name));
        }
        let Some(name) = name else { continue };
        let Some((dst, src)) = name.split_once("/from/") else {
            return Err(format!("invalid staging pair in {}", row.name));
        };
        if check_branch_name(dst).is_err() || src.split('/').any(|s| s.is_empty() || s == "from") {
            return Err(format!("invalid staging pair in {}", row.name));
        }
        if stages.insert((dst, src), row).is_some() {
            return Err(format!("duplicate live staging pair in {}", row.name));
        }
    }
    Ok(stages)
}

/// Check staging names, pair isolation and reply attribution against two DAG observations.
// spec: [F13 §3.5] I41′
pub fn i41p_staging_per_pair(
    before: &Dag,
    after: &Dag,
    attempt: I41pAttempt<'_>,
    reply: &Reply,
) -> Result<(), String> {
    let old = live_stages(before)?;
    let new = live_stages(after)?;
    let (dst, src, kind) = match attempt {
        I41pAttempt::Merge { dst, src } => (dst, src, "merge"),
        I41pAttempt::Sync { lane } => (lane, "main", "sync"),
    };
    let destination = before.live(dst).ok_or("missing attempt destination")?;
    let source = before.live(src).ok_or("missing attempt source")?;
    let primary = (dst, src);
    let step0 = (dst == "main"
        && matches!(source.kind, RefKind::Work | RefKind::Plan)
        && source
            .tip
            .is_some_and(|t| !before.ancestors(destination.tip).contains(&t))
        && destination
            .tip
            .is_some_and(|t| !before.ancestors(source.tip).contains(&t)))
    .then_some((src, "main"));

    let collision = old
        .get(&primary)
        .or_else(|| step0.and_then(|pair| old.get(&pair)));
    let refusal = reply
        .error
        .as_ref()
        .filter(|error| error.code == "staging_exists");
    if let Some(row) = collision {
        let Some(refusal) = refusal else {
            return Err(format!("expected staging_exists for {}", row.name));
        };
        if reply.outcome != Outcome::Refused || reply.exit != 6 || refusal.exit != 6 {
            return Err("invalid staging_exists refusal".into());
        }
        if refusal.get_str("staging_ref") != Some(row.name.as_str()) {
            return Err("staging_exists names the wrong pair".into());
        }
        return if before.refs == after.refs && before.commits == after.commits {
            Ok(())
        } else {
            Err("staging_exists changed refs or commits".into())
        };
    }
    if refusal.is_some() {
        return Err("staging_exists without an open eligible pair".into());
    }
    for (pair, row) in &old {
        if new.get(pair) != Some(row) {
            return Err(format!("changed an existing staging ref {}", row.name));
        }
    }

    let mut added = new.iter().filter(|(pair, _)| !old.contains_key(*pair));
    if reply.outcome != Outcome::Staged {
        return if added.next().is_none() {
            Ok(())
        } else {
            Err("created a live stage without a staged reply".into())
        };
    }
    let Some((&pair, &stage)) = added.next() else {
        return Err("staged reply without a new live stage".into());
    };
    if added.next().is_some() || before.refs.contains_key(&stage.id) {
        return Err("staged reply must have one fresh staging ref".into());
    }
    let Data::Merge(data) = &reply.data else {
        return Err("staged reply is missing merge data".into());
    };
    let seq = reply.commit.ok_or("staged reply is missing its commit")?;
    if data.staging_ref.as_deref() != Some(stage.name.as_str()) || stage.tip != Some(seq) {
        return Err("staged reply does not identify the new staging ref and tip".into());
    }

    let (stage_dst, src_tip, kind) = if Some(pair) == step0 {
        if !data
            .sync
            .as_ref()
            .is_some_and(|sync| sync.outcome == "staged" && sync.commit == Some(seq))
        {
            return Err("staged step 0 is missing its sync commit in the reply".into());
        }
        (source, destination.tip, "sync")
    } else if pair == primary {
        let src_tip = if step0.is_some() {
            let sync_tip = after.live(src).and_then(|row| row.tip);
            let landed = sync_tip.is_some_and(|tip| {
                !before.commits.contains_key(&tip)
                    && after
                        .commits
                        .get(&tip)
                        .is_some_and(|c| c.kind == "sync" && c.ref_id == source.id)
            });
            if sync_tip == source.tip
                || !landed
                || !data
                    .sync
                    .as_ref()
                    .is_some_and(|sync| sync.outcome == "landed" && sync.commit == sync_tip)
            {
                return Err("merge staged after step 0 without a landed sync".into());
            }
            sync_tip
        } else {
            source.tip
        };
        (destination, src_tip, kind)
    } else {
        return Err("new stage belongs to a different pair".into());
    };
    let parents = [stage_dst.tip, src_tip].into_iter().flatten();
    let commit = after.commits.get(&seq).ok_or("missing staged commit")?;
    if before.commits.contains_key(&seq)
        || commit.seq != seq
        || commit.ref_id != stage.id
        || commit.kind != kind
        || !commit.parents.iter().copied().eq(parents)
        || stage.fork != stage_dst.tip
        || after
            .live(pair.0)
            .is_none_or(|row| row.tip != stage_dst.tip)
    {
        return Err("new stage does not hold the expected commit for its pair".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
pub(crate) mod threeway;
