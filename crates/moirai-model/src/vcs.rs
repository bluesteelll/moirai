//! Commit identity, ancestry and bases by definition ([F12 §3]–§5; [F07 §12.1]; [60 §4.2] "LCA and the virtual
//! base", "ahead/behind `main`"): full ancestor sets, maximal common ancestors ordered by (gen, commit id), the
//! recursive virtual base built by materialising each LCA's state and merging them with the typed rules, the origin
//! walk of RS-007's hierarchy values ([`Dag::origin`]), revisions, and ahead/behind as the size of an ancestor-set
//! difference.

use crate::canon::{self, Header};
use crate::dag::{Commit, Dag, Ref, RefKind};
use crate::err::{Refusal, Res};
use crate::merge::{self, Ctx, Fresh, MoveKey, Op};
use crate::state::{Alloc, Aspect, Changeset, KState, KVal, Key, State, touched};
use crate::value::{Nid, Uid, hex};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

impl Dag {
    /// The order key of a commit: (gen, id) ([F12 §4.1]).
    pub fn order_key(&self, c: u64) -> (u32, [u8; 32]) {
        let x = &self.commits[&c];
        (x.generation, x.id)
    }

    /// The maximal elements of a set of commits — those that are no parent of another member, which for a set closed
    /// under ancestry are those no member descends from — sorted ascending by (gen, id) ([F12 §4.2]).
    pub fn maximal(&self, set: &BTreeSet<u64>) -> Vec<u64> {
        let parents: BTreeSet<u64> = set
            .iter()
            .flat_map(|c| self.commits[c].parents.iter().copied())
            .collect();
        let mut v: Vec<u64> = set
            .iter()
            .copied()
            .filter(|c| !parents.contains(c))
            .collect();
        v.sort_by_key(|c| self.order_key(*c));
        v
    }

    /// LCA(x, y): the maximal elements of anc*(x) ∩ anc*(y), ascending by (gen, id); empty when x or y is ε
    /// ([F12 §4.2]).
    // spec: [F12 §4.2]
    pub fn lcas(&self, x: Option<u64>, y: Option<u64>) -> Vec<u64> {
        let (ax, ay) = (self.ancestors(x), self.ancestors(y));
        let common: BTreeSet<u64> = ax.intersection(&ay).copied().collect();
        self.maximal(&common)
    }

    /// ahead/behind of `a` against `b`: |anc*(a) \ anc*(b)| and |anc*(b) \ anc*(a)| ([60 §4.2]).
    // spec: [60 §4.2] ahead/behind
    pub fn ahead_behind(&self, a: Option<u64>, b: Option<u64>) -> (u64, u64) {
        let (x, y) = (self.ancestors(a), self.ancestors(b));
        (
            x.difference(&y).count() as u64,
            y.difference(&x).count() as u64,
        )
    }

    /// The commits whose id, in lower-case hex, begins with `prefix`, ascending by seq ([F12 §3.4]).
    pub fn by_prefix(&self, prefix: &str) -> Vec<u64> {
        self.commits
            .values()
            .filter(|c| hex(&c.id).starts_with(prefix))
            .map(|c| c.seq)
            .collect()
    }

    /// The origin of the hierarchy value commit `c` holds for node `n` (RS-007; [AR §11] OQ-A-13 13.4 (a)): the (hlc,
    /// commit id) of the commit that produced it. A value is compared canonically as (live, flat): on a commit where
    /// the node is not live the key holds `absent`, which equals no live value, so a live root with no order is not
    /// `absent` (OQ-A-13 F3). The walk starts at `c`; a commit whose net changeset against its first parent leaves the
    /// key's value as it was (neither its flat hierarchy value nor the node's liveness changed) passes it on to its
    /// first parent; a two-parent commit that changed it against its first parent but holds its second parent's value
    /// passes it on to its second parent (a `sync` that takes `main`'s move, a merge that takes the merged branch's);
    /// any other commit that changed it produced it (a delete, and a revert that brings the node back, included). ε
    /// gives (0, 0). The walk reads only each commit's own net changeset and, at a two-parent commit that changed the
    /// key, its own and its second parent's value of it: an engine follows the key's per-node chain (the commits whose
    /// net changeset holds the key or the node's existence) and hops to the second parent's chain at such a commit, and
    /// since a commit's origins never change they may be kept with it.
    ///
    /// The commit a `merge --continue` lands is walked by the same rules, by state, whatever its resolutions' choices
    /// (OQ-A-13 13.4 (a) read by state; R-20): a resolution whose value equals its first parent's passes the origin on
    /// to that parent, one that holds its second parent's value at a two-parent commit passes it on to the second
    /// parent, `base` included in both, and one whose value equals neither parent's produced it. The walk reads no
    /// `Resolve` choice, which is neither hashed nor exported ([F07 §11]; [F12 §6.7]), so two stores that hold the
    /// same commits compute the same origins ([F12 §5.6]).
    pub fn origin(&self, c: Option<u64>, n: Nid, alloc: &dyn Alloc) -> MoveKey {
        let k = Key::Node(n, Aspect::Hierarchy);
        let e = Key::Node(n, Aspect::Existence);
        let live = |v: &crate::state::KState| matches!(merge::flat(v), Some(KVal::Live(_)));
        let mut cur = c;
        while let Some(x) = cur {
            let cm = &self.commits[&x];
            let moved = cm
                .changeset
                .get(&k)
                .is_some_and(|(b, a)| merge::flat(b) != merge::flat(a));
            let revived = cm
                .changeset
                .get(&e)
                .is_some_and(|(b, a)| live(b) != live(a));
            if !moved && !revived {
                cur = cm.parents.first().copied();
                continue;
            }
            if let [_, p2] = cm.parents[..]
                && self.value_at(p2, n, alloc) == self.value_at(x, n, alloc)
            {
                cur = Some(p2);
                continue;
            }
            return (cm.hlc, cm.id);
        }
        (0, [0; 32])
    }

    /// Node `n`'s hierarchy key at commit `c` as [`Dag::origin`] compares it: (live, flat value).
    fn value_at(&self, c: u64, n: Nid, alloc: &dyn Alloc) -> (bool, Option<KVal>) {
        let s = self.state_at(Some(c), alloc);
        (
            s.live(n).is_some(),
            merge::flat(&merge::cval(&s, n, &Aspect::Hierarchy)),
        )
    }

    /// The origin of value `v` of node `n`'s hierarchy key on a side whose state is a fold of the commits `tips`
    /// (one commit for a real side; the LCAs folded so far for a virtual merge's dst), where the node is live on the
    /// side iff `live`: the latest [`Dag::origin`] among the tips that hold (`live`, `v`), compared as [`Dag::origin`]
    /// compares (so a tip where the node is dead does not hold a live root), and (0, 0) when none does (a value only a
    /// base or a virtual merge produced).
    pub fn origin_among(
        &self,
        tips: &[u64],
        n: Nid,
        live: bool,
        v: &Option<KVal>,
        alloc: &dyn Alloc,
    ) -> MoveKey {
        let want = (live, v.clone());
        tips.iter()
            .filter(|c| self.value_at(**c, n, alloc) == want)
            .map(|c| self.origin(Some(*c), n, alloc))
            .max()
            .unwrap_or((0, [0; 32]))
    }

    /// Items 1–9 of a stored commit ([F07 §12.1]): its kind, its parents' ids, its `hlc`, actor, role, session, git
    /// provenance, message, schema version, origin and foreign object ID.
    pub fn header(&self, c: &Commit) -> Header {
        Header {
            kind: c.kind.to_string(),
            parents: c.parents.iter().map(|p| self.commits[p].id).collect(),
            hlc: c.hlc,
            actor: c.actor.clone(),
            role: c.role.clone(),
            session: c.session.clone(),
            git: c.git.clone(),
            message: c.message.clone(),
            schema_version: c.schema_version,
            origin: c.origin.map(|o| self.commits[&o].id),
            foreign: c.foreign_oid.clone(),
        }
    }

    /// Sets a new commit's `changeset_digest` and `commit_id` from the state at its first parent and its own state
    /// ([F07 §10.1], §3.1): the canonical keys of the nodes its net changeset touches, or of every node when it changes
    /// a schema item. Its parents must be in the DAG.
    // spec: [F07 §10.1]
    // spec: [F07 §12.1]
    pub fn identify(&self, c: &mut Commit, parent: &State, st: &State, uid: &dyn Fn(Nid) -> Uid) {
        let (p, q) = canonical_pair(parent, st, &c.changeset, uid);
        c.digest = canon::changeset_digest(&p, &q);
        c.id = canon::commit_id(&self.header(c), &c.digest);
    }

    /// Recomputes every commit's `changeset_digest` from `state_at` of it and of its first parent and its id from its
    /// header, the definition [`Dag::identify`] must agree with (`doctor --verify`'s check, [F07 §15]); the first
    /// commit whose stored value differs is the error.
    pub fn verify_ids(&self, alloc: &dyn Alloc) -> Result<(), String> {
        let uid = |n: Nid| alloc.uid(n);
        for c in self.commits.values() {
            let parent = self.state_from_scratch(c.parents.first().copied(), alloc);
            let st = self.state_from_scratch(Some(c.seq), alloc);
            let p = canon::canonical_state(&parent, &uid);
            let q = canon::canonical_state(&st, &uid);
            let d = canon::changeset_digest(&p, &q);
            if d != c.digest {
                return Err(format!(
                    "s{}: changeset_digest differs from its states",
                    c.seq
                ));
            }
            if canon::commit_id(&self.header(c), &d) != c.id {
                return Err(format!("s{}: commit_id differs from its header", c.seq));
            }
        }
        Ok(())
    }
}

/// The canonical states the item 10 of a changeset compares: restricted to its touched nodes and the schema, or whole
/// when it changes a schema item.
fn canonical_pair(
    parent: &State,
    st: &State,
    cs: &Changeset,
    uid: &dyn Fn(Nid) -> Uid,
) -> (canon::Cs, canon::Cs) {
    if cs.keys().any(|k| matches!(k, Key::Schema(_))) {
        return (
            canon::canonical_state(parent, uid),
            canon::canonical_state(st, uid),
        );
    }
    let nodes: BTreeSet<Nid> = touched(cs);
    (
        canon::canonical_of(parent, &nodes, uid),
        canon::canonical_of(st, &nodes, uid),
    )
}

/// A state with its ancestor set ([F12 §5.2]).
type StateAnc = (Rc<State>, Rc<BTreeSet<u64>>);

/// A base of a merge ([F12 §4.3]): its state and its ancestor set A(B) (§5.2), with the LCAs it came from.
#[derive(Clone, Debug)]
pub struct Base {
    /// The state.
    pub st: Rc<State>,
    /// A(B).
    pub anc: Rc<BTreeSet<u64>>,
    /// The LCAs, ascending by (gen, id); empty for `--base` and for unrelated histories.
    pub lcas: Vec<u64>,
    /// Whether two or more LCAs were merged into a virtual base.
    pub virtual_base: bool,
}

#[cfg(test)]
mod i31_fixture;

#[cfg(test)]
struct I31Fold {
    scope: Vec<[u8; 32]>,
    incoming_at: usize,
    inner: Vec<[u8; 32]>,
    frame: usize,
}

/// The base-selection rule of I31′ with the recursive virtual base ([F12 §4.3], §5): memoised by the sorted LCA list
/// within one merge (§5.5).
pub struct Bases<'a> {
    dag: &'a Dag,
    alloc: &'a dyn Alloc,
    uid: &'a dyn Fn(Nid) -> Uid,
    nid: &'a dyn Fn(Uid) -> Option<Nid>,
    memo: BTreeMap<Vec<u64>, StateAnc>,
    #[cfg(test)]
    i31_folds: Option<Vec<I31Fold>>,
    /// The `#N`s the virtual merges gave re-keyed uids.
    pub fresh: Fresh,
    /// The store's dropped set ([`Ctx::dropped`]), which every virtual merge reads ([F12 §5.6]): empty unless the
    /// caller sets it.
    pub dropped: &'a BTreeSet<[u8; 16]>,
}

impl<'a> Bases<'a> {
    /// A base selector over one store.
    pub fn new(
        dag: &'a Dag,
        alloc: &'a dyn Alloc,
        uid: &'a dyn Fn(Nid) -> Uid,
        nid: &'a dyn Fn(Uid) -> Option<Nid>,
    ) -> Bases<'a> {
        Bases {
            dag,
            alloc,
            uid,
            nid,
            memo: BTreeMap::new(),
            #[cfg(test)]
            i31_folds: None,
            fresh: Fresh::default(),
            dropped: &merge::NO_DROPPED,
        }
    }

    fn state(&self, c: u64) -> Rc<State> {
        self.dag.state_at(Some(c), self.alloc)
    }

    /// The base of a merge of `y` into `x` ([F12 §4.3]): `forced` (`--base`), else by the LCAs: none → the empty state,
    /// one → its state, several → the recursive virtual base.
    // spec: [F12 §4.3]
    // rule: VB-001, VB-002, VB-003, VB-004
    // spec: [F13 §3.5] I31′
    pub fn base(&mut self, x: Option<u64>, y: Option<u64>, forced: Option<u64>) -> Base {
        if let Some(c) = forced {
            return Base {
                st: self.state(c),
                anc: Rc::new(self.dag.ancestors(Some(c))),
                lcas: Vec::new(),
                virtual_base: false,
            };
        }
        let l = self.dag.lcas(x, y);
        let (st, anc) = self.of(&l);
        Base {
            st,
            anc,
            virtual_base: l.len() >= 2,
            lcas: l,
        }
    }

    /// The state and ancestor set a sorted LCA list stands for.
    fn of(&mut self, l: &[u64]) -> StateAnc {
        match l {
            [] => (Rc::new(State::default()), Rc::new(BTreeSet::new())),
            [m] => (self.state(*m), Rc::new(self.dag.ancestors(Some(*m)))),
            _ => self.vbase(l),
        }
    }

    /// VBase(L) of [F12 §5.1]: V₁ = state(L₁); for i = 2 … k, Vᵢ = VM(Vᵢ₋₁, state(Lᵢ), Bᵢ) with Bᵢ the base of the pair
    /// over the ancestor sets of §5.2, A(Vᵢ) = A(Vᵢ₋₁) ∪ anc*(Lᵢ).
    // spec: [F12 §5.1]
    // spec: [F12 §5.2]
    // rule: VB-005, VB-006, VB-007, VB-008, VB-013, VB-014, VB-015, VB-016, VB-017, VB-018, DM-009
    fn vbase(&mut self, l: &[u64]) -> StateAnc {
        if let Some(v) = self.memo.get(l) {
            return v.clone();
        }
        let mut v = self.state(l[0]);
        let mut a: BTreeSet<u64> = self.dag.ancestors(Some(l[0]));
        let empty_auto = BTreeMap::new();
        for (i, li) in l[1..].iter().enumerate() {
            let al = self.dag.ancestors(Some(*li));
            let common: BTreeSet<u64> = a.intersection(&al).copied().collect();
            let m = self.dag.maximal(&common);
            let (b, _) = self.of(&m);
            let src = self.state(*li);
            // VM-7: RS-007 over the pair. The origin of each side's value: dst is the fold of the LCAs before this one,
            // src this LCA.
            let (dag, alloc, li_c) = (self.dag, self.alloc, *li);
            let folded: Vec<u64> = l[..=i].to_vec();
            let og = move |side: usize, n: Nid, live: bool, v: &Option<KVal>| {
                if side == 1 {
                    dag.origin_among(&folded, n, live, v, alloc)
                } else {
                    dag.origin_among(&[li_c], n, live, v, alloc)
                }
            };
            let cx = Ctx {
                op: Op::Virtual,
                dst_main: false,
                dst_plan: false,
                policy: None,
                auto: &empty_auto,
                uid: self.uid,
                nid: self.nid,
                origin: Some(&og),
                // A virtual merge stages nothing (VB-019).
                strict: false,
                dropped: self.dropped,
            };
            #[cfg(test)]
            if let Some(folds) = &mut self.i31_folds {
                let ids = |seqs: &[u64]| seqs.iter().map(|seq| dag.commits[seq].id).collect();
                folds.push(I31Fold {
                    scope: ids(l),
                    incoming_at: i + 1,
                    inner: ids(&m),
                    frame: merge::i25p::frame_count().expect("I31′ observer requires I25′ capture"),
                });
            }
            let merged = merge::merge(&b, &v, &src, &cx, &mut self.fresh);
            v = Rc::new(merged.st);
            a.extend(al);
        }
        let out = (v, Rc::new(a));
        self.memo.insert(l.to_vec(), out.clone());
        out
    }
}

/// What a revision resolves to ([F12 §3.4]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    /// A ref (live, or a deleted row named through a reflog suffix), by id.
    Ref(u32),
    /// A commit, or ε (`None`).
    Commit(Option<u64>),
}

/// What resolving a revision reads besides the DAG ([F12 §3.3]): the caller's `HEAD` and the clock and reflog window of
/// `@T`.
pub struct RevCtx {
    /// `HEAD`: the caller's branch, or a detached commit.
    pub head: Result<String, u64>,
    /// Now, in ms.
    pub now_ms: i64,
    /// `gc.reflog-expire` in ms.
    pub reflog_expire_ms: u64,
}

fn e301(text: &str, why: impl Into<String>) -> Refusal {
    Refusal::lq("E301", format!("{text}: {}", why.into()))
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `YYYY-MM-DDTHH:MM:SSZ` in ms since the epoch.
fn time_ms(t: &str) -> Option<i64> {
    let n = |a: usize, b: usize| t.get(a..b)?.parse::<i64>().ok();
    let days = days_from_civil(n(0, 4)?, n(5, 7)?, n(8, 10)?);
    Some(((days * 24 + n(11, 13)?) * 60 + n(14, 16)?) * 60_000 + n(17, 19)? * 1000)
}

impl Dag {
    /// The held moves of a ref, newest first: its reflog ([F12 §3.5] "Moves").
    fn held<'b>(&self, r: &'b Ref) -> impl Iterator<Item = &'b crate::dag::RefMove> {
        r.moves.iter().rev()
    }

    /// Resolves a revision's text ([F12 §3]): its base, then its suffixes left to right. A malformed text is `usage`
    /// (exit 2); a revision that names nothing is E301 (exit 3).
    // spec: [F12 §3.4]
    // spec: [F12 §3.5]
    pub fn resolve_rev(&self, text: &str, cx: &RevCtx) -> Res<Resolved> {
        self.resolve_rev_with(text, cx, None)
    }

    fn resolve_rev_with(
        &self,
        text: &str,
        cx: &RevCtx,
        keyed_coordinate: Option<&str>,
    ) -> Res<Resolved> {
        use crate::lq::ast::{Rev, RevKind, Suffix};
        let lx = crate::lq::lexer::Lexer::new(text);
        let mut toks = Vec::new();
        let (rev, end) = lx
            .revspec(0, &mut toks)
            .map_err(|_| Refusal::usage(format!("{text} is not a revision")))?;
        if end != text.len() {
            return Err(Refusal::usage(format!("{text} is not a revision")));
        }
        // Flatten the suffixes: base first.
        let mut sufs: Vec<Suffix> = Vec::new();
        let mut cur: &Rev = &rev;
        while let RevKind::Suf(b, s) = &cur.kind {
            sufs.push(s.clone());
            cur = b;
        }
        sufs.reverse();
        if let Some(coordinate) = keyed_coordinate
            && !matches!(cur.kind, RevKind::Param(_))
        {
            let ref_base = matches!(cur.kind, RevKind::Head | RevKind::Ref(_));
            if sufs.iter().enumerate().any(|(i, suffix)| {
                matches!(suffix, Suffix::At(_) | Suffix::AtTime(_)) && (i != 0 || !ref_base)
            }) {
                return Err(e301(
                    text,
                    "a reflog suffix follows only a ref name or HEAD",
                ));
            }
            if matches!(sufs.first(), Some(Suffix::AtTime(_))) {
                return Err(Refusal::bad_value(
                    "shape",
                    format!(
                        "{coordinate} expects a full commit ID for a keyed time selection; got {text}"
                    ),
                ));
            }
        }
        let tip = |r: &Ref| Resolved::Commit(r.tip);
        let mut value = match &cur.kind {
            RevKind::Head => match &cx.head {
                Ok(b) => Resolved::Ref(
                    self.live(b)
                        .ok_or_else(|| e301(text, format!("no live ref {b}")))?
                        .id,
                ),
                Err(c) => Resolved::Commit(Some(*c)),
            },
            RevKind::Ref(name) => match self.live(name) {
                Some(r) => Resolved::Ref(r.id),
                None if matches!(sufs.first(), Some(Suffix::At(_) | Suffix::AtTime(_))) => {
                    Resolved::Ref(
                        self.refs
                            .values()
                            .rev()
                            .find(|r| r.deleted && r.name == *name)
                            .ok_or_else(|| e301(text, format!("no ref {name}")))?
                            .id,
                    )
                }
                None => return Err(e301(text, format!("no ref {name}"))),
            },
            RevKind::Commit(h) => {
                let v = self.by_prefix(h);
                match v.as_slice() {
                    [c] => Resolved::Commit(Some(*c)),
                    [] => return Err(e301(text, "no commit has this id")),
                    many => {
                        return Err(e301(
                            text,
                            format!(
                                "several commits match: {}",
                                many.iter()
                                    .map(|c| format!("s{c}"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        ));
                    }
                }
            }
            RevKind::Seq(0) => Resolved::Commit(None),
            RevKind::Seq(n) => {
                if !self.commits.contains_key(n) {
                    return Err(e301(text, format!("no commit s{n}")));
                }
                Resolved::Commit(Some(*n))
            }
            RevKind::Param(_) => return Err(Refusal::usage(format!("{text} is not a revision"))),
            RevKind::Suf(..) => unreachable_suffix(),
        };
        for (i, s) in sufs.iter().enumerate() {
            value = match (s, &value) {
                (Suffix::At(n), Resolved::Ref(id)) if i == 0 => {
                    let r = &self.refs[id];
                    let c = if *n == 0 {
                        r.tip
                    } else {
                        self.held(r)
                            .nth(*n as usize - 1)
                            .ok_or_else(|| {
                                e301(
                                    text,
                                    format!("{} has {} recorded moves", r.name, r.moves.len()),
                                )
                            })?
                            .old
                    };
                    Resolved::Commit(Some(c.ok_or_else(|| e301(text, "the ref had no commit"))?))
                }
                (Suffix::AtTime(t), Resolved::Ref(id)) if i == 0 => {
                    let r = &self.refs[id];
                    let t =
                        time_ms(t).ok_or_else(|| Refusal::usage(format!("{text}: a bad time")))?;
                    let newest = self.held(r).find(|m| ((m.hlc >> 16) as i64) <= t);
                    let c = match newest {
                        Some(m) => m.new,
                        None if t >= cx.now_ms - cx.reflog_expire_ms as i64 => {
                            r.moves.first().map_or(r.tip, |m| m.old)
                        }
                        None => return Err(e301(text, "no move of the reflog is that old")),
                    };
                    Resolved::Commit(Some(c.ok_or_else(|| e301(text, "the ref had no commit"))?))
                }
                (Suffix::At(_) | Suffix::AtTime(_), _) => {
                    return Err(e301(
                        text,
                        "a reflog suffix follows only a ref name or HEAD",
                    ));
                }
                (Suffix::Tilde(n), v) => {
                    let mut c = match v {
                        Resolved::Ref(id) => self.refs[id].tip,
                        Resolved::Commit(c) => *c,
                    };
                    for _ in 0..*n {
                        let x = c.ok_or_else(|| e301(text, "the revision has no parent"))?;
                        c = Some(
                            self.commits[&x]
                                .parents
                                .first()
                                .copied()
                                .ok_or_else(|| e301(text, "a root commit has no parent"))?,
                        );
                    }
                    Resolved::Commit(c)
                }
                (Suffix::Caret(n), v) => {
                    let c = match v {
                        Resolved::Ref(id) => self.refs[id].tip,
                        Resolved::Commit(c) => *c,
                    };
                    if *n == 0 {
                        Resolved::Commit(c)
                    } else {
                        let x = c.ok_or_else(|| e301(text, "the revision has no parent"))?;
                        Resolved::Commit(Some(
                            self.commits[&x]
                                .parents
                                .get(*n as usize - 1)
                                .copied()
                                .ok_or_else(|| {
                                    e301(text, format!("the commit has no parent {n}"))
                                })?,
                        ))
                    }
                }
            };
        }
        Ok(match value {
            Resolved::Ref(id) if !sufs.is_empty() => tip(&self.refs[&id]),
            v => v,
        })
    }

    /// A revision as the commit it stands for: a ref's tip, a commit, or ε.
    pub fn rev_commit(&self, text: &str, cx: &RevCtx) -> Res<Option<u64>> {
        self.rev_commit_with(text, cx, None)
    }

    pub(crate) fn rev_commit_with(
        &self,
        text: &str,
        cx: &RevCtx,
        keyed_coordinate: Option<&str>,
    ) -> Res<Option<u64>> {
        Ok(match self.resolve_rev_with(text, cx, keyed_coordinate)? {
            Resolved::Ref(id) => self.refs[&id].tip,
            Resolved::Commit(c) => c,
        })
    }
}

fn unreachable_suffix() -> ! {
    panic!("a flattened revision has no suffix at its base")
}

/// The independently expected keyed consequence of a revert or cherry-pick.
pub enum I34pCase<'a> {
    /// A target live at the selected base is missing on the destination.
    NotFound {
        /// The source-changed key.
        key: &'a Key,
    },
    /// A before-image mismatch governed by a rule that produces a FieldEdit.
    FieldEdit {
        /// The source-changed key.
        key: &'a Key,
        /// The key's state on the original destination.
        old: &'a KState,
        /// The expected plain side from the selected base, if present.
        base: Option<&'a KVal>,
        /// The expected plain side from the original destination, if present.
        ours: Option<&'a KVal>,
        /// The expected plain side from the operation's source, if present.
        theirs: Option<&'a KVal>,
        /// The command also has an independently identified reason to stage.
        staged_for_structural_violation: bool,
    },
}

/// Check one expected consequence of a completed top-level revert or cherry-pick.
// spec: [F13 §3.5] I34′
pub fn i34p_revert_cherry_pick(
    after: &Dag,
    before_dst: &Ref,
    op: Op,
    origin: u64,
    written: u64,
    expected: I34pCase<'_>,
) -> bool {
    let kind = match op {
        Op::Revert => "revert",
        Op::CherryPick => "cherry-pick",
        _ => return false,
    };
    let (Some(source), Some(dst), Some(commit)) = (
        after.commits.get(&origin),
        after.live(&before_dst.name),
        after.commits.get(&written),
    ) else {
        return false;
    };
    if dst.id != before_dst.id
        || Some(written) == before_dst.tip
        || commit.kind != kind
        || commit.origin != Some(origin)
        || commit.parents.as_slice() != before_dst.tip.as_slice()
    {
        return false;
    }

    let staged = || {
        let name = crate::history::staging_name(&dst.name, &format!("c{}", hex(&source.id)));
        dst.tip == before_dst.tip
            && after.live(&name).is_some_and(|stage| {
                stage.kind == RefKind::Merge
                    && stage.fork == before_dst.tip
                    && stage.tip == Some(written)
                    && commit.ref_id == stage.id
                    && commit.ref_seq == 1
            })
    };

    match expected {
        I34pCase::NotFound { key } => {
            staged()
                && commit.violations.iter().any(|violation| {
                    violation.class == "NotFound" && violation.key.as_ref() == Some(key)
                })
        }
        I34pCase::FieldEdit {
            key,
            old,
            base,
            ours,
            theirs,
            staged_for_structural_violation,
        } => {
            let placed = if staged_for_structural_violation {
                staged() && !commit.violations.is_empty()
            } else {
                dst.tip == Some(written) && commit.ref_id == dst.id && commit.violations.is_empty()
            };
            placed
                && matches!(
                    commit.changeset.get(key),
                    Some((actual_old, KState::Conflict(actual)))
                        if actual_old == old
                            && actual.class == "FieldEdit"
                            && actual.base.as_ref() == base
                            && actual.ours.as_ref() == ours
                            && actual.theirs.as_ref() == theirs
                )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dag::{MoveReason, RefMove};

    #[test]
    fn i34p_revert_cherry_pick_checks_typed_results() {
        use crate::api::Cmd;
        use crate::lq::ctx::Value as P;
        use crate::suite::{S, orch, orch_on, set, task, tx};
        use crate::tx::{Stmt, Target};
        use crate::value::Value;

        fn setup() -> S {
            let mut s = S::base();
            s.ok(tx(vec![task("a", "task a"), task("b", "task b")]), orch());
            s.ok(
                Cmd::BranchCreate {
                    name: "x".into(),
                    from: Some("main".into()),
                    kind: None,
                },
                orch(),
            );
            s
        }

        fn apply(s: &mut S, op: Op, origin: u64) -> (Ref, u64) {
            let before = s.st.dag.live("main").unwrap().clone();
            let commit = format!("s{origin}");
            let onto = Some("main".into());
            let command = match op {
                Op::Revert => Cmd::Revert {
                    commit,
                    onto,
                    mainline: None,
                    message: String::new(),
                },
                Op::CherryPick => Cmd::CherryPick {
                    commit,
                    onto,
                    message: String::new(),
                },
                _ => unreachable!(),
            };
            let reply = s.run(command, orch());
            let written = reply
                .commit
                .unwrap_or_else(|| panic!("{op:?} did not write a commit: {:?}", reply.error));
            (before, written)
        }

        let priority = |n| Key::Node(Nid(n), Aspect::Field("priority".into()));
        let set_priority = |n, p| set(n, &[("priority", P::Int(p))]);
        let value = |p: &str| KVal::Value(Value::Enum(p.into()));
        let (p0, p1, p3) = (value("P0"), value("P1"), value("P3"));
        let key = priority(1);
        let old_p1 = KState::Plain(Some(p1.clone()));
        let old_p3 = KState::Plain(Some(p3.clone()));

        let mut s = setup();
        let origin = s
            .ok(tx(vec![set_priority(1, 3)]), orch_on("lane/x"))
            .commit
            .unwrap();
        s.ok(tx(vec![set_priority(1, 1)]), orch());
        let op = Op::CherryPick;
        let (before, written) = apply(&mut s, op, origin);
        let after = &s.st.dag;
        let expected = || I34pCase::FieldEdit {
            key: &key,
            old: &old_p1,
            base: None,
            ours: Some(&p1),
            theirs: Some(&p3),
            staged_for_structural_violation: false,
        };
        assert!(i34p_revert_cherry_pick(
            after,
            &before,
            op,
            origin,
            written,
            expected()
        ));
        let dst_tip = after.live("main").unwrap().tip;
        let KState::Conflict(conflict) = after.state_at(dst_tip, &s.st.alloc).kstate(&key) else {
            panic!("the cherry-picked priority must materialise as a conflict");
        };
        assert_eq!(conflict.class, "FieldEdit");
        assert_eq!(
            (
                conflict.base.as_ref(),
                conflict.ours.as_ref(),
                conflict.theirs.as_ref()
            ),
            (None, Some(&p1), Some(&p3))
        );

        let mut plain = after.clone();
        let commit = plain.commits.get_mut(&written).unwrap();
        commit.changeset.get_mut(&key).unwrap().1 = old_p1.clone();
        assert!(
            !i34p_revert_cherry_pick(&plain, &before, op, origin, written, expected()),
            "a plain value cannot satisfy the DATA observation"
        );

        let mut swapped = after.clone();
        let commit = swapped.commits.get_mut(&written).unwrap();
        let KState::Conflict(conflict) = &mut commit.changeset.get_mut(&key).unwrap().1 else {
            panic!("expected the stored cherry-pick conflict");
        };
        std::mem::swap(&mut conflict.ours, &mut conflict.theirs);
        assert!(
            !i34p_revert_cherry_pick(&swapped, &before, op, origin, written, expected()),
            "reversed sides cannot satisfy the DATA observation"
        );

        let mut s = setup();
        s.ok(tx(vec![set_priority(1, 1)]), orch());
        let origin = s.ok(tx(vec![set_priority(1, 0)]), orch()).commit.unwrap();
        s.ok(tx(vec![set_priority(1, 3)]), orch());
        let op = Op::Revert;
        let (before, written) = apply(&mut s, op, origin);
        assert!(i34p_revert_cherry_pick(
            &s.st.dag,
            &before,
            op,
            origin,
            written,
            I34pCase::FieldEdit {
                key: &key,
                old: &old_p3,
                base: Some(&p0),
                ours: Some(&p3),
                theirs: Some(&p1),
                staged_for_structural_violation: false,
            },
        ));

        let other_key = priority(2);
        for (op, mixed) in [
            (Op::Revert, false),
            (Op::CherryPick, false),
            (Op::CherryPick, true),
        ] {
            let mut s = setup();
            let (source, edits) = match (op, mixed) {
                (Op::Revert, _) => (orch(), vec![set_priority(1, 0)]),
                (_, false) => (orch_on("lane/x"), vec![set_priority(1, 0)]),
                (_, true) => (
                    orch_on("lane/x"),
                    vec![set_priority(1, 0), set_priority(2, 3)],
                ),
            };
            let origin = s.ok(tx(edits), source).commit.unwrap();
            let mut destination_edits = vec![Stmt::Delete {
                target: Target::Id(Nid(1)),
                policy: None,
                replaced_by: None,
                release: false,
                reason: Some("gone".into()),
            }];
            if mixed {
                destination_edits.push(set_priority(2, 1));
            }
            s.ok(tx(destination_edits), orch());
            let (before, written) = apply(&mut s, op, origin);
            let after = &s.st.dag;
            let name = format!("merge/main/from/c{}", hex(&after.commits[&origin].id));
            assert_eq!(after.live(&name).unwrap().tip, Some(written));

            let expected = || I34pCase::NotFound { key: &key };
            assert!(i34p_revert_cherry_pick(
                after,
                &before,
                op,
                origin,
                written,
                expected()
            ));
            if mixed {
                assert!(i34p_revert_cherry_pick(
                    after,
                    &before,
                    op,
                    origin,
                    written,
                    I34pCase::FieldEdit {
                        key: &other_key,
                        old: &old_p1,
                        base: None,
                        ours: Some(&p1),
                        theirs: Some(&p3),
                        staged_for_structural_violation: true,
                    },
                ));
            }

            let mut advanced = after.clone();
            advanced.live_mut("main").unwrap().tip = Some(written);
            assert!(
                !i34p_revert_cherry_pick(&advanced, &before, op, origin, written, expected()),
                "a staged NotFound must leave the destination tip unchanged"
            );

            let mut wrong_key = after.clone();
            let commit = wrong_key.commits.get_mut(&written).unwrap();
            let violation = commit
                .violations
                .iter_mut()
                .find(|violation| {
                    violation.class == "NotFound" && violation.key == Some(key.clone())
                })
                .unwrap();
            violation.key = Some(other_key.clone());
            assert!(
                !i34p_revert_cherry_pick(&wrong_key, &before, op, origin, written, expected()),
                "NotFound on another key cannot satisfy the observation"
            );
        }
    }

    fn commit(dag: &mut Dag, seq: u64, parents: Vec<u64>) {
        let mut c = Commit::new(
            seq,
            0,
            seq,
            "ordinary",
            parents,
            seq << 16,
            Changeset::new(),
        );
        c.id = canon::b3_256(&seq.to_le_bytes());
        dag.insert(c);
    }

    /// A criss-cross: R; L1, L2 off R; A = merge(L1, L2), B = merge(L2, L1): LCA(A, B) = {L1, L2} by (gen, id).
    #[test]
    fn a_criss_cross_has_two_lcas_in_gen_then_id_order() {
        let mut d = Dag::default();
        commit(&mut d, 1, vec![]);
        commit(&mut d, 2, vec![1]);
        commit(&mut d, 3, vec![1]);
        commit(&mut d, 4, vec![2, 3]);
        commit(&mut d, 5, vec![3, 2]);
        let l = d.lcas(Some(4), Some(5));
        let mut want = vec![2, 3];
        want.sort_by_key(|c| d.order_key(*c));
        assert_eq!(l, want);
        assert_eq!(d.commits[&4].generation, 3);
        assert_eq!(
            d.lcas(Some(2), Some(4)),
            vec![2],
            "an ancestor is its own LCA"
        );
        assert!(d.lcas(None, Some(4)).is_empty());
        assert_eq!(d.ahead_behind(Some(4), Some(5)), (1, 1));
        assert_eq!(d.ahead_behind(Some(4), Some(1)), (3, 0));
    }

    /// VBC-5 ([F12 §5.7]): changing the local enumeration of three LCAs preserves the virtual base and merge result.
    #[test]
    fn vbc_5_three_lca_enumerations_keep_base_and_result() {
        use crate::state::{self, Conflict, Creator, Node};
        use crate::value::Value;

        const TASK: Nid = Nid(1);
        const TASK_UID: Uid = Uid(1u128.to_be_bytes());

        struct TaskAlloc;
        impl Alloc for TaskAlloc {
            fn uid(&self, n: Nid) -> Uid {
                assert_eq!(n, TASK);
                TASK_UID
            }

            fn creator(&self, _: Nid) -> Creator {
                Creator {
                    actor: "a".into(),
                    role: "orchestrator".into(),
                }
            }
        }
        let alloc = TaskAlloc;
        let uid = |n| alloc.uid(n);
        let nid = |u| (u == TASK_UID).then_some(TASK);
        let priority = Aspect::Field("priority".into());
        let field_conflict = |ours: &str, theirs: &str| {
            let side = |value: &str| Some(KVal::Value(Value::Enum(value.into())));
            Conflict {
                class: "FieldEdit".into(),
                base: side("P1"),
                ours: side(ours),
                theirs: side(theirs),
                prov: None,
                images: [None, None, None],
            }
        };
        let task = |title: &str, value: &str, conflict: Option<Conflict>| {
            let mut st = State::default();
            let mut node = Node::new(TASK_UID, "task", &st.schema, alloc.creator(TASK));
            node.set_field(&st.schema, "title", Some(Value::Text(title.into())));
            node.set_field(&st.schema, "priority", Some(Value::Enum(value.into())));
            if let Some(conflict) = conflict {
                node.conflicts.insert(priority.clone(), conflict);
            }
            st.nodes.insert(TASK, node);
            st
        };
        let empty = State::default();
        let root = task("initial title", "P1", None);
        let a = task("initial title", "P0", None);
        let b = task("initial title", "P4", None);
        let c = task("retitled task", "P1", None);
        let ours = task("retitled task", "P0", None);
        let theirs = task("retitled task", "P4", None);
        let ma = task("retitled task", "P0", Some(field_conflict("P0", "P4")));
        let mb = task("retitled task", "P4", Some(field_conflict("P4", "P0")));

        // The labels are the repeated bytes of the synthetic commit IDs.
        const R: u8 = 0x01;
        const A: u8 = 0x30;
        const B: u8 = 0x10;
        const C: u8 = 0x20;
        const A0: u8 = 0x40;
        const B0: u8 = 0x50;
        const MA: u8 = 0x60;
        const MB: u8 = 0x70;
        const O: u8 = 0x80;
        const T: u8 = 0x90;
        let history = BTreeMap::from([
            (R, (1, "ordinary", &[] as &[u8], &root)),
            (A, (2, "ordinary", &[R], &a)),
            (B, (2, "ordinary", &[R], &b)),
            (C, (2, "ordinary", &[R], &c)),
            (A0, (3, "merge", &[A, C], &ours)),
            (B0, (3, "merge", &[B, C], &theirs)),
            (MA, (4, "merge", &[A0, B], &ma)),
            (MB, (4, "merge", &[B0, A], &mb)),
            // Each tip resolves its first parent's conflict to that parent's ours value.
            (O, (5, "ordinary", &[MA], &ours)),
            (T, (5, "ordinary", &[MB], &theirs)),
        ]);
        let cx = Ctx {
            op: Op::Merge,
            dst_main: false,
            dst_plan: false,
            policy: None,
            auto: &BTreeMap::new(),
            uid: &uid,
            nid: &nid,
            origin: None,
            strict: false,
            dropped: &merge::NO_DROPPED,
        };
        for (middle, expected_lcas) in [
            ([A, B, C], [3, 4, 2]),
            ([A, C, B], [4, 3, 2]),
            ([B, A, C], [2, 4, 3]),
            ([B, C, A], [2, 3, 4]),
            ([C, A, B], [4, 2, 3]),
            ([C, B, A], [3, 2, 4]),
        ] {
            let [first, second, third] = middle;
            let order = [R, first, second, third, A0, B0, MA, MB, O, T];
            let seq: BTreeMap<_, _> = order.into_iter().zip(1u64..).collect();
            let mut dag = Dag::default();
            for id in order {
                let (generation, kind, parents, after) = history[&id];
                let before = parents.first().map_or(&empty, |id| history[id].3);
                let mut commit = Commit::new(
                    seq[&id],
                    0,
                    seq[&id],
                    kind,
                    parents.iter().map(|id| seq[id]).collect(),
                    generation << 16,
                    state::diff(before, after),
                );
                commit.id = [id; 32];
                commit.append_hlc = seq[&id] << 16;
                dag.insert(commit);
            }

            let leg = format!("LCAs at local seq 2, 3, 4 with ID bytes {middle:02x?}");
            let dst = Some(9);
            let src = Some(10);
            let base = Bases::new(&dag, &alloc, &uid, &nid).base(dst, src, None);
            assert_eq!(base.lcas, expected_lcas, "LCA order for {leg}");
            assert!(base.virtual_base, "expected a virtual base for {leg}");
            // B, C, A yields the same conflict orientation as MB.
            assert_eq!(*base.st, mb, "virtual base state for {leg}");
            let dst = dag.state_at(dst, &alloc);
            let src = dag.state_at(src, &alloc);
            assert_eq!(*dst, ours, "destination tip state for {leg}");
            assert_eq!(*src, theirs, "source tip state for {leg}");

            // The real destination resolved to P0, giving the opposite orientation from the base.
            let merged = merge::merge(&base.st, &dst, &src, &cx, &mut Fresh::default());
            assert_eq!(merged.st, ma, "final merge state for {leg}");
            assert_eq!(
                merged.conflicts,
                [(Key::Node(TASK, priority.clone()), "FieldEdit".into())],
                "final merge conflicts for {leg}"
            );
            assert_eq!(merged.violations, [], "final merge violations for {leg}");
        }
    }

    /// VBC-6 ([F12 §5.7]): the three-LCA fold uses a different singleton inner base at each step.
    #[test]
    fn three_lca_virtual_base_uses_the_second_inner_base() {
        use crate::state::{self, Creator, Node};
        use crate::value::Value;

        const TASK: Nid = Nid(1);
        const TASK_UID: Uid = Uid(1u128.to_be_bytes());

        struct TaskAlloc;
        impl Alloc for TaskAlloc {
            fn uid(&self, n: Nid) -> Uid {
                assert_eq!(n, TASK);
                TASK_UID
            }

            fn creator(&self, _: Nid) -> Creator {
                Creator {
                    actor: "a".into(),
                    role: "orchestrator".into(),
                }
            }
        }

        let alloc = TaskAlloc;
        let uid = |n| alloc.uid(n);
        let nid = |u| (u == TASK_UID).then_some(TASK);
        let history: [(u64, u8, &[u64], i64); 9] = [
            (1, 0x10, &[], 2),      // R
            (2, 0x20, &[1], 5),     // H
            (3, 0x40, &[2], 16),    // L3
            (4, 0x50, &[1], 9),     // L2
            (5, 0x30, &[2], 12),    // L1
            (6, 0x60, &[4, 5], 19), // M12
            (7, 0x70, &[4, 3], 23), // M23
            (8, 0x80, &[6, 3], 30), // T1
            (9, 0x90, &[5, 7], 30), // T2
        ];
        let empty = State::default();
        let mut authored = BTreeMap::new();
        let mut dag = Dag::default();
        for (seq, id, parents, counter) in history {
            let mut after = State::default();
            let mut node = Node::new(TASK_UID, "task", &after.schema, alloc.creator(TASK));
            node.set_field(&after.schema, "title", Some(Value::Text("task".into())));
            node.set_field(&after.schema, "reopen_count", Some(Value::Counter(counter)));
            after.nodes.insert(TASK, node);

            let before = parents.first().map_or(&empty, |parent| &authored[parent]);
            let kind = if parents.len() == 2 {
                "merge"
            } else {
                "ordinary"
            };
            let mut commit = Commit::new(
                seq,
                0,
                seq,
                kind,
                parents.to_vec(),
                seq << 16,
                state::diff(before, &after),
            );
            commit.id = [id; 32];
            dag.insert(commit);
            authored.insert(seq, after);
        }

        assert_eq!(
            dag.commits[&3].parents,
            [2],
            "L3's authored ordered parents"
        );
        let (t1, t2) = (Some(8), Some(9));
        assert_eq!(dag.lcas(t1, t2), [4, 5, 3], "ordered tip LCAs");
        assert_eq!(dag.lcas(Some(4), Some(5)), [1], "first inner frontier");

        let (prefix, prefix_ancestors) = Bases::new(&dag, &alloc, &uid, &nid).of(&[4, 5]);
        let l3_ancestors = dag.ancestors(Some(3));
        let common = prefix_ancestors
            .intersection(&l3_ancestors)
            .copied()
            .collect();
        assert_eq!(dag.maximal(&common), [2], "second inner frontier");

        let counter_key = Key::Node(TASK, Aspect::Counter("reopen_count".into()));
        let plain_counter = |n| KState::Plain(Some(KVal::Value(Value::Counter(n))));
        assert_eq!(
            dag.state_at(Some(1), &alloc).kstate(&counter_key),
            plain_counter(2),
            "R counter"
        );
        assert_eq!(
            dag.state_at(Some(2), &alloc).kstate(&counter_key),
            plain_counter(5),
            "H counter"
        );
        // The first step uses R: 9 + 12 - 2 = 19.
        assert_eq!(
            prefix.kstate(&counter_key),
            plain_counter(19),
            "prefix counter"
        );

        let base = Bases::new(&dag, &alloc, &uid, &nid).base(t1, t2, None);
        assert_eq!(base.lcas, [4, 5, 3], "ordered virtual-base LCAs");
        assert!(base.virtual_base);
        // The second step uses H: 19 + 16 - 5 = 30.
        assert_eq!(
            base.st.kstate(&counter_key),
            plain_counter(30),
            "second fold counter"
        );
    }

    /// VBC-7 ([F12 §5.7]): a two-LCA virtual base recursively folds its two inner LCAs.
    #[test]
    fn two_lca_inner_base_is_folded_recursively() {
        use crate::state::{self, Creator, Node};
        use crate::value::Value;

        const TASK: Nid = Nid(1);
        const TASK_UID: Uid = Uid(1u128.to_be_bytes());

        struct TaskAlloc;
        impl Alloc for TaskAlloc {
            fn uid(&self, n: Nid) -> Uid {
                assert_eq!(n, TASK);
                TASK_UID
            }

            fn creator(&self, _: Nid) -> Creator {
                Creator {
                    actor: "a".into(),
                    role: "orchestrator".into(),
                }
            }
        }

        let alloc = TaskAlloc;
        let uid = |n| alloc.uid(n);
        let nid = |u| (u == TASK_UID).then_some(TASK);
        let history: [(u64, u8, &[u64], i64); 9] = [
            (1, 0x10, &[], 2),      // R
            (2, 0x20, &[1], 7),     // U
            (3, 0x30, &[1], 11),    // V
            (4, 0x40, &[2, 3], 16), // X
            (5, 0x50, &[3, 2], 16), // Y
            (6, 0x60, &[4], 19),    // L1
            (7, 0x70, &[5], 27),    // L2
            (8, 0x80, &[6, 7], 30), // T1
            (9, 0x90, &[7, 6], 30), // T2
        ];
        let empty = State::default();
        let mut authored = BTreeMap::new();
        let mut dag = Dag::default();
        for (seq, id, parents, counter) in history {
            let mut after = State::default();
            let mut node = Node::new(TASK_UID, "task", &after.schema, alloc.creator(TASK));
            node.set_field(&after.schema, "title", Some(Value::Text("task".into())));
            node.set_field(&after.schema, "reopen_count", Some(Value::Counter(counter)));
            after.nodes.insert(TASK, node);

            let before = parents.first().map_or(&empty, |parent| &authored[parent]);
            let kind = if parents.len() == 2 {
                "merge"
            } else {
                "ordinary"
            };
            let mut commit = Commit::new(
                seq,
                0,
                seq,
                kind,
                parents.to_vec(),
                seq << 16,
                state::diff(before, &after),
            );
            commit.id = [id; 32];
            dag.insert(commit);
            authored.insert(seq, after);
        }

        assert_eq!(
            dag.commits[&5].parents,
            [3, 2],
            "Y's authored ordered parents"
        );
        let (t1, t2) = (Some(8), Some(9));
        assert_eq!(dag.lcas(t1, t2), [6, 7], "ordered tip LCAs");
        assert_eq!(dag.lcas(Some(6), Some(7)), [2, 3], "inner frontier");

        let mut bases = Bases::new(&dag, &alloc, &uid, &nid);
        let base = bases.base(t1, t2, None);
        assert_eq!(base.lcas, [6, 7], "ordered virtual-base LCAs");
        assert!(base.virtual_base);

        let counter_key = Key::Node(TASK, Aspect::Counter("reopen_count".into()));
        let plain_counter = |n| KState::Plain(Some(KVal::Value(Value::Counter(n))));
        // The outer fold uses the inner counter: 19 + 27 - 16 = 30.
        assert_eq!(
            base.st.kstate(&counter_key),
            plain_counter(30),
            "outer fold counter"
        );

        // The same query must have folded U and V using R: 7 + 11 - 2 = 16.
        let (inner, _) = bases
            .memo
            .get(&[2_u64, 3][..])
            .expect("memoized inner base");
        assert_eq!(
            inner.kstate(&counter_key),
            plain_counter(16),
            "inner fold counter"
        );
    }

    /// VBC-8 ([F12 §5.7]): two unrelated roots have no LCA, and their base is the empty state with no ancestors.
    #[test]
    fn vbc_8_unrelated_roots_have_the_empty_base() {
        struct NoAlloc;
        impl Alloc for NoAlloc {
            fn uid(&self, n: Nid) -> Uid {
                let mut b = [0u8; 16];
                b[12..].copy_from_slice(&n.0.to_be_bytes());
                Uid(b)
            }
            fn creator(&self, _: Nid) -> crate::state::Creator {
                crate::state::Creator {
                    actor: "a".into(),
                    role: "orchestrator".into(),
                }
            }
        }
        let mut d = Dag::default();
        commit(&mut d, 1, vec![]);
        commit(&mut d, 2, vec![]);
        commit(&mut d, 3, vec![1]);
        assert!(d.lcas(Some(3), Some(2)).is_empty());
        assert_eq!(d.ahead_behind(Some(3), Some(2)), (2, 1));
        let uid = |n: Nid| NoAlloc.uid(n);
        let nid = |_: Uid| None;
        let mut bases = Bases::new(&d, &NoAlloc, &uid, &nid);
        let b = bases.base(Some(3), Some(2), None);
        assert!(b.lcas.is_empty() && !b.virtual_base);
        assert_eq!(*b.st, State::default());
        assert!(b.anc.is_empty());
    }

    #[test]
    fn revisions_resolve_with_their_suffixes() {
        let mut d = Dag::default();
        commit(&mut d, 1, vec![]);
        commit(&mut d, 2, vec![1]);
        commit(&mut d, 3, vec![2, 1]);
        d.refs.insert(
            0,
            Ref {
                id: 0,
                name: "main".into(),
                kind: RefKind::Work,
                tip: Some(3),
                ref_seq_next: 4,
                fork: None,
                deleted: false,
                message: None,
                pinned: false,
                moves: (1..=3)
                    .map(|s| RefMove {
                        old: (s > 1).then_some(s - 1),
                        new: Some(s),
                        reason: MoveReason::Commit,
                        actor: String::new(),
                        hlc: s << 16,
                    })
                    .collect(),
            },
        );
        let cx = RevCtx {
            head: Ok("main".into()),
            now_ms: 10,
            reflog_expire_ms: 1000,
        };
        let r = |t: &str| d.rev_commit(t, &cx);
        assert_eq!(r("main").unwrap(), Some(3));
        assert_eq!(r("HEAD~1").unwrap(), Some(2));
        assert_eq!(r("main^2").unwrap(), Some(1));
        assert_eq!(r("main@1").unwrap(), Some(2));
        assert_eq!(r("main@{2}").unwrap(), Some(1));
        assert_eq!(r("s2").unwrap(), Some(2));
        assert_eq!(r("s0").unwrap(), None);
        let id = hex(&d.commits[&2].id);
        assert_eq!(r(&format!("c{}", &id[..12])).unwrap(), Some(2));
        assert_eq!(r("main~3").unwrap_err().code, "E301");
        assert_eq!(r("main@3").unwrap_err().code, "E301");
        assert_eq!(r("s2@1").unwrap_err().code, "E301");
        assert_eq!(r("lane/x").unwrap_err().code, "E301");
        assert_eq!(r("main junk").unwrap_err().code, "usage");
    }

    #[test]
    fn civil_days_count_from_the_epoch() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(time_ms("1970-01-02T00:00:01Z"), Some(86_401_000));
    }
}
