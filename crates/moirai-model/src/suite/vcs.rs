//! The version-control verbs through the Store API ([API §11.7]–§11.11): merges with the sync-first step, conflicts that
//! land or stage, `merge --continue` and `--abort`, `sync`, `revert` and `cherry-pick` with their refusals and
//! `NotFound`, `undo` and `op restore`, replays; the recursive-virtual-base cases of [F12 §5.7] (E5) built through the
//! API; and after every stream, every commit id recomputed from the states by definition ([`Dag::verify_ids`]).

use super::*;
use crate::api::{Data, Outcome};
use crate::history::MergeData;
use crate::state::{Alloc, Aspect, Conflict, KState, KVal, Key};
use crate::tx::Take;
use crate::value::Value;

mod i25p_evidence {
    mod i25_fixture;

    use super::*;
    use crate::canon::{self, CKey, CVal};
    use crate::dag::Dag;
    use crate::merge::{self, Op, i25p};
    use crate::state::{Alloc, State};
    use crate::value::Uid;
    use std::collections::{BTreeMap, BTreeSet};

    fn at(s: &S, seq: u64) -> std::rc::Rc<State> {
        s.st.dag.state_at(Some(seq), &s.st.alloc)
    }

    fn parents_only(dag: &Dag, tip: u64) -> BTreeSet<u64> {
        let mut seen = BTreeSet::new();
        let mut pending = vec![tip];
        while let Some(seq) = pending.pop() {
            if seen.insert(seq) {
                pending.extend(&dag.commits[&seq].parents);
            }
        }
        seen
    }

    fn lcas(dag: &Dag, x: u64, y: u64) -> Vec<u64> {
        let a = parents_only(dag, x);
        let b = parents_only(dag, y);
        assert!(!a.contains(&y) && !b.contains(&x), "tips must diverge");
        let shared: Vec<_> = a.intersection(&b).copied().collect();
        let mut maximal: Vec<_> = shared
            .iter()
            .copied()
            .filter(|c| {
                !shared
                    .iter()
                    .any(|other| c != other && parents_only(dag, *other).contains(c))
            })
            .collect();
        maximal.sort_by_key(|seq| {
            let commit = &dag.commits[seq];
            (commit.generation, commit.id)
        });
        maximal
    }

    fn ck(s: &S, n: u32, aspect: Aspect) -> CKey {
        let st = state(s, "main");
        merge::canonical_key(
            &Key::Node(Nid(n), aspect),
            &|n| s.st.alloc.uid(n),
            &st.schema,
        )
    }

    fn enc(s: &S, a: &Aspect, value: &KState) -> Option<CVal> {
        canon::kstate_cval(a, value, &|n| s.st.alloc.uid(n))
    }

    fn put_value(st: &mut State, n: u32, a: &Aspect, value: KState) {
        st.nodes
            .get_mut(&Nid(n))
            .unwrap()
            .set_kstate(&st.schema, a, value);
    }

    fn field_edit(base: &KState, o: &KState, t: &KState) -> KState {
        let plain = |value: &KState| match value {
            KState::Plain(value) => value.clone(),
            _ => panic!("the authored FieldEdit sides must be plain"),
        };
        KState::Conflict(Box::new(Conflict {
            class: "FieldEdit".into(),
            base: plain(base),
            ours: plain(o),
            theirs: plain(t),
            images: [None, None, None],
            prov: None,
        }))
    }

    fn stored(s: &S, n: u32, a: &Aspect, seq: u64) -> KState {
        merge::cval(&at(s, seq), Nid(n), a)
    }

    fn set_fields(s: &mut S, lane: &str, values: &[(u32, &str, i64)]) -> u64 {
        s.ok(
            tx(values
                .iter()
                .map(|&(n, field, value)| set(n, &[(field, P::Int(value))]))
                .collect()),
            fresh_on(lane),
        )
        .commit
        .unwrap()
    }

    fn based(src: &str, dst: &str, base: Option<u64>) -> Cmd {
        Cmd::Merge {
            src: src.into(),
            into: Some(dst.into()),
            policy: None,
            strict: Some(false),
            base: base.map(|seq| format!("s{seq}")),
            message: String::new(),
        }
    }

    fn check_phases(f: &i25p::Frame, label: &str) {
        let typed = f.typed.as_ref().unwrap();
        let validated = f.validated.as_ref().unwrap();
        assert_eq!(
            f.validation_entry.as_ref(),
            Some(typed),
            "{label}: EP-WD entry"
        );
        assert!(
            validated.conflicts.starts_with(&typed.conflicts),
            "{label}: typed/validated conflicts"
        );
        assert!(
            validated.violations.starts_with(&typed.violations),
            "{label}: typed/validated violations"
        );
        assert_eq!(validated.skipped, typed.skipped, "{label}: EP-WD skipped");
        let hints: Vec<_> = typed
            .hints
            .iter()
            .chain(typed.keyed_hints.iter().map(|(_, hint)| hint))
            .cloned()
            .collect();
        assert!(validated.hints.starts_with(&hints), "{label}: EP-WD hints");
    }

    fn check_state_preserved(f: &i25p::Frame, label: &str) {
        assert_eq!(
            f.validated.as_ref().unwrap().state,
            f.typed.as_ref().unwrap().state,
            "{label}: EP-WD preserves the fixture's typed state"
        );
    }

    fn check_protection(
        f: &i25p::Frame,
        base: &i25p::Projection,
        exceptions: &[i25p::ExistenceException],
        label: &str,
    ) {
        let failures = merge::i25p_untouched_no_conflict(f, base, exceptions);
        assert!(
            failures.is_empty(),
            "{label}: EP-MG keyed failures {failures:?}"
        );
        assert_eq!(&f.raw[0].nodes, &base.nodes, "{label}: raw base nodes");
    }

    struct Attempt<'a> {
        label: &'a str,
        dst: &'a str,
        src: &'a str,
        op: Op,
        strict: bool,
        policy: Option<&'a str>,
        staged: bool,
        lcas: &'a [u64],
        base: &'a State,
    }

    impl Attempt<'_> {
        fn run(&self, s: &mut S, cmd: Cmd) -> (Reply, Vec<i25p::Frame>) {
            let label = self.label;
            let started = std::time::Instant::now();
            let prior = [self.dst, self.src].map(|lane| tip(s, lane).unwrap());
            let natural = lcas(&s.st.dag, prior[0], prior[1]);
            assert!(
                self.lcas.is_empty() || natural == self.lcas,
                "{label}: LCA witness"
            );
            let project = |st: &State| i25p::project(st, &|n| s.st.alloc.uid(n));
            let sides = prior.map(|seq| project(&at(s, seq)));
            let base = project(self.base);
            let prior_uids = s.st.alloc.uids.clone();
            let prior_uidx = s.st.alloc.uidx.clone();
            let policies = crate::policy::merge_policies(&at(s, prior[0]).schema);
            let dropped = s.st.dropped.clone();
            let sequence = s.st.dag.commits.len();
            let stage = crate::history::staging_name(self.dst, self.src);
            assert_eq!(tip(s, &stage), None, "{label}: fresh staging ref");
            let (reply, frames) = i25p::capture(|| s.run(cmd, fresh_on(self.dst)));
            let virtual_base = self.lcas.len() > 1;
            assert_eq!(
                frames.len(),
                1 + usize::from(virtual_base),
                "{label}: typed/validated frames"
            );
            for f in &frames {
                check_phases(f, label);
            }
            let f = frames.last().unwrap();
            assert_eq!(f.context.op, self.op, "{label}: outer typed op");
            assert_eq!(f.context.strict, self.strict, "{label}: strict");
            assert_eq!(f.context.policy.as_deref(), self.policy, "{label}: policy");
            assert!(
                !f.context.dst_main && !f.context.dst_plan,
                "{label}: dst flags"
            );
            assert_eq!(f.context.auto, policies, "{label}: automatic policies");
            assert_eq!(f.context.dropped, dropped, "{label}: dropped bodies");
            assert!(f.context.seed.is_empty(), "{label}: provisional seed");
            assert_eq!(&f.raw[1..], &sides, "{label}: raw parents");
            assert_eq!(f.raw[0], base, "{label}: raw base witness");
            assert_eq!(
                f.effective.as_ref(),
                Some(&f.raw),
                "{label}: unchanged inputs"
            );
            let expected_known: BTreeMap<_, _> = prior_uids
                .iter()
                .filter(|(_, uid)| f.raw.iter().any(|p| p.nodes.contains_key(uid)))
                .map(|(&n, &uid)| (n, (uid, prior_uidx.get(&uid).copied())))
                .collect();
            assert_eq!(
                f.context.known, expected_known,
                "{label}: entry UID/ID seed"
            );
            let expected_uids = expected_known
                .into_iter()
                .map(|(n, (u, _))| (n, u))
                .collect();
            assert_eq!(f.uids, expected_uids, "{label}: effective UID/ID map");

            if self.staged {
                let typed = f.typed.as_ref().unwrap();
                let validated = f.validated.as_ref().unwrap();
                assert_eq!(
                    typed.skipped.len(),
                    1,
                    "{label}: EP-MG skipped hierarchy key"
                );
                assert_eq!(
                    validated.violations.len(),
                    1,
                    "{label}: expected V01 for {:?} in the acyclic typed candidate",
                    typed.skipped
                );
                assert!(
                    matches!(
                        &validated.violations[0],
                        (Some(CKey::Node { uid, .. }), v)
                            if typed.skipped.contains(uid) && v.class == "HierarchyCycle"
                    ),
                    "{label}: V01 must name the typed skip"
                );
            }
            let outcome = if self.staged {
                Outcome::Staged
            } else {
                Outcome::Ok
            };
            assert_eq!(reply.outcome, outcome, "{label}: {:?}", reply.error);
            assert_eq!(reply.exit, if self.staged { 6 } else { 0 }, "{label}");
            let d = data(&reply);
            assert_eq!(
                (d.src.as_str(), d.into.as_str()),
                (self.src, self.dst),
                "{label}"
            );
            assert_eq!(d.lca, self.lcas, "{label}: reply LCAs");
            assert_eq!(d.virtual_base, virtual_base, "{label}: reply virtual base");
            assert!(d.sync.is_none(), "{label}: standalone command");
            let landed = reply.commit.unwrap();
            assert_eq!(
                s.st.dag.commits.len(),
                sequence + 1,
                "{label}: one new commit"
            );
            assert_eq!(reply.rev_new, Some(landed), "{label}");
            assert_eq!(
                tip(s, self.src),
                Some(prior[1]),
                "{label}: unchanged source"
            );
            let target = if self.staged {
                assert_eq!(
                    tip(s, self.dst),
                    Some(prior[0]),
                    "{label}: unchanged destination"
                );
                assert_eq!(d.staging_ref.as_deref(), Some(stage.as_str()), "{label}");
                assert_eq!(d.outcome, "staged", "{label}");
                stage.as_str()
            } else {
                assert_eq!(d.outcome, "landed", "{label}");
                assert_eq!(d.staging_ref, None, "{label}");
                assert!(s.st.dag.live(&stage).is_none(), "{label}");
                self.dst
            };
            assert_eq!(tip(s, target), Some(landed), "{label}");
            let commit = &s.st.dag.commits[&landed];
            assert_eq!(commit.parents, prior, "{label}: ordered parents");
            let kind = if self.op == Op::Sync { "sync" } else { "merge" };
            assert_eq!(commit.kind, kind, "{label}");
            let uid = |n| s.st.alloc.uid(n);
            let checked = f.validated.as_ref().unwrap();
            assert_eq!(
                checked.state,
                i25p::project(&at(s, landed), &uid),
                "{label}: validated/landed"
            );
            let conflicts: Vec<_> = checked
                .conflicts
                .iter()
                .map(|(ck, k, class)| {
                    assert_eq!(
                        ck,
                        &merge::canonical_key(k, &uid, &at(s, landed).schema),
                        "{label}"
                    );
                    (merge::key_text(k, &uid), class.clone())
                })
                .collect();
            assert_eq!(d.conflicts, conflicts, "{label}: validated/reply conflicts");
            let expected_violations: Vec<_> = checked
                .violations
                .iter()
                .map(|(ck, v)| {
                    assert_eq!(
                        ck,
                        &v.key.as_ref().map(|k| merge::canonical_key(
                            k,
                            &uid,
                            &at(s, landed).schema
                        )),
                        "{label}"
                    );
                    crate::history::ViolationOut {
                        key: v
                            .key
                            .as_ref()
                            .map_or_else(|| "-".into(), |k| merge::key_text(k, &uid)),
                        class: v.class.into(),
                        code: v.code,
                        description: v.description.clone(),
                        suggested: v.suggested.clone(),
                    }
                })
                .collect();
            assert_eq!(
                d.violations, expected_violations,
                "{label}: validated/reply violations"
            );
            assert_eq!(
                d.hints,
                checked
                    .hints
                    .iter()
                    .map(|h| (h.class.into(), h.text.clone()))
                    .collect::<Vec<_>>(),
                "{label}: validated/reply hints"
            );
            if self.staged {
                assert_eq!(
                    commit.violations,
                    checked
                        .violations
                        .iter()
                        .map(|(_, v)| v.clone())
                        .collect::<Vec<_>>(),
                    "{label}: staged violations"
                );
            }
            eprintln!(
                "I25′ command {label} elapsed_us={}",
                started.elapsed().as_micros()
            );
            (reply, frames)
        }
    }

    fn commanded_bases() {
        let mut s = S::base();
        s.ok(tx(vec![task("a", "task a"), task("b", "task b")]), orch());
        let l = set_fields(&mut s, "main", &[(1, "priority", 0)]);
        for lane in ["lane/x", "lane/y", "lane/z"] {
            s.ok(branch(lane, "main"), fresh_on("main"));
            assert_eq!(tip(&s, lane), Some(l));
        }
        let x = set_fields(&mut s, "lane/x", &[(1, "priority", 1)]);
        let y = set_fields(&mut s, "lane/y", &[(1, "priority", 3)]);
        let c = set_fields(&mut s, "lane/z", &[(1, "priority", 3), (2, "estimate", 7)]);
        assert_eq!(tip(&s, "lane/z"), Some(c));
        assert!(![l, x, y].contains(&c) && s.st.dag.commits.contains_key(&c));
        assert!(!parents_only(&s.st.dag, x).contains(&c));
        assert!(!parents_only(&s.st.dag, y).contains(&c));
        assert_eq!(lcas(&s.st.dag, x, y), [l]);
        let priority = Aspect::Field("priority".into());
        let estimate = Aspect::Field("estimate".into());
        let pk = ck(&s, 1, priority.clone());
        let ek = ck(&s, 2, estimate.clone());
        let value7 = KState::Plain(Some(KVal::Value(Value::Int(7))));
        for (seq, p, e) in [
            (l, prio("P0"), KState::ABSENT),
            (x, prio("P1"), KState::ABSENT),
            (y, prio("P3"), KState::ABSENT),
            (c, prio("P3"), value7),
        ] {
            assert!(at(&s, seq).live(Nid(1)).is_some() && at(&s, seq).live(Nid(2)).is_some());
            assert_eq!(stored(&s, 1, &priority, seq), p, "named priority at s{seq}");
            assert_eq!(stored(&s, 2, &estimate, seq), e, "named estimate at s{seq}");
        }
        let expected_conflict = field_edit(&prio("P0"), &prio("P1"), &prio("P3"));
        for (label, forced, base, lcas, priority_out, conflict) in [
            (
                "ordinary unique LCA",
                None,
                l,
                vec![l],
                expected_conflict,
                true,
            ),
            ("held off-ancestry C", Some(c), c, vec![], prio("P1"), false),
            (
                "explicit destination X",
                Some(x),
                x,
                vec![],
                prio("P3"),
                false,
            ),
        ] {
            let mut copy = S { st: s.st.clone() };
            let b = at(&s, base);
            let attempt = Attempt {
                label,
                dst: "lane/x",
                src: "lane/y",
                op: Op::Merge,
                strict: false,
                policy: None,
                staged: false,
                lcas: &lcas,
                base: &b,
            };
            let (reply, mut frames) = attempt.run(&mut copy, based("lane/y", "lane/x", forced));
            let f = &frames[0];
            let expected_base = i25p::project(&b, &|n| s.st.alloc.uid(n));
            check_protection(f, &expected_base, &[], label);
            let t = f.typed.as_ref().unwrap();
            let expected_priority = enc(&s, &priority, &priority_out);
            for (phase, candidate) in [("EP-MG", t), ("EP-WD", f.validated.as_ref().unwrap())] {
                assert_eq!(
                    candidate.state.values.get(&pk),
                    expected_priority.as_ref(),
                    "{label}: {phase} priority"
                );
                assert!(
                    !candidate.state.values.contains_key(&ek),
                    "{label}: {phase} estimate remains absent"
                );
            }
            assert_eq!(t.conflicts.len(), usize::from(conflict), "{label}");
            assert!(t.violations.is_empty() && t.skipped.is_empty(), "{label}");
            assert!(
                data(&reply).hints.is_empty() && data(&reply).violations.is_empty(),
                "{label}"
            );
            assert_eq!(
                data(&reply).conflicts,
                if conflict {
                    vec![("#1.priority".into(), "FieldEdit".into())]
                } else {
                    vec![]
                },
                "{label}"
            );
            assert_eq!(tip(&copy, "lane/z"), Some(c), "{label}: C still held");
            if forced == Some(c) {
                let use_dst = i25p::project(&at(&s, x), &|n| s.st.alloc.uid(n));
                let f = &mut frames[0];
                let original = std::mem::replace(&mut f.raw[0], use_dst);
                let failures = merge::i25p_untouched_no_conflict(f, &expected_base, &[]);
                assert_eq!(
                    failures.iter().map(|(k, _)| k).collect::<BTreeSet<_>>(),
                    BTreeSet::from([&pk, &ek]),
                    "C sensitivity requires both priority and estimate"
                );
                f.raw[0] = original;
                check_protection(f, &expected_base, &[], "restored C sensitivity input");
            }
        }
        let previous_refs = ref_tips(&s);
        let previous_commits = s.st.dag.commits.len();
        let (reply, frames) = i25p::capture(|| {
            s.refused(
                based("lane/y", "lane/x", Some(0)),
                fresh_on("lane/x"),
                "E301",
            )
        });
        assert!(frames.is_empty(), "s0 reached the typed planner: {reply:?}");
        assert_eq!(ref_tips(&s), previous_refs);
        assert_eq!(s.st.dag.commits.len(), previous_commits);
    }

    fn assert_forest(p: &i25p::Projection) {
        for (&uid, node) in &p.nodes {
            if !node.live {
                continue;
            }
            let mut seen = BTreeSet::from([uid]);
            let mut current = node.parent;
            while let Some(parent) = current {
                assert!(seen.insert(parent), "hierarchy cycle at {parent:?}");
                let node = &p.nodes[&parent];
                assert!(node.live, "hierarchy parent is missing or dead: {parent:?}");
                current = node.parent;
            }
        }
    }

    fn hierarchy_options(s: &S, tasks: &[u32], f: &i25p::Frame) -> super::super::rs007eval::Oracle {
        let uids: BTreeMap<_, _> = tasks.iter().map(|&n| (s.st.alloc.uid(Nid(n)), n)).collect();
        let expected_domain: BTreeSet<_> = uids.keys().copied().collect();
        let read = |p: &i25p::Projection| {
            let domain = p
                .nodes
                .iter()
                .filter(|(_, x)| x.live)
                .map(|(&uid, _)| uid)
                .collect();
            assert_eq!(
                expected_domain, domain,
                "RS-007 independently expected live domain"
            );
            let view: Vec<_> = tasks
                .iter()
                .map(|&n| {
                    let x = &p.nodes[&s.st.alloc.uid(Nid(n))];
                    assert_eq!(x.kind, "task", "RS-007 fixture has only tasks");
                    Some((x.parent.map(|parent| uids[&parent]), x.order.clone()))
                })
                .collect();
            view
        };
        assert!(tasks.len() <= 6, "RS-007 64-choice ceiling");
        let [b, o, t] = f.raw.each_ref().map(read);
        let typed = read(&f.typed.as_ref().unwrap().state);
        let choices = (0..tasks.len())
            .filter(|&i| o[i] != b[i] && t[i] != b[i] && o[i] != t[i])
            .count();
        assert!(choices <= 6, "RS-007 two-choice ceiling");
        let solved = super::super::rs007eval::oracle(&b, &o, &t, &typed);
        assert!(!solved.partial, "authored cases have no missing tasks");
        if solved.forest {
            for (i, allowed) in solved.allowed.iter().enumerate() {
                assert!(
                    allowed.contains(&typed[i]),
                    "conserving forest lost task #{}: {allowed:?} vs {:?}",
                    tasks[i],
                    typed[i]
                );
            }
        }
        assert_forest(&f.typed.as_ref().unwrap().state);
        solved
    }

    fn observer_negatives(
        f: &mut i25p::Frame,
        base: &i25p::Projection,
        returned: &CKey,
        plain: (CKey, Key),
    ) {
        let result = f.typed.as_mut().unwrap();
        let original_reports = result.conflicts.clone();
        let injected = result
            .state
            .values
            .get(&original_reports[0].0)
            .unwrap()
            .clone();
        let original_value = result
            .state
            .values
            .insert(returned.clone(), injected)
            .unwrap();
        let failures = merge::i25p_untouched_no_conflict(f, base, &[]);
        assert!(
            failures.contains(&(returned.clone(), "new typed value on a protected key")),
            "{failures:?}"
        );
        assert!(
            failures.iter().all(|(k, _)| k == returned),
            "positive conflict was disturbed"
        );
        let result = f.typed.as_mut().unwrap();
        assert_eq!(result.conflicts, original_reports);
        result.state.values.insert(returned.clone(), original_value);
        result
            .conflicts
            .push((plain.0.clone(), plain.1, "FieldEdit".into()));
        assert_eq!(
            merge::i25p_untouched_no_conflict(f, base, &[]),
            [(plain.0, "stray typed conflict record on a plain key")]
        );
        f.typed.as_mut().unwrap().conflicts = original_reports;
        check_protection(f, base, &[], "restored observer sensitivity input");
    }

    fn reciprocal(s: &mut S, policy: Option<&str>) {
        s.ok(branch("lane/a1", "lane/a"), orch());
        s.ok(branch("lane/b1", "lane/b"), orch());
        for (src, dst) in [("lane/b1", "lane/a"), ("lane/a1", "lane/b")] {
            let cmd = policy.map_or_else(|| based(src, dst, None), |p| merge_p(src, dst, p));
            let r = s.ok(cmd, fresh_on(dst));
            assert_eq!(data(&r).outcome, "landed");
        }
    }

    fn check_virtual(
        fold: &i25p::Frame,
        s: &S,
        inner: u64,
        lca: &[u64],
        expected: &State,
        label: &str,
    ) {
        assert_eq!(fold.context.op, Op::Virtual, "{label}");
        assert!(
            !fold.context.strict && !fold.context.dst_main && !fold.context.dst_plan,
            "{label}"
        );
        assert_eq!(fold.context.policy, None, "{label}");
        assert!(
            fold.context.auto.is_empty()
                && fold.context.dropped.is_empty()
                && fold.context.seed.is_empty(),
            "{label}"
        );
        let project = |st: &State| i25p::project(st, &|n| s.st.alloc.uid(n));
        assert_eq!(
            fold.raw,
            [inner, lca[0], lca[1]].map(|seq| project(&at(s, seq))),
            "{label}: fold inputs"
        );
        let typed = fold.typed.as_ref().unwrap();
        let checked = fold.validated.as_ref().unwrap();
        assert_eq!(typed, checked, "{label}: virtual validation silence");
        assert_eq!(typed.state, project(expected), "{label}: virtual candidate");
        assert!(
            typed.violations.is_empty() && typed.hints.is_empty() && typed.keyed_hints.is_empty(),
            "{label}"
        );
    }

    fn ordered_edits(s: &S, tips: [u64; 2]) -> [(u64, &'static str); 2] {
        let mut edits = [(tips[0], "lane/a"), (tips[1], "lane/b")];
        edits.sort_by_key(|(seq, _)| {
            let c = &s.st.dag.commits[seq];
            (c.generation, c.id)
        });
        edits
    }

    fn scalar_virtual() {
        let mut s = S::base();
        s.ok(tx(vec![task("a", "task a"), task("b", "task b")]), orch());
        let inner = set_fields(&mut s, "main", &[(1, "priority", 1), (2, "priority", 1)]);
        for lane in ["lane/a", "lane/b"] {
            s.ok(branch(lane, "main"), orch());
        }
        let a = set_fields(&mut s, "lane/a", &[(1, "priority", 0), (2, "priority", 0)]);
        let b = set_fields(&mut s, "lane/b", &[(1, "priority", 4), (2, "priority", 4)]);
        assert_eq!(lcas(&s.st.dag, a, b), [inner], "scalar inner base");
        let [(first, resolving), (second, reflected)] = ordered_edits(&s, [a, b]);
        let expected_lcas = [first, second];
        let priority = Aspect::Field("priority".into());
        let values = [inner, first, second].map(|seq| stored(&s, 1, &priority, seq));
        assert_eq!(
            values,
            if first == a {
                [prio("P1"), prio("P0"), prio("P4")]
            } else {
                [prio("P1"), prio("P4"), prio("P0")]
            }
        );
        let fold_value = field_edit(&values[0], &values[1], &values[2]);
        let reflected_value = field_edit(&values[0], &values[2], &values[1]);
        let enc_fold = enc(&s, &priority, &fold_value);
        let enc_reflected = enc(&s, &priority, &reflected_value);
        assert_ne!(enc_fold, enc_reflected);
        assert!(i25p::approximately(
            enc_fold.as_ref(),
            enc_reflected.as_ref()
        ));
        let mut expected = (*at(&s, first)).clone();
        for n in [1, 2] {
            put_value(&mut expected, n, &priority, fold_value.clone());
        }
        reciprocal(&mut s, None);
        let reflected_tip = tip(&s, reflected).unwrap();
        assert_eq!(stored(&s, 1, &priority, reflected_tip), reflected_value);
        s.ok(resolve("#1.priority", Take::Ours), fresh_on(resolving));
        // Keep the reflected value at key 1, and resolve key 2 differently on the two sides.
        s.ok(resolve("#2.priority", Take::Ours), fresh_on(resolving));
        s.ok(resolve("#2.priority", Take::Ours), fresh_on(reflected));
        assert_eq!(
            lcas(
                &s.st.dag,
                tip(&s, resolving).unwrap(),
                tip(&s, reflected).unwrap()
            ),
            expected_lcas
        );
        let pk = [ck(&s, 1, priority.clone()), ck(&s, 2, priority.clone())];
        let bp = i25p::project(&expected, &|n| s.st.alloc.uid(n));
        for (dst, src, o, t) in [
            (resolving, reflected, &values[1], &values[2]),
            (reflected, resolving, &values[2], &values[1]),
        ] {
            let mut copy = S { st: s.st.clone() };
            let label = format!("scalar RVB-2/3 and RVB-4 {src} into {dst}");
            let (r, f) = Attempt {
                label: &label,
                dst,
                src,
                op: Op::Merge,
                strict: false,
                policy: None,
                staged: false,
                lcas: &expected_lcas,
                base: &expected,
            }
            .run(&mut copy, based(src, dst, None));
            check_virtual(&f[0], &s, inner, &expected_lcas, &expected, &label);
            check_protection(&f[0], &f[0].raw[0], &[], &label);
            check_protection(&f[1], &bp, &[], &label);
            let outer = &f[1];
            let typed = outer.typed.as_ref().unwrap();
            let reflected_side = if dst == reflected { 1 } else { 2 };
            assert_eq!(
                outer.raw[reflected_side].values.get(&pk[0]),
                enc_reflected.as_ref(),
                "{label}: authored reflection"
            );
            assert_eq!(
                typed.state.values.get(&pk[0]),
                enc(&s, &priority, &values[1]).as_ref(),
                "{label}: RVB-2/3 typed resolution"
            );
            let rvb4 = field_edit(&values[0], o, t);
            assert_eq!(
                typed.state.values.get(&pk[1]),
                enc(&s, &priority, &rvb4).as_ref(),
                "{label}: RVB-4 inner base"
            );
            check_state_preserved(outer, &label);
            assert_eq!(
                data(&r).conflicts,
                [("#2.priority".into(), "FieldEdit".into())]
            );
            assert!(
                data(&r).violations.is_empty() && data(&r).hints.is_empty(),
                "{label}"
            );
        }
    }

    fn deletion_conflict(
        n: Nid,
        b: &State,
        o: &State,
        t: &State,
        prov: crate::state::Side,
    ) -> KState {
        let states = [b, o, t];
        let [base, ours, theirs] = states.map(|st| {
            let KState::Plain(value) = merge::cval(st, n, &Aspect::Existence) else {
                panic!("plain existence witness")
            };
            value
        });
        let images = states.map(|st| st.live(n).map(|node| canon::node_image(&st.schema, node)));
        KState::Conflict(Box::new(Conflict {
            class: "DeleteVsModify".into(),
            base,
            ours,
            theirs,
            prov: Some(prov),
            images,
        }))
    }

    fn materialized_ctx<'a>(
        schema: &crate::schema::Schema,
        uid: &'a dyn Fn(Nid) -> Uid,
        nid: &'a dyn Fn(Uid) -> Option<Nid>,
        auto: &'a BTreeMap<String, String>,
    ) -> merge::Ctx<'a> {
        assert_eq!(*auto, crate::policy::merge_policies(schema));
        merge::Ctx {
            op: Op::Merge,
            dst_main: false,
            dst_plan: false,
            policy: None,
            auto,
            uid,
            nid,
            origin: None,
            strict: false,
            dropped: &merge::NO_DROPPED,
        }
    }

    fn existence_virtual() {
        use crate::state::Side;
        let mut s = S::base();
        s.ok(tx(vec![task("a", "task a")]), orch());
        let inner = set_fields(&mut s, "main", &[(1, "priority", 1)]);
        for lane in ["lane/a", "lane/b"] {
            s.ok(branch(lane, "main"), orch());
        }
        let deceased = s.ok(delete(1), fresh_on("lane/a")).commit.unwrap();
        let edited = set_fields(&mut s, "lane/b", &[(1, "priority", 4)]);
        assert_eq!(lcas(&s.st.dag, deceased, edited), [inner]);
        let [(first, resolving), (second, reflected)] = ordered_edits(&s, [deceased, edited]);
        let lca = [first, second];
        let [b, o, t] = [inner, first, second].map(|seq| at(&s, seq));
        let dead_first = first == deceased;
        let prov = if dead_first { Side::Ours } else { Side::Theirs };
        let reversed = if dead_first { Side::Theirs } else { Side::Ours };
        let folded = deletion_conflict(Nid(1), &b, &o, &t, prov);
        let reflected_value = deletion_conflict(Nid(1), &b, &t, &o, reversed);
        let mut expected = (*at(&s, deceased)).clone();
        let KState::Conflict(folded_conflict) = &folded else {
            unreachable!()
        };
        expected
            .nodes
            .get_mut(&Nid(1))
            .unwrap()
            .conflicts
            .insert(Aspect::Existence, (**folded_conflict).clone());
        reciprocal(&mut s, Some("delete-wins"));
        let aspect = Aspect::Existence;
        let key = Key::Node(Nid(1), aspect.clone());
        let ckey = ck(&s, 1, aspect.clone());
        assert_eq!(
            stored(&s, 1, &aspect, tip(&s, reflected).unwrap()),
            reflected_value
        );
        let cb = enc(&s, &aspect, &folded);
        let cr = enc(&s, &aspect, &reflected_value);
        assert_ne!(cb, cr, "existence canonical_exact=false");
        assert!(
            i25p::approximately(cb.as_ref(), cr.as_ref()),
            "existence independent exchanged images/prov"
        );
        let uid = |n| s.st.alloc.uid(n);
        let nid = |u| s.st.alloc.nid(u);
        let auto = crate::policy::merge_policies(&b.schema);
        let cx = materialized_ctx(&b.schema, &uid, &nid, &auto);
        assert!(
            i25p::probe_approx(&b, &cx, &key, &folded, &reflected_value),
            "Engine::approx reflected existence"
        );
        let KState::Conflict(reflected_c) = &reflected_value else {
            unreachable!()
        };
        let mut wrong_prov = reflected_c.clone();
        wrong_prov.prov = Some(prov);
        let mut wrong_image = reflected_c.clone();
        let image_slot = if dead_first { 1 } else { 2 };
        let old_image = canon::node_image(&b.schema, b.live(Nid(1)).unwrap());
        assert_ne!(
            wrong_image.images[image_slot],
            Some(old_image.clone()),
            "alternate live image (P1 instead of P4)"
        );
        wrong_image.images[image_slot] = Some(old_image);
        for (name, variant) in [("prov", wrong_prov), ("image", wrong_image)] {
            let variant = KState::Conflict(variant);
            let encoded = enc(&s, &aspect, &variant);
            assert_ne!(encoded, cr, "{name}: distinct single-field variant");
            assert!(
                !i25p::approximately(cb.as_ref(), encoded.as_ref()),
                "{name}: independent relation"
            );
            assert!(
                !i25p::probe_approx(&b, &cx, &key, &folded, &variant),
                "Engine::approx accepted wrong reflected {name}"
            );
        }
        s.ok(
            resolve(
                "#1.existence",
                if dead_first { Take::Theirs } else { Take::Ours },
            ),
            fresh_on(resolving),
        );
        let resolving_state = state(&s, resolving);
        assert!(resolving_state.live(Nid(1)).is_some());
        assert_eq!(
            merge::cval(&resolving_state, Nid(1), &Aspect::Field("priority".into())),
            prio("P4")
        );
        let bp = i25p::project(&expected, &|n| s.st.alloc.uid(n));
        let exception = i25p::ExistenceException {
            key: ckey.clone(),
            value: cb.unwrap(),
            kind: "task",
            policy: "delete-wins",
        };
        for (dst, src) in [(resolving, reflected), (reflected, resolving)] {
            let mut copy = S { st: s.st.clone() };
            let label = format!("existence RVB-2/3 {src} into {dst}");
            let (r, f) = Attempt {
                label: &label,
                dst,
                src,
                op: Op::Merge,
                strict: false,
                policy: Some("delete-wins"),
                staged: false,
                lcas: &lca,
                base: &expected,
            }
            .run(&mut copy, merge_p(src, dst, "delete-wins"));
            check_virtual(&f[0], &s, inner, &lca, &expected, &label);
            check_protection(
                &f[0],
                &f[0].raw[0],
                std::slice::from_ref(&exception),
                &label,
            );
            let typed = f[1].typed.as_ref().unwrap();
            assert_eq!(
                typed.state.values.get(&ckey),
                enc(&s, &aspect, &KState::Plain(Some(KVal::Live("task".into())))).as_ref(),
                "{label}: typed resolution"
            );
            check_protection(&f[1], &bp, &[], &label);
            assert_eq!(
                typed.state,
                i25p::project(&resolving_state, &|n| s.st.alloc.uid(n)),
                "{label}"
            );
            check_state_preserved(&f[1], &label);
            assert!(
                data(&r).conflicts.is_empty()
                    && data(&r).violations.is_empty()
                    && data(&r).hints.is_empty(),
                "{label}"
            );
        }
    }

    fn unrelated_roots() {
        use crate::dag::Commit;
        let s = two_tasks();
        let mut dag = Dag::default();
        let empty = State::default();
        let uid = |n| s.st.alloc.uid(n);
        for (seq, n) in [(1, Nid(1)), (2, Nid(2))] {
            let mut st = (*state(&s, "main")).clone();
            st.nodes.retain(|id, _| *id == n);
            let mut commit = Commit::new(
                seq,
                seq as u32,
                1,
                "tx",
                vec![],
                seq,
                crate::state::diff(&empty, &st),
            );
            dag.identify(&mut commit, &empty, &st, &uid);
            dag.insert(commit);
        }
        let mut held_empty = Commit::new(3, 3, 1, "tx", vec![], 3, BTreeMap::new());
        dag.identify(&mut held_empty, &empty, &empty, &uid);
        dag.insert(held_empty);
        let nid = |u| s.st.alloc.nid(u);
        let witness = i25p::project(&empty, &uid);
        assert!(lcas(&dag, 1, 2).is_empty());
        assert!(parents_only(&dag, 1).is_disjoint(&parents_only(&dag, 2)));
        for (dst, src, incoming) in [(1, 2, 2), (2, 1, 1)] {
            let started = std::time::Instant::now();
            let mut bases = crate::vcs::Bases::new(&dag, &s.st.alloc, &uid, &nid);
            let selected = bases.base(Some(dst), Some(src), None);
            assert!(selected.lcas.is_empty() && !selected.virtual_base && selected.anc.is_empty());
            assert_eq!(i25p::project(&selected.st, &uid), witness);
            let d = dag.state_at(Some(dst), &s.st.alloc);
            let t = dag.state_at(Some(src), &s.st.alloc);
            let auto = crate::policy::merge_policies(&d.schema);
            let cx = materialized_ctx(&d.schema, &uid, &nid, &auto);
            let (_, frames) =
                i25p::capture(|| merge::merge(&selected.st, &d, &t, &cx, &mut bases.fresh));
            let f = &frames[0];
            check_phases(f, "unrelated roots selector → EP-MG → EP-WD");
            check_protection(f, &witness, &[], "unrelated roots have ε");
            let key = ck(&s, incoming, Aspect::Existence);
            assert!(!f.raw[0].values.contains_key(&key) && !f.raw[1].values.contains_key(&key));
            let present = enc(
                &s,
                &Aspect::Existence,
                &KState::Plain(Some(KVal::Live("task".into()))),
            );
            assert_eq!(f.raw[2].values.get(&key), present.as_ref());
            for result in [f.typed.as_ref().unwrap(), f.validated.as_ref().unwrap()] {
                assert_eq!(result.state.values.get(&key), present.as_ref());
                assert!(result.conflicts.is_empty() && result.violations.is_empty());
            }
            let forced = bases.base(Some(dst), Some(src), Some(3));
            assert!(forced.lcas.is_empty() && !forced.virtual_base);
            assert_eq!(i25p::project(&forced.st, &uid), witness);
            assert_eq!(
                *forced.anc,
                parents_only(&dag, 3),
                "held empty has an ancestry identity"
            );
            eprintln!(
                "I25′ selector unrelated roots {src} into {dst} elapsed_us={}",
                started.elapsed().as_micros()
            );
        }
    }

    pub(super) fn selected_bases() {
        commanded_bases();
        unrelated_roots();
        scalar_virtual();
        existence_virtual();
    }

    fn carry() {
        use crate::state::Side;
        let mut s = S::base();
        let l = s
            .ok(
                tx(vec![
                    task("p1", "p1"),
                    task("p2", "p2"),
                    child("k", "k", Target::Var("p1".into())),
                ]),
                orch(),
            )
            .commit
            .unwrap();
        for lane in ["lane/x", "lane/y", "lane/z"] {
            s.ok(branch(lane, "main"), orch());
        }
        let moved = s.ok(mv(3, Some(2)), fresh_on("lane/x")).commit.unwrap();
        let deleted = s.ok(delete(3), fresh_on("lane/y")).commit.unwrap();
        let b = at(&s, l);
        let m_value = deletion_conflict(Nid(3), &b, &at(&s, moved), &at(&s, deleted), Side::Theirs);
        let key = Key::Node(Nid(3), Aspect::Existence);
        let ckey = ck(&s, 3, Aspect::Existence);
        let value = enc(&s, &Aspect::Existence, &m_value).unwrap();
        let bp = i25p::project(&b, &|n| s.st.alloc.uid(n));
        let (made, creation) = Attempt {
            label: "ordinary task MR-042 maker",
            dst: "lane/x",
            src: "lane/y",
            op: Op::Merge,
            strict: false,
            policy: None,
            staged: false,
            lcas: &[l],
            base: &b,
        }
        .run(&mut s, based("lane/y", "lane/x", None));
        check_protection(
            &creation[0],
            &bp,
            &[i25p::ExistenceException {
                key: ckey.clone(),
                value: value.clone(),
                kind: "task",
                policy: "delete-wins",
            }],
            "independently earned MR-042 exception",
        );
        drop(creation);
        let maker = made.commit.unwrap();
        assert_eq!(stored(&s, 3, &Aspect::Existence, maker), m_value);
        assert_eq!(s.st.dag.commits[&maker].parents, [moved, deleted]);
        assert_eq!(at(&s, moved).nodes[&Nid(3)].parent, Some(Nid(2)));
        assert_eq!(b.nodes[&Nid(3)].parent, Some(Nid(1)));
        let z = set_fields(&mut s, "lane/z", &[(1, "priority", 1)]);
        let prior = stored(&s, 3, &Aspect::Existence, z);
        assert!(matches!(prior, KState::Plain(Some(KVal::Live(_)))));
        let (carried, phases) = Attempt {
            label: "ordinary source carry",
            dst: "lane/z",
            src: "lane/x",
            op: Op::Merge,
            strict: false,
            policy: None,
            staged: false,
            lcas: &[l],
            base: &b,
        }
        .run(&mut s, based("lane/x", "lane/z", None));
        let f = &phases[0];
        check_protection(f, &bp, &[], "same-key carry, no exception needed");
        assert_ne!(f.raw[1].values.get(&ckey), Some(&value));
        assert_eq!(f.raw[2].values.get(&ckey), Some(&value));
        assert_eq!(
            f.typed.as_ref().unwrap().state.values.get(&ckey),
            Some(&value)
        );
        assert_eq!(
            data(&carried).conflicts,
            [("#3.existence".into(), "DeleteVsModify".into())]
        );
        let landed = carried.commit.unwrap();
        assert_ne!(maker, landed);
        let c = &s.st.dag.commits[&landed];
        assert_eq!(c.parents, [z, maker]);
        assert_eq!(
            c.changeset.get(&key),
            Some(&(prior, m_value.clone())),
            "destination changeset puts the carried conflict"
        );
        assert_eq!(stored(&s, 3, &Aspect::Existence, landed), m_value);
        s.ok(resolve("#3.existence", Take::Ours), fresh_on("lane/z"));
        let restored = state(&s, "lane/z");
        assert_eq!(restored.live(Nid(3)).unwrap().parent, Some(Nid(2)));
        assert!(restored.live(Nid(3)).unwrap().conflicts.is_empty());
        ids_verify(&s);
    }

    fn artifact(st: &State, origin: &str) -> crate::state::Node {
        let uid = merge::uid_file("project", origin, None);
        let mut node = crate::state::Node::new(uid, "artifact", &st.schema, Default::default());
        node.status = "planned".into();
        node.fields.extend([
            ("root".into(), Value::Text("project".into())),
            ("origin_path".into(), path(origin)),
            ("path".into(), path(origin)),
        ]);
        node
    }

    fn path(name: &str) -> Value {
        Value::Path(crate::value::PathVal {
            root: "project".into(),
            text: name.into(),
        })
    }

    fn tombstone(mut node: crate::state::Node) -> crate::state::Node {
        node.tomb = Some(crate::state::Tomb {
            reason: Some("removed synthetic file".into()),
            replaced_by: None,
        });
        node.fields.clear();
        node
    }

    fn changed_path(st: &mut State, n: Nid, new_path: &str) {
        st.nodes
            .get_mut(&n)
            .unwrap()
            .fields
            .insert("path".into(), path(new_path));
    }

    fn materialized(input: [&State; 3], label: &str) -> i25p::Frame {
        let started = std::time::Instant::now();
        let known: BTreeMap<_, _> = input
            .iter()
            .flat_map(|st| st.nodes.iter().map(|(&n, x)| (n, x.uid)))
            .collect();
        let uid = |n| known[&n];
        let nid = |u| {
            known
                .iter()
                .find_map(|(&n, &stored)| (u == stored).then_some(n))
        };
        let auto = crate::policy::merge_policies(&input[1].schema);
        let cx = materialized_ctx(&input[1].schema, &uid, &nid, &auto);
        let ((), mut frames) = i25p::capture(|| {
            merge::typed(
                input[0],
                input[1],
                input[2],
                &cx,
                &mut merge::Fresh::default(),
            )
            .validate(&cx);
        });
        assert_eq!(
            frames.len(),
            1,
            "{label}: materialized typed/validator phases"
        );
        let f = frames.pop().unwrap();
        check_phases(&f, label);
        assert_eq!(f.raw, input.map(|st| i25p::project(st, &uid)), "{label}");
        assert_eq!(f.context.op, Op::Merge, "{label}");
        assert_eq!(f.context.policy, None, "{label}");
        assert_eq!(f.context.auto, auto, "{label}");
        assert!(f.context.seed.is_empty() && f.origins.is_empty(), "{label}");
        eprintln!(
            "I25′ materialized {label} elapsed_us={}",
            started.elapsed().as_micros()
        );
        f
    }

    fn cnode(uid: Uid, aspect: &Aspect) -> CKey {
        canon::node_ckey(uid, aspect, &|n| panic!("unbound reference {n}"), false)
    }

    fn historical_ref(st: &mut State, src: Nid, dst: Nid) -> (CKey, CVal) {
        use crate::state::{EdgeKey, EdgeProps};
        let kind = st.schema.edge("mentions").unwrap();
        let source = &st.nodes[&src];
        assert!(
            kind.src.allows(&source.kind) && kind.dst.allows(&st.nodes[&dst].kind),
            "historical mentions permits both endpoint kinds"
        );
        assert_eq!(kind.class, crate::schema::EdgeClass::Historical);
        let edge = EdgeKey {
            kind: "mentions".into(),
            dst,
            disc: None,
        };
        let payload = EdgeProps::default();
        let key = canon::node_ckey(
            source.uid,
            &Aspect::Edge(edge.clone()),
            &|n| st.nodes[&n].uid,
            false,
        );
        st.nodes
            .get_mut(&src)
            .unwrap()
            .out
            .insert(edge, payload.clone());
        (key, CVal::Plain(canon::edge_value(&payload)))
    }

    fn rekey(base: &State) {
        let f = Nid(3);
        let old = artifact(base, "origin.txt");
        let u = old.uid;
        let next = merge::uid_file("project", "origin.txt", Some(u));
        assert_ne!(u, next);
        let mut o = base.clone();
        let mut t = base.clone();
        o.nodes.insert(f, old.clone());
        t.nodes.insert(f, tombstone(old));
        let (old_edge, payload) = historical_ref(&mut o, Nid(1), f);
        let (retained_edge, retained_payload) = historical_ref(&mut t, Nid(2), f);
        let edge_for = |dst| CKey::Node {
            uid: base.nodes[&Nid(1)].uid,
            class: 7,
            name: "mentions".into(),
            dst: Some(dst),
            disc: None,
        };
        assert_eq!(old_edge, edge_for(u));
        let new_edge = edge_for(next);
        let origin = Aspect::Field("origin_path".into());
        let predecessor = Aspect::Field("origin_pred".into());
        let obs = Aspect::Observation;
        let orig_observation = merge::cval(&o, f, &obs);
        changed_path(&mut o, f, "other.txt");
        let alternative = merge::cval(&o, f, &obs);
        put_value(
            &mut o,
            f.0,
            &obs,
            field_edit(&KState::ABSENT, &orig_observation, &alternative),
        );
        let carried =
            canon::kstate_cval(&obs, &merge::cval(&o, f, &obs), &|n| o.nodes[&n].uid).unwrap();
        let capture = materialized([base, &o, &t], "LM-007 materialized");
        let [b, moved, nonmoving] = capture.effective.as_ref().unwrap();
        let expected_base = i25p::project(base, &|n| base.nodes[&n].uid);
        check_protection(
            &capture,
            &expected_base,
            &[],
            "LM-007 effective typed inputs",
        );
        assert!(!b.nodes.contains_key(&u) && !b.nodes.contains_key(&next));
        for p in &capture.raw {
            assert!(!p.nodes.contains_key(&next) && !p.values.contains_key(&new_edge));
        }
        assert!(capture.raw[1].nodes[&u].live && !capture.raw[2].nodes[&u].live);
        assert!(!b.values.contains_key(&old_edge) && !b.values.contains_key(&new_edge));
        assert_eq!(capture.raw[1].values.get(&old_edge), Some(&payload));
        assert!(!moved.nodes.contains_key(&u) && moved.nodes[&next].live);
        assert!(
            !moved.values.contains_key(&old_edge),
            "LM-007 post-re-key Kold still targets the predecessor"
        );
        assert_eq!(
            moved.values.get(&new_edge),
            Some(&payload),
            "LM-007 post-re-key Knew payload and discriminator"
        );
        assert_eq!(
            nonmoving, &capture.raw[2],
            "LM-007 preserves predecessor and its referrers"
        );
        let provisional = capture
            .uids
            .iter()
            .find_map(|(&n, &uid)| (uid == next).then_some(n))
            .unwrap();
        assert_eq!(provisional, Nid(u32::MAX));
        let expected_pred = canon::kstate_cval(
            &predecessor,
            &KState::Plain(Some(KVal::Value(Value::Ref(f)))),
            &|n| o.nodes[&n].uid,
        );
        let expected_origin = capture.raw[1].values.get(&cnode(u, &origin));
        assert!(expected_origin.is_some());
        let new_obs = cnode(next, &obs);
        assert_eq!(capture.raw[1].values.get(&cnode(u, &obs)), Some(&carried));
        assert!(
            !capture.raw[1].values.contains_key(&new_obs)
                && !capture.raw[2].values.contains_key(&new_obs)
        );
        let typed = capture.typed.as_ref().unwrap();
        assert!(
            typed.conflicts.is_empty(),
            "the effective destination already holds the carry"
        );
        for p in [moved, &typed.state] {
            assert_eq!(p.values.get(&cnode(next, &origin)), expected_origin);
            assert_eq!(
                p.values.get(&cnode(next, &predecessor)),
                expected_pred.as_ref()
            );
            assert_eq!(
                p.values.get(&new_obs),
                Some(&carried),
                "carry moved to U′ despite absence at that key in real inputs"
            );
        }
        assert!(!typed.state.nodes[&u].live && typed.state.nodes[&next].live);
        assert_eq!(
            typed.state.values.get(&cnode(u, &Aspect::Existence)),
            nonmoving.values.get(&cnode(u, &Aspect::Existence))
        );
        assert_eq!(
            typed.state.values.get(&retained_edge),
            Some(&retained_payload)
        );
        assert_eq!(typed.state.values.get(&new_edge), Some(&payload));
        assert!(!typed.state.values.contains_key(&old_edge));
        assert!(
            capture.validated.as_ref().unwrap().violations.is_empty(),
            "{:?}",
            capture.validated.as_ref().unwrap().violations
        );
    }

    fn file_existence(base: &State) {
        use crate::state::Side;
        let n = Nid(3);
        let file = artifact(base, "owned.txt");
        let u = file.uid;
        let mut b = base.clone();
        b.nodes.insert(n, file.clone());
        let mut deleted = b.clone();
        deleted.nodes.insert(n, tombstone(file));
        let mut owned = b.clone();
        changed_path(&mut owned, n, "owned-new.txt");
        let uid = |n| b.nodes[&n].uid;
        let ex = Aspect::Existence;
        let k = cnode(u, &ex);
        let obs = cnode(u, &Aspect::Observation);
        let bp = i25p::project(&b, &uid);
        let live = bp.values.get(&k);
        let deleted_value = canon::kstate_cval(&ex, &merge::cval(&deleted, n, &ex), &uid);
        assert_ne!(live, deleted_value.as_ref());
        let owner_keys = |p: &i25p::Projection| {
            p.values
                .iter()
                .filter(|(k, _)| matches!(k, CKey::Node { uid, .. } if *uid == u))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        let mut observation = vec![None; crate::state::OBSERVATION.len()];
        observation[0] = Some(path("owned-new.txt"));
        let modified_observation = canon::kstate_cval(
            &Aspect::Observation,
            &KState::Plain(Some(KVal::Observation(observation))),
            &uid,
        )
        .unwrap();
        for (o, t, kept_live) in [(&owned, &deleted, true), (&deleted, &owned, false)] {
            let label = if kept_live {
                "LM-010 modified dst"
            } else {
                "LM-010 deleting dst"
            };
            let f = materialized([&b, o, t], label);
            let [_, live_side, delete_side] = if kept_live {
                [&f.raw[0], &f.raw[1], &f.raw[2]]
            } else {
                [&f.raw[0], &f.raw[2], &f.raw[1]]
            };
            assert_eq!(live_side.values.get(&k), live);
            assert!(live_side.nodes[&u].live && !delete_side.nodes[&u].live);
            assert_ne!(
                live_side.values.get(&obs),
                bp.values.get(&obs),
                "{label}: owned observation"
            );
            let expected = deletion_conflict(n, &b, o, t, Side::Ours);
            let cv = canon::kstate_cval(&ex, &expected, &uid).unwrap();
            check_protection(
                &f,
                &bp,
                &[i25p::ExistenceException {
                    key: k.clone(),
                    value: cv.clone(),
                    kind: "artifact",
                    policy: "none",
                }],
                label,
            );
            let selected = i25p::project(o, &uid);
            let mut selected_keys = owner_keys(&selected);
            selected_keys.remove(&k);
            let selected_observation = kept_live.then_some(&modified_observation);
            assert_eq!(
                selected_keys.get(&obs),
                selected_observation,
                "{label}: authored destination observation"
            );
            let typed = f.typed.as_ref().unwrap();
            let validated = f.validated.as_ref().unwrap();
            for (phase, candidate) in [("EP-MG", typed), ("EP-WD", validated)] {
                assert_eq!(
                    candidate.state.values.get(&k),
                    Some(&cv),
                    "{label}: {phase} exact existence conflict and image"
                );
                assert_eq!(
                    candidate.state.nodes[&u].live, kept_live,
                    "{label}: {phase} provisional dst"
                );
                assert_eq!(
                    candidate.state.values.get(&obs),
                    selected_observation,
                    "{label}: {phase} selected observation"
                );
                let mut candidate_keys = owner_keys(&candidate.state);
                candidate_keys.remove(&k);
                assert_eq!(
                    candidate_keys, selected_keys,
                    "{label}: {phase} selected owned keys"
                );
            }
            assert_eq!(
                typed
                    .conflicts
                    .iter()
                    .map(|(k, _, c)| (k, c.as_str()))
                    .collect::<Vec<_>>(),
                [(&k, "DeleteVsModify")]
            );
            assert!(
                validated.violations.is_empty(),
                "{label}: {:?}",
                validated.violations
            );
        }
        let mut incoming = b.clone();
        let (edge, payload) = historical_ref(&mut incoming, Nid(1), n);
        let f = materialized([&b, &incoming, &deleted], "LM-010 historical incoming only");
        check_protection(&f, &bp, &[], "LM-010 incoming-only is clean");
        assert_eq!(
            owner_keys(&f.raw[1]),
            owner_keys(&bp),
            "live artifact owns no changed key"
        );
        assert!(!bp.values.contains_key(&edge));
        assert_eq!(f.raw[1].values.get(&edge), Some(&payload));
        for p in [f.typed.as_ref().unwrap(), f.validated.as_ref().unwrap()] {
            assert_eq!(p.state.values.get(&k), deleted_value.as_ref());
            assert!(!p.state.nodes[&u].live);
            assert_eq!(
                p.state.values.get(&edge),
                Some(&payload),
                "retained tombstone reference"
            );
            assert!(
                p.conflicts.is_empty() && p.violations.is_empty(),
                "{:?}",
                p.violations
            );
        }
    }

    fn validator_path_claim(base: &State) {
        let id = [Nid(3), Nid(4)];
        let files = [artifact(base, "left.txt"), artifact(base, "right.txt")];
        let uid = [files[0].uid, files[1].uid];
        assert_ne!(uid[0], uid[1]);
        let mut b = base.clone();
        b.nodes.extend(id.into_iter().zip(files));
        let [mut o, mut t] = [b.clone(), b.clone()];
        changed_path(&mut o, id[0], "shared.txt");
        changed_path(&mut t, id[1], "shared.txt");
        let mut f = materialized([&b, &o, &t], "V08 convergent paths");
        let bp = i25p::project(&b, &|n| b.nodes[&n].uid);
        check_protection(&f, &bp, &[], "independent V08 EP-MG");
        let obs = Aspect::Observation;
        let keys = uid.map(|u| cnode(u, &obs));
        let flat = |st, n| {
            let KState::Plain(p) = merge::cval(st, n, &obs) else {
                panic!("authored observation is plain")
            };
            p
        };
        let mut reports = Vec::new();
        let mut expected = BTreeMap::new();
        let typed = f.typed.as_ref().unwrap();
        assert!(
            typed.conflicts.is_empty() && typed.violations.is_empty(),
            "V08 paths are typed clean"
        );
        for i in 0..2 {
            let [base, ours, theirs] = [&b, &o, &t].map(|st| flat(st, id[i]));
            assert_ne!(ours, theirs);
            let changed = if i == 0 { &ours } else { &theirs };
            let unchanged = if i == 0 { &theirs } else { &ours };
            assert_eq!(unchanged, &base);
            assert!(
                matches!(changed, Some(KVal::Observation(values)) if values[0] == Some(path("shared.txt")))
            );
            let encode = |v| canon::kstate_cval(&obs, &v, &|n| b.nodes[&n].uid).unwrap();
            assert_eq!(
                typed.state.values.get(&keys[i]),
                Some(&encode(KState::Plain(changed.clone())))
            );
            let value = KState::Conflict(Box::new(Conflict {
                class: "PathClaim".into(),
                base,
                ours,
                theirs,
                images: [None, None, None],
                prov: None,
            }));
            expected.insert(keys[i].clone(), encode(value));
            reports.push((
                keys[i].clone(),
                Key::Node(id[i], obs.clone()),
                "PathClaim".into(),
            ));
        }
        reports.sort_by(|a, b| a.0.cmp(&b.0));
        let checked = |result: &i25p::Result| {
            result.conflicts == reports
                && result.violations.is_empty()
                && expected
                    .iter()
                    .all(|(k, v)| result.state.values.get(k) == Some(v))
        };
        assert!(
            checked(f.validated.as_ref().unwrap()),
            "V08 added two exact observation conflicts: {:?}",
            f.validated.as_ref().unwrap().conflicts
        );
        f.validated.as_mut().unwrap().conflicts[0].0 = cnode(uid[0], &Aspect::Existence);
        assert!(
            !checked(f.validated.as_ref().unwrap()),
            "V08 sensitivity rejects a misattributed key"
        );
    }

    pub(super) fn typed_and_validation() {
        carry();
        let s = two_tasks();
        let setup = state(&s, "main");
        rekey(&setup);
        file_existence(&setup);
        validator_path_claim(&setup);
    }

    fn hierarchy_controls() {
        for conserving in [false, true] {
            let mut s = S::base();
            let mut tasks = vec![task("a", "task a"), task("b", "task b")];
            if conserving {
                tasks.push(task("c", "task c"));
            }
            let base = s.ok(tx(tasks), orch()).commit.unwrap();
            for lane in ["lane/x", "lane/y"] {
                s.ok(branch(lane, "main"), orch());
            }
            let a_move = s.ok(mv(1, Some(2)), fresh_on("lane/x")).commit.unwrap();
            let x = if conserving {
                s.ok(mv(2, Some(3)), fresh_on("lane/x")).commit.unwrap()
            } else {
                a_move
            };
            let y = s.ok(mv(2, Some(1)), fresh_on("lane/y")).commit.unwrap();
            let uid = |n| s.st.alloc.uid(Nid(n));
            let (a, b) = (uid(1), uid(2));
            let base_state = at(&s, base);
            let bp = i25p::project(&base_state, &|n| s.st.alloc.uid(n));
            let bkey = ck(&s, 2, Aspect::Hierarchy);
            for strict in if conserving {
                &[false, true][..]
            } else {
                &[false][..]
            } {
                let mut copy = S { st: s.st.clone() };
                let staged = !conserving || *strict;
                let label = format!("RS-007 conserving={conserving} strict={strict}");
                let cmd = if *strict {
                    strict_merge("lane/y", "lane/x")
                } else {
                    based("lane/y", "lane/x", None)
                };
                let (r, frames) = Attempt {
                    label: &label,
                    dst: "lane/x",
                    src: "lane/y",
                    op: Op::Merge,
                    strict: *strict,
                    policy: None,
                    staged,
                    lcas: &[base],
                    base: &base_state,
                }
                .run(&mut copy, cmd);
                let f = &frames[0];
                check_protection(f, &bp, &[], &label);
                let tasks = if conserving {
                    &[1, 2, 3][..]
                } else {
                    &[1, 2][..]
                };
                let solved = hierarchy_options(&s, tasks, f);
                assert_eq!(solved.forest, conserving, "{label}");
                assert_eq!(
                    solved.allowed[1].len(),
                    if conserving { 2 } else { 1 },
                    "{label}"
                );
                let c = conserving.then(|| uid(3));
                for (i, parents) in [[None, None], [Some(b), c], [None, Some(a)]]
                    .iter()
                    .enumerate()
                {
                    for (&u, expected_parent) in [a, b].iter().zip(parents) {
                        assert_eq!(
                            f.raw[i].nodes[&u].parent, *expected_parent,
                            "{label}: parent of {u:?}"
                        );
                    }
                    if let Some(c) = c {
                        assert_eq!(f.raw[i].nodes[&c].parent, None, "{label}: C is a root");
                    }
                }
                let origin = |seq| {
                    let c = &s.st.dag.commits[&seq];
                    (c.hlc, c.id)
                };
                if !conserving {
                    assert_eq!(
                        f.origins.get(&(1, a)),
                        Some(&origin(a_move)),
                        "{label}: A's original move: {:?}",
                        f.origins
                    );
                }
                assert_eq!(
                    f.origins.get(&(2, b)),
                    Some(&origin(y)),
                    "{label}: B's later original move: {:?}",
                    f.origins
                );
                assert!(origin(a_move) < origin(y), "{label}");
                if conserving {
                    assert_eq!(
                        f.origins.get(&(1, b)),
                        Some(&origin(x)),
                        "{label}: B's alternate origin: {:?}",
                        f.origins
                    );
                }
                let typed = f.typed.as_ref().unwrap();
                assert_eq!(typed.state.nodes[&a].parent, Some(b), "{label}");
                assert_eq!(typed.state.nodes[&b].parent, c, "{label}");
                assert_eq!(
                    typed.state.nodes[&a].order, f.raw[1].nodes[&a].order,
                    "{label}: A's order"
                );
                let b_side = usize::from(conserving);
                assert_eq!(
                    typed.state.nodes[&b].order, f.raw[b_side].nodes[&b].order,
                    "{label}: B's order"
                );
                check_state_preserved(f, &label);
                assert!(
                    typed.conflicts.is_empty() && typed.violations.is_empty(),
                    "{label}: EP-MG"
                );
                let d = data(&r);
                assert!(d.conflicts.is_empty(), "{label}");
                if staged {
                    assert_eq!(typed.skipped, BTreeSet::from([b]), "{label}: typed skip");
                    assert!(
                        typed.keyed_hints.is_empty() && d.hints.is_empty(),
                        "{label}"
                    );
                    assert_eq!(
                        violations(d),
                        [("#2.parent", "HierarchyCycle")],
                        "{label}: V01 (typed forest already acyclic)"
                    );
                    assert_eq!(
                        f.validated.as_ref().unwrap().violations[0].0.as_ref(),
                        Some(&bkey),
                        "{label}"
                    );
                } else {
                    assert!(
                        typed.skipped.is_empty() && d.violations.is_empty(),
                        "{label}"
                    );
                    assert_eq!(
                        d.hints,
                        [(
                            "MoveSkipped".into(),
                            "#2.parent took ours; theirs skipped (cycle)".into()
                        )],
                        "{label}"
                    );
                    assert_eq!(typed.keyed_hints.len(), 1, "{label}");
                    assert_eq!(typed.keyed_hints[0].0, bkey, "{label}");
                }
            }
        }
    }

    fn virtual_hierarchy() {
        let mut s = S::base();
        let inner = s
            .ok(tx(vec![task("a", "task a"), task("b", "task b")]), orch())
            .commit
            .unwrap();
        for lane in ["lane/a", "lane/b"] {
            s.ok(branch(lane, "main"), orch());
        }
        let first = s.ok(mv(1, Some(2)), fresh_on("lane/a")).commit.unwrap();
        s.ok(branch("lane/a1", "lane/a"), orch());
        s.ok(mv(1, None), fresh_on("lane/a"));
        let second = s.ok(mv(2, Some(1)), fresh_on("lane/b")).commit.unwrap();
        s.ok(branch("lane/b1", "lane/b"), orch());
        s.ok(mv(2, None), fresh_on("lane/b"));
        for (src, dst) in [("lane/b1", "lane/a"), ("lane/a1", "lane/b")] {
            let r = s.ok(based(src, dst, None), fresh_on(dst));
            assert_eq!(data(&r).outcome, "landed");
        }
        let lca = ordered_edits(&s, [first, second]).map(|(seq, _)| seq);
        assert_eq!(
            lcas(
                &s.st.dag,
                tip(&s, "lane/a").unwrap(),
                tip(&s, "lane/b").unwrap()
            ),
            lca
        );
        let expected = at(&s, first);
        let bp = i25p::project(&expected, &|n| s.st.alloc.uid(n));
        let dst_before = i25p::project(&state(&s, "lane/a"), &|n| s.st.alloc.uid(n));
        let mut copy = S { st: s.st.clone() };
        let label = "virtual RS-007 cycle repair and EP-WD silence";
        let (r, f) = Attempt {
            label,
            dst: "lane/a",
            src: "lane/b",
            op: Op::Merge,
            strict: false,
            policy: None,
            staged: false,
            lcas: &lca,
            base: &expected,
        }
        .run(&mut copy, based("lane/b", "lane/a", None));
        check_virtual(&f[0], &s, inner, &lca, &expected, label);
        assert!(!hierarchy_options(&s, &[1, 2], &f[0]).forest);
        assert_eq!(
            f[0].typed.as_ref().unwrap().skipped,
            BTreeSet::from([s.st.alloc.uid(Nid(2))])
        );
        assert!(f[0].typed.as_ref().unwrap().conflicts.is_empty());
        check_protection(&f[1], &bp, &[], label);
        assert_eq!(f[1].typed.as_ref().unwrap().state, dst_before);
        check_state_preserved(&f[1], label);
        assert!(
            data(&r).conflicts.is_empty()
                && data(&r).violations.is_empty()
                && data(&r).hints.is_empty()
        );
    }

    pub(super) fn interleaved() {
        use proptest::prelude::any;
        use proptest::strategy::{Strategy, ValueTree};
        use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
        let mut syncs = 0;
        let mut merges = [0; 2];
        let mut samples = [0; 4];
        for seed in 0..32_u8 {
            let started = std::time::Instant::now();
            let family = 1 + seed / 16;
            let mut bytes = *b"moirai-model/i25p/live-dag-seed!";
            bytes[31] ^= seed;
            bytes[30] ^= family;
            let mut runner = TestRunner::new_with_rng(
                Config::default(),
                TestRng::from_seed(RngAlgorithm::ChaCha, &bytes),
            );
            let draws = any::<[u8; 8]>().new_tree(&mut runner).unwrap().current();
            let mut roles = [1, 2, 3, 4];
            for (i, draw) in (1..4).rev().zip(draws) {
                roles.swap(i, usize::from(draw) % (i + 1));
            }
            let [from_main, absent, positive, returned] = roles;
            let (left, right) = if draws[3].is_multiple_of(2) {
                ("lane/x", "lane/y")
            } else {
                ("lane/y", "lane/x")
            };
            let mut s = S::base();
            s.ok(
                tx(vec![
                    task("a", "task a"),
                    task("b", "task b"),
                    task("c", "task c"),
                    task("d", "task d"),
                ]),
                orch(),
            );
            let base = set_fields(
                &mut s,
                "main",
                &[(positive, "priority", 3), (returned, "priority", 3)],
            );
            let b = at(&s, base);
            let before = s.st.dag.commits.len();
            s.ok(branch(left, "main"), orch());
            s.ok(branch(right, "main"), orch());
            let mut events = 2;
            let partner = if family == 2 {
                let fork = if draws[4].is_multiple_of(2) {
                    left
                } else {
                    right
                };
                s.ok(branch("lane/z", fork), orch());
                assert_eq!(
                    tip(&s, "lane/z"),
                    Some(base),
                    "seed {seed}: branch of branch"
                );
                events += 1;
                "lane/z"
            } else {
                right
            };
            let mut left_edits = [(positive, "priority", 0), (returned, "priority", 1)];
            let mut other_edits = [
                (positive, "priority", 4),
                (absent, "estimate", 7),
                (returned, "priority", 4),
            ];
            if !draws[5].is_multiple_of(2) {
                left_edits.reverse();
            }
            if !draws[6].is_multiple_of(2) {
                other_edits.reverse();
            }
            let away = set_fields(&mut s, left, &left_edits);
            let priority = Aspect::Field("priority".into());
            assert_eq!(stored(&s, returned, &priority, away), prio("P1"));
            set_fields(&mut s, "main", &[(from_main, "priority", 1)]);
            events += 3;
            let label = format!("seed {seed}, event {events}, sync {left}");
            {
                let (r, f) = Attempt {
                    label: &label,
                    dst: left,
                    src: "main",
                    op: Op::Sync,
                    strict: false,
                    policy: None,
                    staged: false,
                    lcas: &[base],
                    base: &b,
                }
                .run(&mut s, sync(left));
                let expected_base = i25p::project(&b, &|n| s.st.alloc.uid(n));
                check_protection(&f[0], &expected_base, &[], &label);
                assert!(hierarchy_options(&s, &[1, 2, 3, 4], &f[0]).forest);
                assert!(
                    data(&r).conflicts.is_empty()
                        && data(&r).violations.is_empty()
                        && data(&r).hints.is_empty(),
                    "{label}"
                );
                let landed = r.commit.unwrap();
                for (n, p) in [(from_main, "P1"), (positive, "P0"), (returned, "P1")] {
                    assert_eq!(stored(&s, n, &priority, landed), prio(p), "{label}: #{n}");
                }
                syncs += 1;
            }
            let back = set_fields(&mut s, left, &[(returned, "priority", 3)]);
            set_fields(&mut s, partner, &other_edits);
            let (child, parent) = if draws[7].is_multiple_of(2) {
                (from_main, absent)
            } else {
                (absent, from_main)
            };
            s.ok(mv(child, Some(parent)), fresh_on(partner));
            s.ok(
                tx(vec![link(returned, "blocks", positive)]),
                fresh_on(partner),
            );
            events += 4;
            let estimate = Aspect::Field("estimate".into());
            let ekey = ck(&s, absent, estimate.clone());
            let rkey = ck(&s, returned, priority.clone());
            let pkey = ck(&s, positive, priority.clone());
            let hkey = ck(&s, child, Aspect::Hierarchy);
            let edge = Aspect::Edge(crate::state::EdgeKey {
                kind: "blocks".into(),
                dst: Nid(positive),
                disc: None,
            });
            let edge_key = ck(&s, returned, edge.clone());
            let edge_value = KState::Plain(Some(KVal::Edge(crate::state::EdgeProps::default())));
            let edge_side = enc(&s, &edge, &edge_value);
            let expected_base = i25p::project(&b, &|n| s.st.alloc.uid(n));
            assert!(b.live(Nid(absent)).is_some());
            assert_eq!(stored(&s, absent, &estimate, base), KState::ABSENT);
            assert_eq!(stored(&s, absent, &estimate, back), KState::ABSENT);
            assert_eq!(stored(&s, returned, &priority, back), prio("P3"));
            assert_eq!(stored(&s, returned, &priority, base), prio("P3"));
            assert_ne!(away, back);
            assert!(parents_only(&s.st.dag, back).contains(&away));
            for (direction, (dst, src, o, t)) in
                [(left, partner, "P0", "P4"), (partner, left, "P4", "P0")]
                    .into_iter()
                    .enumerate()
            {
                let (r, mut f) = {
                    let mut copy = S { st: s.st.clone() };
                    let label = format!(
                        "seed {seed}, event {}, merge {src} into {dst}",
                        events + direction + 1
                    );
                    let result = Attempt {
                        label: &label,
                        dst,
                        src,
                        op: Op::Merge,
                        strict: false,
                        policy: None,
                        staged: false,
                        lcas: &[base],
                        base: &b,
                    }
                    .run(&mut copy, based(src, dst, None));
                    assert!(
                        copy.st.dag.commits.len() - before <= 24,
                        "{label}: committed entry bound"
                    );
                    result
                };
                let label = format!("seed {seed}, event {}", events + direction + 1);
                let frame = &mut f[0];
                check_protection(frame, &expected_base, &[], &label);
                assert!(hierarchy_options(&s, &[1, 2, 3, 4], frame).forest);
                let typed = frame.typed.as_ref().unwrap();
                let changed = if direction == 0 { 2 } else { 1 };
                assert!(
                    !frame.raw[0].values.contains_key(&edge_key),
                    "{label}: EP-MG base {edge_key:?}"
                );
                assert!(
                    !frame.raw[3 - changed].values.contains_key(&edge_key),
                    "{label}: EP-MG unchanged side {edge_key:?}"
                );
                assert_eq!(
                    frame.raw[changed].values.get(&edge_key),
                    edge_side.as_ref(),
                    "{label}: EP-MG changed side {edge_key:?}"
                );
                for (key, aspect, expected) in [
                    (
                        &ekey,
                        &estimate,
                        KState::Plain(Some(KVal::Value(Value::Int(7)))),
                    ),
                    (&rkey, &priority, prio("P4")),
                    (
                        &pkey,
                        &priority,
                        field_edit(&prio("P3"), &prio(o), &prio(t)),
                    ),
                    (&edge_key, &edge, edge_value.clone()),
                ] {
                    assert_eq!(
                        typed.state.values.get(key),
                        enc(&s, aspect, &expected).as_ref(),
                        "{label}: EP-MG {key:?}"
                    );
                }
                assert_eq!(
                    typed.state.values.get(&hkey),
                    frame.raw[changed].values.get(&hkey),
                    "{label}: EP-MG {hkey:?}"
                );
                assert_eq!(
                    typed.state.nodes[&s.st.alloc.uid(Nid(child))].parent,
                    Some(s.st.alloc.uid(Nid(parent)))
                );
                check_state_preserved(frame, &label);
                assert_eq!(
                    data(&r).conflicts,
                    [(format!("#{positive}.priority"), "FieldEdit".into())],
                    "{label}"
                );
                assert!(
                    data(&r).violations.is_empty() && data(&r).hints.is_empty(),
                    "{label}"
                );
                if seed == 0 && direction == 0 {
                    observer_negatives(
                        frame,
                        &expected_base,
                        &rkey,
                        (ekey.clone(), Key::Node(Nid(absent), estimate.clone())),
                    );
                }
                merges[direction] += 1;
            }
            assert!(events + 2 <= 24, "seed {seed}: command event bound");
            for count in &mut samples {
                *count += 1;
            }
            eprintln!(
                "I25′ random seed={seed} family={family} events={} elapsed_us={}",
                events + 2,
                started.elapsed().as_micros()
            );
        }
        assert_eq!(syncs, 32);
        assert_eq!(merges, [32, 32]);
        assert_eq!(samples, [32; 4]);
        eprintln!("I25′ live DAGs sync={syncs} merge={merges:?} samples={samples:?}");
        hierarchy_controls();
        virtual_hierarchy();
    }
}

#[test]
fn i25p_interleaved_sync_merge_dags() {
    i25p_evidence::interleaved();
}

#[test]
fn i25p_selected_base_variants() {
    i25p_evidence::selected_bases();
}

#[test]
fn i25p_typed_conflicts_and_validation_controls() {
    i25p_evidence::typed_and_validation();
}

fn merge(src: &str, into: &str) -> Cmd {
    Cmd::Merge {
        src: src.into(),
        into: Some(into.into()),
        policy: None,
        strict: None,
        base: None,
        message: String::new(),
    }
}

fn branch(name: &str, from: &str) -> Cmd {
    Cmd::BranchCreate {
        name: name.into(),
        from: Some(from.into()),
        kind: None,
    }
}

fn data(r: &crate::api::Reply) -> &MergeData {
    match &r.data {
        Data::Merge(d) => d,
        other => panic!("not a merge result: {other:?}"),
    }
}

fn tip(s: &S, r: &str) -> Option<u64> {
    s.st.dag.live(r).and_then(|x| x.tip)
}

fn state(s: &S, r: &str) -> std::rc::Rc<crate::state::State> {
    s.st.dag.state_at(tip(s, r), &s.st.alloc)
}

fn field(s: &S, r: &str, n: u32, f: &str) -> KState {
    state(s, r).kstate(&Key::Node(Nid(n), Aspect::Field(f.into())))
}

fn prio(p: &str) -> KState {
    KState::Plain(Some(KVal::Value(Value::Enum(p.into()))))
}

fn resolve(key: &str, take: Take) -> Cmd {
    // Each call is a new command: the tests resolve one key on several branches.
    tx(vec![Stmt::Resolve {
        key: key.into(),
        take,
    }])
}

/// The orchestrator on a branch, without the default idempotency key.
fn fresh_on(b: &str) -> Ctx {
    Ctx {
        no_dedupe: true,
        ..orch_on(b)
    }
}

/// The ids of every commit equal their definition over the states ([F07 §15]; [`crate::dag::Dag::verify_ids`]).
fn ids_verify(s: &S) {
    s.st.dag.verify_ids(&s.st.alloc).unwrap();
}

/// A store with tasks #1 and #2 on `main` and `lane/x` forked from it.
fn two_tasks() -> S {
    let mut s = S::base();
    s.ok(tx(vec![task("a", "task a"), task("b", "task b")]), orch());
    s.ok(branch("x", "main"), orch());
    s
}

fn r1059_edge(name: &str, id: u8, token: &str) -> crate::schema::EdgeItem {
    use crate::schema::{Acyclic, Card, EdgeClass, EdgeItem, Ends, Props};

    EdgeItem {
        name: name.into(),
        id,
        class: EdgeClass::Historical,
        on_src: "retain",
        on_dst: "tombstone",
        acyclic: Acyclic::None,
        card: Card::Many,
        max_depth: 0,
        props: Props::None,
        symmetric: false,
        same_kind: false,
        lq_name: token.into(),
        src: Ends::Any,
        dst: Ends::Any,
        reverse: Vec::new(),
        reading: "{a} relates to {b}".into(),
        retired: false,
    }
}

fn r1059_add_edge(s: &mut S, branch: &str, expected: &crate::schema::EdgeItem) -> u64 {
    use crate::schema::Item;

    let old_tip = tip(s, branch).unwrap();
    let item = Item::Edge(expected.clone());
    let key = Key::Schema(item.key());
    assert_eq!(state(s, branch).kstate(&key), KState::ABSENT);
    let landed = s.ok(
        Cmd::Schema {
            items: vec![item],
            message: String::new(),
        },
        fresh_on(branch),
    );
    let commit = landed.commit.expect("R-1059: schema write must commit");
    assert_ne!(commit, old_tip);
    assert_eq!(tip(s, branch), Some(commit));
    assert_eq!(s.st.dag.commits[&commit].parents, [old_tip]);
    let stored = state(s, branch);
    let actual = stored.schema.edge(&expected.name).unwrap();
    assert!((64..=254).contains(&actual.id), "R-1059: allocated edge ID");
    let mut expected = expected.clone();
    expected.id = actual.id;
    assert_eq!(*actual, expected, "R-1059: committed branch declaration");
    assert_eq!(
        stored.kstate(&key),
        KState::Plain(Some(KVal::Item(Item::Edge(expected))))
    );
    commit
}

fn r1059_declaration_report(name: &str, token: &str) -> crate::merge::Violation {
    crate::merge::Violation {
        class: "SchemaConflict",
        code: 69,
        key: Some(Key::Schema(crate::schema::ItemKey::Edge(name.into()))),
        description: format!("active edge declarations share display name `{token}`"),
        suggested: String::new(),
    }
}

#[test]
fn r1059_merge_continue_without_applying_overlay() {
    for strict in [false, true] {
        r1059_merge_empty_overlay(strict);
    }
}

fn r1059_merge_empty_overlay(strict: bool) {
    use crate::merge::{Op, i25p};
    use crate::schema::{Item, ItemKey};
    use crate::state::Alloc;

    let mut s = S::base();
    let base = s.ok(tx(vec![task("base", "base")]), orch()).commit.unwrap();
    s.ok(branch("x", "main"), orch());
    assert_eq!(tip(&s, "lane/x"), Some(base));
    assert_eq!(tip(&s, "main"), Some(base));

    let names = ["r1059_alpha", "r1059_beta"];
    let token = "R1059_SHARED";
    let common = state(&s, "main");
    assert!(common.schema.edges().iter().all(|edge| {
        !edge.lq_name.eq_ignore_ascii_case(token)
            && !names.contains(&edge.name.as_str())
            && !edge
                .reverse
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(token))
    }));
    let parent = r1059_add_edge(&mut s, "lane/x", &r1059_edge(names[0], 64, token));
    let source = r1059_add_edge(&mut s, "main", &r1059_edge(names[1], 65, token));
    assert_ne!(parent, source, "R-1059: independent branch tips");
    let ours = state(&s, "lane/x");
    let theirs = state(&s, "main");
    assert!(ours.schema.edge(names[1]).is_none());
    assert!(theirs.schema.edge(names[0]).is_none());

    let run = r1059_capture(&mut s, r1059_merge(strict), Op::Merge, strict, &names, &[]);
    let frame = &run.frame;
    let reply = &run.reply;
    assert_eq!(frame.context.op, Op::Merge);
    assert_eq!(frame.context.strict, strict);
    assert!(!frame.context.dst_main && !frame.context.dst_plan);
    let project = |state| i25p::project(state, &|n| s.st.alloc.uid(n));
    assert_eq!(
        frame.raw,
        [project(&common), project(&ours), project(&theirs)]
    );
    let d = data(reply);
    assert_eq!((d.src.as_str(), d.into.as_str()), ("main", "lane/x"));
    assert_eq!(d.lca, [base]);
    assert!(!d.virtual_base && d.sync.is_none());
    assert_eq!(
        s.st.dag.commits[&reply.commit.unwrap()].parents,
        [parent, source]
    );

    let typed = frame.typed.as_ref().unwrap();
    let entry = frame.validation_entry.as_ref().unwrap();
    let validated = frame.validated.as_ref().unwrap();
    assert_eq!(typed.declarations, entry.declarations);
    let selected = &entry.declarations;
    assert_eq!(selected.len(), 2);
    for (fact, (name, side)) in selected.iter().zip(names.into_iter().zip([&ours, &theirs])) {
        assert_eq!(fact.key, Key::Schema(ItemKey::Edge(name.into())));
        let active = fact
            .active
            .as_ref()
            .expect("R-1059: effective active declaration");
        assert!(
            (64..=254).contains(&active.id),
            "R-1059: usable candidate ID"
        );
        let mut expected = side.schema.edge(name).unwrap().clone();
        expected.id = active.id;
        assert_eq!(*active, expected, "R-1059: selected full declaration");
        assert_eq!(active.lq_name, token);
        assert!(fact.decision.is_some(), "R-1059: actual schema decision");
        assert_eq!(
            fact.value,
            KState::Plain(Some(KVal::Item(Item::Edge(expected))))
        );
    }
    assert_ne!(
        selected[0].active.as_ref().unwrap().id,
        selected[1].active.as_ref().unwrap().id,
        "R-1059: independently usable selected IDs",
    );
    assert!(
        typed.violations.is_empty(),
        "R-1059: no prior typed reports"
    );
    assert_eq!(
        validated
            .violations
            .iter()
            .map(|(_, v)| v.clone())
            .collect::<Vec<_>>(),
        [r1059_declaration_report(names[0], token)],
        "R-1059: missing exact ordinary declaration with both plain active keys selected, outcome={:?}, stage={:?}",
        reply.outcome,
        d.staging_ref,
    );
    assert_eq!(reply.outcome, Outcome::Staged);
    assert_eq!(tip(&s, "lane/x"), Some(parent));
    run.once();
    r1059_restage_empty(&mut s, &run, parent, Some(source), "merge", None);
}

const R1059_NAMES: [&str; 2] = ["r1059_alpha", "r1059_beta"];
const R1059_SHARED: &str = "R1059_SHARED";

fn r1059_key(name: &str) -> Key {
    Key::Schema(crate::schema::ItemKey::Edge(name.into()))
}

fn r1059_base(forest: bool) -> (S, u64) {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "ordinary declaration"),
            task("b", "ordinary declaration"),
        ]),
        orch(),
    );
    if forest {
        let mut edge = r1059_edge("r1059_forest", 70, "R1059_FOREST");
        edge.acyclic = crate::schema::Acyclic::Forest;
        edge.max_depth = 8;
        r1059_add_edge(&mut s, "main", &edge);
    }
    let base = tip(&s, "main").unwrap();
    s.ok(branch("x", "main"), orch());
    assert_eq!(tip(&s, "lane/x"), Some(base));
    (s, base)
}

fn r1059_fixture(conflicting_alpha: bool, second_group: bool, forest: bool) -> (S, u64) {
    let (mut s, base) = r1059_base(forest);
    let [alpha, beta] = R1059_NAMES;
    r1059_add_edge(&mut s, "lane/x", &r1059_edge(alpha, 64, R1059_SHARED));
    if conflicting_alpha {
        r1059_add_edge(
            &mut s,
            "main",
            &r1059_edge(alpha, 66, "R1059_ALPHA_DISTINCT"),
        );
    }
    r1059_add_edge(&mut s, "main", &r1059_edge(beta, 65, R1059_SHARED));
    if second_group {
        r1059_add_edge(&mut s, "lane/x", &r1059_edge("r1059_c", 67, "R1059_OTHER"));
        r1059_add_edge(&mut s, "main", &r1059_edge("r1059_d", 68, "R1059_OTHER"));
    }
    (s, base)
}

fn r1059_merge(strict: bool) -> Cmd {
    Cmd::Merge {
        src: "main".into(),
        into: Some("lane/x".into()),
        policy: None,
        strict: Some(strict),
        base: None,
        message: String::new(),
    }
}

fn r1059_set_strict(s: &mut S, strict: bool) {
    s.ok(
        Cmd::ConfigSet {
            key: "merge.strict".into(),
            value: strict.to_string(),
            scope: crate::confcmd::FileScope::Store,
        },
        Ctx::default(),
    );
}

struct R1059Run {
    reply: crate::api::Reply,
    frame: crate::merge::i25p::Frame,
    trace: crate::merge::i25p::DeclarationTrace,
}

impl R1059Run {
    fn typed(&self) -> &crate::merge::i25p::Result {
        self.frame.typed.as_ref().unwrap()
    }

    fn entered(&self) -> &crate::merge::i25p::Result {
        self.frame.validation_entry.as_ref().unwrap()
    }

    fn validated(&self) -> &crate::merge::i25p::Result {
        self.frame.validated.as_ref().unwrap()
    }

    fn reports(&self) -> Vec<&crate::merge::Violation> {
        self.validated().violations.iter().map(|(_, v)| v).collect()
    }

    fn overlay(&self, wanted: &[(Key, KState)]) {
        let overlay = self
            .trace
            .overlay
            .as_ref()
            .expect("actual ordinary overlay call");
        assert_eq!(overlay.total, wanted.len(), "total admitted keys");
        assert_eq!(
            overlay.admitted,
            wanted.iter().cloned().collect(),
            "exact admitted keys and states"
        );
    }

    fn once(&self) {
        assert!(
            self.typed().r1059_events.is_empty(),
            "ordinary typed assembly never evaluates declarations"
        );
        assert!(self.entered().r1059_events.is_empty());
        assert_eq!(
            self.trace.events,
            ["V08", "V09", "ordinary-declarations", "V10", "V11"],
            "one actual final ordinary declaration evaluation",
        );
        assert_eq!(self.validated().r1059_events, self.trace.events);
    }

    fn stage(
        &self,
        s: &S,
        dst: u64,
        parent2: Option<u64>,
        kind: &str,
        origin: Option<u64>,
    ) -> String {
        assert_eq!(
            self.reply.outcome,
            Outcome::Staged,
            "actual stage: {:?}",
            self.reply.error
        );
        assert_eq!(self.reply.exit, 6);
        assert_eq!(
            tip(s, "lane/x"),
            Some(dst),
            "staging leaves live destination in place"
        );
        let d = data(&self.reply);
        assert_eq!(d.outcome, "staged");
        assert_eq!(d.into, "lane/x");
        assert_eq!(d.origin, origin);
        assert!(!d.virtual_base && d.sync.is_none());
        let stage = d.staging_ref.clone().unwrap();
        let commit = self.reply.commit.unwrap();
        assert_eq!(tip(s, &stage), Some(commit));
        let landed = &s.st.dag.commits[&commit];
        assert_eq!(landed.kind, kind);
        assert_eq!(landed.origin, origin);
        assert_eq!(
            landed.parents,
            std::iter::once(dst).chain(parent2).collect::<Vec<_>>()
        );
        assert_eq!(
            landed.stage.as_ref().is_some_and(|group| group.strict),
            self.frame.context.strict
        );
        stage
    }

    fn side_states(&self, s: &S, commits: [u64; 3]) {
        use crate::merge::i25p::project;
        use crate::state::Alloc;
        assert_eq!(
            self.frame.raw,
            commits.map(|c| project(&s.st.dag.state_at(Some(c), &s.st.alloc), &|n| s
                .st
                .alloc
                .uid(n))),
            "actual ordered planner inputs",
        );
    }

    fn pair(
        &self,
        result: &crate::merge::i25p::Result,
        alpha: &crate::schema::EdgeItem,
        beta: &crate::schema::EdgeItem,
    ) {
        let [a, b, ..] = result.declarations.as_slice() else {
            panic!("both scoped candidate declarations");
        };
        r1059_selected(a, alpha);
        r1059_selected(b, beta);
        assert_ne!(a.active.as_ref().unwrap().id, b.active.as_ref().unwrap().id);
    }
}

fn r1059_selected(fact: &crate::merge::i25p::DeclarationFact, expected: &crate::schema::EdgeItem) {
    let active = fact
        .active
        .as_ref()
        .expect("active, usable candidate declaration");
    assert_eq!(fact.key, r1059_key(&expected.name));
    assert!((64..=254).contains(&active.id));
    let mut expected = expected.clone();
    expected.id = active.id;
    assert_eq!(active, &expected);
    assert_eq!(
        fact.value,
        KState::Plain(Some(KVal::Item(crate::schema::Item::Edge(expected))))
    );
}

fn r1059_capture(
    s: &mut S,
    cmd: Cmd,
    op: crate::merge::Op,
    strict: bool,
    names: &[&str],
    rows: &[(Nid, crate::state::EdgeKey)],
) -> R1059Run {
    let (reply, frames, trace) =
        crate::merge::i25p::capture_r1059(names, rows, false, || s.run(cmd, fresh_on("lane/x")));
    let [frame] = frames.try_into().unwrap_or_else(|frames: Vec<_>| {
        panic!(
            "one real {op:?} frame, got {} for {:?}",
            frames.len(),
            reply.error
        )
    });
    assert_eq!((frame.context.op, frame.context.strict), (op, strict));
    assert!(!frame.context.dst_main && !frame.context.dst_plan);
    R1059Run {
        reply,
        frame,
        trace,
    }
}

fn r1059_initial_pair(run: &R1059Run, s: &S, base: u64, dst: u64, src: u64) {
    let ours = state(s, "lane/x");
    let theirs = state(s, "main");
    let [alpha, beta] = R1059_NAMES;
    assert!(ours.schema.edge(beta).is_none());
    assert!(theirs.schema.edge(alpha).is_none());
    run.side_states(s, [base, dst, src]);
    assert_eq!(run.typed().declarations, run.entered().declarations);
    run.pair(
        run.typed(),
        ours.schema.edge(alpha).unwrap(),
        theirs.schema.edge(beta).unwrap(),
    );
    assert!(
        run.typed()
            .declarations
            .iter()
            .all(|fact| fact.decision.is_some())
    );
}

fn r1059_restage_empty(
    s: &mut S,
    run: &R1059Run,
    dst: u64,
    parent2: Option<u64>,
    kind: &str,
    origin: Option<u64>,
) {
    let stage = run.stage(s, dst, parent2, kind, origin);
    let staged_tip = tip(s, &stage).unwrap();
    let src = data(&run.reply).src.clone();
    r1059_set_strict(s, !run.frame.context.strict);
    let next = r1059_capture(
        s,
        continue_(&src, "lane/x"),
        run.frame.context.op,
        run.frame.context.strict,
        &R1059_NAMES,
        &[],
    );
    next.overlay(&[]);
    next.once();
    assert_eq!(
        next.frame.raw, run.frame.raw,
        "continue recomputes the original ordered sides"
    );
    assert_eq!(next.typed().declarations, next.entered().declarations);
    assert_eq!(next.entered().declarations, run.entered().declarations);
    assert_eq!(next.reports(), run.reports());
    assert_eq!(next.stage(s, dst, parent2, kind, origin), stage);
    assert_ne!(tip(s, &stage), Some(staged_tip));
}

#[test]
fn r1059_sync_continue_without_applying_overlay() {
    use crate::merge::Op;
    for strict in [false, true] {
        let (mut s, base) = r1059_fixture(false, false, false);
        let dst = tip(&s, "lane/x").unwrap();
        let src = tip(&s, "main").unwrap();
        r1059_set_strict(&mut s, strict);
        let run = r1059_capture(
            &mut s,
            Cmd::Sync {
                lane: Some("lane/x".into()),
                check: false,
            },
            Op::Sync,
            strict,
            &R1059_NAMES,
            &[],
        );
        r1059_initial_pair(&run, &s, base, dst, src);
        assert_eq!(data(&run.reply).src, "main");
        assert_eq!(data(&run.reply).lca, [base]);
        assert_eq!(
            run.reports(),
            [&r1059_declaration_report(R1059_NAMES[0], R1059_SHARED)]
        );
        run.once();
        assert_eq!(
            s.st.dag.commits[&run.reply.commit.unwrap()].sync_base,
            Some(src)
        );
        r1059_restage_empty(&mut s, &run, dst, Some(src), "sync", None);
    }
}

#[test]
fn r1059_cherry_pick_continue_without_applying_overlay() {
    use crate::merge::Op;
    let (mut s, base) = r1059_fixture(false, false, false);
    let dst = tip(&s, "lane/x").unwrap();
    let src = tip(&s, "main").unwrap();
    let run = r1059_capture(
        &mut s,
        Cmd::CherryPick {
            commit: format!("s{src}"),
            onto: Some("lane/x".into()),
            message: String::new(),
        },
        Op::CherryPick,
        false,
        &R1059_NAMES,
        &[],
    );
    r1059_initial_pair(&run, &s, base, dst, src);
    assert!(data(&run.reply).lca.is_empty());
    assert_eq!(
        run.reports(),
        [&r1059_declaration_report(R1059_NAMES[0], R1059_SHARED)]
    );
    run.once();
    r1059_restage_empty(&mut s, &run, dst, None, "cherry-pick", Some(src));
}

fn r1059_edit_edge(s: &mut S, name: &str, change: crate::schema::EdgePatch) -> u64 {
    use crate::schema::{Item, ItemEdit, Patch};
    let old_tip = tip(s, "lane/x").unwrap();
    let before = state(s, "lane/x");
    let mut expected = before.schema.edge(name).unwrap().clone();
    assert!(change.reading.is_some() ^ change.lq_name.is_some());
    if let Some(reading) = &change.reading {
        expected.reading.clone_from(reading);
    }
    if let Some(label) = &change.lq_name {
        expected.lq_name.clone_from(label);
    }
    let old = before.kstate(&r1059_key(name));
    let want = KState::Plain(Some(KVal::Item(Item::Edge(expected.clone()))));
    assert_ne!(old, want);
    let reply = s.ok(
        Cmd::Migrate {
            items: vec![ItemEdit::Edge(name.into(), Patch::Edit(change))],
            stmts: Vec::new(),
            message: String::new(),
        },
        fresh_on("lane/x"),
    );
    assert_eq!(
        reply.data,
        Data::Migrate {
            items: vec![format!("schema:edge:{name}")],
            migrated: Vec::new()
        },
    );
    let commit = reply.commit.unwrap();
    assert_eq!(tip(s, "lane/x"), Some(commit));
    let entry = &s.st.dag.commits[&commit];
    assert_eq!(entry.parents, [old_tip]);
    assert_eq!(
        entry.changeset,
        [(r1059_key(name), (old, want.clone()))].into()
    );
    assert!(entry.resolves.is_empty());
    assert_eq!(entry.stmt_sym.as_deref(), Some("migrate"));
    let after = state(s, "lane/x");
    assert_eq!(after.schema.edge(name), Some(&expected));
    assert_eq!(after.kstate(&r1059_key(name)), want);
    assert_eq!(
        after.nodes.keys().collect::<Vec<_>>(),
        before.nodes.keys().collect::<Vec<_>>()
    );
    for (nid, node) in &before.nodes {
        let new = &after.nodes[nid];
        assert_eq!(new.live(), node.live());
        assert_eq!(new.out, node.out);
    }
    commit
}

#[test]
fn r1059_revert_continue_without_applying_overlay() {
    use crate::merge::Op;
    let (mut s, _) = r1059_base(false);
    let [alpha, beta] = R1059_NAMES;
    let p = r1059_add_edge(&mut s, "lane/x", &r1059_edge(beta, 65, R1059_SHARED));
    let old_beta = state(&s, "lane/x").schema.edge(beta).unwrap().clone();
    let c = r1059_edit_edge(
        &mut s,
        beta,
        crate::schema::EdgePatch {
            lq_name: Some("R1059_BETA_DISTINCT".into()),
            ..Default::default()
        },
    );
    let d = r1059_add_edge(&mut s, "lane/x", &r1059_edge(alpha, 64, R1059_SHARED));
    let current = state(&s, "lane/x");
    assert_eq!(
        current.schema.edge(beta).unwrap().lq_name,
        "R1059_BETA_DISTINCT"
    );
    let run = r1059_capture(
        &mut s,
        Cmd::Revert {
            commit: format!("s{c}"),
            onto: Some("lane/x".into()),
            mainline: None,
            message: String::new(),
        },
        Op::Revert,
        false,
        &R1059_NAMES,
        &[],
    );
    run.side_states(&s, [c, d, p]);
    run.pair(run.typed(), current.schema.edge(alpha).unwrap(), &old_beta);
    assert_eq!(run.typed().declarations, run.entered().declarations);
    assert_eq!(
        run.entered().declarations[0].active.as_ref(),
        current.schema.edge(alpha),
        "revert keeps the destination declaration and its allocated ID",
    );
    let before = current.schema.edge(beta).unwrap();
    let restored = run.entered().declarations[1].active.as_ref().unwrap();
    assert_eq!(restored.id, before.id);
    assert_eq!(restored, &old_beta);
    assert_eq!(
        run.reports(),
        [&r1059_declaration_report(alpha, R1059_SHARED)]
    );
    run.once();
    r1059_restage_empty(&mut s, &run, d, None, "revert", Some(c));
}

fn r1059_earlier_alpha() -> crate::merge::Violation {
    let mut report = r1059_declaration_report(R1059_NAMES[0], R1059_SHARED);
    report.description = "SchemaConflict on schema:edge:r1059_alpha".into();
    report.suggested = "moirai resolve the key with --take ours|theirs|base".into();
    report
}

fn r1059_natural_prior(run: &R1059Run, s: &S, base: u64, dst: u64, src: u64) {
    let [alpha, beta] = R1059_NAMES;
    let b = s.st.dag.state_at(Some(base), &s.st.alloc);
    assert_eq!(b.kstate(&r1059_key(alpha)), KState::ABSENT);
    let o = state(s, "lane/x");
    let t = state(s, "main");
    assert_eq!(
        t.schema.edge(alpha).unwrap().lq_name,
        "R1059_ALPHA_DISTINCT"
    );
    run.side_states(s, [base, dst, src]);
    run.pair(
        run.typed(),
        o.schema.edge(alpha).unwrap(),
        t.schema.edge(beta).unwrap(),
    );
    assert_eq!(
        run.typed().declarations[0].decision.as_deref(),
        Some("MR-056")
    );
    assert_eq!(
        run.typed()
            .violations
            .iter()
            .map(|(_, v)| v)
            .collect::<Vec<_>>(),
        [&r1059_earlier_alpha()],
    );
}

fn r1059_resolve(s: &mut S, stage: &str, name: &str, take: Take, want: &KState) {
    let prev = tip(s, stage).unwrap();
    let reply = s.ok(
        resolve(&format!("schema:edge:{name}"), take),
        fresh_on(stage),
    );
    let commit = reply.commit.unwrap();
    assert_eq!(tip(s, stage), Some(commit));
    let saved = &s.st.dag.commits[&commit];
    assert_eq!(saved.parents, [prev]);
    assert!(
        saved
            .resolves
            .iter()
            .any(|(key, _)| *key == r1059_key(name))
    );
    assert_eq!(&state(s, stage).kstate(&r1059_key(name)), want);
}

#[test]
fn r1059_merge_continue_admits_same_value_schema_resolution() {
    use crate::merge::Op;
    let (mut s, base) = r1059_fixture(true, false, false);
    let [alpha, beta] = R1059_NAMES;
    let dst = tip(&s, "lane/x").unwrap();
    let src = tip(&s, "main").unwrap();
    let want_alpha = state(&s, "lane/x").kstate(&r1059_key(alpha));
    let old = r1059_capture(
        &mut s,
        r1059_merge(false),
        Op::Merge,
        false,
        &R1059_NAMES,
        &[],
    );
    r1059_natural_prior(&old, &s, base, dst, src);
    assert_eq!(old.typed().declarations, old.entered().declarations);
    assert_eq!(old.typed().violations, old.entered().violations);
    let fresh = r1059_declaration_report(alpha, R1059_SHARED);
    assert_eq!(old.reports(), [&r1059_earlier_alpha(), &fresh]);
    let stage = old.stage(&s, dst, Some(src), "merge", None);
    assert_eq!(state(&s, &stage).kstate(&r1059_key(alpha)), want_alpha);
    r1059_resolve(&mut s, &stage, alpha, Take::Ours, &want_alpha);
    let next = r1059_capture(
        &mut s,
        continue_("main", "lane/x"),
        Op::Merge,
        false,
        &R1059_NAMES,
        &[],
    );
    r1059_natural_prior(&next, &s, base, dst, src);
    next.overlay(&[(r1059_key(alpha), want_alpha)]);
    next.once();
    assert_eq!(next.typed().declarations, next.entered().declarations);
    assert!(
        next.entered().violations.is_empty(),
        "same-value resolution settles the typed report"
    );
    assert_eq!(next.entered().declarations[1].key, r1059_key(beta));
    assert_eq!(
        next.reports(),
        [&fresh],
        "one fresh report after actual settlement"
    );
    assert_eq!(next.stage(&s, dst, Some(src), "merge", None), stage);
}

#[test]
fn r1059_merge_continue_repairs_from_absent_base_or_theirs() {
    use crate::merge::Op;
    for take in [Take::Base, Take::Theirs] {
        let (mut s, base) = r1059_fixture(false, false, false);
        let [alpha, beta] = R1059_NAMES;
        let dst = tip(&s, "lane/x").unwrap();
        let src = tip(&s, "main").unwrap();
        let old = r1059_capture(
            &mut s,
            r1059_merge(false),
            Op::Merge,
            false,
            &R1059_NAMES,
            &[],
        );
        r1059_initial_pair(&old, &s, base, dst, src);
        assert_eq!(
            old.reports(),
            [&r1059_declaration_report(alpha, R1059_SHARED)]
        );
        let stage = old.stage(&s, dst, Some(src), "merge", None);
        assert_eq!(
            s.st.dag
                .state_at(Some(base), &s.st.alloc)
                .kstate(&r1059_key(alpha)),
            KState::ABSENT
        );
        assert_eq!(state(&s, "main").kstate(&r1059_key(alpha)), KState::ABSENT);
        r1059_resolve(&mut s, &stage, alpha, take, &KState::ABSENT);
        let next = r1059_capture(
            &mut s,
            continue_("main", "lane/x"),
            Op::Merge,
            false,
            &R1059_NAMES,
            &[],
        );
        next.overlay(&[(r1059_key(alpha), KState::ABSENT)]);
        next.once();
        assert_eq!(next.typed().declarations, old.typed().declarations);
        assert_eq!(next.entered().declarations[0].value, KState::ABSENT);
        assert!(next.entered().declarations[0].active.is_none());
        assert_eq!(
            next.entered().declarations[1],
            old.entered().declarations[1]
        );
        assert!(next.reports().is_empty());
        assert_eq!(next.reply.outcome, Outcome::Ok);
        assert_eq!(data(&next.reply).outcome, "landed");
        assert_eq!(tip(&s, "lane/x"), next.reply.commit);
        assert!(tip(&s, &stage).is_none());
        let final_state = state(&s, "lane/x");
        assert_eq!(final_state.kstate(&r1059_key(alpha)), KState::ABSENT);
        assert!(final_state.schema.edge(beta).is_some());
    }
}

#[test]
fn r1059_merge_continue_applies_resolution_on_different_schema_key() {
    use crate::merge::Op;
    let (mut s, base) = r1059_fixture(true, true, false);
    let [alpha, beta] = R1059_NAMES;
    let names = [alpha, beta, "r1059_c", "r1059_d"];
    let dst = tip(&s, "lane/x").unwrap();
    let src = tip(&s, "main").unwrap();
    let old = r1059_capture(&mut s, r1059_merge(false), Op::Merge, false, &names, &[]);
    r1059_natural_prior(&old, &s, base, dst, src);
    let prior = r1059_earlier_alpha();
    let fresh = r1059_declaration_report(alpha, R1059_SHARED);
    let other = r1059_declaration_report("r1059_c", "R1059_OTHER");
    assert_eq!(old.reports(), [&prior, &fresh, &other]);
    let stage = old.stage(&s, dst, Some(src), "merge", None);
    r1059_resolve(&mut s, &stage, "r1059_c", Take::Base, &KState::ABSENT);
    let next = r1059_capture(
        &mut s,
        continue_("main", "lane/x"),
        Op::Merge,
        false,
        &names,
        &[],
    );
    r1059_natural_prior(&next, &s, base, dst, src);
    next.overlay(&[(r1059_key("r1059_c"), KState::ABSENT)]);
    next.once();
    assert_eq!(
        next.entered().declarations[..2],
        next.typed().declarations[..2]
    );
    assert_eq!(next.entered().declarations[2].value, KState::ABSENT);
    assert_eq!(next.entered().declarations[3], next.typed().declarations[3]);
    assert_eq!(next.entered().violations, next.typed().violations);
    assert_eq!(next.reports(), [&prior, &fresh]);
    assert_eq!(next.stage(&s, dst, Some(src), "merge", None), stage);
}

#[test]
fn r1059_merge_continue_excludes_stale_schema_resolution() {
    use crate::merge::Op;
    let (mut s, base) = r1059_fixture(false, false, false);
    let [alpha, beta] = R1059_NAMES;
    let key = r1059_key(alpha);
    let dst = tip(&s, "lane/x").unwrap();
    let src = tip(&s, "main").unwrap();
    let old = r1059_capture(
        &mut s,
        r1059_merge(false),
        Op::Merge,
        false,
        &R1059_NAMES,
        &[],
    );
    r1059_initial_pair(&old, &s, base, dst, src);
    let fresh = r1059_declaration_report(alpha, R1059_SHARED);
    assert_eq!(old.reports(), [&fresh]);
    let stage = old.stage(&s, dst, Some(src), "merge", None);
    let staged = tip(&s, &stage).unwrap();
    let dk = s.st.dag.commits[&staged].parents[0];
    assert_eq!(dk, dst);
    let value_dk = s.st.dag.state_at(Some(dk), &s.st.alloc).kstate(&key);
    r1059_resolve(&mut s, &stage, alpha, Take::Ours, &value_dk);
    let resolved_tip = tip(&s, &stage).unwrap();
    let d1 = r1059_edit_edge(
        &mut s,
        alpha,
        crate::schema::EdgePatch {
            reading: Some("{a} accompanies {b}".into()),
            ..Default::default()
        },
    );
    let ours = state(&s, "lane/x");
    let theirs = state(&s, "main");
    assert_eq!(tip(&s, &stage), Some(resolved_tip));
    let value_d1 = ours.kstate(&key);
    assert_ne!(value_d1, value_dk, "whole alpha values on actual D1 and Dk");
    assert_eq!(ours.schema.edge(alpha).unwrap().lq_name, R1059_SHARED);
    let next = r1059_capture(
        &mut s,
        continue_("main", "lane/x"),
        Op::Merge,
        false,
        &R1059_NAMES,
        &[],
    );
    next.side_states(&s, [base, d1, src]);
    assert_eq!(
        data(&next.reply).notices,
        ["the resolution of schema:edge:r1059_alpha is stale: lane/x changed it after staging"]
    );
    next.overlay(&[]);
    next.once();
    next.pair(
        next.typed(),
        ours.schema.edge(alpha).unwrap(),
        theirs.schema.edge(beta).unwrap(),
    );
    assert_eq!(next.entered().declarations[0].value, value_d1);
    assert_eq!(next.entered().declarations, next.typed().declarations);
    assert_eq!(next.reports(), [&fresh]);
    assert_eq!(next.stage(&s, d1, Some(src), "merge", None), stage);
}

#[test]
fn r1059_merge_continue_rechecks_after_destination_repair_without_overlay() {
    use crate::merge::Op;
    let (mut s, base) = r1059_fixture(false, false, false);
    let [alpha, beta] = R1059_NAMES;
    let dst = tip(&s, "lane/x").unwrap();
    let src = tip(&s, "main").unwrap();
    let old = r1059_capture(
        &mut s,
        r1059_merge(false),
        Op::Merge,
        false,
        &R1059_NAMES,
        &[],
    );
    r1059_initial_pair(&old, &s, base, dst, src);
    assert_eq!(
        old.reports(),
        [&r1059_declaration_report(alpha, R1059_SHARED)]
    );
    let stage = old.stage(&s, dst, Some(src), "merge", None);
    let staged = tip(&s, &stage);
    let repaired = r1059_edit_edge(
        &mut s,
        alpha,
        crate::schema::EdgePatch {
            lq_name: Some("R1059_ALPHA_REPAIRED".into()),
            ..Default::default()
        },
    );
    assert_eq!(tip(&s, &stage), staged);
    let ours = state(&s, "lane/x");
    let theirs = state(&s, "main");
    let next = r1059_capture(
        &mut s,
        continue_("main", "lane/x"),
        Op::Merge,
        false,
        &R1059_NAMES,
        &[],
    );
    next.side_states(&s, [base, repaired, src]);
    next.overlay(&[]);
    next.once();
    next.pair(
        next.entered(),
        ours.schema.edge(alpha).unwrap(),
        theirs.schema.edge(beta).unwrap(),
    );
    assert_eq!(next.typed().declarations, next.entered().declarations);
    assert_eq!(
        next.entered()
            .declarations
            .iter()
            .map(|fact| fact.active.as_ref().unwrap().lq_name.as_str())
            .collect::<Vec<_>>(),
        ["R1059_ALPHA_REPAIRED", R1059_SHARED],
    );
    assert!(data(&next.reply).notices.is_empty());
    assert!(next.reports().is_empty());
    assert_eq!(next.reply.outcome, Outcome::Ok);
    assert_eq!(data(&next.reply).outcome, "landed");
    assert_eq!(tip(&s, "lane/x"), next.reply.commit);
    assert_eq!(
        s.st.dag.commits[&next.reply.commit.unwrap()].parents,
        [repaired, src]
    );
    assert!(tip(&s, &stage).is_none());
}

const R1059_HANDOFF_STAGE: &str = "merge/lane/x/from/main";

fn r1059_handoff_fixture() -> (S, u64) {
    let (mut s, base) = r1059_fixture(true, false, true);
    for (branch, src, dst) in [("lane/x", 1, 2), ("main", 2, 1)] {
        let parent = tip(&s, branch).unwrap();
        let reply = s.ok(tx(vec![link(src, "r1059_forest", dst)]), fresh_on(branch));
        let commit = reply.commit.unwrap();
        assert_eq!(tip(&s, branch), Some(commit));
        assert_eq!(s.st.dag.commits[&commit].parents, [parent]);
    }
    (s, base)
}

fn r1059_handoff_tips(s: &S) -> [Option<u64>; 3] {
    ["lane/x", "main", R1059_HANDOFF_STAGE].map(|branch| tip(s, branch))
}

fn r1059_handoff_stage(
    s: &S,
    reply: &crate::api::Reply,
    base: u64,
    parents: [u64; 2],
    kind: &str,
) -> u64 {
    assert_eq!(reply.outcome, Outcome::Staged, "{:?}", reply.error);
    assert_eq!(reply.exit, 6);
    assert_eq!(reply.error.as_ref().unwrap().code, "staged");
    let result = data(reply);
    assert_eq!(result.outcome, "staged");
    assert_eq!(result.src, "main");
    assert_eq!(result.into, "lane/x");
    assert_eq!(result.lca, [base]);
    assert!(result.origin.is_none() && result.sync.is_none() && !result.virtual_base);
    assert_eq!(result.staging_ref.as_deref(), Some(R1059_HANDOFF_STAGE));
    let seq = reply.commit.unwrap();
    let [dst, src] = parents;
    assert_eq!(r1059_handoff_tips(s), [Some(dst), Some(src), Some(seq)]);
    let commit = &s.st.dag.commits[&seq];
    assert_eq!(commit.kind, kind);
    assert!(commit.origin.is_none());
    assert_eq!(commit.parents, parents);
    assert_eq!(commit.sync_base, (kind == "sync").then_some(src));
    assert!(!commit.stage.as_ref().is_some_and(|group| group.strict));
    seq
}

fn r1059_handoff_projection(s: &S, reply: &crate::api::Reply, typed: &[crate::merge::Violation]) {
    use crate::err::Kv;
    use crate::merge::Violation;
    use crate::state::{Alloc, EdgeKey};

    let (one, two) = (Nid(1), Nid(2));
    let (src, dst) = if s.st.alloc.uid(two) < s.st.alloc.uid(one) {
        (two, one)
    } else {
        (one, two)
    };
    let kind = "r1059_forest";
    let node_key = format!("edge:#{}:{kind}:#{}", src.0, dst.0);
    let instance = Violation {
        class: "SchemaConflict",
        code: 69,
        key: Some(Key::Node(
            src,
            Aspect::Edge(EdgeKey {
                kind: kind.into(),
                dst,
                disc: None,
            }),
        )),
        description: format!("{node_key} lies on a directed cycle"),
        suggested: format!("moirai resolve '{node_key}' --take ours"),
    };
    let expected = [
        r1059_earlier_alpha(),
        instance,
        r1059_declaration_report(R1059_NAMES[0], R1059_SHARED),
    ];
    assert_eq!(typed, expected);
    assert!(
        !typed[0].suggested.is_empty(),
        "earlier occurrence retains its suggestion"
    );
    assert!(
        typed[2].suggested.is_empty(),
        "fresh occurrence has an empty original suggestion"
    );

    let keys = [
        "schema:edge:r1059_alpha",
        node_key.as_str(),
        "schema:edge:r1059_alpha",
    ];
    let result = data(reply);
    assert_eq!(result.violations.len(), expected.len());
    for ((projected, expected), key) in result.violations.iter().zip(&expected).zip(keys) {
        assert_eq!(projected.key, key);
        assert_eq!(projected.class, expected.class);
        assert_eq!(projected.code, expected.code);
        assert_eq!(projected.description, expected.description);
        assert_eq!(projected.suggested, expected.suggested);
    }
    if reply.outcome == Outcome::Staged {
        let objects = expected
            .iter()
            .zip(keys)
            .map(|(v, key)| {
                Kv::Obj(vec![
                    ("key".into(), Kv::Str(key.into())),
                    ("class".into(), Kv::Str(v.class.into())),
                    ("code".into(), Kv::Int(i64::from(v.code))),
                    ("description".into(), Kv::Str(v.description.clone())),
                    ("suggested".into(), Kv::Str(v.suggested.clone())),
                ])
            })
            .collect();
        assert_eq!(
            reply.error.as_ref().unwrap().get("violations"),
            Some(&Kv::List(objects))
        );
    }
}

fn r1059_handoff_reply_eq(a: &crate::api::Reply, b: &crate::api::Reply) {
    assert_eq!(a, b);
    assert_eq!(
        a.error.as_ref().map(|e| (&e.detail, &e.more)),
        b.error.as_ref().map(|e| (&e.detail, &e.more)),
    );
}

#[test]
fn r1059_typed_handoff_write_matches_legacy() {
    let (mut s, base) = r1059_handoff_fixture();
    let mut legacy = S { st: s.st.clone() };
    let cmd = r1059_merge(false);
    let ctx = fresh_on("lane/x");
    let [Some(dst), Some(src), None] = r1059_handoff_tips(&s) else {
        panic!("live divergent recipe branches without a stage");
    };
    let parents = [dst, src];
    let mut observed_batches = Vec::new();
    let initial =
        s.st.run_with_merge_continue_violations(&cmd, &ctx, &mut |rows| {
            observed_batches.push(rows.to_vec());
        });
    let old = legacy.st.run(&cmd, &ctx);
    r1059_handoff_reply_eq(&initial, &old);
    let generation = r1059_handoff_stage(&s, &initial, base, parents, "merge");
    assert_eq!(r1059_handoff_tips(&s), r1059_handoff_tips(&legacy));
    assert_eq!(s.st.dag.commits, legacy.st.dag.commits);
    assert!(observed_batches.is_empty(), "initial merge must not lend");

    let cmd = continue_("main", "lane/x");
    let observed =
        s.st.run_with_merge_continue_violations(&cmd, &ctx, &mut |rows| {
            observed_batches.push(rows.to_vec());
        });
    let ordinary = legacy.st.run(&cmd, &ctx);
    r1059_handoff_reply_eq(&observed, &ordinary);
    let restaged = r1059_handoff_stage(&s, &observed, base, parents, "merge");
    assert_ne!(restaged, generation);
    assert_eq!(r1059_handoff_tips(&s), r1059_handoff_tips(&legacy));
    assert_eq!(s.st.dag.commits, legacy.st.dag.commits);
    assert_eq!(
        observed_batches.len(),
        1,
        "fresh writing continue must lend once"
    );
    r1059_handoff_projection(&s, &observed, &observed_batches[0]);
    r1059_handoff_check_sync();
}

fn r1059_handoff_start() -> (S, u64, [u64; 2], u64) {
    let (mut s, base) = r1059_handoff_fixture();
    let parents = [tip(&s, "lane/x").unwrap(), tip(&s, "main").unwrap()];
    let initial = s.run(r1059_merge(false), fresh_on("lane/x"));
    let generation = r1059_handoff_stage(&s, &initial, base, parents, "merge");
    (s, base, parents, generation)
}

fn r1059_handoff_check_sync() {
    let (mut s, base) = r1059_fixture(false, false, false);
    let dst = tip(&s, "lane/x").unwrap();
    let src = tip(&s, "main").unwrap();
    let parents = [dst, src];
    r1059_set_strict(&mut s, false);
    let initial = s.run(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        fresh_on("lane/x"),
    );
    let generation = r1059_handoff_stage(&s, &initial, base, parents, "sync");
    let expected = crate::history::ViolationOut {
        key: "schema:edge:r1059_alpha".into(),
        class: "SchemaConflict".into(),
        code: 69,
        description: r1059_declaration_report(R1059_NAMES[0], R1059_SHARED).description,
        suggested: String::new(),
    };
    assert_eq!(
        data(&initial).violations.as_slice(),
        std::slice::from_ref(&expected)
    );

    r1059_set_strict(&mut s, true);
    assert_eq!(
        r1059_handoff_tips(&s),
        [Some(dst), Some(src), Some(generation)]
    );
    let mut legacy = S { st: s.st.clone() };
    let cmd = continue_("main", "lane/x");
    let ctx = fresh_on("lane/x");
    let mut calls = 0;
    let observed =
        s.st.run_with_merge_continue_violations(&cmd, &ctx, &mut |_| calls += 1);
    let ordinary = legacy.st.run(&cmd, &ctx);
    r1059_handoff_reply_eq(&observed, &ordinary);
    let new = r1059_handoff_stage(&s, &observed, base, parents, "sync");
    assert_ne!(new, generation);
    assert_eq!(r1059_handoff_tips(&s), r1059_handoff_tips(&legacy));
    assert_eq!(s.st.dag.commits, legacy.st.dag.commits);
    assert_eq!(data(&observed).violations, [expected]);
    assert_eq!(calls, 0, "sync-origin continue must not lend");
}

#[test]
fn r1059_typed_handoff_dry_observes_without_publishing() {
    let (mut s, _, _, _) = r1059_handoff_start();
    let tips = r1059_handoff_tips(&s);
    let commits = s.st.dag.commits.clone();
    let ctx = Ctx {
        dry: true,
        ..fresh_on("lane/x")
    };
    let mut observed = Vec::new();
    let reply =
        s.st.run_with_merge_continue_violations(&continue_("main", "lane/x"), &ctx, &mut |rows| {
            observed.push(rows.to_vec())
        });
    assert_eq!(reply.outcome, Outcome::Dry);
    assert_eq!(reply.exit, 0);
    assert!(reply.commit.is_none() && reply.rev_new.is_none() && reply.error.is_none());
    assert!(data(&reply).staging_ref.is_none());
    assert_eq!(r1059_handoff_tips(&s), tips);
    assert_eq!(s.st.dag.commits, commits);
    assert_eq!(observed.len(), 1, "fresh dry continue must lend once");
    r1059_handoff_projection(&s, &reply, &observed[0]);
}

#[test]
fn r1059_typed_handoff_observes_empty_validated_result() {
    let (mut s, base) = r1059_fixture(false, false, false);
    let [Some(dst), Some(src), None] = r1059_handoff_tips(&s) else {
        panic!("live divergent recipe branches without a stage");
    };
    let initial = s.run(r1059_merge(false), fresh_on("lane/x"));
    let generation = r1059_handoff_stage(&s, &initial, base, [dst, src], "merge");
    assert_eq!(
        data(&initial).violations[0].description,
        r1059_declaration_report(R1059_NAMES[0], R1059_SHARED).description,
    );
    let repaired = r1059_edit_edge(
        &mut s,
        R1059_NAMES[0],
        crate::schema::EdgePatch {
            lq_name: Some("R1059_ALPHA_REPAIRED".into()),
            ..Default::default()
        },
    );
    assert_eq!(
        r1059_handoff_tips(&s),
        [Some(repaired), Some(src), Some(generation)]
    );

    let mut lengths = Vec::new();
    let reply = s.st.run_with_merge_continue_violations(
        &continue_("main", "lane/x"),
        &fresh_on("lane/x"),
        &mut |rows| lengths.push(rows.len()),
    );
    assert_eq!(reply.outcome, Outcome::Ok);
    assert_eq!(data(&reply).outcome, "landed");
    assert!(data(&reply).violations.is_empty());
    let seq = reply.commit.unwrap();
    assert_eq!(r1059_handoff_tips(&s), [Some(seq), Some(src), None]);
    assert_eq!(s.st.dag.commits[&seq].parents, [repaired, src]);
    assert_eq!(
        lengths,
        [0],
        "fresh landed continue must lend its empty validated slice once"
    );
}

#[test]
fn r1059_typed_handoff_keyed_replay_does_not_observe() {
    let (mut s, base, parents, old) = r1059_handoff_start();
    let cmd = continue_("main", "lane/x");
    let key = "r1059-handoff-replay";
    let ctx = Ctx {
        key: Some(key.into()),
        ..fresh_on("lane/x")
    };
    let destination = s.st.dag.live("lane/x").unwrap().id;
    let mut observed = Vec::new();
    let first =
        s.st.run_with_merge_continue_violations(&cmd, &ctx, &mut |rows| {
            observed.push(rows.to_vec());
        });
    assert_eq!(first.key.as_deref(), Some(key));
    let live_stage = r1059_handoff_stage(&s, &first, base, parents, "merge");
    assert_ne!(live_stage, old);
    assert_eq!(
        observed.len(),
        1,
        "fresh explicitly keyed continue must lend once"
    );
    r1059_handoff_projection(&s, &first, &observed[0]);
    observed.clear();

    let tips = r1059_handoff_tips(&s);
    assert_eq!(tips[2], Some(live_stage));
    assert_eq!(s.st.dag.live("lane/x").unwrap().id, destination);
    let refs = ["lane/x", "main", R1059_HANDOFF_STAGE];
    let ref_ids = refs.map(|name| s.st.dag.live(name).unwrap().id);
    let commits = s.st.dag.commits.clone();
    let replay =
        s.st.run_with_merge_continue_violations(&cmd, &ctx, &mut |rows| {
            observed.push(rows.to_vec());
        });
    assert_eq!(replay.outcome, Outcome::Staged, "{:?}", replay.error);
    assert_eq!(replay.exit, 6);
    let expected_error = crate::err::Refusal::new("staged", 6, "staged on merge/lane/x/from/main")
        .key("staging_ref", R1059_HANDOFF_STAGE)
        .key("conflicts", 0_i64);
    let error = replay.error.as_ref().unwrap();
    assert_eq!(error, &expected_error);
    assert_eq!(error.detail, expected_error.detail);
    assert_eq!(error.more, expected_error.more);
    assert_eq!(replay.commit, Some(live_stage));
    assert_eq!(replay.rev_new, Some(live_stage));
    assert_eq!(replay.key.as_deref(), Some(key));
    assert_eq!(data(&replay), data(&first));
    assert_eq!(r1059_handoff_tips(&s), tips);
    assert_eq!(refs.map(|name| s.st.dag.live(name).unwrap().id), ref_ids);
    assert_eq!(s.st.dag.commits, commits);
    assert!(observed.is_empty(), "replayed continue must not lend");
}

#[test]
fn r1059_typed_handoff_interrupted_dispatch_does_not_observe() {
    let (mut s, _, [dst, src], old) = r1059_handoff_start();
    let mut legacy = S { st: s.st.clone() };
    let crash = Cmd::EnvCrash { in_next: true };
    assert_eq!(
        s.st.run(&crash, &Ctx::default()),
        legacy.st.run(&crash, &Ctx::default())
    );
    let cmd = continue_("main", "lane/x");
    let ctx = fresh_on("lane/x");
    let mut calls = 0;
    let reply =
        s.st.run_with_merge_continue_violations(&cmd, &ctx, &mut |_| calls += 1);
    let ordinary = legacy.st.run(&cmd, &ctx);
    r1059_handoff_reply_eq(&reply, &ordinary);
    assert_eq!(reply.outcome, Outcome::Refused);
    assert_eq!(reply.exit, 7);
    assert_eq!(reply.error.as_ref().unwrap().code, "outcome_unknown");
    let live_stage = tip(&s, R1059_HANDOFF_STAGE).unwrap();
    assert_ne!(live_stage, old, "the interrupted candidate actually staged");
    assert_eq!(
        r1059_handoff_tips(&s),
        [Some(dst), Some(src), Some(live_stage)]
    );
    assert_eq!(r1059_handoff_tips(&s), r1059_handoff_tips(&legacy));
    assert_eq!(s.st.dag.commits, legacy.st.dag.commits);
    let stored = &s.st.dag.commits[&live_stage];
    assert_eq!(stored.kind, "merge");
    assert!(stored.origin.is_none());
    assert_eq!(stored.parents, [dst, src]);
    assert_eq!(calls, 0, "interrupted continue must not lend");
}

#[test]
fn r1059_typed_handoff_early_refusal_does_not_observe() {
    let (mut s, _) = r1059_handoff_fixture();
    let mut legacy = S { st: s.st.clone() };
    let tips = r1059_handoff_tips(&s);
    assert!(tips[2].is_none());
    let commits = s.st.dag.commits.clone();
    let cmd = Cmd::MergeContinue {
        src: None,
        into: Some("lane/x".into()),
    };
    let ctx = fresh_on("lane/x");
    let mut calls = 0;
    let reply =
        s.st.run_with_merge_continue_violations(&cmd, &ctx, &mut |_| calls += 1);
    let ordinary = legacy.st.run(&cmd, &ctx);
    r1059_handoff_reply_eq(&reply, &ordinary);
    assert_eq!(reply.outcome, Outcome::Refused);
    assert_eq!(reply.exit, 2);
    let refusal = reply.error.as_ref().unwrap();
    assert_eq!(refusal.code, "usage");
    assert_eq!(refusal.detail, "lane/x has no open staging ref");
    assert_eq!(r1059_handoff_tips(&s), tips);
    assert_eq!(s.st.dag.commits, commits);
    assert_eq!(calls, 0, "early refused continue must not lend");
}

#[test]
fn r1059_merge_continue_preserves_structured_violation_order() {
    use crate::err::Kv;
    use crate::merge::{Op, Violation};
    use crate::state::{Alloc, EdgeKey, EdgeProps};
    let (mut s, base) = r1059_fixture(true, false, true);
    let [alpha, _] = R1059_NAMES;
    let forest = "r1059_forest";
    let rows = [(Nid(1), Nid(2)), (Nid(2), Nid(1))].map(|(src, dst)| {
        (
            src,
            EdgeKey {
                kind: forest.into(),
                dst,
                disc: None,
            },
        )
    });
    let mut tips = Vec::new();
    let present = KState::Plain(Some(KVal::Edge(EdgeProps::default())));
    let nodes = rows
        .each_ref()
        .map(|(src, row)| Key::Node(*src, Aspect::Edge(row.clone())));
    for (ix, branch_name) in ["lane/x", "main"].into_iter().enumerate() {
        let (src, row) = &rows[ix];
        let before = tip(&s, branch_name).unwrap();
        let reply = s.ok(
            tx(vec![link(src.0, forest, row.dst.0)]),
            fresh_on(branch_name),
        );
        let commit = reply.commit.unwrap();
        assert_eq!(tip(&s, branch_name), Some(commit));
        assert_eq!(s.st.dag.commits[&commit].parents, [before]);
        let actual = state(&s, branch_name);
        assert!(actual.live(*src).is_some() && actual.live(row.dst).is_some());
        assert_eq!(actual.kstate(&nodes[ix]), present);
        assert_eq!(actual.kstate(&nodes[1 - ix]), KState::ABSENT);
        tips.push(commit);
    }
    let [dst, src] = tips[..] else {
        panic!("both real forest-side tips");
    };
    let selected_forest = state(&s, "lane/x").schema.edge(forest).unwrap().clone();
    assert_eq!(
        state(&s, "main").schema.edge(forest),
        Some(&selected_forest)
    );
    let dst_uid = |n| s.st.alloc.uid(n);
    let ix = usize::from(dst_uid(rows[1].0) < dst_uid(rows[0].0));
    let node_key = &nodes[ix];
    let node_text = format!("edge:#{}:{forest}:#{}", rows[ix].0.0, rows[ix].1.dst.0);
    let prior = r1059_earlier_alpha();
    let instance = Violation {
        class: "SchemaConflict",
        code: 69,
        key: Some(node_key.clone()),
        description: format!("{node_text} lies on a directed cycle"),
        suggested: format!("moirai resolve '{node_text}' --take ours"),
    };
    let fresh = r1059_declaration_report(alpha, R1059_SHARED);
    let first = r1059_capture(
        &mut s,
        r1059_merge(false),
        Op::Merge,
        false,
        &R1059_NAMES,
        &rows,
    );
    r1059_natural_prior(&first, &s, base, dst, src);
    assert_eq!(first.entered().declarations, first.typed().declarations);
    assert_eq!(first.entered().violations, first.typed().violations);
    assert!(first.trace.overlay.is_none());
    assert_eq!(first.reports(), [&prior, &instance, &fresh]);
    let stage = first.stage(&s, dst, Some(src), "merge", None);
    let next = r1059_capture(
        &mut s,
        continue_("main", "lane/x"),
        Op::Merge,
        false,
        &R1059_NAMES,
        &rows,
    );
    r1059_natural_prior(&next, &s, base, dst, src);
    next.overlay(&[]);
    next.once();
    assert_eq!(next.typed().violations, next.entered().violations);
    assert_eq!(next.typed().declarations, next.entered().declarations);
    for actual in [
        first.typed(),
        first.entered(),
        next.typed(),
        next.entered(),
        next.validated(),
    ] {
        assert_eq!(actual.r1059_rows.len(), rows.len());
        for (fact, (src, row)) in actual.r1059_rows.iter().zip(&rows) {
            assert_eq!(fact.row, *row);
            assert_eq!(
                (fact.source, fact.destination),
                (s.st.alloc.uid(*src), s.st.alloc.uid(row.dst))
            );
            assert!(fact.source_live && fact.destination_live);
            assert_eq!(fact.properties, present);
            assert_eq!(fact.declaration.as_ref(), Some(&selected_forest));
        }
    }
    assert_eq!(next.reports(), [&prior, &instance, &fresh]);
    assert_eq!(next.stage(&s, dst, Some(src), "merge", None), stage);
    let declaration_key = "schema:edge:r1059_alpha";
    let tuples = [
        (declaration_key, &prior),
        (node_text.as_str(), &instance),
        (declaration_key, &fresh),
    ];
    let structured = tuples
        .into_iter()
        .map(|(key, v)| {
            Kv::Obj(vec![
                ("key".into(), Kv::Str(key.into())),
                ("class".into(), Kv::Str(v.class.into())),
                ("code".into(), Kv::Int(i64::from(v.code))),
                ("description".into(), Kv::Str(v.description.clone())),
                ("suggested".into(), Kv::Str(v.suggested.clone())),
            ])
        })
        .collect();
    assert_eq!(
        next.reply.error.as_ref().unwrap().get("violations"),
        Some(&Kv::List(structured)),
        "real staged structured result in typed order, including present empty declaration suggestion",
    );
}

fn status_value(status: &str) -> KVal {
    KVal::Status {
        status: status.into(),
        resolution: "none".into(),
    }
}

fn plain_status(status: &str) -> KState {
    KState::Plain(Some(status_value(status)))
}

fn write_finding_status(s: &mut S, lane: &str, status: &str) -> u64 {
    let before = tip(s, lane);
    let r = s.run(tx(vec![set(1, &[("status", t(status))])]), fresh_on(lane));
    assert_eq!(r.outcome, Outcome::Ok, "{lane} to {status}: {:?}", r.error);
    let after = tip(s, lane).expect("status write advanced the lane");
    assert_ne!(before, Some(after));
    assert_eq!(r.commit, Some(after));
    after
}

fn finding_on_merge_lanes() -> (S, u64, u64) {
    let mut s = S::base();
    s.ok(
        tx(vec![node(
            "f",
            "finding",
            &[
                ("title", t("merge finding")),
                ("failure_scenario", t("synthetic")),
                ("f_kind", t("correctness")),
            ],
        )]),
        orch(),
    );
    let base = tip(&s, "main").unwrap();
    let st = state(&s, "main");
    let finding = &st.nodes[&Nid(1)];
    assert_eq!(finding.status, "open");
    assert_eq!(finding.resolution, "none");
    assert_eq!(
        st.kstate(&Key::Node(Nid(1), Aspect::Status)),
        KState::ABSENT
    );
    for lane in ["lane/ours", "lane/theirs"] {
        s.ok(branch(lane, "main"), orch());
        assert_eq!(tip(&s, lane), Some(base));
    }
    let ours = write_finding_status(&mut s, "lane/ours", "confirmed");
    assert_eq!(
        state(&s, "lane/ours").kstate(&Key::Node(Nid(1), Aspect::Status)),
        plain_status("confirmed")
    );
    (s, base, ours)
}

fn ordinary_merge(src: &str, into: &str) -> Cmd {
    Cmd::Merge {
        src: src.into(),
        into: Some(into.into()),
        policy: None,
        strict: Some(false),
        base: None,
        message: String::new(),
    }
}

fn assert_ordinary_status_merge(s: &S, r: &Reply, base: u64, ours: u64, theirs: u64, before: u64) {
    assert_eq!((r.outcome, r.exit), (Outcome::Ok, 0), "{:?}", r.error);
    let d = data(r);
    assert_eq!(d.outcome, "landed");
    assert_eq!(d.src, "lane/theirs");
    assert_eq!(d.into, "lane/ours");
    assert!(d.sync.is_none());
    assert_eq!(d.lca, vec![base]);
    assert!(!d.virtual_base);
    assert!(d.violations.is_empty());
    assert!(d.staging_ref.is_none());

    let merged = r.rev_new.expect("ordinary merge landed");
    assert_eq!(r.rev, Some(ours));
    assert_eq!(r.commit, Some(merged));
    assert_eq!(tip(s, "lane/ours"), Some(merged));
    assert_eq!(tip(s, "lane/theirs"), Some(theirs));
    assert_eq!(tip(s, "main"), Some(base));
    assert_eq!(s.st.commit_seq, before + 1);
    assert_eq!(merged, s.st.commit_seq);
    let commit = &s.st.dag.commits[&merged];
    assert_eq!(commit.kind, "merge");
    assert_eq!(commit.stmt_origin, "merge");
    assert_eq!(commit.parents, vec![ours, theirs]);
    assert!(commit.violations.is_empty());
    assert!(commit.resolves.is_empty());
    assert!(commit.sync_base.is_none());
    assert!(commit.stage.is_none());
    assert_eq!(
        field(s, "lane/ours", 1, "title"),
        KState::Plain(Some(KVal::Value(Value::Text("merge finding".into()))))
    );
    assert!(
        !commit
            .changeset
            .contains_key(&Key::Node(Nid(1), Aspect::Field("title".into())))
    );
}

mod clean_named_query_merge {
    use super::*;
    use crate::schema::{Item, ItemKey, QueryItem};

    const NAME: &str = "task_summary";
    const DST: &str = "lane/ours";
    const SRC: &str = "lane/theirs";
    const STAGE: &str = "merge/lane/ours/from/lane/theirs";

    fn definition(params: &str, budget: &str, text: &str) -> QueryItem {
        QueryItem {
            name: NAME.into(),
            lq_version: 1,
            params: params.into(),
            shape: "table".into(),
            budget: budget.into(),
            text: text.into(),
        }
    }

    fn original() -> QueryItem {
        definition(
            "$limit: int = 2",
            "light",
            "DEFINE QUERY task_summary($limit: int = 2) SHAPE table BUDGET light AS { \
             MATCH (t:task) RETURN t.title LIMIT $limit }",
        )
    }

    fn changed() -> QueryItem {
        definition(
            "$limit: int = 3",
            "medium",
            "DEFINE QUERY task_summary($limit: int = 3) SHAPE table BUDGET medium AS { \
             MATCH (t:task) RETURN t.status LIMIT $limit }",
        )
    }

    fn assert_query(s: &S, branch: &str, expected: Option<&QueryItem>, case: &str) {
        let view = state(s, branch);
        assert_eq!(
            view.schema.query(NAME),
            expected,
            "{case}: active query at {branch}"
        );
        let key = Key::Schema(ItemKey::Query(NAME.into()));
        let value = expected.map(|q| KVal::Item(Item::Query(q.clone())));
        assert_eq!(
            view.kstate(&key),
            KState::Plain(value),
            "{case}: plain query value at {branch}"
        );
    }

    fn prepare(
        s: &mut S,
        branch: &str,
        before: Option<&QueryItem>,
        after: Option<&QueryItem>,
        case: &str,
    ) -> u64 {
        let cmd = if before == after {
            // Give the unchanged query side a sibling commit of its own.
            tx(vec![task("t", "synthetic merge task")])
        } else {
            let statement = after.map_or_else(|| format!("DROP QUERY {NAME}"), |q| q.text.clone());
            Cmd::TxLq {
                lq: format!("TX {{ {statement} }}"),
                params: crate::lq::ctx::Params::new(),
                message: String::new(),
                if_targets: None,
            }
        };
        let r = s.ok(cmd, fresh_on(branch));
        let authored = r.commit.expect("the branch edit commits");
        assert_eq!(tip(s, branch), Some(authored), "{case}: prepared {branch}");
        assert_query(s, branch, after, case);
        authored
    }

    fn prepare_merge(
        case: &str,
        base: Option<&QueryItem>,
        ours: Option<&QueryItem>,
        theirs: Option<&QueryItem>,
    ) -> (S, [u64; 3]) {
        let mut s = S::base();
        let base_tip = prepare(&mut s, "main", None, base, case);
        for lane in ["ours", "theirs"] {
            s.ok(branch(lane, "main"), orch());
        }
        let ours_tip = prepare(&mut s, DST, base, ours, case);
        let theirs_tip = prepare(&mut s, SRC, base, theirs, case);

        assert_ne!(ours_tip, theirs_tip, "{case}: distinct sibling commits");
        for sibling in [ours_tip, theirs_tip] {
            assert_eq!(
                s.st.dag.commits[&sibling].parents,
                [base_tip],
                "{case}: sibling parent"
            );
        }

        (s, [base_tip, ours_tip, theirs_tip])
    }

    fn land_merge(s: &mut S, [base_tip, ours_tip, theirs_tip]: [u64; 3], case: &str) -> u64 {
        let r = s.run(ordinary_merge(SRC, DST), fresh_on(DST));
        assert_eq!(
            (r.outcome, r.exit),
            (Outcome::Ok, 0),
            "{case}: {:?}",
            r.error
        );
        let d = data(&r);
        assert_eq!(
            (d.src.as_str(), d.into.as_str(), d.outcome),
            (SRC, DST, "landed"),
            "{case}: merge destination"
        );
        assert_eq!(d.lca, [base_tip], "{case}: merge base");
        assert!(!d.virtual_base && d.sync.is_none(), "{case}: sibling merge");
        assert!(d.conflicts.is_empty(), "{case}: {:?}", d.conflicts);
        assert!(d.violations.is_empty(), "{case}: {:?}", d.violations);
        assert!(d.staging_ref.is_none(), "{case}: unexpected staging ref");

        let merged = r.commit.expect("the clean merge commits");
        assert_eq!((r.rev, r.rev_new), (Some(ours_tip), Some(merged)), "{case}");
        let commit = &s.st.dag.commits[&merged];
        assert_eq!(commit.kind, "merge", "{case}: commit kind");
        assert_eq!(
            commit.parents,
            [ours_tip, theirs_tip],
            "{case}: merge parents"
        );
        assert_eq!(tip(s, DST), Some(merged), "{case}: destination tip");
        assert_eq!(tip(s, SRC), Some(theirs_tip), "{case}: source tip");
        assert_eq!(tip(s, "main"), Some(base_tip), "{case}: base tip");
        assert_eq!(tip(s, STAGE), None, "{case}: unexpected stage tip");
        merged
    }

    fn check_merge(
        case: &str,
        base: Option<&QueryItem>,
        ours: Option<&QueryItem>,
        theirs: Option<&QueryItem>,
        expected: Option<&QueryItem>,
    ) {
        let (mut s, tips) = prepare_merge(case, base, ours, theirs);
        land_merge(&mut s, tips, case);
        assert_query(&s, SRC, theirs, case);
        assert_query(&s, DST, expected, case);
    }

    fn assert_named_result(s: &mut S, branch: &str, rev: u64, marker: i64, case: &str) {
        use crate::api::QueryInput;
        use crate::lq::catalog::Ty;
        use crate::lq::eval::{Mode, val::V};

        let r = s.run(
            Cmd::Query {
                input: QueryInput::Named(NAME.into()),
                params: Default::default(),
                at: None,
                mode: Mode::Run,
                strict_gql: false,
                ablations: Default::default(),
            },
            fresh_on(branch),
        );
        assert_eq!(
            (r.outcome, r.exit),
            (Outcome::Ok, 0),
            "{case}: {:?}",
            r.error
        );
        assert_eq!(
            (r.branch.as_deref(), r.rev),
            (Some(branch), Some(rev)),
            "{case}: named query view"
        );
        let Data::Query(out) = r.data else {
            panic!("{case}: expected typed query result at {branch}");
        };
        assert_eq!(
            out.cols,
            ["marker"],
            "{case}: named query column at {branch}"
        );
        assert_eq!(out.types, [Ty::Int], "{case}: named query type at {branch}");
        assert_eq!(
            out.rows,
            [[V::Int(marker)]],
            "{case}: named query row at {branch}"
        );
    }

    pub(super) fn check_destination_spelling(case: &str, ours: &str, theirs: &str) {
        let base = definition(
            "",
            "light",
            "DEFINE QUERY task_summary() SHAPE table BUDGET light AS { RETURN 1 AS marker }",
        );
        let ours = definition("", "light", ours);
        let theirs = definition("", "light", theirs);
        let (mut s, tips) = prepare_merge(case, Some(&base), Some(&ours), Some(&theirs));
        let [base_tip, ours_tip, theirs_tip] = tips;
        assert_named_result(&mut s, "main", base_tip, 1, case);
        assert_named_result(&mut s, DST, ours_tip, 2, case);
        assert_named_result(&mut s, SRC, theirs_tip, 2, case);

        let merged = land_merge(&mut s, tips, case);
        assert!(!tips.contains(&merged), "{case}: fresh merge commit");
        assert_query(&s, "main", Some(&base), case);
        assert_query(&s, SRC, Some(&theirs), case);
        assert_query(&s, DST, Some(&ours), case);
        assert_named_result(&mut s, DST, merged, 2, case);
    }

    #[test]
    fn mr057_identical_named_query_definitions_coalesce() {
        let original = &original();
        let original = Some(original);
        check_merge("identical additions", None, original, original, original);
    }

    #[test]
    fn mr058_ours_only_named_query_changes_land() {
        let original = &original();
        let original = Some(original);
        let changed = &changed();
        let changed = Some(changed);
        check_merge("ours-only addition", None, changed, None, changed);
        check_merge(
            "ours-only replacement",
            original,
            changed,
            original,
            changed,
        );
        check_merge("ours-only deletion", original, None, original, None);
    }

    #[test]
    fn mr059_theirs_only_named_query_changes_land() {
        let original = &original();
        let original = Some(original);
        let changed = &changed();
        let changed = Some(changed);
        check_merge("theirs-only addition", None, None, changed, changed);
        check_merge(
            "theirs-only replacement",
            original,
            original,
            changed,
            changed,
        );
        check_merge("theirs-only deletion", original, original, None, None);
    }
}

#[test]
fn mr061_same_named_query_ast_keeps_destination_spelling() {
    const UPPER: &str =
        "DEFINE QUERY task_summary() SHAPE table BUDGET light AS { RETURN 2 AS marker }";
    const LOWER: &str =
        "DEFINE QUERY task_summary() SHAPE table BUDGET light AS { return  2 AS marker }";
    clean_named_query_merge::check_destination_spelling("uppercase destination", UPPER, LOWER);
    clean_named_query_merge::check_destination_spelling("lowercase destination", LOWER, UPPER);
}

/// MR-062 treats a named query definition as one value, even when the edits affect different parts.
#[test]
fn distinct_named_query_edits_preserve_whole_definitions() {
    use crate::schema::{Item, ItemKey, QueryItem};

    let name = "task_summary";
    let query = |params: &str, text: &str| QueryItem {
        name: name.into(),
        lq_version: 1,
        params: params.into(),
        shape: "table".into(),
        budget: "light".into(),
        text: text.into(),
    };
    let base = query(
        "$limit: int = 2",
        "DEFINE QUERY task_summary($limit: int = 2) SHAPE table BUDGET light AS { \
         MATCH (t:task) RETURN t.title LIMIT $limit }",
    );
    let ours = query(
        "$limit: int = 3",
        "DEFINE QUERY task_summary($limit: int = 3) SHAPE table BUDGET light AS { \
         MATCH (t:task) RETURN t.title LIMIT $limit }",
    );
    let theirs = query(
        "$limit: int = 2",
        "DEFINE QUERY task_summary($limit: int = 2) SHAPE table BUDGET light AS { \
         MATCH (t:task) RETURN t.status LIMIT $limit }",
    );
    let key = Key::Schema(ItemKey::Query(name.into()));
    let value = |q: &QueryItem| Some(KVal::Item(Item::Query(q.clone())));
    let define = |s: &mut S, branch: &str, q: &QueryItem| {
        let r = s.ok(
            Cmd::TxLq {
                lq: format!("TX {{ {} }}", q.text),
                params: crate::lq::ctx::Params::new(),
                message: String::new(),
                if_targets: None,
            },
            fresh_on(branch),
        );
        let authored = r.commit.expect("the named query definition commits");
        assert_eq!(tip(s, branch), Some(authored));
        let prepared = state(s, branch);
        assert_eq!(prepared.schema.query(name), Some(q));
        assert_eq!(prepared.kstate(&key), KState::Plain(value(q)));
        authored
    };

    let dst = "lane/ours";
    let src = "lane/theirs";
    let stage = "merge/lane/ours/from/lane/theirs";
    let expected_conflict = KState::Conflict(Box::new(Conflict {
        class: "FieldEdit".into(),
        base: value(&base),
        ours: value(&ours),
        theirs: value(&theirs),
        images: [None, None, None],
        prov: None,
    }));
    for (cmd, outcome, exit, result, staging) in [
        (
            strict_merge(src, dst),
            Outcome::Staged,
            6,
            "staged",
            Some(stage),
        ),
        (ordinary_merge(src, dst), Outcome::Ok, 0, "landed", None),
    ] {
        let mut s = S::base();
        let base_tip = define(&mut s, "main", &base);
        for lane in ["ours", "theirs"] {
            s.ok(branch(lane, "main"), orch());
        }
        let ours_tip = define(&mut s, dst, &ours);
        let theirs_tip = define(&mut s, src, &theirs);

        let r = s.run(cmd, fresh_on(dst));
        assert_eq!((r.outcome, r.exit), (outcome, exit), "{:?}", r.error);
        let d = data(&r);
        assert_eq!(
            (d.src.as_str(), d.into.as_str(), d.outcome),
            (src, dst, result)
        );
        assert_eq!(d.lca, [base_tip]);
        assert!(!d.virtual_base && d.sync.is_none());
        assert_eq!(
            d.conflicts,
            [("query:task_summary".into(), "FieldEdit".into())]
        );
        assert!(d.violations.is_empty());
        assert_eq!(d.staging_ref.as_deref(), staging);

        let merged = r.commit.expect("merge produced a commit");
        assert_eq!((r.rev, r.rev_new), (Some(ours_tip), Some(merged)));
        let commit = &s.st.dag.commits[&merged];
        assert_eq!(commit.kind, "merge");
        assert_eq!(commit.parents, [ours_tip, theirs_tip]);
        assert_eq!(tip(&s, "main"), Some(base_tip));
        assert_eq!(tip(&s, src), Some(theirs_tip));
        assert_eq!(tip(&s, stage), staging.map(|_| merged));
        if staging.is_some() {
            assert_eq!(tip(&s, dst), Some(ours_tip));
            let unchanged = state(&s, dst);
            assert_eq!(unchanged.kstate(&key), KState::Plain(value(&ours)));
            assert_eq!(unchanged.schema.query(name), Some(&ours));
        } else {
            assert_eq!(tip(&s, dst), Some(merged));
        }
        let merged_view = state(&s, staging.unwrap_or(dst));
        assert_eq!(
            merged_view.kstate(&key),
            expected_conflict,
            "{result}: atomic named-query conflict alternatives"
        );
        assert_eq!(
            merged_view.schema.query(name),
            Some(&ours),
            "{result}: provisional named query"
        );
    }
}

#[test]
fn an_ordinary_merge_coalesces_equal_branch_edits() {
    use crate::state::Body;

    let task_edit = |priority, body: &str| Stmt::Set {
        target: Target::Id(Nid(1)),
        fields: vec![("priority".into(), P::Int(priority))],
        incr: vec![],
        body: Some(Some(body.into())),
        guard: None,
    };
    let base_body = "Initial findings.\n";
    let edited_body = "Initial findings.\nBoth lanes verified the result.\n";
    let base_title = "merge finding";
    let source_title = "verified merge finding";
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("t", "merge task"),
            node(
                "f",
                "finding",
                &[
                    ("title", t(base_title)),
                    ("failure_scenario", t("synthetic")),
                    ("f_kind", t("correctness")),
                ],
            ),
        ]),
        orch(),
    );
    let base = s
        .ok(tx(vec![task_edit(3, base_body)]), fresh_on("main"))
        .commit
        .unwrap();
    assert_eq!(tip(&s, "main"), Some(base));
    for lane in ["lane/ours", "lane/theirs"] {
        s.ok(branch(lane, "main"), orch());
        assert_eq!(tip(&s, lane), Some(base));
    }

    let ours = s
        .ok(
            tx(vec![
                task_edit(1, edited_body),
                set(2, &[("status", t("confirmed"))]),
            ]),
            fresh_on("lane/ours"),
        )
        .commit
        .unwrap();
    let theirs = s
        .ok(
            tx(vec![
                task_edit(1, edited_body),
                set(2, &[("status", t("confirmed")), ("title", t(source_title))]),
            ]),
            fresh_on("lane/theirs"),
        )
        .commit
        .unwrap();
    assert_ne!(ours, theirs);
    for (lane, seq) in [("lane/ours", ours), ("lane/theirs", theirs)] {
        assert_eq!(tip(&s, lane), Some(seq));
        assert_eq!(s.st.dag.commits[&seq].parents, vec![base]);
    }

    let priority_key = Key::Node(Nid(1), Aspect::Field("priority".into()));
    let title_key = Key::Node(Nid(2), Aspect::Field("title".into()));
    let title_value = |title: &str| KState::Plain(Some(KVal::Value(Value::Text(title.into()))));
    let check_shared = |s: &S, seq, priority, status, body: &str| {
        let st = s.st.dag.state_at(Some(seq), &s.st.alloc);
        assert_eq!(
            st.kstate(&priority_key),
            prio(priority),
            "MR-006: priority at s{seq}"
        );
        let finding = &st.nodes[&Nid(2)];
        assert_eq!(
            (finding.status.as_str(), finding.resolution.as_str()),
            (status, "none"),
            "MR-021: status pair at s{seq}"
        );
        assert_eq!(
            st.nodes[&Nid(1)].body,
            Some(Body::Text(body.into())),
            "MR-028: ordinary body at s{seq}"
        );
    };
    check_shared(&s, base, "P3", "open", base_body);
    check_shared(&s, ours, "P1", "confirmed", edited_body);
    check_shared(&s, theirs, "P1", "confirmed", edited_body);
    assert_eq!(field(&s, "main", 2, "title"), title_value(base_title));
    assert_eq!(field(&s, "lane/ours", 2, "title"), title_value(base_title));
    assert_eq!(
        field(&s, "lane/theirs", 2, "title"),
        title_value(source_title)
    );

    let before = s.st.commit_seq;
    let r = s.ok(ordinary_merge("lane/theirs", "lane/ours"), fresh_on("main"));
    let d = data(&r);
    assert_eq!(r.exit, 0);
    assert_eq!(d.outcome, "landed");
    assert_eq!(d.lca, vec![base]);
    assert!(!d.virtual_base);
    assert!(d.sync.is_none());
    assert!(d.conflicts.is_empty());
    assert!(d.violations.is_empty());
    assert!(d.staging_ref.is_none());

    let merged = r.rev_new.expect("ordinary merge landed");
    assert_eq!(r.rev, Some(ours));
    assert_eq!(r.commit, Some(merged));
    assert_eq!(merged, before + 1);
    assert_eq!(s.st.commit_seq, merged);
    assert_eq!(tip(&s, "lane/ours"), Some(merged));
    assert_eq!(tip(&s, "lane/theirs"), Some(theirs));
    assert_eq!(tip(&s, "main"), Some(base));
    let commit = &s.st.dag.commits[&merged];
    assert_eq!(commit.kind, "merge");
    assert_eq!(commit.parents, vec![ours, theirs]);
    assert!(commit.violations.is_empty());
    assert!(commit.stage.is_none());

    check_shared(&s, merged, "P1", "confirmed", edited_body);
    let landed = state(&s, "lane/ours");
    assert!(landed.nodes[&Nid(1)].conflicts.is_empty());
    assert!(landed.nodes[&Nid(2)].conflicts.is_empty());
    assert_eq!(landed.kstate(&title_key), title_value(source_title));
    assert_eq!(
        commit.changeset.keys().collect::<Vec<_>>(),
        vec![&title_key]
    );
    assert_eq!(
        commit.changeset[&title_key],
        (title_value(base_title), title_value(source_title))
    );
}

/// FC-026 and RE-007: an ordinary edge-only landing advances the owner's revision without updating its fields.
#[test]
fn an_edge_only_merge_updates_only_the_touched_node_revision() {
    use crate::lq::eval::{QueryReq, V};
    use crate::state::{EdgeKey, EdgeProps};

    let mut s = S::base();
    assert!(s.st.dag.commits.is_empty());
    assert_eq!(tip(&s, "main"), None);
    let base = s.ok(
        tx(vec![
            task("source", "Revision source"),
            task("control", "Revision control"),
        ]),
        orch(),
    );
    assert_eq!(base.commit, Some(1));
    for lane in ["lane/ours", "lane/theirs"] {
        s.ok(branch(lane, "main"), orch());
        assert_eq!(tip(&s, lane), Some(1));
    }

    let ours = s.ok(
        tx(vec![set(2, &[("priority", P::Int(1))])]),
        fresh_on("lane/ours"),
    );
    assert_eq!(ours.commit, Some(2));
    let theirs = s.ok(tx(vec![link(1, "blocks", 2)]), fresh_on("lane/theirs"));
    assert_eq!(theirs.commit, Some(3));
    for (lane, seq) in [("lane/ours", 2), ("lane/theirs", 3)] {
        assert_eq!(tip(&s, lane), Some(seq));
        assert_eq!(s.st.dag.commits[&seq].parents, [1]);
    }

    let revisions = |s: &S, lane, id| {
        let text = format!("MATCH (n:task) WHERE n.id = #{id} RETURN n.rev, n.created, n.updated");
        let read = s.st.query(&QueryReq::lq(&text), &fresh_on(lane)).unwrap();
        assert_eq!(read.exit, 0, "{lane} #{id}");
        let [row]: [Vec<V>; 1] = read.rows.try_into().expect("one live task row");
        let [rev, created, updated] = row.try_into().expect("three revision cells");
        [rev, created, updated]
    };
    let ours_before = [revisions(&s, "lane/ours", 1), revisions(&s, "lane/ours", 2)];
    let theirs_before = [
        revisions(&s, "lane/theirs", 1),
        revisions(&s, "lane/theirs", 2),
    ];

    let reply = s.ok(ordinary_merge("lane/theirs", "lane/ours"), fresh_on("main"));
    let merge = data(&reply);
    assert_eq!((reply.outcome, reply.exit), (Outcome::Ok, 0));
    assert_eq!(merge.outcome, "landed");
    assert_eq!(merge.lca, [1]);
    assert!(!merge.virtual_base);
    assert!(merge.sync.is_none() && merge.staging_ref.is_none());
    assert!(merge.conflicts.is_empty() && merge.violations.is_empty());
    assert_eq!(
        (reply.rev, reply.commit, reply.rev_new),
        (Some(2), Some(4), Some(4))
    );
    assert_eq!(tip(&s, "lane/ours"), Some(4));
    assert_eq!(tip(&s, "lane/theirs"), Some(3));
    let commit = &s.st.dag.commits[&4];
    assert_eq!((commit.kind, commit.seq, commit.ref_seq), ("merge", 4, 2));
    assert_eq!(commit.parents, [2, 3]);
    assert!(commit.sync_base.is_none() && commit.stage.is_none());

    let edge_key = Key::Node(
        Nid(1),
        Aspect::Edge(EdgeKey {
            kind: "blocks".into(),
            dst: Nid(2),
            disc: None,
        }),
    );
    let edge = KState::Plain(Some(KVal::Edge(EdgeProps::default())));
    assert_eq!(commit.changeset.len(), 1);
    assert_eq!(commit.changeset[&edge_key], (KState::ABSENT, edge.clone()));
    assert_eq!(state(&s, "lane/ours").kstate(&edge_key), edge);
    assert_eq!(field(&s, "lane/ours", 2, "priority"), prio("P1"));

    let [rev, created, updated] = revisions(&s, "lane/ours", 1);
    assert_eq!(rev, V::Rev(4), "landed Task #1 rev");
    assert_eq!((created, updated), (V::Rev(1), V::Rev(1)));
    assert_eq!(
        revisions(&s, "lane/ours", 2),
        [V::Rev(2), V::Rev(1), V::Rev(2)]
    );
    assert_eq!(
        ours_before,
        [
            [V::Rev(1), V::Rev(1), V::Rev(1)],
            [V::Rev(2), V::Rev(1), V::Rev(2)]
        ]
    );
    assert_eq!(
        theirs_before,
        [
            [V::Rev(3), V::Rev(1), V::Rev(1)],
            [V::Rev(1), V::Rev(1), V::Rev(1)]
        ]
    );

    assert_eq!(s.st.dag.local_seqs(Some(4), Nid(1)), (4, 1, 1));
    assert_eq!(s.st.dag.local_seqs(Some(4), Nid(2)), (2, 1, 2));
}

/// FC-027 and FC-028: an ordinary landing derives node times from the destination's first-parent history.
#[test]
fn merge_node_times_follow_the_destination_first_parent() {
    use crate::lq::eval::{QueryReq, V};

    const DESTINATION: &str = "lane/ours";
    const SOURCE: &str = "lane/theirs";
    let mut s = S::base();
    let base = s.ok(
        tx(vec![node(
            "shared",
            "task",
            &[("title", t("Shared task")), ("priority", P::Int(3))],
        )]),
        orch(),
    );
    assert_eq!(base.commit, Some(1));
    assert_eq!(field(&s, "main", 1, "priority"), prio("P3"));
    for lane in [DESTINATION, SOURCE] {
        s.ok(branch(lane, "main"), orch());
        assert_eq!(tip(&s, lane), Some(1));
    }

    let edit_priority = || set(1, &[("priority", P::Int(1))]);
    let ours = s.ok(tx(vec![edit_priority()]), fresh_on(DESTINATION));
    let theirs = s.ok(
        tx(vec![edit_priority(), task("incoming", "Incoming task")]),
        fresh_on(SOURCE),
    );
    assert_eq!((ours.commit, theirs.commit), (Some(2), Some(3)));
    let priority = Key::Node(Nid(1), Aspect::Field("priority".into()));
    for (lane, seq) in [(DESTINATION, 2), (SOURCE, 3)] {
        assert_eq!(tip(&s, lane), Some(seq));
        let commit = &s.st.dag.commits[&seq];
        assert_eq!(commit.parents, [1]);
        assert_eq!(commit.changeset[&priority], (prio("P3"), prio("P1")));
    }

    let node_times = |s: &S, lane| {
        let text =
            format!("USE {lane} MATCH (n:task) RETURN n.id, n.created, n.updated ORDER BY n.id");
        let read = s.st.query(&QueryReq::lq(&text), &fresh_on("main")).unwrap();
        assert_eq!(read.exit, 0, "{lane}");
        read.rows
    };
    assert_eq!(
        node_times(&s, DESTINATION),
        [vec![V::Node(Nid(1)), V::Rev(1), V::Rev(2)]]
    );
    let [source_shared, source_incoming]: [Vec<V>; 2] = node_times(&s, SOURCE).try_into().unwrap();
    assert_eq!(source_shared, [V::Node(Nid(1)), V::Rev(1), V::Rev(3)]);
    assert_eq!(source_incoming, [V::Node(Nid(2)), V::Rev(3), V::Rev(3)]);

    let reply = s.ok(ordinary_merge(SOURCE, DESTINATION), fresh_on("main"));
    let merge = data(&reply);
    assert_eq!((reply.outcome, reply.exit), (Outcome::Ok, 0));
    assert_eq!(merge.outcome, "landed");
    assert_eq!(merge.lca, [1]);
    assert!(!merge.virtual_base);
    assert!(merge.sync.is_none() && merge.staging_ref.is_none());
    assert!(merge.conflicts.is_empty() && merge.violations.is_empty());
    assert_eq!(
        (reply.rev, reply.commit, reply.rev_new),
        (Some(2), Some(4), Some(4))
    );
    assert_eq!(s.st.commit_seq, 4);
    assert_eq!(tip(&s, DESTINATION), Some(4));
    assert_eq!(tip(&s, SOURCE), Some(3));
    assert_eq!(tip(&s, "main"), Some(1));
    let commit = &s.st.dag.commits[&4];
    assert_eq!((commit.kind, commit.seq, commit.ref_seq), ("merge", 4, 2));
    assert_eq!(commit.parents, [2, 3]);
    assert!(commit.sync_base.is_none() && commit.stage.is_none());

    let existence = Key::Node(Nid(2), Aspect::Existence);
    assert_eq!(
        commit.changeset[&existence],
        (
            KState::ABSENT,
            KState::Plain(Some(KVal::Live("task".into())))
        )
    );
    assert!(
        commit
            .changeset
            .keys()
            .all(|key| matches!(key, Key::Node(Nid(2), _)))
    );

    let [shared, incoming]: [Vec<V>; 2] = node_times(&s, DESTINATION).try_into().unwrap();
    let [incoming_id, incoming_created, incoming_updated]: [V; 3] = incoming.try_into().unwrap();
    assert_eq!(incoming_id, V::Node(Nid(2)));
    assert_eq!(incoming_created, V::Rev(4), "landed Task #2 created");
    assert_eq!(incoming_updated, V::Rev(4), "landed Task #2 updated");
    let [shared_id, shared_created, shared_updated]: [V; 3] = shared.try_into().unwrap();
    assert_eq!(shared_id, V::Node(Nid(1)));
    assert_eq!(shared_created, V::Rev(1), "landed Task #1 created");
    assert_eq!(shared_updated, V::Rev(2), "landed Task #1 updated");
}

#[test]
fn an_ordinary_merge_combines_independent_body_edits() {
    use crate::state::{Body, Changeset};

    const DESTINATION: &str = "lane/ours";
    const SOURCE: &str = "lane/theirs";
    let initial = "Initial observations.\n";
    let destination_edit = "Destination added a checklist.\n";
    let source_edit = "Source added a follow-up.\n";
    let shared_edit = "Both lanes added the same heading.\n";
    let body_key = |id| Key::Node(Nid(id), Aspect::Body);
    let text = |body: &str| KState::Plain(Some(KVal::Body(Body::Text(body.into()))));
    let set_body = |id, body: &str| Stmt::Set {
        target: Target::Id(Nid(id)),
        fields: vec![],
        incr: vec![],
        body: Some(Some(body.into())),
        guard: None,
    };
    let section = |name, title| {
        node(
            name,
            "doc",
            &[("title", t(title)), ("doc_kind", t("section"))],
        )
    };
    let check_bodies = |s: &S, lane, phase, expected| {
        let st = state(s, lane);
        let cases = [
            (1, "MR-029"),
            (2, "MR-030"),
            (3, "MR-034"),
            (4, "MR-035"),
            (5, "MR-033"),
        ];
        for ((id, rule), body) in cases.into_iter().zip(expected) {
            assert_eq!(st.kstate(&body_key(id)), text(body), "{rule} {phase} body");
        }
    };

    let mut s = S::base();
    s.ok(
        tx(vec![
            task("dst_task", "Destination task"),
            task("src_task", "Source task"),
            section("dst_section", "Destination section"),
            section("src_section", "Source section"),
            section("shared_section", "Shared section"),
        ]),
        orch(),
    );
    let base = s
        .ok(
            tx((1..=5).map(|id| set_body(id, initial)).collect()),
            fresh_on("main"),
        )
        .commit
        .unwrap();
    assert_eq!(tip(&s, "main"), Some(base));
    check_bodies(&s, "main", "base", [initial; 5]);
    for id in 3..=5 {
        let base_state = state(&s, "main");
        assert_eq!(base_state.nodes[&Nid(id)].kind, "doc");
        assert_eq!(
            base_state.nodes[&Nid(id)].fields.get("doc_kind"),
            Some(&Value::Enum("section".into()))
        );
    }

    for lane in [DESTINATION, SOURCE] {
        s.ok(branch(lane, "main"), orch());
        assert_eq!(tip(&s, lane), Some(base));
    }
    let ours = s
        .ok(
            tx(vec![
                set_body(1, destination_edit),
                set_body(3, destination_edit),
                set_body(5, shared_edit),
            ]),
            fresh_on(DESTINATION),
        )
        .commit
        .unwrap();
    let theirs = s
        .ok(
            tx(vec![
                set_body(2, source_edit),
                set_body(4, source_edit),
                set_body(5, shared_edit),
            ]),
            fresh_on(SOURCE),
        )
        .commit
        .unwrap();
    assert_ne!(ours, theirs);
    for (lane, seq) in [(DESTINATION, ours), (SOURCE, theirs)] {
        assert_eq!(tip(&s, lane), Some(seq));
        assert_eq!(s.st.dag.commits[&seq].parents, vec![base]);
    }
    check_bodies(
        &s,
        DESTINATION,
        "destination before merge",
        [
            destination_edit,
            initial,
            destination_edit,
            initial,
            shared_edit,
        ],
    );
    check_bodies(
        &s,
        SOURCE,
        "source before merge",
        [initial, source_edit, initial, source_edit, shared_edit],
    );

    let before = s.st.commit_seq;
    let reply = s.ok(ordinary_merge(SOURCE, DESTINATION), fresh_on("main"));
    let result = data(&reply);
    assert_eq!(reply.exit, 0);
    assert_eq!(result.outcome, "landed");
    assert_eq!(result.lca, vec![base]);
    assert!(!result.virtual_base);
    assert!(result.sync.is_none());
    assert!(result.conflicts.is_empty());
    assert!(result.violations.is_empty());
    assert!(result.staging_ref.is_none());

    let merged = reply.rev_new.expect("ordinary merge landed");
    assert_eq!(reply.rev, Some(ours));
    assert_eq!(reply.commit, Some(merged));
    assert_eq!(merged, before + 1);
    assert_eq!(s.st.commit_seq, merged);
    assert_eq!(tip(&s, DESTINATION), Some(merged));
    assert_eq!(tip(&s, SOURCE), Some(theirs));
    assert_eq!(tip(&s, "main"), Some(base));
    let commit = &s.st.dag.commits[&merged];
    assert_eq!(commit.kind, "merge");
    assert_eq!(commit.parents, vec![ours, theirs]);
    assert!(commit.violations.is_empty());
    assert!(commit.stage.is_none());
    check_bodies(
        &s,
        DESTINATION,
        "merge selection",
        [
            destination_edit,
            source_edit,
            destination_edit,
            source_edit,
            shared_edit,
        ],
    );
    assert_eq!(
        commit.changeset,
        Changeset::from([
            (body_key(2), (text(initial), text(source_edit))),
            (body_key(4), (text(initial), text(source_edit))),
        ])
    );
}

#[test]
fn an_ordinary_merge_combines_disjoint_section_insertions() {
    use crate::state::{Body, Changeset};

    const DESTINATION: &str = "lane/ours";
    const SOURCE: &str = "lane/theirs";
    let initial = "Scope\nInputs\nSteps\nReview\n";
    let destination_edit = "Scope\nList exclusions\nInputs\nSteps\nReview\n";
    let source_edit = "Scope\nInputs\nSteps\nRecord results\nReview\n";
    let combined = "Scope\nList exclusions\nInputs\nSteps\nRecord results\nReview\n";
    let section = Nid(1);
    let body_key = Key::Node(section, Aspect::Body);
    let text = |body: &str| KState::Plain(Some(KVal::Body(Body::Text(body.into()))));
    let set_body = |body: &str| {
        tx(vec![Stmt::Set {
            target: Target::Id(section),
            fields: vec![],
            incr: vec![],
            body: Some(Some(body.into())),
            guard: None,
        }])
    };

    let mut s = S::base();
    s.ok(
        tx(vec![node(
            "section",
            "doc",
            &[("title", t("Procedure")), ("doc_kind", t("section"))],
        )]),
        orch(),
    );
    let base = s.ok(set_body(initial), fresh_on("main")).commit.unwrap();
    let base_state = state(&s, "main");
    assert_eq!(base_state.nodes[&section].kind, "doc");
    assert_eq!(
        base_state.nodes[&section].fields.get("doc_kind"),
        Some(&Value::Enum("section".into()))
    );
    assert_eq!(base_state.kstate(&body_key), text(initial));

    for lane in [DESTINATION, SOURCE] {
        s.ok(branch(lane, "main"), orch());
        assert_eq!(tip(&s, lane), Some(base));
    }
    let ours = s
        .ok(set_body(destination_edit), fresh_on(DESTINATION))
        .commit
        .unwrap();
    let theirs = s
        .ok(set_body(source_edit), fresh_on(SOURCE))
        .commit
        .unwrap();
    assert_ne!(ours, theirs);
    for (lane, seq, body) in [
        (DESTINATION, ours, destination_edit),
        (SOURCE, theirs, source_edit),
    ] {
        assert_eq!(tip(&s, lane), Some(seq));
        assert_eq!(s.st.dag.commits[&seq].parents, vec![base]);
        assert_eq!(state(&s, lane).kstate(&body_key), text(body), "{lane} body");
    }

    let before = s.st.commit_seq;
    let reply = s.ok(ordinary_merge(SOURCE, DESTINATION), fresh_on("main"));
    let result = data(&reply);
    assert_eq!((reply.outcome, reply.exit), (Outcome::Ok, 0));
    assert_eq!(result.outcome, "landed");
    assert_eq!(result.lca, vec![base]);
    assert!(!result.virtual_base);
    assert!(result.sync.is_none());
    assert!(result.conflicts.is_empty());
    assert!(result.violations.is_empty());
    assert!(result.staging_ref.is_none());

    let merged = reply.rev_new.expect("ordinary merge landed");
    assert_eq!(reply.rev, Some(ours));
    assert_eq!(reply.commit, Some(merged));
    assert_eq!(merged, before + 1);
    assert_eq!(s.st.commit_seq, merged);
    assert_eq!(tip(&s, DESTINATION), Some(merged));
    assert_eq!(tip(&s, SOURCE), Some(theirs));
    assert_eq!(tip(&s, "main"), Some(base));
    let commit = &s.st.dag.commits[&merged];
    assert_eq!(commit.kind, "merge");
    assert_eq!(commit.parents, vec![ours, theirs]);
    assert!(commit.stage.is_none());
    assert_eq!(
        state(&s, DESTINATION).kstate(&body_key),
        text(combined),
        "MR-037 merged section body"
    );
    assert_eq!(
        commit.changeset,
        Changeset::from([(body_key, (text(destination_edit), text(combined)))])
    );
}

#[test]
fn an_ordinary_merge_joins_comparable_forward_statuses() {
    let (mut s, base, ours) = finding_on_merge_lanes();
    let key = Key::Node(Nid(1), Aspect::Status);
    write_finding_status(&mut s, "lane/theirs", "confirmed");
    let theirs = write_finding_status(&mut s, "lane/theirs", "fixed");
    assert_eq!(state(&s, "lane/theirs").kstate(&key), plain_status("fixed"));

    let before = s.st.commit_seq;
    let r = s.run(ordinary_merge("lane/theirs", "lane/ours"), fresh_on("main"));
    assert_eq!(
        data(&r).conflicts,
        Vec::<(String, String)>::new(),
        "MR-024: comparable forward statuses must land without conflicts"
    );
    assert_ordinary_status_merge(&s, &r, base, ours, theirs, before);
    let commit = &s.st.dag.commits[&r.commit.unwrap()];
    assert_eq!(commit.changeset.len(), 1);
    assert_eq!(
        commit.changeset[&key],
        (plain_status("confirmed"), plain_status("fixed"))
    );
    let st = state(&s, "lane/ours");
    assert_eq!(st.kstate(&key), plain_status("fixed"));
    let finding = &st.nodes[&Nid(1)];
    assert_eq!(finding.status, "fixed");
    assert_eq!(finding.resolution, "none");
    assert!(finding.conflicts.is_empty());
}

#[test]
fn an_ordinary_merge_lands_a_status_fork_for_incomparable_forward_statuses() {
    let (mut s, base, ours) = finding_on_merge_lanes();
    let key = Key::Node(Nid(1), Aspect::Status);
    let theirs = write_finding_status(&mut s, "lane/theirs", "refuted");
    assert_eq!(
        state(&s, "lane/theirs").kstate(&key),
        plain_status("refuted")
    );

    let before = s.st.commit_seq;
    let r = s.run(ordinary_merge("lane/theirs", "lane/ours"), fresh_on("main"));
    assert_eq!(
        data(&r).conflicts,
        vec![("#1.status".to_string(), "StatusFork".to_string())]
    );
    let conflict = Conflict {
        class: "StatusFork".into(),
        base: None,
        ours: Some(status_value("confirmed")),
        theirs: Some(status_value("refuted")),
        prov: None,
        images: [None, None, None],
    };
    let expected = KState::Conflict(Box::new(conflict.clone()));
    let st =
        s.st.dag
            .state_at(Some(r.rev_new.expect("status fork landed")), &s.st.alloc);
    assert_eq!(
        st.kstate(&key),
        expected,
        "MR-025: StatusFork must preserve merge-side orientation"
    );
    assert_ordinary_status_merge(&s, &r, base, ours, theirs, before);
    let commit = &s.st.dag.commits[&r.commit.unwrap()];
    assert_eq!(commit.changeset.len(), 1);
    assert_eq!(
        commit.changeset[&key],
        (plain_status("confirmed"), expected)
    );
    let finding = &st.nodes[&Nid(1)];
    assert_eq!(finding.status, "confirmed");
    assert_eq!(finding.resolution, "none");
    assert_eq!(finding.conflicts.len(), 1);
    assert_eq!(finding.conflicts[&Aspect::Status], conflict);
}

#[test]
fn i25p_mixed_unique_lca_merge_keeps_one_sided_keys_clean() {
    use crate::merge::{self, Ctx as MergeCtx, Op};
    use crate::state::{Alloc, State};
    use crate::vcs::Bases;

    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
            task("d", "task d"),
        ]),
        fresh_on("main"),
    );
    let base = s
        .ok(
            tx(vec![
                set(1, &[("priority", P::Int(3))]),
                set(3, &[("priority", P::Int(3))]),
                set(4, &[("priority", P::Int(3))]),
            ]),
            fresh_on("main"),
        )
        .commit
        .unwrap();
    for lane in ["lane/x", "lane/y"] {
        s.ok(branch(lane, "main"), fresh_on("main"));
        assert_eq!(tip(&s, lane), Some(base));
    }

    let priority = Aspect::Field("priority".into());
    let fourth_priority = |st: &State| merge::cval(st, Nid(4), &priority);
    let base_priority = fourth_priority(&state(&s, "main"));
    assert_eq!(base_priority, prio("P3"));
    let x1 = s
        .ok(
            tx(vec![
                set(3, &[("priority", P::Int(0))]),
                set(4, &[("priority", P::Int(1))]),
            ]),
            fresh_on("lane/x"),
        )
        .commit
        .unwrap();
    assert_eq!(tip(&s, "lane/x"), Some(x1));
    let away_priority = fourth_priority(&state(&s, "lane/x"));
    assert_eq!(away_priority, prio("P1"));
    assert_ne!(away_priority, base_priority);

    let x2 = s
        .ok(
            tx(vec![set(4, &[("priority", P::Int(3))])]),
            fresh_on("lane/x"),
        )
        .commit
        .unwrap();
    assert_ne!(x1, x2);
    assert_eq!(tip(&s, "lane/x"), Some(x2));
    assert_eq!(s.st.dag.commits[&x2].parents.first(), Some(&x1));
    assert_eq!(fourth_priority(&state(&s, "lane/x")), base_priority);

    let y = s
        .ok(
            tx(vec![
                set(2, &[("estimate", P::Int(7))]),
                set(3, &[("priority", P::Int(4))]),
                set(4, &[("priority", P::Int(4))]),
            ]),
            fresh_on("lane/y"),
        )
        .commit
        .unwrap();
    let main = s
        .ok(
            tx(vec![set(1, &[("priority", P::Int(1))])]),
            fresh_on("main"),
        )
        .commit
        .unwrap();
    let reply = s.run(sync("lane/x"), fresh_on("lane/x"));
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Ok, 0),
        "{:?}",
        reply.error
    );
    let d = data(&reply);
    assert_eq!(d.outcome, "landed");
    assert_eq!(d.lca, vec![base]);
    assert!(!d.virtual_base);
    assert!(d.conflicts.is_empty());
    assert!(d.violations.is_empty());
    assert!(d.staging_ref.is_none());
    let synced = reply.commit.unwrap();
    let sync_commit = &s.st.dag.commits[&synced];
    assert_eq!(sync_commit.kind, "sync");
    assert_eq!(sync_commit.parents, vec![x2, main]);
    assert_eq!(tip(&s, "lane/x"), Some(synced));
    assert_eq!(tip(&s, "lane/y"), Some(y));
    assert_eq!(tip(&s, "main"), Some(main));

    let x_anc = s.st.dag.ancestors(Some(synced));
    let y_anc = s.st.dag.ancestors(Some(y));
    assert_ne!(synced, base);
    assert_ne!(y, base);
    assert!(!x_anc.contains(&y));
    assert!(!y_anc.contains(&synced));
    assert!(x_anc.contains(&main));
    assert!(!y_anc.contains(&main));

    let estimate = Aspect::Field("estimate".into());
    let seven = KState::Plain(Some(KVal::Value(Value::Int(7))));
    let values = |st: &State| {
        [
            merge::cval(st, Nid(1), &priority),
            merge::cval(st, Nid(2), &estimate),
            merge::cval(st, Nid(3), &priority),
            fourth_priority(st),
        ]
    };
    let expected_x = [prio("P1"), KState::ABSENT, prio("P0"), prio("P3")];
    let expected_y = [prio("P3"), seven.clone(), prio("P4"), prio("P4")];
    for (dst, src, dst_tip, src_tip, dst_values, src_values, ours, theirs) in [
        (
            "lane/x",
            "lane/y",
            synced,
            y,
            &expected_x,
            &expected_y,
            "P0",
            "P4",
        ),
        (
            "lane/y",
            "lane/x",
            y,
            synced,
            &expected_y,
            &expected_x,
            "P4",
            "P0",
        ),
    ] {
        let mut copy = S { st: s.st.clone() };
        let priority_value = |p: &str| Some(KVal::Value(Value::Enum(p.into())));
        let expected = [
            prio("P1"),
            seven.clone(),
            KState::Conflict(Box::new(Conflict {
                class: "FieldEdit".into(),
                base: priority_value("P3"),
                ours: priority_value(ours),
                theirs: priority_value(theirs),
                prov: None,
                images: [None, None, None],
            })),
            prio("P4"),
        ];
        {
            // Observe the actual typed decision before validators add any records.
            let (dag, alloc) = (&copy.st.dag, &copy.st.alloc);
            let uid = |n| alloc.uid(n);
            let nid = |u| alloc.nid(u);
            let mut bases = Bases::new(dag, alloc, &uid, &nid);
            bases.dropped = &copy.st.dropped;
            let selected = bases.base(Some(dst_tip), Some(src_tip), None);
            assert_eq!(selected.lcas, vec![base], "{src} into {dst}");
            assert!(!selected.virtual_base);
            let o = dag.state_at(Some(dst_tip), alloc);
            let t = dag.state_at(Some(src_tip), alloc);
            assert_eq!(
                values(&selected.st),
                [prio("P3"), KState::ABSENT, prio("P3"), prio("P3")],
                "{src} into {dst}: base values"
            );
            assert_eq!(&values(&o), dst_values, "{dst}: destination values");
            assert_eq!(&values(&t), src_values, "{src}: source values");
            assert!(
                [&selected.st, &o, &t]
                    .iter()
                    .all(|st| st.live(Nid(2)).is_some())
            );

            let origin = |side, n, live, v: &Option<KVal>| {
                let seq = if side == 1 { dst_tip } else { src_tip };
                dag.origin_among(&[seq], n, live, v, alloc)
            };
            let auto = crate::policy::merge_policies(&o.schema);
            let cx = MergeCtx {
                op: Op::Merge,
                dst_main: false,
                dst_plan: false,
                policy: None,
                auto: &auto,
                uid: &uid,
                nid: &nid,
                origin: Some(&origin),
                strict: false,
                dropped: &copy.st.dropped,
            };
            let mut fresh = bases.fresh.clone();
            let pending = merge::typed(&selected.st, &o, &t, &cx, &mut fresh);
            let genuine = (Key::Node(Nid(3), priority.clone()), "FieldEdit".into());
            assert!(
                pending.m.conflicts.contains(&genuine),
                "{src} into {dst}: missing genuine #3.priority FieldEdit in {:?}",
                pending.m.conflicts
            );
            assert_eq!(
                pending.m.conflicts,
                vec![genuine],
                "{src} into {dst}: raw typed conflicts"
            );
            assert!(pending.m.violations.is_empty());
            assert!(pending.skipped.is_empty());
            assert_eq!(
                values(&pending.m.st),
                expected,
                "{src} into {dst}: typed values"
            );
        }

        let reply = copy.run(ordinary_merge(src, dst), fresh_on(dst));
        assert_eq!(
            (reply.outcome, reply.exit),
            (Outcome::Ok, 0),
            "{:?}",
            reply.error
        );
        let d = data(&reply);
        assert_eq!((d.src.as_str(), d.into.as_str()), (src, dst));
        assert_eq!(d.outcome, "landed");
        assert_eq!(d.lca, vec![base]);
        assert!(!d.virtual_base);
        assert!(d.sync.is_none());
        assert!(d.violations.is_empty());
        assert!(d.staging_ref.is_none());
        assert!(
            copy.st
                .dag
                .live(&crate::history::staging_name(dst, src))
                .is_none()
        );
        assert_eq!(
            d.conflicts,
            vec![("#3.priority".into(), "FieldEdit".into())]
        );
        let landed = reply.commit.unwrap();
        assert_eq!(reply.rev_new, Some(landed));
        assert_eq!(tip(&copy, dst), Some(landed));
        assert_eq!(tip(&copy, src), Some(src_tip));
        assert_eq!(tip(&copy, "main"), Some(main));
        assert_eq!(copy.st.dag.commits[&landed].parents, vec![dst_tip, src_tip]);
        assert_eq!(
            values(&state(&copy, dst)),
            expected,
            "{src} into {dst}: landed values"
        );
        ids_verify(&copy);
    }
}

#[test]
fn a_merge_into_main_syncs_first_and_lands_two_parents() {
    let mut s = two_tasks();
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(1))])]),
        orch_on("lane/x"),
    );
    s.ok(tx(vec![set(2, &[("priority", P::Int(3))])]), orch());
    let main_before = tip(&s, "main");
    let r = s.ok(merge("lane/x", "main"), orch());
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    let sync = d.sync.as_ref().expect("step 0 synced the lane");
    assert_eq!(sync.outcome, "landed");
    let sc = &s.st.dag.commits[&sync.commit.unwrap()];
    assert_eq!(sc.kind, "sync");
    assert_eq!(sc.sync_base, main_before);
    assert_eq!(sc.parents[1], main_before.unwrap());
    let m = &s.st.dag.commits[&tip(&s, "main").unwrap()];
    assert_eq!(m.kind, "merge");
    assert_eq!(m.parents, vec![main_before.unwrap(), sc.seq]);
    assert_eq!(
        d.lca,
        main_before.into_iter().collect::<Vec<_>>(),
        "after the sync the LCA is main's tip"
    );
    assert_eq!(field(&s, "main", 1, "priority"), prio("P1"));
    assert_eq!(field(&s, "main", 2, "priority"), prio("P3"));
    assert_eq!(
        d.absorbed.get("lane/x"),
        Some(&s.st.dag.commits[&sc.seq].ref_seq)
    );
    // Merging again (a new command, not a retry): up to date, nothing appended.
    let n = s.st.commit_seq;
    let fresh = Ctx {
        no_dedupe: true,
        ..orch()
    };
    let r = s.ok(merge("lane/x", "main"), fresh);
    assert_eq!(data(&r).outcome, "up-to-date");
    assert_eq!(s.st.commit_seq, n);
    ids_verify(&s);
}

#[test]
fn a_tasks_phase_state_is_an_ordinary_scalar() {
    let mut s = S::base();
    s.ok(tx(vec![task("t", "task with a workflow phase")]), orch());
    let initial = state(&s, "main");
    let task = &initial.nodes[&Nid(1)];
    assert!(task.live());
    let status = (task.status.as_str(), task.resolution.as_str());
    assert_eq!(status, ("open", "none"));

    let assert_status = |s: &S, lane: &str| {
        let st = state(s, lane);
        let task = &st.nodes[&Nid(1)];
        assert_eq!((task.status.as_str(), task.resolution.as_str()), status);
    };
    let phase_value = |phase: &str| Some(KVal::Value(Value::Enum(phase.into())));
    for phase in ["implementing", "designing"] {
        s.ok(
            tx(vec![set(1, &[("phase_state", t(phase))])]),
            fresh_on("main"),
        );
        assert_eq!(
            field(&s, "main", 1, "phase_state"),
            KState::Plain(phase_value(phase)),
            "GR-016: direct phase-state write stores {phase}"
        );
        assert_status(&s, "main");
    }
    let base = tip(&s, "main").unwrap();
    for (lane, phase) in [("lane/ours", "code_review"), ("lane/theirs", "testing")] {
        s.ok(branch(lane, "main"), orch());
        assert_eq!(tip(&s, lane), Some(base));
        s.ok(
            tx(vec![set(1, &[("phase_state", t(phase))])]),
            fresh_on(lane),
        );
        assert_eq!(
            field(&s, lane, 1, "phase_state"),
            KState::Plain(phase_value(phase))
        );
        assert_status(&s, lane);
    }

    let r = s.ok(ordinary_merge("lane/theirs", "lane/ours"), fresh_on("main"));
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert_eq!(d.lca, vec![base]);
    assert_eq!(
        d.conflicts,
        [("#1.phase_state".to_string(), "FieldEdit".to_string())]
    );
    let KState::Conflict(conflict) = field(&s, "lane/ours", 1, "phase_state") else {
        panic!("the landed phase_state must hold a FieldEdit");
    };
    assert_eq!(conflict.class, "FieldEdit");
    assert_eq!(
        (conflict.base, conflict.ours, conflict.theirs),
        (
            phase_value("designing"),
            phase_value("code_review"),
            phase_value("testing")
        ),
        "FC-036: phase-state conflict preserves base, ours, and theirs"
    );
    assert_status(&s, "lane/ours");
}

#[test]
fn a_value_conflict_lands_and_strict_stages_until_continue() {
    let mut s = two_tasks();
    s.ok(tx(vec![set(1, &[("priority", P::Int(1))])]), orch());
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(3))])]),
        orch_on("lane/x"),
    );
    // Landing: a FieldEdit value on the lane; the node is `conflicted`.
    let mut t = S { st: s.st.clone() };
    let r = t.ok(merge("main", "lane/x"), orch());
    assert_eq!(
        data(&r).conflicts,
        vec![("#1.priority".to_string(), "FieldEdit".to_string())]
    );
    let st = state(&t, "lane/x");
    assert!(
        st.nodes[&Nid(1)]
            .conflicts
            .contains_key(&Aspect::Field("priority".into()))
    );
    ids_verify(&t);
    // Staging under --strict: the lane does not move; exit 6 `staged`.
    let before = tip(&s, "lane/x");
    let r = s.run(
        Cmd::Merge {
            src: "main".into(),
            into: Some("lane/x".into()),
            policy: None,
            strict: Some(true),
            base: None,
            message: String::new(),
        },
        orch(),
    );
    assert_eq!((r.outcome, r.exit), (Outcome::Staged, 6));
    assert_eq!(r.error.as_ref().unwrap().code, "staged");
    let g = "merge/lane/x/from/main";
    assert_eq!(data(&r).staging_ref.as_deref(), Some(g));
    assert_eq!(tip(&s, "lane/x"), before);
    // A second merge of the pair is refused while the staging ref is open (I41′).
    s.refused(merge("main", "lane/x"), orch(), "staging_exists");
    // Resolve on the staging ref, then continue: the resolution lands.
    s.ok(resolve("#1.priority", Take::Theirs), orch_on(g));
    let r = s.run(
        Cmd::MergeContinue {
            src: Some("main".into()),
            into: Some("lane/x".into()),
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(data(&r).outcome, "landed");
    assert!(s.st.dag.live(g).is_none(), "the staging ref is deleted");
    assert_eq!(field(&s, "lane/x", 1, "priority"), prio("P1"));
    assert_eq!(s.st.dag.commits[&tip(&s, "lane/x").unwrap()].kind, "merge");
    ids_verify(&s);
}

/// F13 I41′: two source refs can stage into the same unchanged destination tip.
#[test]
fn i41_staged_merges_are_isolated_by_source() {
    let mut s = S::base();
    s.ok(tx(vec![task("a", "task a")]), orch());
    for lane in ["x", "y"] {
        s.ok(branch(lane, "main"), orch());
    }
    let dst = "lane/x";
    let [m, y, x] = [("main", 1), ("lane/y", 4), (dst, 3)].map(|(r, priority)| {
        s.ok(
            tx(vec![set(1, &[("priority", P::Int(priority))])]),
            fresh_on(r),
        )
        .commit
        .expect("the priority edit commits")
    });
    assert!(m != y && m != x && y != x);

    let main_ref = "merge/lane/x/from/main";
    let y_ref = "merge/lane/x/from/lane/y";
    let [main_stage, y_stage] = [("main", main_ref, m, "P1"), ("lane/y", y_ref, y, "P4")].map(
        |(src, stage, source_tip, priority)| {
            let r = s.run(strict_merge(src, dst), fresh_on(dst));
            assert_eq!(
                (r.outcome, r.exit),
                (Outcome::Staged, 6),
                "{src}: {:?}",
                r.error
            );
            let d = data(&r);
            assert_eq!(d.staging_ref.as_deref(), Some(stage));
            assert_eq!(
                d.conflicts,
                vec![("#1.priority".to_string(), "FieldEdit".to_string())]
            );
            let staged = r.commit.expect("the merge created a staging commit");
            assert_eq!(tip(&s, stage), Some(staged));
            assert_eq!(tip(&s, dst), Some(x));
            let commit = &s.st.dag.commits[&staged];
            assert_eq!(commit.kind, "merge");
            assert_eq!(commit.parents, [x, source_tip]);
            let KState::Conflict(conflict) = field(&s, stage, 1, "priority") else {
                panic!("{stage} must hold a priority conflict");
            };
            assert_eq!(conflict.class, "FieldEdit");
            assert_eq!(conflict.ours, Some(KVal::Value(Value::Enum("P3".into()))));
            assert_eq!(
                conflict.theirs,
                Some(KVal::Value(Value::Enum(priority.into())))
            );
            staged
        },
    );
    assert_eq!(
        tip(&s, main_ref),
        Some(main_stage),
        "staging from lane/y preserves the original main-source stage tip"
    );
    assert_eq!(tip(&s, y_ref), Some(y_stage));
    assert_ne!(main_stage, y_stage);
    assert_ne!(
        field(&s, main_ref, 1, "priority"),
        field(&s, y_ref, 1, "priority"),
        "the two live stages hold different conflicts"
    );

    let live_tips = [
        ("main", m),
        ("lane/y", y),
        (dst, x),
        (main_ref, main_stage),
        (y_ref, y_stage),
    ];
    for (src, stage) in [("main", main_ref), ("lane/y", y_ref)] {
        let r = s.refused(strict_merge(src, dst), fresh_on(dst), "staging_exists");
        assert_eq!(r.exit, 6);
        assert_eq!(
            r.error.unwrap().keys,
            [("staging_ref".into(), stage.into())]
        );
        for (reference, before) in live_tips {
            assert_eq!(
                tip(&s, reference),
                Some(before),
                "retry from {src} moved {reference}"
            );
        }
    }

    s.ok(resolve("#1.priority", Take::Theirs), fresh_on(y_ref));
    let r = s.run(continue_("lane/y", dst), fresh_on(dst));
    assert_eq!((r.outcome, r.exit), (Outcome::Ok, 0), "{:?}", r.error);
    assert_eq!(data(&r).outcome, "landed");
    let landed = r.commit.expect("the resolved lane/y merge landed");
    assert_eq!(tip(&s, dst), Some(landed));
    assert_eq!(field(&s, dst, 1, "priority"), prio("P4"));
    assert!(s.st.dag.live(y_ref).is_none(), "the lane/y stage closes");
    assert_eq!(tip(&s, main_ref), Some(main_stage));
    ids_verify(&s);
}

/// F13 I41′: a lane sync proceeds while only another source has staged into the lane.
#[test]
fn i41_sync_ignores_same_destination_other_source_stage() {
    let mut s = two_tasks();
    s.ok(branch("y", "main"), orch());

    let dst = "lane/x";
    let src = "lane/y";
    let y_ref = "merge/lane/x/from/lane/y";
    let main_ref = "merge/lane/x/from/main";
    let [x, y] = [(dst, 3), (src, 4)].map(|(lane, priority)| {
        s.ok(
            tx(vec![set(1, &[("priority", P::Int(priority))])]),
            fresh_on(lane),
        )
        .commit
        .expect("the priority edit commits")
    });

    let staged = s.run(strict_merge(src, dst), fresh_on(dst));
    assert_eq!(
        (staged.outcome, staged.exit),
        (Outcome::Staged, 6),
        "{:?}",
        staged.error
    );
    let d = data(&staged);
    assert_eq!(d.outcome, "staged");
    assert_eq!(d.staging_ref.as_deref(), Some(y_ref));
    assert_eq!(
        d.conflicts,
        vec![("#1.priority".to_string(), "FieldEdit".to_string())]
    );
    let y_stage = staged.commit.expect("the strict merge staged");
    assert_eq!(tip(&s, y_ref), Some(y_stage));
    assert_eq!(s.st.dag.commits[&y_stage].parents, [x, y]);
    assert_eq!(tip(&s, dst), Some(x));
    let staged_priority = field(&s, y_ref, 1, "priority");
    let KState::Conflict(conflict) = &staged_priority else {
        panic!("{y_ref} must hold the priority conflict");
    };
    assert_eq!(conflict.class, "FieldEdit");
    assert_eq!(conflict.ours, Some(KVal::Value(Value::Enum("P3".into()))));
    assert_eq!(conflict.theirs, Some(KVal::Value(Value::Enum("P4".into()))));

    let main = s
        .ok(
            tx(vec![set(2, &[("priority", P::Int(0))])]),
            fresh_on("main"),
        )
        .commit
        .expect("the main priority edit commits");
    assert_eq!(field(&s, dst, 2, "priority"), KState::ABSENT);
    assert!(s.st.dag.live(main_ref).is_none());
    let source_tips = [("main", Some(main)), (src, Some(y))];
    for (reference, before) in source_tips {
        assert_eq!(tip(&s, reference), before);
    }

    let synced = s.run(
        Cmd::Sync {
            lane: Some(dst.into()),
            check: false,
        },
        fresh_on(dst),
    );
    assert_eq!(
        (synced.outcome, synced.exit),
        (Outcome::Ok, 0),
        "sync of {dst}: {:?}",
        synced.error
    );
    assert_eq!(data(&synced).outcome, "landed");
    let landed = synced.commit.expect("sync landed a commit");
    assert_eq!(tip(&s, dst), Some(landed));
    let commit = &s.st.dag.commits[&landed];
    assert_eq!(commit.kind, "sync");
    assert_eq!(commit.parents, [x, main]);
    assert_eq!(field(&s, dst, 1, "priority"), prio("P3"));
    assert_eq!(field(&s, dst, 2, "priority"), prio("P0"));
    assert_eq!(tip(&s, y_ref), Some(y_stage), "sync preserves {y_ref}");
    assert_eq!(field(&s, y_ref, 1, "priority"), staged_priority);
    assert!(s.st.dag.live(main_ref).is_none());
    for (reference, before) in source_tips {
        assert_eq!(tip(&s, reference), before, "sync preserves {reference}");
    }
    ids_verify(&s);
}

const I41P_HEADS: [&str; 4] = ["main", "lane/a", "lane/b", "lane/c"];

fn i41p_input() -> String {
    use std::fs::File;
    use std::io::{ErrorKind, Read};

    const SIZE: usize = 1684;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/canonical/i41-staging-pair-v1.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!("I41P_INPUT_ABSENT: pinned independent fixture");
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take((SIZE + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert_eq!(bytes.len(), SIZE, "I41 fixture length");
    assert!(
        bytes
            .iter()
            .all(|b| *b == b'\n' || (b' '..=b'~').contains(b)),
        "I41 fixture ASCII/LF"
    );
    assert_eq!(bytes.iter().filter(|&&b| b == b'\n').count(), 52);
    assert_eq!(bytes.last(), Some(&b'\n'));
    String::from_utf8(bytes).expect("I41 fixture decoding")
}

fn i41p_section<'a, const N: usize>(lines: &mut std::str::Lines<'a>, header: &str) -> [&'a str; N] {
    assert_eq!(lines.next(), Some(header), "I41 section order");
    std::array::from_fn(|_| lines.next().expect("truncated I41 section"))
}

fn i41p_words(line: &str) -> Vec<&str> {
    let words: Vec<_> = line.split(' ').collect();
    assert!(
        line.len() <= 77
            && words.len() <= 14
            && words
                .iter()
                .all(|word| !word.is_empty() && word.len() <= 24),
        "malformed I41 fixture line {line:?}"
    );
    words
}

fn i41p_ok(reply: &Reply) {
    assert_eq!(
        (reply.outcome, reply.exit, &reply.error),
        (Outcome::Ok, 0, &None)
    );
}

fn i41p_text(value: &str) -> Option<KVal> {
    Some(KVal::Value(Value::Text(value.into())))
}

fn i41p_title(nid: Nid) -> Key {
    Key::Node(nid, Aspect::Field("title".into()))
}

fn i41p_edit(nid: Nid, value: &str) -> Cmd {
    tx(vec![set(nid.0, &[("title", P::Text(value.into()))])])
}

fn i41p_setup<'a>(s: &mut S, setup: &[&'a str]) -> (Nid, std::collections::BTreeMap<&'a str, u64>) {
    use crate::confcmd::FileScope;
    use crate::dag::RefKind;
    use crate::registry::{Proc, Source};
    use std::collections::BTreeMap;

    let [config, create, main, fork_a, fork_b, fork_c, edit_a, edit_b] = setup else {
        panic!("expected eight I41 setup records");
    };
    let config = i41p_words(config);
    let ["config", key @ "merge.strict", value @ "true"] = config.as_slice() else {
        panic!("bad I41 config: {config:?}");
    };
    let reply = s.run(
        Cmd::ConfigSet {
            key: (*key).into(),
            value: (*value).into(),
            scope: FileScope::Store,
        },
        fresh_on("main"),
    );
    i41p_ok(&reply);
    assert!(matches!(reply.data, Data::Config(c) if c.key == *key && c.scope == FileScope::Store));
    assert_eq!(
        s.st.conf.effective(key, Proc::Cli),
        Some(((*value).into(), Source::Store))
    );
    assert!(s.st.conf.flag(key));

    let create = i41p_words(create);
    let [
        "create",
        root @ "R",
        dst @ "main",
        "task",
        name @ "T",
        "title",
        value,
    ] = create.as_slice()
    else {
        panic!("bad I41 task setup: {create:?}");
    };
    let reply = s.run(tx(vec![task(name, value)]), fresh_on(dst));
    i41p_ok(&reply);
    let [statement] = reply.statements.as_slice() else {
        panic!("I41 task creation must return one statement");
    };
    let [nid] = statement.targets.as_slice() else {
        panic!("I41 task creation must bind one node");
    };
    let nid = *nid;
    assert_eq!(
        field(s, dst, nid.0, "title"),
        KState::Plain(i41p_text(value))
    );
    let mut commits = BTreeMap::from([(*root, reply.commit.expect("creation commit"))]);
    let edit = |s: &mut S, row: &'a str, label, lane| {
        let words = i41p_words(row);
        let ["set", expected, dst, task, "title", value] = words.as_slice() else {
            panic!("bad I41 setup edit: {row}");
        };
        assert_eq!((*expected, *dst, *task), (label, lane, *name));
        let reply = s.run(i41p_edit(nid, value), fresh_on(dst));
        i41p_ok(&reply);
        assert_eq!(
            field(s, dst, nid.0, "title"),
            KState::Plain(i41p_text(value))
        );
        (*expected, reply.commit.expect("setup edit commit"))
    };
    let (main_label, main_tip) = edit(s, main, "M1", "main");
    assert!(commits.insert(main_label, main_tip).is_none());
    for (row, lane) in [fork_a, fork_b, fork_c].into_iter().zip(&I41P_HEADS[1..]) {
        let words = i41p_words(row);
        let ["fork", dst, from] = words.as_slice() else {
            panic!("bad I41 fork: {row}");
        };
        assert_eq!((*dst, *from), (*lane, main_label));
        let reply = s.run(
            branch(dst, &format!("s{}", commits[from])),
            fresh_on("main"),
        );
        i41p_ok(&reply);
        let Data::BranchCreate(name, id, RefKind::Work, Some(fork)) = reply.data else {
            panic!("I41 fork returned {reply:?}");
        };
        assert_eq!((name.as_str(), fork), (*dst, main_tip));
        let reference = &s.st.dag.refs[&id];
        assert_eq!(
            (reference.name.as_str(), reference.fork, reference.tip),
            (*dst, Some(fork), Some(fork))
        );
    }
    for (row, label, lane) in [(edit_a, "A", "lane/a"), (edit_b, "B", "lane/b")] {
        let (label, seq) = edit(s, row, label, lane);
        assert!(commits.insert(label, seq).is_none());
    }
    (nid, commits)
}

#[derive(Debug, PartialEq, Eq)]
struct I41pLive {
    ref_id: u32,
    tip: u64,
    tip_id: [u8; 32],
    ref_seq: u64,
    kind: crate::dag::RefKind,
    operation: &'static str,
}

fn i41p_live(s: &S, row: &str) -> std::collections::BTreeMap<String, I41pLive> {
    use crate::dag::RefKind;
    use std::collections::BTreeMap;

    let mut observed = 0;
    let mut live = BTreeMap::new();
    for reference in s.st.dag.live_refs() {
        let name = &reference.name;
        assert_eq!(
            name.starts_with("merge/"),
            reference.kind == RefKind::Merge,
            "{row} {name}"
        );
        let seq = reference.tip.expect("a live fixture ref has a tip");
        let commit = &s.st.dag.commits[&seq];
        observed += 1;
        let old = live.insert(
            name.clone(),
            I41pLive {
                ref_id: reference.id,
                tip: seq,
                tip_id: commit.id,
                ref_seq: commit.ref_seq,
                kind: reference.kind,
                operation: commit.kind,
            },
        );
        assert!(old.is_none(), "{row}: duplicate live name {name}");
    }
    assert_eq!(live.len(), observed, "{row}: projected live refs");
    live
}

fn i41p_append_to(reference: &mut crate::dag::Ref, commit: &crate::dag::Commit) {
    use crate::dag::{MoveReason, RefMove};

    assert_eq!(commit.ref_id, reference.id);
    assert_eq!(commit.ref_seq, reference.ref_seq_next);
    let old = reference.tip.replace(commit.seq);
    reference.ref_seq_next += 1;
    reference.moves.push(RefMove {
        old,
        new: Some(commit.seq),
        reason: MoveReason::Commit,
        actor: commit.actor.clone(),
        hlc: commit.append_hlc,
    });
}

fn i41p_merge_reply<'a>(
    reply: &'a Reply,
    dst: &str,
    src: &str,
    before: u64,
    seq: u64,
    row: &str,
) -> &'a MergeData {
    assert_eq!(
        (
            reply.branch.as_deref(),
            reply.rev,
            reply.commit,
            reply.rev_new
        ),
        (Some(dst), Some(before), Some(seq), Some(seq)),
        "{row}: direct merge-family envelope"
    );
    let result = data(reply);
    assert_eq!(
        (result.into.as_str(), result.src.as_str()),
        (dst, src),
        "{row}"
    );
    assert!(result.sync.is_none(), "{row}: unexpected step-0 sync");
    result
}

fn i41p_sync_base(s: &S, commit: &crate::dag::Commit, source: u64, row: &str) {
    let seq = commit.sync_base.expect("sync stores its base");
    let found = s.st.dag.commits[&seq].id;
    let expected = s.st.dag.commits[&source].id;
    assert_eq!((seq, found), (source, expected), "{row}: stored sync base");
    assert_eq!(commit.parents.get(1), Some(&seq), "{row}: sync source");
    assert_eq!(
        crate::value::hex(&found[..16]),
        crate::value::hex(&expected[..16]),
        "{row}: sync base id16"
    );
}

fn i41p_stage(
    s: &S,
    commit: &crate::dag::Commit,
    result: &MergeData,
    nid: Nid,
    words: &[&str],
    row: &str,
) {
    let [_, name, _, _, _, _, details @ ..] = words else {
        panic!("{row}: malformed stage header {words:?}");
    };
    let [
        "T",
        "title",
        class @ "FieldEdit",
        base,
        ours,
        theirs,
        violations,
    ] = details
    else {
        panic!("{row}: malformed stage conflict {details:?}");
    };
    let count = violations.parse::<usize>().expect("stage violation count");
    assert_eq!(count, 0, "{row}: stage scope");
    assert_eq!(commit.violations.len(), count, "{row}: stored violations");
    assert_eq!(result.violations.len(), count, "{row}: reply violations");
    assert_eq!(result.outcome, "staged", "{row}");
    assert_eq!(result.staging_ref.as_deref(), Some(*name), "{row}");
    assert_eq!(
        result.conflicts,
        [(format!("#{}.title", nid.0), (*class).into())],
        "{row}"
    );
    let staged = s.st.dag.state_at(Some(commit.seq), &s.st.alloc);
    let key = i41p_title(nid);
    let value = staged.kstate(&key);
    let KState::Conflict(conflict) = &value else {
        panic!("{row}: the stage has no title conflict");
    };
    let before =
        s.st.dag
            .state_at(commit.parents.first().copied(), &s.st.alloc);
    assert_eq!(
        commit.changeset,
        std::collections::BTreeMap::from([(key.clone(), (before.kstate(&key), value.clone()))]),
        "{row}: staged changeset"
    );
    assert_eq!(conflict.class, *class, "{row}");
    assert_eq!(
        (&conflict.base, &conflict.ours, &conflict.theirs),
        (&i41p_text(base), &i41p_text(ours), &i41p_text(theirs)),
        "{row}: conflict sides"
    );
}

/// F13 I41′: replay the independent staging-pair fixture through ordinary commands.
#[test]
fn i41p_staging_pair_isolation_fixture() {
    use crate::dag::{MoveReason, Ref, RefKind, RefMove};
    use crate::err::Kv;
    use crate::state::diff;
    use std::collections::BTreeMap;

    let input = i41p_input();
    let mut lines = input.lines();
    assert_eq!(lines.next(), Some("%% case i41-staging-pair-v1"));
    let setup = i41p_section::<8>(&mut lines, "%% setup");
    let [initial_heads, initial_live] = i41p_section(&mut lines, "%% initial");
    let steps = i41p_section::<13>(&mut lines, "%% steps");
    let results = i41p_section::<13>(&mut lines, "%% results");
    let mut stage_rows = i41p_section::<7>(&mut lines, "%% stages").into_iter();
    let [clean] = i41p_section(&mut lines, "%% clean-sync");
    let mut clean_row = Some(clean);
    assert_eq!(lines.next(), Some("%% end"));
    assert_eq!(lines.next(), None, "trailing I41 fixture records");

    let mut s = S::base();
    let (nid, mut aliases) = i41p_setup(&mut s, &setup);
    let initial = i41p_words(initial_heads);
    let ["heads", main, a, b, c] = initial.as_slice() else {
        panic!("malformed I41 initial heads");
    };
    assert_eq!(initial_live, "live -");
    let mut live = i41p_live(&s, "initial");
    assert_eq!(live.len(), I41P_HEADS.len(), "initial live refs");
    for (name, label) in I41P_HEADS.into_iter().zip([main, a, b, c]) {
        assert_eq!(
            (live[name].kind, live[name].tip),
            (RefKind::Work, aliases[label]),
            "initial {name}"
        );
    }
    let mut stages = BTreeMap::<&str, (&str, u32, u64)>::new();
    for (index, (step, result)) in steps.into_iter().zip(results).enumerate() {
        let step = i41p_words(step);
        let result = i41p_words(result);
        let [
            row,
            exit,
            expected,
            label,
            main,
            a,
            b,
            c,
            stage_list,
            writes,
        ] = result.as_slice()
        else {
            panic!("malformed I41 result: {result:?}");
        };
        assert_eq!(*row, format!("{:02}", index + 1), "I41 result inventory");
        assert_eq!(step.first(), Some(row), "I41 operation order");
        let (dst, src, operation, forced, cmd) = match &step[1..] {
            ["merge", src, dst, base] => {
                let forced = (*base != "auto").then(|| aliases[base]);
                let cmd = Cmd::Merge {
                    src: (*src).into(),
                    into: Some((*dst).into()),
                    policy: None,
                    strict: None,
                    base: forced
                        .map(|seq| format!("c{}", crate::value::hex(&s.st.dag.commits[&seq].id))),
                    message: String::new(),
                };
                (*dst, Some(*src), "merge", forced, cmd)
            }
            ["sync", dst] => (*dst, Some("main"), "sync", None, sync(dst)),
            ["set", "main", "T", "title", value] => {
                ("main", None, "ordinary", None, i41p_edit(nid, value))
            }
            ["abort", src, dst] => (
                *dst,
                Some(*src),
                "abort",
                None,
                Cmd::MergeAbort {
                    src: Some((*src).into()),
                    into: Some((*dst).into()),
                },
            ),
            _ => panic!("{row}: malformed I41 operation {step:?}"),
        };
        let dst_tip = live[dst].tip;
        let dst_id = live[dst].ref_id;
        let source_tip = src.map(|name| live[name].tip);
        let pair = src.map(|src| format!("merge/{dst}/from/{src}"));
        let ctx = fresh_on(dst);
        let actor =
            s.st.resolve(&ctx, false)
                .expect("authorized I41 caller")
                .actor;
        let write_hlc = s.st.hlc.peek(s.st.env.wall_ms);
        let mut next_id = s.st.next_ref_id;
        let mut seq = s.st.commit_seq;
        let mut refs = s.st.dag.refs.clone();
        let mut commits = s.st.dag.commits.clone();
        let reply = s.run(cmd, ctx);
        let expected_exit: u8 = exit.parse().expect("I41 result exit");
        let expected_outcome = match *expected {
            "staged" => Outcome::Staged,
            "staging_exists" => Outcome::Refused,
            "set" | "synced" | "aborted" => Outcome::Ok,
            _ => panic!("{row}: unknown result {expected}"),
        };
        assert_eq!(
            (reply.outcome, reply.exit),
            (expected_outcome, expected_exit),
            "I41 operation {row}: {reply:?}"
        );

        match *expected {
            "staging_exists" => {
                assert!(matches!(operation, "merge" | "sync"), "{row}");
                assert_eq!(*writes, "zero", "{row}");
                let (name, id, tip) = stages[label];
                assert_eq!(pair.as_deref(), Some(name), "{row}");
                assert_eq!((live[name].ref_id, live[name].tip), (id, tip), "{row}");
                let error = reply.error.as_ref().expect("I41 refusal has an error");
                assert_eq!(
                    (error.code.as_str(), error.exit),
                    (*expected, 6),
                    "{row}: {error:?}"
                );
                assert_eq!(
                    error.keys,
                    [("staging_ref".into(), Kv::Str(name.into()))],
                    "{row}: {error:?}"
                );
                assert!(
                    matches!(
                        reply,
                        Reply {
                            branch: None,
                            rev: None,
                            commit: None,
                            rev_new: None,
                            key: None,
                            lease: None,
                            targets: None,
                            data: Data::None,
                            ..
                        }
                    ),
                    "{row}: refusal identity or data: {reply:?}"
                );
                assert_eq!(
                    [
                        reply.statements.len(),
                        reply.ready.len(),
                        reply.other.len(),
                        reply.diff.len(),
                        reply.yields.len(),
                        reply.warnings.len(),
                        reply.markers.len(),
                        reply.hints.len(),
                    ],
                    [0; 8],
                    "{row}: refusal payload: {reply:?}"
                );
            }
            "aborted" => {
                assert_eq!((operation, *writes), ("abort", "-"), "{row}");
                i41p_ok(&reply);
                let (name, id, tip) = stages[label];
                assert_eq!(pair.as_deref(), Some(name), "{row}");
                assert_eq!((live[name].ref_id, live[name].tip), (id, tip), "{row}");
                assert_eq!(reply.data, Data::MergeAbort(name.into()), "{row}");
                assert_eq!(
                    (
                        reply.branch.as_deref(),
                        reply.rev,
                        reply.commit,
                        reply.rev_new
                    ),
                    (Some(dst), Some(dst_tip), None, None),
                    "{row}"
                );
                let victim = refs.get_mut(&id).expect("original stage is retained");
                victim.deleted = true;
                victim.moves.push(RefMove {
                    old: Some(tip),
                    new: None,
                    reason: MoveReason::Delete,
                    actor,
                    hlc: write_hlc,
                });
            }
            _ => {
                assert_eq!(*writes, "-", "{row}");
                seq += 1;
                assert_eq!(
                    (reply.commit, reply.rev_new),
                    (Some(seq), Some(seq)),
                    "{row}"
                );
                let commit = &s.st.dag.commits[&seq];
                assert_eq!(
                    (commit.seq, commit.kind, &commit.actor),
                    (seq, operation, &actor),
                    "{row}"
                );
                assert!(
                    commits.insert(seq, commit.clone()).is_none(),
                    "{row}: fresh commit"
                );
                match *expected {
                    "staged" => {
                        let record = i41p_words(stage_rows.next().expect("I41 stage inventory"));
                        let [stage_label, name, kind, first, second, source, ..] =
                            record.as_slice()
                        else {
                            panic!("{row}: malformed I41 stage {record:?}");
                        };
                        assert_eq!(
                            (*stage_label, *kind, Some(*name)),
                            (*label, operation, pair.as_deref()),
                            "{row}"
                        );
                        assert_eq!(
                            *label,
                            format!("S{}", stages.len() + 1),
                            "{row}: stage order"
                        );
                        let parents = [aliases[first], aliases[second]];
                        assert_eq!(commit.parents, parents, "{row}: ordered stage parents");
                        assert_eq!(
                            [Some(parents[0]), Some(parents[1])],
                            [Some(dst_tip), source_tip],
                            "{row}"
                        );
                        assert_eq!(
                            commit.parents.get(1),
                            Some(&aliases[source]),
                            "{row}: stage source"
                        );
                        let options = commit.stage.as_ref().expect("stage retains its options");
                        assert_eq!(
                            (options.base, options.policy.as_deref(), options.strict),
                            (forced, None, true),
                            "{row}: stage options"
                        );
                        if operation == "sync" {
                            assert_eq!(*source, "M2", "{row}: sync window");
                            i41p_sync_base(&s, commit, aliases[source], row);
                        } else {
                            assert_eq!(operation, "merge", "{row}");
                            assert_eq!(commit.sync_base, None, "{row}: ordinary merge sync base");
                        }
                        let d = i41p_merge_reply(&reply, dst, src.unwrap(), dst_tip, seq, row);
                        i41p_stage(&s, commit, d, nid, &record, row);
                        let error = reply.error.as_ref().expect("stage has a native error");
                        assert_eq!((error.code.as_str(), error.exit), ("staged", 6), "{row}");
                        assert_eq!(
                            error.keys,
                            [
                                ("staging_ref".into(), Kv::Str((*name).into())),
                                ("violations".into(), Kv::List(vec![])),
                                ("conflicts".into(), Kv::Int(1)),
                            ],
                            "{row}"
                        );
                        let mut reference = Ref {
                            id: next_id,
                            name: (*name).into(),
                            kind: RefKind::Merge,
                            tip: Some(dst_tip),
                            ref_seq_next: 1,
                            fork: Some(dst_tip),
                            deleted: false,
                            message: None,
                            pinned: false,
                            moves: vec![RefMove {
                                old: None,
                                new: Some(dst_tip),
                                reason: MoveReason::Create,
                                actor,
                                hlc: write_hlc,
                            }],
                        };
                        i41p_append_to(&mut reference, commit);
                        assert!(
                            refs.insert(next_id, reference).is_none(),
                            "{row}: reused ref ID"
                        );
                        assert!(
                            stages.insert(label, (name, next_id, seq)).is_none(),
                            "{row}: reused stage label"
                        );
                        next_id += 1;
                    }
                    "set" => {
                        i41p_ok(&reply);
                        let ["04", "set", "main", "T", "title", value] = step.as_slice() else {
                            panic!("{row}: malformed main edit");
                        };
                        assert_eq!(*label, "M2", "{row}");
                        assert_eq!(commit.parents, [dst_tip], "{row}");
                        assert!(commit.sync_base.is_none(), "{row}");
                        assert!(commit.stage.is_none(), "{row}: main edit stage options");
                        let key = i41p_title(nid);
                        let before = s.st.dag.state_at(Some(dst_tip), &s.st.alloc);
                        assert_eq!(
                            commit.changeset,
                            BTreeMap::from([(
                                key.clone(),
                                (before.kstate(&key), KState::Plain(i41p_text(value)),)
                            )]),
                            "{row}: main edit changeset"
                        );
                        assert!(aliases.insert(label, seq).is_none(), "{row}");
                        i41p_append_to(refs.get_mut(&dst_id).unwrap(), commit);
                    }
                    "synced" => {
                        i41p_ok(&reply);
                        assert!(commit.stage.is_none(), "{row}: clean sync stage options");
                        let words = i41p_words(clean_row.take().expect("one I41 clean sync"));
                        let [alias, lane, "sync", first, second, source, details @ ..] =
                            words.as_slice()
                        else {
                            panic!("{row}: malformed clean sync header {words:?}");
                        };
                        let ["T", "title", old, new, equal, "empty", "0", "0"] = details else {
                            panic!("{row}: malformed clean sync result {details:?}");
                        };
                        assert_eq!((*alias, *lane, operation), (*label, dst, "sync"), "{row}");
                        let parents = [aliases[first], aliases[second]];
                        assert_eq!(commit.parents, parents, "{row}");
                        assert_eq!(
                            [Some(parents[0]), Some(parents[1])],
                            [Some(dst_tip), source_tip],
                            "{row}"
                        );
                        assert_eq!(*source, "M2", "{row}: sync window");
                        i41p_sync_base(&s, commit, aliases[source], row);
                        let d = i41p_merge_reply(&reply, dst, src.unwrap(), dst_tip, seq, row);
                        assert_eq!(
                            (d.outcome, d.staging_ref.as_deref()),
                            ("landed", None),
                            "{row}"
                        );
                        assert!(d.conflicts.is_empty(), "{row}: sync reply conflicts");
                        assert!(d.violations.is_empty(), "{row}: sync reply violations");
                        assert!(
                            commit.violations.is_empty(),
                            "{row}: stored sync violations"
                        );
                        let read = |seq| s.st.dag.state_at(Some(seq), &s.st.alloc);
                        let landed = read(seq);
                        let main = read(aliases[equal]);
                        assert_eq!(landed, main, "{row}: sync state equals fixture revision");
                        assert!(
                            diff(&read(aliases[source]), &landed).is_empty(),
                            "{row}: sync deviation"
                        );
                        let change = BTreeMap::from([(
                            i41p_title(nid),
                            (KState::Plain(i41p_text(old)), KState::Plain(i41p_text(new))),
                        )]);
                        assert_eq!(
                            diff(&read(parents[0]), &landed),
                            change,
                            "{row}: clean sync diff"
                        );
                        assert_eq!(
                            diff(&read(parents[0]), &main),
                            change,
                            "{row}: main window diff"
                        );
                        assert_eq!(commit.changeset, change, "{row}: stored sync changeset");
                        assert!(aliases.insert(label, seq).is_none(), "{row}");
                        i41p_append_to(refs.get_mut(&dst_id).unwrap(), commit);
                    }
                    _ => unreachable!("checked I41 result vocabulary"),
                }
            }
        }
        assert_eq!(
            (s.st.commit_seq, s.st.next_ref_id),
            (seq, next_id),
            "{row}: allocation scope"
        );
        assert_eq!(s.st.dag.refs, refs, "{row}: entire ref table");
        assert_eq!(s.st.dag.commits, commits, "{row}: entire commit table");

        live = i41p_live(&s, row);
        let mut names = BTreeMap::new();
        let live_entry = |id, seq| {
            let commit = &commits[&seq];
            I41pLive {
                ref_id: id,
                tip: seq,
                tip_id: commit.id,
                ref_seq: commit.ref_seq,
                kind: refs[&id].kind,
                operation: commit.kind,
            }
        };
        for (name, head) in I41P_HEADS.into_iter().zip([main, a, b, c]) {
            assert!(
                names
                    .insert(name.into(), live_entry(live[name].ref_id, aliases[head]))
                    .is_none(),
                "{row}"
            );
        }
        let mut prior = "";
        for stage in stage_list.split(',') {
            assert!(
                prior < stage,
                "{row}: malformed or duplicate live stage {stage}"
            );
            let (name, id, seq) = stages[stage];
            assert!(
                names.insert(name.into(), live_entry(id, seq)).is_none(),
                "{row}: duplicate expected live name {name}"
            );
            prior = stage;
        }
        assert_eq!(live, names, "{row}: complete live refs and four heads");
    }
    assert!(
        stage_rows.next().is_none() && clean_row.is_none(),
        "unconsumed I41 result records"
    );
}

#[test]
fn merge_abort_drops_the_staging_ref() {
    let mut s = two_tasks();
    s.ok(tx(vec![set(1, &[("priority", P::Int(1))])]), orch());
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(3))])]),
        orch_on("lane/x"),
    );
    let before = s.st.runtime().refs.len();
    let r = s.run(
        Cmd::Merge {
            src: "main".into(),
            into: Some("lane/x".into()),
            policy: None,
            strict: Some(true),
            base: None,
            message: String::new(),
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Staged);
    let r = s.ok(
        Cmd::MergeAbort {
            src: Some("main".into()),
            into: Some("lane/x".into()),
        },
        orch(),
    );
    assert_eq!(r.data, Data::MergeAbort("merge/lane/x/from/main".into()));
    assert!(s.st.dag.live("merge/lane/x/from/main").is_none());
    assert_eq!(
        s.st.runtime().refs.len(),
        before + 1,
        "the deleted row is kept"
    );
    // The pair can merge again.
    s.ok(merge("main", "lane/x"), orch());
}

/// [F08 §4]: an ordinary edit and a live sync preserve the creator of a source-only note.
#[test]
fn an_edited_note_keeps_its_creator_when_synced_from_main() {
    use crate::state::{Creator, State};

    let mut s = two_tasks();
    let fork = tip(&s, "lane/x").unwrap();
    assert_eq!(tip(&s, "main"), Some(fork));
    let claim = s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(1))],
            next: false,
            scope: None,
            role: Some("developer".into()),
            agent: Some("main-author".into()),
            ttl: Some(t("10m")),
            start: false,
            run: None,
            session: false,
        },
        fresh_on("main"),
    );
    let [grant] = claim.yields[0].rows.as_slice() else {
        panic!("expected one task lease grant");
    };
    let grant_value = |key| grant.iter().find(|(k, _)| k == key).unwrap().1.as_str();
    assert_eq!(grant_value("task"), "#1");
    assert_eq!(grant_value("branch"), "main");
    assert_eq!(grant_value("holder"), "main-author");
    assert_eq!(grant_value("role"), "developer");

    let create = s.ok(
        tx(vec![node("source", "note", &[("title", t("source note"))])]),
        Ctx {
            lease: Some(grant_value("lease").into()),
            ..Ctx::default()
        },
    );
    let [note] = create.statements[0].targets.as_slice() else {
        panic!("CREATE must return exactly one note");
    };
    let note = *note;
    let created = create.commit.expect("the note was created");
    assert_eq!(create.branch.as_deref(), Some("main"));
    assert_eq!((create.rev, create.rev_new), (Some(fork), Some(created)));
    assert_eq!(tip(&s, "main"), Some(created));
    assert_eq!(tip(&s, "lane/x"), Some(fork));
    assert!(!state(&s, "lane/x").nodes.contains_key(&note));

    let creator = Creator {
        actor: "main-author".into(),
        role: "developer".into(),
    };
    let existence = Key::Node(note, Aspect::Existence);
    let title = Key::Node(note, Aspect::Field("title".into()));
    let live_note = KState::Plain(Some(KVal::Live("note".into())));
    let source_title = KState::Plain(Some(KVal::Value(Value::Text("source note".into()))));
    let edited_title = KState::Plain(Some(KVal::Value(Value::Text("edited note".into()))));
    let creation = &s.st.dag.commits[&created];
    assert_eq!(creation.parents, [fork]);
    assert_eq!(
        (&creation.actor, &creation.role),
        (&creator.actor, &creator.role)
    );
    assert_eq!(
        creation.changeset.get(&existence),
        Some(&(KState::ABSENT, live_note.clone()))
    );

    let source = state(&s, "main");
    let uid = source.live(note).unwrap().uid;
    let allocation = (uid, creator.clone(), "main".into(), created);
    let next_id = s.st.next_id;
    let assert_allocation = |s: &S| {
        assert_eq!(s.st.next_id, next_id);
        assert_eq!(s.st.alloc.rows[&note], allocation);
        assert_eq!(s.st.alloc.uids[&note], uid);
        assert_eq!(s.st.alloc.uidx[&uid], note);
    };
    let assert_note = |view: &State, title, label| {
        let node = view.live(note).expect("the note is live");
        assert_eq!(
            (node.uid, node.kind.as_str(), node.text("title")),
            (uid, "note", Some(title)),
            "{label}"
        );
        assert_eq!(node.creator, creator, "{label} creator");
    };
    assert_allocation(&s);
    assert_note(&source, "source note", "cached main CREATE");

    let edit = s.ok(
        tx(vec![set(note.0, &[("title", t("edited note"))])]),
        fresh_on("main"),
    );
    let edited = edit.commit.expect("the ordinary title SET committed");
    assert_eq!(edit.branch.as_deref(), Some("main"));
    assert_eq!((edit.rev, edit.rev_new), (Some(created), Some(edited)));
    assert_eq!(tip(&s, "main"), Some(edited));
    assert_eq!(tip(&s, "lane/x"), Some(fork));
    let edit_commit = &s.st.dag.commits[&edited];
    assert_eq!(edit_commit.kind, "ordinary");
    assert_eq!(edit_commit.parents, [created]);
    assert_eq!(
        (edit_commit.actor.as_str(), edit_commit.role.as_str()),
        ("orch", "orchestrator")
    );
    assert_eq!(
        edit_commit.changeset.get(&title),
        Some(&(source_title, edited_title.clone()))
    );
    assert!(!edit_commit.changeset.contains_key(&existence));
    assert_allocation(&s);
    let folded_edit = s.st.dag.state_from_scratch(Some(edited), &s.st.alloc);
    assert_note(&folded_edit, "edited note", "folded main edit");
    assert_note(&state(&s, "main"), "edited note", "cached main edit");

    let reply = s.ok(sync("lane/x"), fresh_on("lane/x"));
    assert_eq!(reply.outcome, Outcome::Ok);
    let synced = reply.commit.expect("the live sync committed");
    assert_eq!(reply.branch.as_deref(), Some("lane/x"));
    assert_eq!((reply.rev, reply.rev_new), (Some(fork), Some(synced)));
    assert_eq!(tip(&s, "main"), Some(edited));
    assert_eq!(tip(&s, "lane/x"), Some(synced));
    let sync_data = data(&reply);
    assert_eq!(
        (sync_data.src.as_str(), sync_data.into.as_str()),
        ("main", "lane/x")
    );
    assert_eq!(sync_data.outcome, "landed");
    assert!(sync_data.conflicts.is_empty());
    assert!(sync_data.violations.is_empty());
    assert!(sync_data.staging_ref.is_none());
    let sync_commit = &s.st.dag.commits[&synced];
    assert_eq!(sync_commit.kind, "sync");
    assert_eq!(sync_commit.parents, [fork, edited]);
    assert_eq!(sync_commit.sync_base, Some(edited));
    assert_eq!(
        (sync_commit.actor.as_str(), sync_commit.role.as_str()),
        ("orch", "orchestrator")
    );
    assert_eq!(
        sync_commit.changeset.get(&existence),
        Some(&(KState::ABSENT, live_note))
    );
    assert_eq!(
        sync_commit.changeset.get(&title),
        Some(&(KState::ABSENT, edited_title))
    );
    assert_allocation(&s);
    let folded_sync = s.st.dag.state_from_scratch(Some(synced), &s.st.alloc);
    assert_note(&folded_sync, "edited note", "folded lane sync");
    assert_note(&state(&s, "lane/x"), "edited note", "cached lane sync");
    ids_verify(&s);
}

#[test]
fn sync_lands_mains_window_as_a_sync_commit() {
    use crate::canon;
    use crate::state::Alloc;

    let mut s = two_tasks();
    let main_edit = s.ok(tx(vec![set(2, &[("priority", P::Int(0))])]), orch());
    let lane_edit = s.ok(
        tx(vec![set(1, &[("priority", P::Int(4))])]),
        orch_on("lane/x"),
    );
    let lane_tip = tip(&s, "lane/x").unwrap();
    let main_tip = tip(&s, "main").unwrap();
    assert_eq!(lane_tip, lane_edit.commit.unwrap());
    assert_eq!(main_tip, main_edit.commit.unwrap());
    assert_ne!(lane_tip, main_tip);
    let lane_id = s.st.dag.commits[&lane_tip].id;
    let main_id = s.st.dag.commits[&main_tip].id;
    assert_ne!(lane_id, main_id);

    let lane_state = s.st.dag.state_at(Some(lane_tip), &s.st.alloc);
    let main_state = s.st.dag.state_at(Some(main_tip), &s.st.alloc);
    let task_1_uid = s.st.alloc.uid(Nid(1));
    let task_2_uid = s.st.alloc.uid(Nid(2));
    assert_ne!(task_1_uid, task_2_uid);
    let priority = Aspect::Field("priority".into());
    for (parent, state, nid, uid, stored) in [
        ("lane/x", &lane_state, Nid(1), task_1_uid, prio("P4")),
        ("lane/x", &lane_state, Nid(2), task_2_uid, KState::ABSENT),
        ("main", &main_state, Nid(1), task_1_uid, KState::ABSENT),
        ("main", &main_state, Nid(2), task_2_uid, prio("P0")),
    ] {
        let node = state.live(nid).expect("each parent holds both live tasks");
        assert_eq!(node.kind, "task", "{parent} {nid} kind");
        assert_eq!(node.uid, uid, "{parent} {nid} uid");
        assert_eq!(
            node.kstate(&state.schema, &priority),
            stored,
            "{parent} {nid} stored priority"
        );
        if stored == KState::ABSENT {
            assert_eq!(
                node.field(&state.schema, "priority"),
                Some(Value::Enum("P2".into())),
                "{parent} {nid} effective priority"
            );
        }
    }

    let preview = s.st.sync_preview("lane/x").unwrap();
    assert_eq!(
        (preview.conflicts, preview.violations, preview.keys),
        (0, 0, 1)
    );
    let r = s.ok(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: true,
        },
        orch(),
    );
    assert_eq!(data(&r).outcome, "landed", "the preview");
    let n = s.st.commit_seq;
    assert_eq!(n, s.st.commit_seq);
    let r = s.ok(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        orch(),
    );
    let c = &s.st.dag.commits[&r.commit.unwrap()];
    assert_eq!(c.kind, "sync");
    assert_eq!(c.parents, [lane_tip, main_tip]);
    assert_eq!(c.sync_base, Some(main_tip));
    assert_eq!(tip(&s, "main"), Some(main_tip), "live main tip after sync");
    assert_eq!(field(&s, "lane/x", 2, "priority"), prio("P0"));
    assert_eq!(field(&s, "lane/x", 1, "priority"), prio("P4"));

    // F07 §§6–7 and 10: each diff sets one priority on the other parent's task.
    let encode_entry = |uid: crate::value::Uid, priority: &[u8; 2]| {
        let mut entry = vec![1];
        entry.extend_from_slice(&uid.0);
        entry.extend_from_slice(b"\x04\x08\0\0\0priority\0\x06\x02\0\0\0");
        entry.extend_from_slice(priority);
        entry
    };
    let hash_digest = |entry: &[u8]| {
        let mut input = b"\x13\0\0\0klotho-changeset-v1".to_vec();
        input.extend_from_slice(entry);
        input.extend_from_slice(&1u64.to_le_bytes());
        *blake3::hash(&input).as_bytes()
    };
    // F07 §§3.1 and 12.1: frame the recorded metadata and the two stated IDs in the given order.
    let encode_c = |first: &[u8; 32], second: &[u8; 32], digest: &[u8; 32]| {
        let mut input = b"\x10\0\0\0klotho-commit-v1\x04\0\0\0sync\x02\0\0\0".to_vec();
        input.extend_from_slice(first);
        input.extend_from_slice(second);
        input.extend_from_slice(&c.hlc.to_le_bytes());
        for text in [&c.actor, &c.role, &c.session] {
            let len = u32::try_from(text.len()).unwrap();
            input.extend_from_slice(&len.to_le_bytes());
            input.extend_from_slice(text.as_bytes());
        }
        input.extend_from_slice(&[0; 24]); // Five empty Git fields and the empty message.
        input.extend_from_slice(&1u32.to_le_bytes()); // Schema version.
        input.extend_from_slice(&[0; 12]); // Empty origin and foreign provenance.
        input.extend_from_slice(digest);
        input
    };

    let lane_entry = encode_entry(task_2_uid, b"P0");
    let lane_digest = hash_digest(&lane_entry);
    let lane_c = encode_c(&lane_id, &main_id, &lane_digest);
    let expected_lane_id = *blake3::hash(&lane_c).as_bytes();

    let landed = s.st.dag.state_at(Some(c.seq), &s.st.alloc);
    let uid = |nid| s.st.alloc.uid(nid);
    let lane = canon::canonical_state(&lane_state, &uid);
    let main = canon::canonical_state(&main_state, &uid);
    let after = canon::canonical_state(&landed, &uid);
    let header = s.st.dag.header(c);
    let (entries, digest, input, id) = canon::i38p_gate0(&header, &lane, &after);
    assert_eq!(
        entries.as_slice(),
        std::slice::from_ref(&lane_entry),
        "lane-to-sync canonical entries"
    );
    assert_eq!(digest, lane_digest, "lane-to-sync canonical digest");
    assert_eq!(input, lane_c, "lane-to-sync canonical input C");
    assert_eq!(id, expected_lane_id, "lane-to-sync native ID");
    assert_eq!(c.digest, lane_digest, "stored sync digest");
    assert_eq!(
        canon::commit_input(&header, &c.digest),
        lane_c,
        "complete sync canonical input"
    );
    assert_eq!(c.id, expected_lane_id, "stored sync commit ID");

    let main_entry = encode_entry(task_1_uid, b"P4");
    let main_digest = hash_digest(&main_entry);
    let main_c = encode_c(&lane_id, &main_id, &main_digest);
    let expected_main_id = *blake3::hash(&main_c).as_bytes();
    let (wrong_entries, wrong_digest, wrong_c, wrong_id) =
        canon::i38p_gate0(&header, &main, &after);
    assert_eq!(
        wrong_entries,
        [main_entry],
        "main-to-sync canonical entries"
    );
    assert_eq!(wrong_digest, main_digest, "main-to-sync canonical digest");
    assert_eq!(wrong_c, main_c, "main-to-sync canonical input C");
    assert_eq!(wrong_id, expected_main_id, "main-to-sync native ID");
    assert_ne!(wrong_entries, entries, "first parent affects entries");
    assert_ne!(wrong_digest, digest, "first parent affects digest");
    assert_ne!(wrong_c, input, "first parent affects C");
    assert_ne!(wrong_id, id, "first parent affects native ID");

    let reordered_c = encode_c(&main_id, &lane_id, &lane_digest);
    let expected_reordered_id = *blake3::hash(&reordered_c).as_bytes();
    let mut reordered = header.clone();
    reordered.parents.swap(0, 1);
    let (reordered_entries, reordered_digest, actual_c, reordered_id) =
        canon::i38p_gate0(&reordered, &lane, &after);
    assert_eq!(reordered_entries, entries, "parent order preserves entries");
    assert_eq!(reordered_digest, digest, "parent order preserves digest");
    assert_eq!(actual_c, reordered_c, "reordered sync canonical input C");
    assert_eq!(
        reordered_id, expected_reordered_id,
        "reordered sync native ID"
    );
    assert_ne!(actual_c, input, "parent order affects C");
    assert_ne!(reordered_id, id, "parent order affects native ID");

    s.refused(
        Cmd::Sync {
            lane: Some("main".into()),
            check: false,
        },
        orch(),
        "usage",
    );
    ids_verify(&s);
}

#[test]
fn revert_and_cherry_pick_apply_a_commit_three_ways() {
    let mut s = two_tasks();
    let c = s
        .ok(tx(vec![set(1, &[("priority", P::Int(0))])]), orch())
        .commit
        .unwrap();
    s.ok(tx(vec![set(2, &[("priority", P::Int(4))])]), orch());
    let r = s.ok(
        Cmd::Revert {
            commit: format!("s{c}"),
            onto: Some("main".into()),
            mainline: None,
            message: String::new(),
        },
        orch(),
    );
    let rc = &s.st.dag.commits[&r.commit.unwrap()];
    assert_eq!((rc.kind, rc.origin), ("revert", Some(c)));
    assert_eq!(field(&s, "main", 1, "priority"), KState::ABSENT);
    assert_eq!(field(&s, "main", 2, "priority"), prio("P4"));
    // Cherry-pick a lane commit onto main.
    let l = s
        .ok(
            tx(vec![set(2, &[("title", t("renamed"))])]),
            orch_on("lane/x"),
        )
        .commit
        .unwrap();
    let r = s.ok(
        Cmd::CherryPick {
            commit: format!("s{l}"),
            onto: Some("main".into()),
            message: String::new(),
        },
        orch(),
    );
    let pc = &s.st.dag.commits[&r.commit.unwrap()];
    assert_eq!((pc.kind, pc.origin), ("cherry-pick", Some(l)));
    assert_eq!(
        field(&s, "main", 2, "title"),
        KState::Plain(Some(KVal::Value(Value::Text("renamed".into()))))
    );
    ids_verify(&s);
}

/// [F06 §7.4]; [F08 §4]: a live cherry-pick keeps the creator of a source-only node at its existing allocation.
#[test]
fn a_live_cherry_pick_preserves_the_original_creators_actor_and_role() {
    use crate::state::{Creator, State};

    let mut s = S::base();
    let fork = s
        .ok(tx(vec![task("ready", "ready task")]), orch())
        .commit
        .unwrap();
    s.ok(branch("x", "main"), orch());

    let control = Nid(s.st.next_id);
    let destination = s
        .ok(
            tx(vec![node(
                "control",
                "note",
                &[("title", t("destination control"))],
            )]),
            Ctx {
                agent: Some("control-author".into()),
                ..Ctx::default()
            },
        )
        .commit
        .unwrap();
    let control_uid = state(&s, "main").live(control).unwrap().uid;
    let control_creator = Creator {
        actor: "control-author".into(),
        role: String::new(),
    };

    let claim = s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(1))],
            next: false,
            scope: None,
            role: Some("developer".into()),
            agent: Some("lane-author".into()),
            ttl: Some(t("10m")),
            start: false,
            run: None,
            session: false,
        },
        orch_on("lane/x"),
    );
    let [grant] = claim.yields[0].rows.as_slice() else {
        panic!("expected one task lease grant");
    };
    let grant_value = |key| grant.iter().find(|(k, _)| k == key).unwrap().1.as_str();
    assert_eq!(grant_value("task"), "#1");
    assert_eq!(grant_value("branch"), "lane/x");
    assert_eq!(grant_value("holder"), "lane-author");
    assert_eq!(grant_value("role"), "developer");

    let imported = Nid(s.st.next_id);
    let origin = s
        .ok(
            tx(vec![node("picked", "note", &[("title", t("lane note"))])]),
            Ctx {
                lease: Some(grant_value("lease").into()),
                ..Ctx::default()
            },
        )
        .commit
        .unwrap();
    let source = state(&s, "lane/x");
    let uid = source.live(imported).unwrap().uid;
    let creator = Creator {
        actor: "lane-author".into(),
        role: "developer".into(),
    };
    let allocation = (uid, creator.clone(), "lane/x".into(), origin);
    let existence = Key::Node(imported, Aspect::Existence);
    let create = (
        KState::ABSENT,
        KState::Plain(Some(KVal::Live("note".into()))),
    );
    let origin_commit = &s.st.dag.commits[&origin];
    assert_eq!(origin_commit.parents, [fork]);
    assert_eq!(
        (&origin_commit.actor, &origin_commit.role),
        (&creator.actor, &creator.role)
    );
    assert_eq!(origin_commit.changeset.get(&existence), Some(&create));
    assert!(
        !s.st
            .dag
            .state_at(Some(fork), &s.st.alloc)
            .nodes
            .contains_key(&imported)
    );
    assert!(!state(&s, "main").nodes.contains_key(&imported));
    assert!(!source.nodes.contains_key(&control));
    assert_eq!(s.st.alloc.rows[&imported], allocation);
    assert_eq!(s.st.alloc.uids[&imported], uid);
    assert_eq!(s.st.alloc.uidx[&uid], imported);
    let next_id = s.st.next_id;

    let pick = s.run(
        Cmd::CherryPick {
            commit: format!("s{origin}"),
            onto: Some("main".into()),
            message: String::new(),
        },
        fresh_on("main"),
    );
    assert_eq!(pick.outcome, Outcome::Ok, "{:?}", pick.error);
    let picked = pick.commit.expect("the cherry-pick committed");
    assert_eq!(pick.branch.as_deref(), Some("main"));
    assert_eq!((pick.rev, pick.rev_new), (Some(destination), Some(picked)));
    assert_eq!(tip(&s, "main"), Some(picked));
    assert_eq!(tip(&s, "lane/x"), Some(origin));
    let pick_data = data(&pick);
    assert_eq!(pick_data.outcome, "landed");
    assert_eq!(pick_data.origin, Some(origin));
    assert!(pick_data.conflicts.is_empty());
    assert!(pick_data.violations.is_empty());
    assert!(pick_data.staging_ref.is_none());

    let commit = &s.st.dag.commits[&picked];
    assert_eq!((commit.kind, commit.origin), ("cherry-pick", Some(origin)));
    assert_eq!(commit.parents, [destination]);
    assert_eq!(
        (commit.actor.as_str(), commit.role.as_str()),
        ("orch", "orchestrator")
    );
    assert_eq!(commit.changeset.get(&existence), Some(&create));
    assert_eq!(s.st.next_id, next_id);
    assert_eq!(s.st.alloc.rows[&imported], allocation);
    assert_eq!(s.st.alloc.uids[&imported], uid);
    assert_eq!(s.st.alloc.uidx[&uid], imported);

    let assert_note = |view: &State, (n, uid, title, creator), label| {
        let note = view.live(n).unwrap();
        assert_eq!(
            (note.uid, note.kind.as_str(), note.text("title")),
            (uid, "note", Some(title)),
            "{label}"
        );
        assert_eq!(&note.creator, creator, "{label} creator");
    };
    let source = state(&s, "lane/x");
    let lane_note = (imported, uid, "lane note", &creator);
    let control_note = (
        control,
        control_uid,
        "destination control",
        &control_creator,
    );
    assert_note(&source, lane_note, "source note");
    assert!(!source.nodes.contains_key(&control));
    let cached = state(&s, "main");
    let folded = s.st.dag.state_from_scratch(Some(picked), &s.st.alloc);
    assert_note(&cached, control_note, "cached control");
    assert_note(&folded, control_note, "folded control");
    assert_note(&folded, lane_note, "folded picked note");
    ids_verify(&s);
    assert_note(&cached, lane_note, "cached picked note");
}

/// Every merge-family reply lists its merge's hints ([F19 §12.3]; [API §11.7], §11.9, §11.10): V13's `Duplicate` of
/// two task nodes with one title under #1, which a side brought in, shows on a `sync`, on the step-0 sync of a merge
/// into `main` (its `sync.hints`) and on the merge itself, and on a cherry-pick.
#[test]
fn every_merge_family_reply_lists_its_hints() {
    let mut s = S::base();
    s.ok(tx(vec![task("p", "parent")]), orch());
    for l in ["x", "y", "z"] {
        s.ok(branch(l, "main"), orch());
    }
    let dup = |name: &str| tx(vec![child(name, "dup", Target::Id(Nid(1)))]);
    s.ok(dup("m"), orch());
    s.ok(dup("x"), orch_on("lane/x"));
    s.ok(dup("y"), orch_on("lane/y"));
    let c = s.ok(dup("z"), orch_on("lane/z")).commit.unwrap();
    let hints = |r: &crate::api::Reply| data(r).hints.clone();
    let sync = s.ok(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        fresh_on("lane/x"),
    );
    let into_main = s.ok(merge("lane/y", "main"), fresh_on("lane/y"));
    let step0 = data(&into_main)
        .sync
        .as_ref()
        .expect("a step-0 sync")
        .hints
        .clone();
    let pick = s.ok(
        Cmd::CherryPick {
            commit: format!("s{c}"),
            onto: Some("main".into()),
            message: String::new(),
        },
        fresh_on("main"),
    );
    let h = |a: u32, b: u32| {
        vec![(
            "Duplicate".to_string(),
            format!("#{a} and #{b} are task nodes with the same title under #1"),
        )]
    };
    assert_eq!(
        (hints(&sync), step0, hints(&into_main), hints(&pick)),
        (h(3, 2), h(4, 2), h(4, 2), h(5, 4)),
        "sync, step 0, merge into main, cherry-pick"
    );
    ids_verify(&s);
}

/// OQ-A-13 F3: the origin walk ([`crate::dag::Dag::origin`]) compares a hierarchy value canonically, as (live, flat):
/// `absent` equals no live value and is not a live root with no order. Deleting #2, a root, changes its key, and the
/// revert that brings it back produces its value again, so the revert is its origin, as the delete is of `absent`; and
/// the delete's tip holds `absent`, not a live root.
#[test]
fn the_origin_walk_compares_absent_canonically() {
    let mut s = two_tasks();
    let d = s
        .ok(
            tx(vec![Stmt::Delete {
                target: Target::Id(Nid(2)),
                policy: None,
                replaced_by: None,
                release: false,
                reason: Some("gone".into()),
            }]),
            orch(),
        )
        .commit
        .unwrap();
    let r = s
        .ok(
            Cmd::Revert {
                commit: format!("s{d}"),
                onto: Some("main".into()),
                mainline: None,
                message: String::new(),
            },
            orch(),
        )
        .commit
        .unwrap();
    assert_eq!(
        state(&s, "main").live(Nid(2)).map(|x| x.parent),
        Some(None),
        "#2 is back at the root"
    );
    let (dag, alloc) = (&s.st.dag, &s.st.alloc);
    let id = |c: u64| (dag.commits[&c].hlc, dag.commits[&c].id);
    assert_eq!(
        (
            dag.origin(Some(r), Nid(2), alloc),
            dag.origin(Some(d), Nid(2), alloc)
        ),
        (id(r), id(d)),
        "the revert produced #2's live root, the delete its absent value"
    );
    assert_eq!(
        (
            dag.origin_among(&[d], Nid(2), false, &None, alloc),
            dag.origin_among(&[d], Nid(2), true, &None, alloc)
        ),
        (id(d), (0, [0; 32])),
        "the delete's tip holds absent, not a live root"
    );
}

#[test]
fn reverting_a_creation_leaves_a_tombstone_and_dependents_refuse() {
    let mut s = S::base();
    let c1 = s.ok(tx(vec![task("a", "task a")]), orch()).commit.unwrap();
    // DM-017: the revert of the creation deletes the node with the empty reason and no replacement.
    let mut t = S { st: s.st.clone() };
    t.ok(
        Cmd::Revert {
            commit: format!("s{c1}"),
            onto: Some("main".into()),
            mainline: None,
            message: String::new(),
        },
        orch(),
    );
    let st = state(&t, "main");
    let x = &st.nodes[&Nid(1)];
    assert!(!x.live());
    assert_eq!(x.tomb.as_ref().unwrap().reason.as_deref(), Some(""));
    ids_verify(&t);
    // DM-008: a later commit added a child of the node c1 created.
    let c2 = s
        .ok(tx(vec![child("b", "child", Target::Id(Nid(1)))]), orch())
        .commit
        .unwrap();
    let r = s.refused(
        Cmd::Revert {
            commit: format!("s{c1}"),
            onto: Some("main".into()),
            mainline: None,
            message: String::new(),
        },
        orch(),
        "revert_refused",
    );
    let e = r.error.unwrap();
    assert_eq!(e.get_str("case"), Some("dependents"));
    assert_eq!(
        e.get("dependents"),
        Some(&crate::err::Kv::List(vec![crate::err::Kv::Commit(c2)]))
    );
}

#[test]
fn reverts_of_syncs_and_merges_are_refused() {
    let mut s = two_tasks();
    s.ok(tx(vec![set(2, &[("priority", P::Int(0))])]), orch());
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(4))])]),
        orch_on("lane/x"),
    );
    let r = s.ok(merge("lane/x", "main"), orch());
    let sync = data(&r).sync.as_ref().unwrap().commit.unwrap();
    let m = r.commit.unwrap();
    let rev = |c: u64, mainline: Option<u32>| Cmd::Revert {
        commit: format!("s{c}"),
        onto: Some("main".into()),
        mainline,
        message: String::new(),
    };
    let e = s
        .refused(rev(sync, None), orch(), "revert_refused")
        .error
        .unwrap();
    assert_eq!(e.get_str("case"), Some("sync"));
    let e = s
        .refused(rev(m, None), orch(), "revert_refused")
        .error
        .unwrap();
    assert_eq!(e.get_str("case"), Some("mainline"));
    s.refused(rev(m, Some(2)), orch(), "usage");
    // `--mainline 1`: the merge's changes against main's parent are undone.
    s.ok(rev(m, Some(1)), orch());
    assert_eq!(field(&s, "main", 1, "priority"), KState::ABSENT);
    assert_eq!(field(&s, "main", 2, "priority"), prio("P0"));
    ids_verify(&s);
}

#[test]
fn a_revert_whose_node_is_gone_stages_not_found() {
    let mut s = S::base();
    s.ok(tx(vec![task("a", "task a")]), orch());
    let c = s
        .ok(tx(vec![set(1, &[("priority", P::Int(0))])]), orch())
        .commit
        .unwrap();
    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(1)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: Some("gone".into()),
        }]),
        orch(),
    );
    let before = tip(&s, "main");
    let r = s.run(
        Cmd::Revert {
            commit: format!("s{c}"),
            onto: Some("main".into()),
            mainline: None,
            message: String::new(),
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.violations[0].class, "NotFound");
    assert_eq!(d.violations[0].key, "#1.priority");
    let g = d.staging_ref.clone().unwrap();
    assert!(g.starts_with("merge/main/from/c") && g.len() == "merge/main/from/c".len() + 64);
    assert_eq!(tip(&s, "main"), before);
    // [F12 §6.5] "On a violation's key": the `NotFound` key keeps main's value (ours), and the revert lands.
    s.ok(resolve("#1.priority", Take::Ours), fresh_on(&g));
    let src = &g["merge/main/from/".len()..];
    let r = s.run(continue_(src, "main"), fresh_on("main"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(d.violations.is_empty(), "{:?}", d.violations);
    let m = &s.st.dag.commits[&tip(&s, "main").unwrap()];
    assert_eq!(
        (m.kind, m.parents.clone(), m.origin),
        ("revert", vec![before.unwrap()], Some(c))
    );
    assert!(state(&s, "main").live(Nid(1)).is_none());
    assert!(s.st.dag.live(&g).is_none(), "G is deleted");
    ids_verify(&s);
}

#[test]
fn a_revert_with_a_scalar_mismatch_lands_a_field_edit() {
    let mut s = two_tasks();
    s.ok(tx(vec![set(1, &[("priority", P::Int(1))])]), orch());
    let c = s
        .ok(tx(vec![set(1, &[("priority", P::Int(0))])]), orch())
        .commit
        .unwrap();
    s.ok(tx(vec![set(1, &[("priority", P::Int(3))])]), orch());
    let before = tip(&s, "main").unwrap();

    let r = s.run(
        Cmd::Revert {
            commit: format!("s{c}"),
            onto: Some("main".into()),
            mainline: None,
            message: String::new(),
        },
        orch(),
    );
    assert_eq!((r.outcome, r.exit), (Outcome::Ok, 0), "{:?}", r.error);
    let d = data(&r);
    assert_eq!(
        d.conflicts,
        vec![("#1.priority".to_string(), "FieldEdit".to_string())]
    );
    assert!(d.violations.is_empty(), "{:?}", d.violations);
    assert!(d.staging_ref.is_none(), "{:?}", d.staging_ref);

    let landed = r.commit.unwrap();
    assert_eq!(tip(&s, "main"), Some(landed));
    let commit = &s.st.dag.commits[&landed];
    assert_eq!(
        (commit.kind, commit.parents.as_slice(), commit.origin),
        ("revert", [before].as_slice(), Some(c))
    );

    let KState::Conflict(conflict) = field(&s, "main", 1, "priority") else {
        panic!("the landed priority must hold a conflict value");
    };
    assert_eq!(conflict.class, "FieldEdit");
    assert_eq!(
        conflict.base,
        Some(KVal::Value(Value::Enum("P0".into()))),
        "reverted value is the base"
    );
    assert_eq!(
        conflict.ours,
        Some(KVal::Value(Value::Enum("P3".into()))),
        "tip value is ours"
    );
    assert_eq!(
        conflict.theirs,
        Some(KVal::Value(Value::Enum("P1".into()))),
        "prior value is theirs"
    );
    ids_verify(&s);
}

#[test]
fn undo_and_op_restore_move_refs_back() {
    let mut s = S::base();
    let c1 = s.ok(tx(vec![task("a", "task a")]), orch()).commit.unwrap();
    let c2 = s
        .ok(tx(vec![set(1, &[("priority", P::Int(0))])]), orch())
        .commit
        .unwrap();
    s.refused(
        Cmd::Undo {
            ref_: Some("main".into()),
            n: None,
            expect: Some(format!("s{c1}")),
        },
        orch(),
        "E402",
    );
    let r = s.ok(
        Cmd::Undo {
            ref_: Some("main".into()),
            n: None,
            expect: Some(format!("s{c2}")),
        },
        orch(),
    );
    match &r.data {
        Data::Undo(u) => assert_eq!((u.old, u.new, u.moved_back), (Some(c2), Some(c1), 1)),
        other => panic!("{other:?}"),
    }
    assert_eq!(tip(&s, "main"), Some(c1));
    s.refused(
        Cmd::Undo {
            ref_: Some("main".into()),
            n: Some(9),
            expect: None,
        },
        orch(),
        "E301",
    );
    // main@3 is the value before c1, zero ([F12 §3.5]).
    let e = s
        .refused(
            Cmd::Undo {
                ref_: Some("main".into()),
                n: Some(3),
                expect: None,
            },
            orch(),
            "E301",
        )
        .error
        .unwrap();
    assert!(e.detail.contains("zero value"), "{}", e.detail);
    // `restore_seq` names a commit seq; a ref move no commit carries lies after the newest commit appended before it.
    // The undo above lies after c2; `lane/x` is created after c2 at c1, c3 lands on it, and `lane/late` is created
    // after c3.
    s.ok(branch("x", "main"), orch());
    let c3 = s
        .ok(
            tx(vec![set(1, &[("priority", P::Int(4))])]),
            orch_on("lane/x"),
        )
        .commit
        .unwrap();
    s.ok(branch("late", "main"), orch());
    // At c1: `main` at c1 (c2 and the undo lie after it), and neither lane exists.
    let dry = s.ok(
        Cmd::OpRestore { seq: c1 },
        Ctx {
            dry: true,
            ..orch()
        },
    );
    assert_eq!(dry.outcome, Outcome::Dry);
    assert!(
        s.st.dag.live("lane/late").is_some(),
        "a dry run moves nothing"
    );
    let r = s.ok(Cmd::OpRestore { seq: c1 }, orch());
    match (&dry.data, &r.data) {
        (Data::OpRestore(p), Data::OpRestore(d)) => {
            assert_eq!(p.moved, d.moved, "the dry run lists what the run moves");
            assert!(
                d.moved.contains(&("lane/late".into(), Some(c1), None)),
                "{:?}",
                d.moved
            );
            assert!(
                d.moved.contains(&("lane/x".into(), Some(c3), None)),
                "{:?}",
                d.moved
            );
            assert!(
                !d.moved.iter().any(|m| m.0 == "main"),
                "main is at c1 already"
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(s.st.dag.live("lane/late").is_none() && s.st.dag.live("lane/x").is_none());
    // Back to c3: `lane/x` (deleted after c3, still held) is restored at its tip c3, `main` stays at c1 (its undo lies
    // before c3), and `lane/late`, created after c3, stays deleted.
    let r = s.ok(Cmd::OpRestore { seq: c3 }, orch());
    match &r.data {
        Data::OpRestore(d) => assert_eq!(d.moved, vec![("lane/x".into(), None, Some(c3))]),
        other => panic!("{other:?}"),
    }
    assert_eq!(tip(&s, "lane/x"), Some(c3));
    assert_eq!(tip(&s, "main"), Some(c1));
    assert!(s.st.dag.live("lane/late").is_none());
    // Restoring the same seq again moves nothing and records nothing.
    let r = s.ok(Cmd::OpRestore { seq: c3 }, fresh_on("main"));
    match &r.data {
        Data::OpRestore(d) => assert!(d.moved.is_empty(), "{:?}", d.moved),
        other => panic!("{other:?}"),
    }
    // A seq beyond the newest commit names nothing.
    s.refused(Cmd::OpRestore { seq: c3 + 1 }, orch(), "E301");
    ids_verify(&s);
}

/// `op restore` of the newest seq takes back the ref moves made since that commit: a name a later ref took is freed for
/// the ref restored under it, and a deleted ref's task leases end (LE-008).
#[test]
fn op_restore_frees_a_retaken_name_and_ends_leases() {
    let mut s = two_tasks();
    let c = s
        .ok(
            tx(vec![set(1, &[("priority", P::Int(1))])]),
            orch_on("lane/x"),
        )
        .commit
        .unwrap();
    let old_id = s.st.dag.live("lane/x").unwrap().id;
    s.ok(
        Cmd::BranchDelete {
            name: "lane/x".into(),
            force: true,
        },
        orch(),
    );
    // A new command (the first `branch x` would replay under the default key).
    s.ok(branch("x", "main"), fresh_on("main"));
    let new_id = s.st.dag.live("lane/x").unwrap().id;
    assert_ne!(old_id, new_id);
    s.ok(branch("y", "main"), orch());
    s.ok(
        Cmd::Claim {
            ids: vec![Target::Id(Nid(2))],
            next: false,
            scope: None,
            role: None,
            agent: Some("dev".into()),
            ttl: Some(t("10m")),
            start: false,
            run: None,
            session: false,
        },
        orch_on("lane/y"),
    );
    let lease =
        s.st.leases
            .values()
            .find(|l| l.branch == "lane/y")
            .map(|l| l.id)
            .expect("a lease on lane/y");
    let r = s.ok(Cmd::OpRestore { seq: c }, orch());
    match &r.data {
        Data::OpRestore(d) => {
            let main_tip = tip(&s, "main");
            assert_eq!(
                d.moved,
                vec![
                    ("lane/x".into(), main_tip, None),
                    ("lane/y".into(), main_tip, None),
                    ("lane/x".into(), None, Some(c)),
                ]
            );
        }
        other => panic!("{other:?}"),
    }
    let x = s.st.dag.live("lane/x").unwrap();
    assert_eq!(
        (x.id, x.tip),
        (old_id, Some(c)),
        "the old lane/x is back under its name"
    );
    assert!(s.st.dag.live("lane/y").is_none());
    assert_eq!(
        s.st.leases[&lease].ended,
        Some(crate::lease::EndReason::BranchDeleted),
        "LE-008"
    );
    ids_verify(&s);
}

#[test]
fn a_keyed_merge_replays() {
    let mut s = two_tasks();
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(1))])]),
        orch_on("lane/x"),
    );
    let ctx = Ctx {
        key: Some("m1".into()),
        ..orch()
    };
    let a = s.ok(merge("lane/x", "main"), ctx.clone());
    let n = s.st.commit_seq;
    let b = s.ok(merge("lane/x", "main"), ctx);
    assert_eq!(b.outcome, Outcome::Replayed);
    assert_eq!(s.st.commit_seq, n);
    assert_eq!((b.commit, &b.data), (a.commit, &a.data));
}

fn branch_replay_tx() -> Cmd {
    tx(vec![node("n", "note", &[("title", t("branch replay"))])])
}

fn delete_replay_lane() -> Cmd {
    Cmd::BranchDelete {
        name: "lane/x".into(),
        force: false,
    }
}

fn ref_tips(s: &S) -> Vec<(u32, Option<u64>, bool)> {
    s.st.dag
        .refs
        .values()
        .map(|r| (r.id, r.tip, r.deleted))
        .collect()
}

fn assert_branch_key_refusal(s: &mut S, ctx: Ctx, original: u64) {
    use crate::err::Kv;

    let counters = (s.st.commit_seq, s.st.next_id, s.st.idem.entries.len());
    let tips = ref_tips(s);
    let key = Kv::from(ctx.key.clone());
    let reply = s.refused(branch_replay_tx(), ctx, "E408");
    assert_eq!(reply.exit, 9);
    let error = reply.error.unwrap();
    assert_eq!(error.get("key"), Some(&key));
    let recorded = error.get("original").unwrap();
    assert_eq!(recorded.member("rev"), Some(&Kv::Int(original as i64)));
    assert_eq!(recorded.member("commit"), Some(&Kv::Commit(original)));
    assert_eq!(recorded.member("ref").and_then(Kv::as_str), Some("lane/x"));
    assert_eq!(
        counters,
        (s.st.commit_seq, s.st.next_id, s.st.idem.entries.len())
    );
    assert_eq!(tips, ref_tips(s));
}

fn assert_branch_key_replay(s: &mut S, ctx: Ctx, branch: &str, original: &Reply) {
    let counters = (s.st.commit_seq, s.st.next_id, s.st.idem.entries.len());
    let tips = ref_tips(s);
    let before = tip(s, branch);
    let replay = s.run(branch_replay_tx(), ctx);
    assert_eq!(
        (replay.outcome, replay.exit),
        (Outcome::Replayed, 0),
        "{branch}: {:?}",
        replay.error
    );
    assert_eq!(replay.branch.as_deref(), Some(branch));
    assert_eq!(replay.rev, before);
    assert_eq!(
        (replay.commit, replay.rev_new),
        (original.commit, original.commit)
    );
    assert_eq!(replay.diff, original.diff);
    assert!(replay.statements.is_empty());
    assert_eq!(
        counters,
        (s.st.commit_seq, s.st.next_id, s.st.idem.entries.len())
    );
    assert_eq!(tips, ref_tips(s));
}

/// [API §7.4] rows 3 and 5 use the caller ref's coverage of the original ref-local sequence.
#[test]
fn explicit_key_replay_requires_absorbing_the_recorded_commit() {
    let mut s = two_tasks();
    let earlier = s
        .ok(
            tx(vec![set(1, &[("priority", P::Int(1))])]),
            orch_on("lane/x"),
        )
        .commit
        .unwrap();
    assert_eq!(s.ok(branch("y", "lane/x"), orch()).outcome, Outcome::Ok);
    let keyed_on = |branch| Ctx {
        key: Some("branch-retry".into()),
        ..orch_on(branch)
    };

    let original = s.ok(branch_replay_tx(), keyed_on("lane/x"));
    assert_eq!(original.outcome, Outcome::Ok);
    let seq = original.commit.unwrap();
    let old = &s.st.dag.commits[&earlier];
    let recorded = &s.st.dag.commits[&seq];
    assert_eq!(recorded.ref_id, s.st.dag.live("lane/x").unwrap().id);
    assert_eq!(old.ref_id, recorded.ref_id);
    assert!(old.ref_seq < recorded.ref_seq);

    assert_branch_key_refusal(&mut s, keyed_on("main"), seq);
    let landed = s.ok(merge("lane/x", "main"), orch());
    assert_eq!(data(&landed).outcome, "landed");
    assert!(s.st.dag.ancestors(tip(&s, "main")).contains(&seq));
    assert_eq!(tip(&s, "lane/y"), Some(earlier));
    assert!(!s.st.dag.ancestors(tip(&s, "lane/y")).contains(&seq));
    assert_branch_key_refusal(&mut s, keyed_on("lane/y"), seq);
    assert_branch_key_replay(&mut s, keyed_on("main"), "main", &original);

    assert_eq!(s.ok(delete_replay_lane(), orch()).outcome, Outcome::Ok);
    assert!(s.st.dag.live("lane/x").is_none());
    assert_branch_key_replay(&mut s, keyed_on("main"), "main", &original);
}

fn fresh_default_branch_tx(s: &mut S, branch: &str) -> Reply {
    let seq = s.st.commit_seq + 1;
    let next_id = s.st.next_id + 1;
    let id = s.st.dag.live(branch).unwrap().id;
    let mut tips = ref_tips(s);
    tips.iter_mut().find(|r| r.0 == id).unwrap().1 = Some(seq);

    let reply = s.run(branch_replay_tx(), orch_on(branch));
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Ok, 0),
        "{branch}: {:?}",
        reply.error
    );
    assert_eq!(reply.branch.as_deref(), Some(branch));
    assert_eq!((reply.commit, reply.rev_new), (Some(seq), Some(seq)));
    assert_eq!((s.st.commit_seq, s.st.next_id), (seq, next_id));
    assert_eq!(ref_tips(s), tips);
    reply
}

/// [API §7.2] and §7.4 row 1: a different branch name gives the same command a fresh default key.
#[test]
fn default_key_runs_again_on_a_different_branch_name() {
    let mut s = two_tasks();
    assert_eq!(s.ok(branch("y", "main"), orch()).outcome, Outcome::Ok);
    let original = fresh_default_branch_tx(&mut s, "lane/x");
    assert_branch_key_replay(&mut s, orch_on("lane/x"), "lane/x", &original);
    assert!(
        !s.st
            .dag
            .ancestors(tip(&s, "lane/y"))
            .contains(&original.commit.unwrap())
    );
    let unrelated = fresh_default_branch_tx(&mut s, "lane/y");
    assert_branch_key_replay(&mut s, orch_on("lane/y"), "lane/y", &unrelated);

    let landed = s.ok(merge("lane/x", "main"), orch());
    assert_eq!(data(&landed).outcome, "landed");
    assert!(
        s.st.dag
            .ancestors(tip(&s, "main"))
            .contains(&original.commit.unwrap())
    );
    let absorbed = fresh_default_branch_tx(&mut s, "main");
    assert_branch_key_replay(&mut s, orch_on("main"), "main", &absorbed);
}

/// [API §7.4] rows 3 and 5: reusing the name retains the default key and tests the replacement ref's coverage.
#[test]
fn default_key_on_a_recreated_name_checks_the_old_ref() {
    let mut s = two_tasks();
    assert_eq!(s.ok(branch("y", "main"), orch()).outcome, Outcome::Ok);
    let original = fresh_default_branch_tx(&mut s, "lane/x");
    let seq = original.commit.unwrap();
    let old = s.st.dag.live("lane/x").unwrap().id;
    let landed = s.ok(merge("lane/x", "main"), orch());
    assert_eq!(data(&landed).outcome, "landed");
    assert_eq!(s.ok(delete_replay_lane(), orch()).outcome, Outcome::Ok);
    assert!(s.st.dag.live("lane/x").is_none());

    assert_eq!(
        s.ok(branch("x", "lane/y"), fresh_on("main")).outcome,
        Outcome::Ok
    );
    let replacement = s.st.dag.live("lane/x").unwrap().id;
    assert_ne!(replacement, old);
    assert!(!s.st.dag.ancestors(tip(&s, "lane/x")).contains(&seq));
    assert_branch_key_refusal(&mut s, orch_on("lane/x"), seq);

    assert_eq!(
        s.ok(delete_replay_lane(), fresh_on("main")).outcome,
        Outcome::Ok
    );
    assert!(s.st.dag.live("lane/x").is_none());
    assert_eq!(
        s.ok(branch("x", "main"), fresh_on("main")).outcome,
        Outcome::Ok
    );
    let absorbed = s.st.dag.live("lane/x").unwrap().id;
    assert_ne!(absorbed, old);
    assert_ne!(absorbed, replacement);
    assert!(s.st.dag.ancestors(tip(&s, "lane/x")).contains(&seq));
    assert_branch_key_replay(&mut s, orch_on("lane/x"), "lane/x", &original);
}

/// Two lanes that each set `priority` of task #1 from its base R, then merge each other's first commit and resolve:
/// `lane/a` keeps `ra`, `lane/b` keeps `rb` (either may be `None`, leaving the conflict value). The next merge of
/// `lane/b` into `lane/a` has two LCAs ([F12 §5.8]).
fn criss_cross(ra: Option<Take>, rb: Option<Take>) -> (S, crate::api::Reply) {
    let mut s = criss_crossed(ra, rb);
    let r = s.ok(merge("lane/b", "lane/a"), orch());
    (s, r)
}

/// [`criss_cross`]'s store before its last merge.
fn criss_crossed(ra: Option<Take>, rb: Option<Take>) -> S {
    let mut s = S::base();
    s.ok(tx(vec![task("k", "task k"), task("m", "task m")]), orch());
    for l in ["a", "b"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(0))])]),
        orch_on("lane/a"),
    );
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(4))])]),
        orch_on("lane/b"),
    );
    s.ok(branch("a1", "lane/a"), orch());
    s.ok(branch("b1", "lane/b"), orch());
    s.ok(merge("lane/b1", "lane/a"), orch());
    s.ok(merge("lane/a1", "lane/b"), orch());
    if let Some(t) = ra {
        s.ok(resolve("#1.priority", t), fresh_on("lane/a"));
    }
    if let Some(t) = rb {
        s.ok(resolve("#1.priority", t), fresh_on("lane/b"));
    }
    s
}

/// VBC-2 ([F12 §5.8]): different resolutions land a conflict whose base is the common root's value. This also
/// holds when one side resolves back to the root's value, since that side still changed the virtual base.
#[test]
fn vbc_2_resolved_differently_conflicts() {
    let mut unresolved = S::base();
    unresolved.ok(
        tx(vec![node(
            "k",
            "task",
            &[("title", t("task k")), ("priority", P::Int(1))],
        )]),
        orch(),
    );
    assert_eq!(field(&unresolved, "main", 1, "priority"), prio("P1"));
    for (name, lane, priority) in [("a", "lane/a", 0), ("b", "lane/b", 4)] {
        unresolved.ok(branch(name, "main"), orch());
        unresolved.ok(
            tx(vec![set(1, &[("priority", P::Int(priority))])]),
            orch_on(lane),
        );
    }

    // The reciprocal merges make these two incomparable commits the maximal common ancestors.
    let mut expected_lcas = [
        tip(&unresolved, "lane/a").unwrap(),
        tip(&unresolved, "lane/b").unwrap(),
    ];
    expected_lcas.sort_by_key(|seq| {
        let c = &unresolved.st.dag.commits[seq];
        (c.generation, c.id)
    });
    unresolved.ok(branch("a1", "lane/a"), orch());
    unresolved.ok(branch("b1", "lane/b"), orch());
    unresolved.ok(merge("lane/b1", "lane/a"), orch());
    unresolved.ok(merge("lane/a1", "lane/b"), orch());

    let key = Key::Node(Nid(1), Aspect::Field("priority".into()));
    let value = |p: &str| Some(KVal::Value(Value::Enum(p.into())));
    for (take, ours) in [(Take::Ours, "P0"), (Take::Base, "P1")] {
        let mut s = S {
            st: unresolved.st.clone(),
        };
        s.ok(resolve("#1.priority", take), fresh_on("lane/a"));
        s.ok(resolve("#1.priority", Take::Ours), fresh_on("lane/b"));
        assert_eq!(field(&s, "lane/a", 1, "priority"), prio(ours));
        assert_eq!(field(&s, "lane/b", 1, "priority"), prio("P4"));
        let dst = tip(&s, "lane/a").unwrap();
        let src = tip(&s, "lane/b").unwrap();

        let r = s.ok(merge("lane/b", "lane/a"), orch());
        let d = data(&r);
        assert_eq!(d.lca, expected_lcas, "ordered Store reply LCAs");
        assert!(d.virtual_base);
        assert_eq!(r.outcome, Outcome::Ok);
        assert_eq!(
            (d.src.as_str(), d.into.as_str(), d.outcome),
            ("lane/b", "lane/a", "landed")
        );
        assert!(d.sync.is_none() && d.staging_ref.is_none() && d.violations.is_empty());
        let landed = tip(&s, "lane/a").unwrap();
        assert_ne!(landed, dst);
        assert_eq!(tip(&s, "lane/b"), Some(src));
        assert_eq!(r.commit, Some(landed));
        assert_eq!(r.rev_new, Some(landed));
        assert_eq!(s.st.dag.commits[&landed].parents, [dst, src]);
        assert_eq!(
            d.conflicts,
            [("#1.priority".to_string(), "FieldEdit".to_string())],
            "Store reply must report the virtual-base conflict for {ours} versus P4"
        );

        let folded = s.st.dag.state_from_scratch(Some(landed), &s.st.alloc);
        assert_eq!(
            folded.kstate(&key),
            KState::Conflict(Box::new(Conflict {
                class: "FieldEdit".into(),
                base: value("P1"),
                ours: value(ours),
                theirs: value("P4"),
                prov: None,
                images: [None, None, None],
            })),
            "folded merge must preserve the conflict for {ours} versus P4"
        );
        ids_verify(&s);
    }
}

/// VBC-1: both sides resolved identically: clean.
#[test]
fn vbc_1_resolved_identically_is_clean() {
    // lane/a keeps its own P0 (ours); lane/b takes lane/a's P0 (theirs).
    let (s, r) = criss_cross(Some(Take::Ours), Some(Take::Theirs));
    assert!(data(&r).conflicts.is_empty(), "{:?}", data(&r).conflicts);
    assert_eq!(field(&s, "lane/a", 1, "priority"), prio("P0"));
}

/// VBC-3: one side holds the virtual base's conflict value unchanged, the other resolved: clean, the resolving side's
/// value (RVB-2, RVB-3), for both lanes. The virtual base orders its conflict value's sides by the LCAs' (gen, id), and
/// a lane's own conflict has its own value as `ours`; [F12 §5.4]'s ≈ equates the two orientations (spec sync 2b,
/// S2B-F-6; R36), so the untouched side is untouched whichever lane it is.
#[test]
fn vbc_3_one_side_untouched_takes_the_resolution() {
    // lane/a leaves its conflict (ours P0, theirs P4) and lane/b resolves to its P4: lane/b's value lands (RVB-2).
    let (s1, r1) = criss_cross(None, Some(Take::Ours));
    assert!(data(&r1).virtual_base);
    assert!(data(&r1).conflicts.is_empty(), "{:?}", data(&r1).conflicts);
    assert_eq!(field(&s1, "lane/a", 1, "priority"), prio("P4"));
    ids_verify(&s1);
    // lane/a resolves to its P0 and lane/b leaves its conflict (ours P4, theirs P0): lane/a's value stays (RVB-3).
    let (s2, r2) = criss_cross(Some(Take::Ours), None);
    assert!(data(&r2).virtual_base);
    assert!(data(&r2).conflicts.is_empty(), "{:?}", data(&r2).conflicts);
    assert_eq!(field(&s2, "lane/a", 1, "priority"), prio("P0"));
    ids_verify(&s2);
}

/// RVB-1 (MR-001): equivalent unresolved values stay in the destination's orientation in both merge directions.
#[test]
fn rvb_1_equivalent_unresolved_priority_conflicts_stay_unresolved() {
    use crate::{canon, state::Alloc, vcs::Bases};
    use std::collections::BTreeMap;

    let priority_key = Key::Node(Nid(1), Aspect::Field("priority".into()));
    let title_aspect = Aspect::Field("title".into());
    let title_key = Key::Node(Nid(2), title_aspect.clone());
    let title = |text: &str| KState::Plain(Some(KVal::Value(Value::Text(text.into()))));
    let before_title = title("task m");
    let new_title = "retitled task m";
    let after_title = title(new_title);
    let conflicts = |ours: &str, theirs: &str| {
        KState::Conflict(Box::new(Conflict {
            class: "FieldEdit".into(),
            base: None,
            ours: Some(KVal::Value(Value::Enum(ours.into()))),
            theirs: Some(KVal::Value(Value::Enum(theirs.into()))),
            prov: None,
            images: [None, None, None],
        }))
    };
    for (dst, src, ours, theirs) in [
        ("lane/a", "lane/b", "P0", "P4"),
        ("lane/b", "lane/a", "P4", "P0"),
    ] {
        let mut s = criss_crossed(None, None);
        s.ok(tx(vec![set(2, &[("title", t(new_title))])]), orch_on(src));
        let dst_tip = tip(&s, dst).unwrap();
        let src_tip = tip(&s, src).unwrap();
        let expected_priority = conflicts(ours, theirs);
        assert_eq!(field(&s, dst, 1, "priority"), expected_priority);
        assert_eq!(field(&s, src, 1, "priority"), conflicts(theirs, ours));
        assert_eq!(field(&s, dst, 2, "title"), before_title);
        assert_eq!(field(&s, src, 2, "title"), after_title);

        let dag = &s.st.dag;
        let mut predecessors = [
            (tip(&s, "lane/a1").unwrap(), "P0"),
            (tip(&s, "lane/b1").unwrap(), "P4"),
        ];
        predecessors.sort_by_key(|&(seq, _)| {
            let commit = &dag.commits[&seq];
            (commit.generation, commit.id)
        });
        let [(first, first_priority), (second, second_priority)] = predecessors;
        let expected_lcas = [first, second];
        for (seq, p) in predecessors {
            assert_eq!(
                dag.state_at(Some(seq), &s.st.alloc).kstate(&priority_key),
                prio(p),
                "priority of preserved LCA s{seq}"
            );
        }
        let uid = |n: Nid| s.st.alloc.uid(n);
        let mut bases = Bases::new(dag, &s.st.alloc, &uid, &|_| None);
        let base = bases.base(Some(dst_tip), Some(src_tip), None);
        assert_eq!(base.lcas, expected_lcas);
        assert!(base.virtual_base);
        assert_eq!(
            base.st.kstate(&priority_key),
            conflicts(first_priority, second_priority),
            "RVB-1 virtual base priority"
        );

        let reply = s.ok(merge(src, dst), orch());
        let report = data(&reply);
        assert_eq!(reply.outcome, Outcome::Ok);
        assert_eq!(
            (report.src.as_str(), report.into.as_str(), report.outcome),
            (src, dst, "landed")
        );
        assert_eq!(report.lca, expected_lcas, "ordered Store reply LCAs");
        assert!(report.virtual_base);
        assert!(report.violations.is_empty());
        assert!(report.sync.is_none() && report.staging_ref.is_none());
        let landed = tip(&s, dst).unwrap();
        assert_eq!(tip(&s, src), Some(src_tip));
        assert_eq!(reply.commit, Some(landed));
        assert_eq!(reply.rev_new, Some(landed));
        let dag = &s.st.dag;
        let commit = &dag.commits[&landed];
        assert_eq!(commit.parents, [dst_tip, src_tip]);
        let folded = dag.state_from_scratch(Some(landed), &s.st.alloc);
        assert_eq!(
            folded.kstate(&priority_key),
            expected_priority,
            "RVB-1 landed priority for {src} into {dst}"
        );
        assert_eq!(folded.kstate(&title_key), after_title);
        assert_eq!(
            report.conflicts,
            [],
            "RVB-1 reply conflicts for {src} into {dst}"
        );
        assert_eq!(
            commit.changeset,
            BTreeMap::from([(
                title_key.clone(),
                (before_title.clone(), after_title.clone()),
            )]),
            "RVB-1 first-parent changeset for {src} into {dst}"
        );
        assert!(commit.resolves.is_empty());

        let first_parent = dag.state_from_scratch(Some(dst_tip), &s.st.alloc);
        let uid = |n: Nid| s.st.alloc.uid(n);
        let canonical_title = canon::node_ckey(uid(Nid(2)), &title_aspect, &uid, false);
        let before = canon::kstate_cval(&title_aspect, &before_title, &uid).unwrap();
        let after = canon::kstate_cval(&title_aspect, &after_title, &uid).unwrap();
        assert_eq!(
            canon::entries(
                &canon::canonical_state(&first_parent, &uid),
                &canon::canonical_state(&folded, &uid),
            ),
            [canon::entry(&canonical_title, Some(&before), Some(&after))],
            "RVB-1 canonical first-parent entries for {src} into {dst}"
        );
        ids_verify(&s);
    }
}

/// VBC-4: two LCAs agree on an untouched title, and the ordinary merge reports no conflict.
#[test]
fn vbc_4_an_untouched_key_lands_cleanly() {
    let mut s = criss_crossed(Some(Take::Ours), Some(Take::Theirs));
    let dst = tip(&s, "lane/a").unwrap();
    let src = tip(&s, "lane/b").unwrap();
    let dag = &s.st.dag;
    // The preserved lane tips are the two incomparable commits used by the reciprocal merges.
    let mut expected_lcas = [tip(&s, "lane/a1").unwrap(), tip(&s, "lane/b1").unwrap()];
    expected_lcas.sort_by_key(|seq| {
        let commit = &dag.commits[seq];
        (commit.generation, commit.id)
    });
    assert_eq!(dag.lcas(Some(dst), Some(src)), expected_lcas);

    let key = Key::Node(Nid(2), Aspect::Field("title".into()));
    let expected_title = KState::Plain(Some(KVal::Value(Value::Text("task m".into()))));
    for (role, seq) in [
        ("first LCA", expected_lcas[0]),
        ("second LCA", expected_lcas[1]),
        ("destination tip", dst),
        ("source tip", src),
    ] {
        let state = dag.state_at(Some(seq), &s.st.alloc);
        assert_eq!(
            state.kstate(&key),
            expected_title,
            "untouched value at {role}"
        );
    }

    let reply = s.ok(merge("lane/b", "lane/a"), orch());
    let report = data(&reply);
    assert_eq!(report.lca, expected_lcas, "ordered Store reply LCAs");
    assert!(report.virtual_base);
    assert_eq!(reply.outcome, Outcome::Ok);
    assert_eq!(
        (report.src.as_str(), report.into.as_str(), report.outcome),
        ("lane/b", "lane/a", "landed")
    );
    let landed = tip(&s, "lane/a").unwrap();
    assert_eq!(tip(&s, "lane/b"), Some(src));
    assert_eq!(reply.commit, Some(landed));
    assert_eq!(reply.rev_new, Some(landed));
    assert_eq!(s.st.dag.commits[&landed].parents, [dst, src]);
    let folded = s.st.dag.state_from_scratch(Some(landed), &s.st.alloc);
    assert_eq!(
        folded.kstate(&key),
        expected_title,
        "untouched landed value"
    );
    assert!(report.violations.is_empty());
    assert!(report.staging_ref.is_none());
    assert_eq!(report.conflicts, [], "ordinary VBC-4 reply conflicts");
}

/// VBC-4: a key both LCAs agree on and neither side touched never conflicts; VBC-9: a counter incremented on both
/// LCAs and on both sides sums over the virtual base.
#[test]
fn vbc_4_and_9_untouched_keys_and_counters() {
    let (s, _) = criss_cross(Some(Take::Ours), Some(Take::Ours));
    assert_eq!(field(&s, "lane/a", 2, "priority"), KState::ABSENT);
    let mut s = S::base();
    s.ok(tx(vec![task("k", "task k")]), orch());
    for l in ["a", "b"] {
        s.ok(branch(l, "main"), orch());
    }
    let incr = |n: i64| {
        tx(vec![Stmt::Set {
            target: Target::Id(Nid(1)),
            fields: vec![],
            incr: vec![("reopen_count".into(), n)],
            body: None,
            guard: None,
        }])
    };
    s.ok(incr(1), orch_on("lane/a"));
    s.ok(incr(10), orch_on("lane/b"));
    s.ok(branch("a1", "lane/a"), orch());
    s.ok(branch("b1", "lane/b"), orch());
    s.ok(merge("lane/b1", "lane/a"), orch());
    s.ok(merge("lane/a1", "lane/b"), orch());
    s.ok(incr(100), orch_on("lane/a"));
    s.ok(incr(1000), orch_on("lane/b"));
    let r = s.ok(merge("lane/b", "lane/a"), orch());
    assert!(data(&r).virtual_base);
    assert_eq!(
        state(&s, "lane/a").kstate(&Key::Node(Nid(1), Aspect::Counter("reopen_count".into()))),
        KState::Plain(Some(KVal::Value(Value::Counter(1111))))
    );
    ids_verify(&s);
}

/// VBC-5: Base(a, b) = Base(b, a) — the LCAs come sorted by (gen, id) whatever the order they are asked in — and the
/// two merge directions exchange the conflict's sides ([F12 §3.6], §7.7).
#[test]
fn vbc_5_the_base_is_symmetric() {
    let s = criss_crossed(Some(Take::Ours), Some(Take::Ours));
    let (a, b) = (tip(&s, "lane/a"), tip(&s, "lane/b"));
    let dag = &s.st.dag;
    assert_eq!(dag.lcas(a, b), dag.lcas(b, a));
    let uid = |n: Nid| s.st.alloc.uids[&n];
    let nid = |_: crate::value::Uid| None;
    let mut b1 = crate::vcs::Bases::new(dag, &s.st.alloc, &uid, &nid);
    let mut b2 = crate::vcs::Bases::new(dag, &s.st.alloc, &uid, &nid);
    let x = b1.base(a, b, None);
    let y = b2.base(b, a, None);
    assert_eq!(x.lcas, y.lcas);
    assert_eq!(*x.st, *y.st);
    // The two directions over that base: one conflict, its class and base equal, its sides exchanged.
    let (mut s1, mut s2) = (S { st: s.st.clone() }, S { st: s.st.clone() });
    s1.ok(merge("lane/b", "lane/a"), orch());
    s2.ok(merge("lane/a", "lane/b"), orch());
    match (
        field(&s1, "lane/a", 1, "priority"),
        field(&s2, "lane/b", 1, "priority"),
    ) {
        (KState::Conflict(x), KState::Conflict(y)) => {
            assert_eq!((&x.class, &x.base), (&y.class, &y.base));
            assert_eq!((&x.ours, &x.theirs), (&y.theirs, &y.ours));
            assert_eq!(x.ours, Some(KVal::Value(Value::Enum("P0".into()))));
        }
        other => panic!("{other:?}"),
    }
}

/// A merge into `main` from a ref that is not a branch takes no sync step: a tag never moves ([F12 §2.2]), so the merge
/// runs directly over the base of §4.3 and the tag keeps its tip (the WP-91 review's spec finding S4). The model runs
/// no `Tag` command ([API §11.6]), so the tag's row is written directly.
#[test]
fn a_merge_of_a_tag_into_main_syncs_nothing() {
    use crate::dag::{MoveReason, Ref, RefKind, RefMove};
    let mut s = two_tasks();
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(1))])]),
        orch_on("lane/x"),
    );
    let at = tip(&s, "lane/x");
    let id = s.st.next_ref_id;
    s.st.next_ref_id += 1;
    s.st.dag.refs.insert(
        id,
        Ref {
            id,
            name: "tags/v1".into(),
            kind: RefKind::Tag,
            tip: at,
            ref_seq_next: 1,
            fork: at,
            deleted: false,
            message: None,
            pinned: false,
            moves: vec![RefMove {
                old: None,
                new: at,
                reason: MoveReason::Create,
                actor: "orchestrator".into(),
                hlc: 0,
            }],
        },
    );
    // main moves past the tag's history.
    s.ok(tx(vec![set(2, &[("priority", P::Int(3))])]), orch());
    let main_before = tip(&s, "main");
    let r = s.ok(merge("tags/v1", "main"), orch());
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(d.sync.is_none(), "no sync step for a tag");
    assert_eq!(tip(&s, "tags/v1"), at, "the tag never moves");
    let m = &s.st.dag.commits[&tip(&s, "main").unwrap()];
    assert_eq!(
        (m.kind, m.parents.clone()),
        ("merge", vec![main_before.unwrap(), at.unwrap()])
    );
    assert_eq!(field(&s, "main", 1, "priority"), prio("P1"));
    assert_eq!(field(&s, "main", 2, "priority"), prio("P3"));
    ids_verify(&s);
}

/// A `move` statement: node `n` under `under`, or to the root.
fn mv(n: u32, under: Option<u32>) -> Cmd {
    tx(vec![Stmt::Move {
        target: Target::Id(Nid(n)),
        under: under.map(|p| Target::Id(Nid(p))),
        position: None,
    }])
}

/// I4 and RS-007 F4: V05 names a residual cycle after the ordinary merge exhausts its repairable keys.
#[test]
fn i4_f4_an_ordinary_merge_retains_the_unrepairable_cycle() {
    use crate::merge::{Op, i25p};
    use crate::state::Alloc;
    use std::collections::BTreeSet;

    const OURS: &str = "lane/x";
    const THEIRS: &str = "lane/y";
    const STAGE: &str = "merge/lane/x/from/lane/y";

    let mut s = S::base();
    let names = ["one", "two", "three", "four", "five", "six", "seven"];
    s.ok(
        tx(names.into_iter().map(|name| task(name, name)).collect()),
        orch(),
    );
    let roots = state(&s, "main");
    assert!(
        roots
            .nodes
            .values()
            .all(|node| node.live() && node.parent.is_none())
    );
    let mut ids: Vec<_> = roots.nodes.keys().map(|id| id.0).collect();
    ids.sort_unstable();
    let [first, second, third, p, q, x, y]: [u32; 7] = ids.try_into().unwrap();
    // V05 keys B↔C at C, distinct from the earlier V01 diagnostics on A and B.
    let mut cycle_roles = [first, second, third];
    cycle_roles.sort_by_key(|&n| s.st.alloc.uid(Nid(n)));
    let [c, a, b] = cycle_roles;

    let move_on = |s: &mut S, lane: &str, moves: &[(u32, u32)]| {
        s.ok(
            tx(moves
                .iter()
                .map(|&(child, parent)| Stmt::Move {
                    target: Target::Id(Nid(child)),
                    under: Some(Target::Id(Nid(parent))),
                    position: None,
                })
                .collect()),
            fresh_on(lane),
        )
        .commit
        .unwrap()
    };
    let base = move_on(&mut s, "main", &[(a, c), (b, c), (x, p), (y, q)]);
    for lane in [OURS, THEIRS] {
        s.ok(branch(lane, "main"), orch());
        assert_eq!(tip(&s, lane), Some(base));
    }
    let early_ours = move_on(&mut s, OURS, &[(q, c), (y, c)]);
    let early_theirs = move_on(&mut s, THEIRS, &[(p, c), (x, c)]);
    let a_move = move_on(&mut s, OURS, &[(a, x)]);
    let b_move = move_on(&mut s, THEIRS, &[(b, y)]);
    let ours = move_on(&mut s, OURS, &[(c, a)]);
    let theirs = move_on(&mut s, THEIRS, &[(c, b)]);

    let (reply, frames) = i25p::capture(|| {
        s.run(
            Cmd::Merge {
                src: THEIRS.into(),
                into: Some(OURS.into()),
                policy: None,
                strict: Some(false),
                base: None,
                message: String::new(),
            },
            fresh_on(OURS),
        )
    });
    let [frame] = frames.as_slice() else {
        panic!("expected one ordinary merge frame")
    };
    assert_eq!(frame.context.op, Op::Merge);
    assert!(!frame.context.strict && !frame.context.dst_main && !frame.context.dst_plan);
    assert!(frame.context.seed.is_empty());
    assert_eq!(frame.effective.as_ref(), Some(&frame.raw));
    let uid = |n| s.st.alloc.uid(Nid(n));
    let project = |snapshot| {
        i25p::project(&s.st.dag.state_at(Some(snapshot), &s.st.alloc), &|n| {
            s.st.alloc.uid(n)
        })
    };
    assert_eq!(frame.raw, [base, ours, theirs].map(project));
    let parents = |projection: &i25p::Projection| {
        assert_eq!(projection.nodes.len(), 7);
        [a, b, c, p, q, x, y].map(|n| {
            let task = &projection.nodes[&uid(n)];
            assert!(task.live && task.kind == "task");
            task.parent
        })
    };
    let expected_inputs = [
        [Some(c), Some(c), None, None, None, Some(p), Some(q)],
        [Some(x), Some(c), Some(a), None, Some(c), Some(p), Some(c)],
        [Some(c), Some(y), Some(b), Some(c), None, Some(c), Some(q)],
    ];
    for (input, expected) in frame.raw.iter().zip(expected_inputs) {
        assert_eq!(parents(input), expected.map(|parent| parent.map(uid)));
    }
    let origin = |seq| {
        let commit = &s.st.dag.commits[&seq];
        (commit.hlc, commit.id)
    };
    let moves = [early_ours, early_theirs, a_move, b_move, ours, theirs].map(origin);
    assert!(moves.windows(2).all(|pair| pair[0] < pair[1]));
    for ((side, node), expected) in [(1, y), (2, x), (1, a), (2, b), (1, c), (2, c)]
        .into_iter()
        .zip(moves)
    {
        assert_eq!(frame.origins.get(&(side, uid(node))), Some(&expected));
    }

    let typed = frame.typed.as_ref().unwrap();
    let typed_parents = parents(&typed.state);
    assert_eq!(
        (typed_parents[1], typed_parents[2]),
        (Some(uid(c)), Some(uid(b))),
        "EP-MG must retain the residual B-C cycle for B=#{b}, C=#{c}"
    );
    assert_eq!(typed_parents, [c, c, b, c, c, c, c].map(|n| Some(uid(n))));
    assert_eq!(typed.skipped, BTreeSet::from([uid(a), uid(b)]));
    assert!(typed.conflicts.is_empty() && typed.violations.is_empty());
    assert!(typed.hints.is_empty() && typed.keyed_hints.is_empty());

    assert_eq!(frame.validation_entry.as_ref(), Some(typed));
    let validated = frame.validated.as_ref().unwrap();
    assert_eq!(validated.state, typed.state);
    assert_eq!(validated.skipped, typed.skipped);
    assert!(validated.conflicts.is_empty() && validated.hints.is_empty());
    assert_eq!(
        (reply.outcome, reply.exit),
        (Outcome::Staged, 6),
        "{:?}",
        reply.error
    );
    let d = data(&reply);
    assert_eq!((d.src.as_str(), d.into.as_str()), (THEIRS, OURS));
    assert_eq!(d.lca, [base]);
    assert!(!d.virtual_base && d.sync.is_none());
    assert_eq!(
        (d.outcome, d.staging_ref.as_deref()),
        ("staged", Some(STAGE))
    );
    assert!(d.conflicts.is_empty() && d.hints.is_empty() && d.notices.is_empty());
    let [a_key, b_key, c_key] = [a, b, c].map(|n| format!("#{n}.parent"));
    let mut expected = [
        (a_key.as_str(), "HierarchyCycle"),
        (b_key.as_str(), "HierarchyCycle"),
        (c_key.as_str(), "HierarchyCycle"),
        (c_key.as_str(), "Cycle"),
    ];
    expected.sort_unstable();
    let mut actual = violations(d);
    actual.sort_unstable();
    let staged = reply.commit.unwrap();
    assert_eq!(s.st.dag.commits[&staged].parents, [ours, theirs]);
    assert_eq!(
        [OURS, THEIRS, STAGE].map(|lane| tip(&s, lane)),
        [ours, theirs, staged].map(Some)
    );
    assert_eq!(project(staged), validated.state);
    assert_eq!(
        actual, expected,
        "EP-WD violations: {:?}",
        validated.violations
    );
    let hierarchy_key = |id| Some(Key::Node(Nid(id), Aspect::Hierarchy));
    let mut expected_internal = [
        (hierarchy_key(a), "HierarchyCycle"),
        (hierarchy_key(b), "HierarchyCycle"),
        (hierarchy_key(c), "HierarchyCycle"),
        (hierarchy_key(c), "Cycle"),
    ];
    expected_internal.sort_unstable();
    let mut internal: Vec<_> = validated
        .violations
        .iter()
        .map(|(_, violation)| (violation.key.clone(), violation.class))
        .collect();
    internal.sort_unstable();
    assert_eq!(internal, expected_internal, "internal EP-WD diagnostics");
}

/// [F13 §5] I37′: a one-sided move supplies the hierarchy for the implied blocker that V03 reports.
#[test]
fn i37p_store_merge_rederives_implied_edges_after_one_sided_move() {
    use crate::state::EdgeKey;

    const DST: &str = "lane/dst";
    const SRC: &str = "lane/src";
    const STAGE: &str = "merge/lane/dst/from/lane/src";

    // Run the two clean controls before the witness so they also run when the witness fails.
    for (add_blocker, move_child, case) in [
        (false, true, "without the new blocker"),
        (true, false, "without the move"),
        (true, true, "the blocker and move together"),
    ] {
        let mut s = S::base();
        s.ok(
            tx(vec![task("x", "X"), task("p", "P"), task("d", "D")]),
            orch(),
        );
        let base = s
            .ok(tx(vec![link(3, "blocks", 1)]), fresh_on("main"))
            .commit
            .expect("base blocker committed");
        for lane in ["dst", "src"] {
            s.ok(branch(lane, "main"), orch());
        }
        assert_eq!((tip(&s, DST), tip(&s, SRC)), (Some(base), Some(base)));

        s.ok(tx(vec![set(1, &[("priority", P::Int(1))])]), fresh_on(DST));
        s.ok(tx(vec![set(2, &[("priority", P::Int(4))])]), fresh_on(SRC));
        if add_blocker {
            s.ok(tx(vec![link(1, "blocks", 2)]), fresh_on(DST));
        }
        if move_child {
            s.ok(mv(3, Some(2)), fresh_on(SRC));
        }
        let dst = tip(&s, DST).expect("destination edits committed");
        let src = tip(&s, SRC).expect("source edits committed");
        assert!(dst != src && dst != base && src != base, "{case}");

        let before = s.st.commit_seq;
        let r = s.run(ordinary_merge(SRC, DST), fresh_on(DST));
        let d = data(&r);
        assert_eq!((d.src.as_str(), d.into.as_str()), (SRC, DST));
        assert_eq!(d.lca, [base]);
        assert!(!d.virtual_base && d.sync.is_none());
        assert!(
            d.conflicts.is_empty() && d.hints.is_empty(),
            "{case}: {d:?}"
        );
        assert_eq!(tip(&s, SRC), Some(src));
        assert_eq!(tip(&s, "main"), Some(base));
        assert_eq!(s.st.commit_seq, before + 1);
        let merged = r.commit.expect("the merge created a commit");
        assert_eq!(merged, s.st.commit_seq);
        let commit = &s.st.dag.commits[&merged];
        assert_eq!(commit.kind, "merge");
        assert_eq!(commit.parents, [dst, src]);

        let outcome = (r.outcome, r.exit, d.outcome);
        let candidate_ref = if add_blocker && move_child {
            // D → X and X → P are stored, and D → P is a parent arc. The implied X → D closes the cycle.
            assert_eq!(outcome, (Outcome::Staged, 6, "staged"), "{case}");
            assert_eq!(violations(d), [("edge:#1:blocks:#2", "Cycle")]);
            assert_eq!(d.violations[0].code, 65);
            assert_eq!(
                d.violations[0].description,
                "#1 implied #3 closes a cycle of the precedence graph (I5')"
            );
            assert_eq!(d.staging_ref.as_deref(), Some(STAGE));
            assert_eq!(tip(&s, STAGE), Some(merged));
            assert_eq!(tip(&s, DST), Some(dst));
            STAGE
        } else {
            assert_eq!(outcome, (Outcome::Ok, 0, "landed"), "{case}");
            assert!(d.violations.is_empty(), "{case}: {d:?}");
            assert!(d.staging_ref.is_none() && s.st.dag.live(STAGE).is_none());
            assert_eq!(tip(&s, DST), Some(merged));
            DST
        };
        let candidate = state(&s, candidate_ref);
        let [x, p, child] = [Nid(1), Nid(2), Nid(3)].map(|id| &candidate.nodes[&id]);
        assert_eq!(
            (x.parent, p.parent, child.parent),
            (None, None, move_child.then_some(Nid(2)))
        );
        let blocks = |dst| EdgeKey {
            kind: "blocks".into(),
            dst: Nid(dst),
            disc: None,
        };
        assert!(child.out.contains_key(&blocks(1)));
        assert_eq!(x.out.contains_key(&blocks(2)), add_blocker);
        ids_verify(&s);
    }
}

#[derive(Clone, Copy, Default)]
struct I37pShape {
    // P under D, D under P; X is always a root.
    parents: [bool; 2],
    // X blocks P, D blocks X.
    blocks: [bool; 2],
}

impl I37pShape {
    fn decode(fields: &[&str], case: &str) -> Self {
        let [
            p @ ("-" | "D"),
            d @ ("-" | "P"),
            xp @ ("0" | "1"),
            dx @ ("0" | "1"),
        ] = fields
        else {
            panic!("I37 {case}: malformed topology {fields:?}");
        };
        Self {
            parents: [*p == "D", *d == "P"],
            blocks: [*xp == "1", *dx == "1"],
        }
    }

    fn hierarchy_edges(self, [_, p, d]: [Nid; 3]) -> [(Nid, Nid, bool); 2] {
        [(p, d, self.parents[0]), (d, p, self.parents[1])]
    }

    fn stored_edges(self, [x, p, d]: [Nid; 3]) -> [(Nid, Nid, bool); 2] {
        [(x, p, self.blocks[0]), (d, x, self.blocks[1])]
    }
}

#[derive(Clone, Copy)]
enum I37pViolation {
    Hierarchy,
    ImpliedCycle,
    ExplicitCycle,
}

impl I37pViolation {
    fn code(self) -> u8 {
        match self {
            Self::Hierarchy => 64,
            Self::ImpliedCycle | Self::ExplicitCycle => 65,
        }
    }
}

struct I37pCase {
    name: &'static str,
    base: I37pShape,
    src: I37pShape,
    dst: I37pShape,
    candidate: I37pShape,
    staged: bool,
    implied: bool,
    violations: Vec<I37pViolation>,
}

fn i37p_input() -> [I37pCase; 3] {
    use std::fs::File;
    use std::io::{ErrorKind, Read};

    const MAX_BYTES: usize = 512;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/canonical/i37-validator-order-v1.cases");
    let file = File::open(&path).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            panic!("I37P_INPUT_ABSENT: pinned independent fixture");
        }
        panic!("open {}: {error}", path.display());
    });
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert!(
        bytes.len() <= MAX_BYTES,
        "I37 fixture exceeds its byte limit"
    );
    assert_eq!(
        bytes.last(),
        Some(&b'\n'),
        "I37 fixture requires terminal LF"
    );
    assert!(
        bytes
            .iter()
            .all(|b| *b == b'\n' || (b' '..=b'~').contains(b)),
        "I37 fixture requires printable ASCII and LF"
    );
    let input = std::str::from_utf8(&bytes).expect("I37 fixture decoding");
    let mut lines = input.lines();
    assert_eq!(lines.clone().count(), 22, "I37 fixture record count");
    assert_eq!(
        lines.next(),
        Some("i37-validator-order-v1"),
        "I37 fixture header"
    );

    let cases = ["implied-added", "implied-removed", "joint-repair"].map(|name| {
        let mut next = || {
            let line = lines
                .next()
                .unwrap_or_else(|| panic!("I37 {name}: truncated case"));
            assert!(
                !line.is_empty() && line.len() <= 64,
                "I37 {name}: record length"
            );
            line
        };
        assert_eq!(next(), format!("%% case {name}"), "I37 case inventory");
        let mut shape = |role| {
            let fields: Vec<_> = next().split(' ').collect();
            let [tag, shape @ ..] = fields.as_slice() else {
                panic!("I37 {name}: missing {role} topology");
            };
            assert_eq!(*tag, role, "I37 {name}: topology order");
            I37pShape::decode(shape, name)
        };
        let [base, src, dst] = ["base", "src", "dst"].map(&mut shape);
        let fields: Vec<_> = next().split(' ').collect();
        let [
            "expect",
            outcome @ ("staged" | "landed"),
            candidate @ ..,
            implied @ ("-" | "X:D"),
        ] = fields.as_slice()
        else {
            panic!("I37 {name}: malformed outcome {fields:?}");
        };
        let candidate = I37pShape::decode(candidate, name);
        let mut violations: Vec<I37pViolation> = Vec::new();
        loop {
            let line = next();
            if line == "%% end" {
                break;
            }
            let fields: Vec<_> = line.split(' ').collect();
            let violation = match fields.as_slice() {
                ["violation", "64", "P.parent", "-", "-", "-"] => I37pViolation::Hierarchy,
                ["violation", "65", "edge:X:blocks:P", "implied", "X", "D"] => {
                    I37pViolation::ImpliedCycle
                }
                ["violation", "65", "edge:X:blocks:P", "explicit", "X", "P"] => {
                    I37pViolation::ExplicitCycle
                }
                _ => panic!("I37 {name}: malformed violation {line:?}"),
            };
            assert!(
                violations.iter().all(|v| v.code() != violation.code()),
                "I37 {name}: duplicate violation"
            );
            violations.push(violation);
        }
        let staged = *outcome == "staged";
        assert_eq!(
            staged,
            !violations.is_empty(),
            "I37 {name}: stage and violations"
        );
        I37pCase {
            name,
            base,
            src,
            dst,
            candidate,
            staged,
            implied: *implied == "X:D",
            violations,
        }
    });
    assert!(lines.next().is_none(), "trailing I37 fixture records");
    cases
}

fn i37p_write(s: &mut S, cmd: Cmd, branch: &str, case: &str) -> u64 {
    let before = s.st.commit_seq;
    let prior = tip(s, branch);
    let reply = s.run(cmd, fresh_on(branch));
    assert_eq!(
        (reply.outcome, reply.exit, &reply.error),
        (Outcome::Ok, 0, &None),
        "I37 {case} {branch}: setup write {reply:?}"
    );
    let seq = reply
        .commit
        .unwrap_or_else(|| panic!("I37 {case} {branch}: missing setup commit"));
    assert_eq!(
        (seq, s.st.commit_seq, reply.rev_new, tip(s, branch)),
        (before + 1, seq, Some(seq), Some(seq)),
        "I37 {case} {branch}: setup identity"
    );
    let commit = &s.st.dag.commits[&seq];
    assert_eq!(
        commit.kind, "ordinary",
        "I37 {case} {branch}: setup commit kind"
    );
    assert_eq!(
        commit.parents.first().copied(),
        prior,
        "I37 {case} {branch}: prior tip"
    );
    assert_eq!(
        commit.parents.len(),
        usize::from(prior.is_some()),
        "I37 {case} {branch}: setup parents"
    );
    seq
}

fn i37p_apply_shape(
    s: &mut S,
    ids: [Nid; 3],
    branch: &str,
    old: I37pShape,
    new: I37pShape,
    case: &str,
) -> [Option<u64>; 2] {
    let moves = std::array::from_fn(|i| {
        let (node, parent, attached) = new.hierarchy_edges(ids)[i];
        (attached != old.parents[i])
            .then(|| i37p_write(s, mv(node.0, attached.then_some(parent.0)), branch, case))
    });
    for ((a, b, keep), prior) in new.stored_edges(ids).into_iter().zip(old.blocks) {
        assert!(
            !prior || keep,
            "I37 {case} {branch}: removal outside the fixture grammar"
        );
        if keep && !prior {
            i37p_write(s, tx(vec![link(a.0, "blocks", b.0)]), branch, case);
        }
    }
    moves
}

fn i37p_topology(
    state: &crate::state::State,
    ids: [Nid; 3],
    shape: I37pShape,
    implied: bool,
    acyclic: bool,
    label: &str,
) {
    use crate::derived::{Index, precedence_edges, scc};
    use std::collections::BTreeMap;

    let [x, _, d] = ids;
    assert_eq!(state.nodes.len(), ids.len(), "I37 {label}: task set");
    for id in ids {
        let node = state
            .live(id)
            .unwrap_or_else(|| panic!("I37 {label}: missing task {id}"));
        assert_eq!(
            (node.kind.as_str(), node.status.as_str()),
            ("task", "open"),
            "I37 {label}: task {id}"
        );
    }
    assert_eq!(state.nodes[&x].parent, None, "I37 {label}: X is a root");
    let mut expected = Vec::new();
    for (node, parent, attached) in shape.hierarchy_edges(ids) {
        assert_eq!(
            state.nodes[&node].parent,
            attached.then_some(parent),
            "I37 {label}: parent of {node}"
        );
        if attached {
            expected.push((node, parent, "parent"));
        }
    }
    let mut stored = Vec::new();
    for (&from, node) in &state.nodes {
        for (edge, props) in &node.out {
            assert_eq!(
                (edge.kind.as_str(), edge.disc),
                ("blocks", None),
                "I37 {label}: stored edge"
            );
            assert_eq!(
                *props,
                crate::state::EdgeProps::default(),
                "I37 {label}: stored edge properties"
            );
            stored.push((from, edge.dst, "blocks"));
        }
    }
    let mut expected_stored: Vec<_> = shape
        .stored_edges(ids)
        .into_iter()
        .filter_map(|(a, b, present)| present.then_some((a, b, "blocks")))
        .collect();
    stored.sort_unstable();
    expected_stored.sort_unstable();
    assert_eq!(
        stored, expected_stored,
        "I37 {label}: complete stored edges"
    );
    expected.extend(expected_stored);
    if implied {
        expected.push((x, d, "implied"));
    }
    let mut actual = precedence_edges(&Index::new(state));
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(actual, expected, "I37 {label}: complete precedence graph");

    if acyclic {
        let mut adjacency: BTreeMap<_, Vec<_>> =
            ids.into_iter().map(|id| (id, Vec::new())).collect();
        for &(from, to, _) in &actual {
            adjacency.get_mut(&from).unwrap().push(to);
        }
        let component = scc(&adjacency);
        assert!(
            actual.iter().all(|(a, b, _)| component[a] != component[b]),
            "I37 {label}: legal precedence graph"
        );
    }
}

fn i37p_witness(description: &str, ids: [Nid; 3], label: &str) -> (&'static str, Nid, Nid) {
    let Some(prefix) = description.strip_suffix(" closes a cycle of the precedence graph (I5')")
    else {
        panic!("I37 {label}: malformed V03 witness description {description:?}");
    };
    let words: Vec<_> = prefix.split(' ').collect();
    let [from, kind, to] = words.as_slice() else {
        panic!("I37 {label}: malformed V03 witness {prefix:?}");
    };
    let resolve = |token: &str| {
        ids.into_iter()
            .find(|id| id.to_string() == token)
            .unwrap_or_else(|| panic!("I37 {label}: unknown V03 node in {description:?}"))
    };
    let provenance = match *kind {
        "implied" => "implied",
        "blocks" => "explicit",
        _ => panic!("I37 {label}: unexpected V03 provenance in {description:?}"),
    };
    (provenance, resolve(from), resolve(to))
}

fn i37p_violations(
    case: &I37pCase,
    ids: [Nid; 3],
    stored: &[crate::merge::Violation],
    rendered: &[crate::history::ViolationOut],
) {
    let [x, p, d] = ids;
    let name = case.name;
    let expected_codes: Vec<_> = case.violations.iter().map(|v| v.code()).collect();
    let stored_codes: Vec<_> = stored.iter().map(|v| v.code).collect();
    let rendered_codes: Vec<_> = rendered.iter().map(|v| v.code).collect();
    assert_eq!(
        stored_codes, expected_codes,
        "I37 {name}: stored violation order"
    );
    assert_eq!(
        rendered_codes, expected_codes,
        "I37 {name}: rendered violation order"
    );
    for ((expected, stored), rendered) in case.violations.iter().zip(stored).zip(rendered) {
        let (key, rendered_key, class) = match expected {
            I37pViolation::Hierarchy => (
                Key::Node(p, Aspect::Hierarchy),
                format!("{p}.parent"),
                "HierarchyCycle",
            ),
            _ => (
                Key::Node(
                    x,
                    Aspect::Edge(crate::state::EdgeKey {
                        kind: "blocks".into(),
                        dst: p,
                        disc: None,
                    }),
                ),
                format!("edge:{x}:blocks:{p}"),
                "Cycle",
            ),
        };
        assert_eq!(
            (stored.key.as_ref(), stored.class),
            (Some(&key), class),
            "I37 {name}: stored violation"
        );
        assert_eq!(
            (rendered.key.as_str(), rendered.class.as_str()),
            (rendered_key.as_str(), class),
            "I37 {name}: rendered violation"
        );
        let expected_witness = match expected {
            I37pViolation::Hierarchy => continue,
            I37pViolation::ImpliedCycle => ("implied", x, d),
            I37pViolation::ExplicitCycle => ("explicit", x, p),
        };
        assert_eq!(
            i37p_witness(&stored.description, ids, name),
            expected_witness,
            "I37 {name}: stored V03 witness provenance: {:?}",
            stored.description
        );
        assert_eq!(
            i37p_witness(&rendered.description, ids, name),
            expected_witness,
            "I37 {name}: rendered V03 witness provenance: {:?}",
            rendered.description
        );
    }
}

/// I37′: check the order and witnesses of native validators after ordinary merges.
#[test]
fn i37p_validator_order_independent_fixture() {
    use crate::dag::RefKind;
    use crate::err::Kv;

    const SRC: &str = "lane/src";
    const DST: &str = "lane/dst";
    const STAGE: &str = "merge/lane/dst/from/lane/src";
    for case in i37p_input() {
        let mut s = S::base();
        let name = case.name;
        i37p_write(
            &mut s,
            tx(vec![task("x", "X"), task("p", "P"), task("d", "D")]),
            "main",
            name,
        );
        let initial = state(&s, "main");
        let ids = ["X", "P", "D"].map(|role| {
            let title = Value::Text(role.into());
            let mut matching = initial
                .nodes
                .iter()
                .filter(|(_, node)| node.fields.get("title") == Some(&title));
            let (id, _) = matching
                .next()
                .unwrap_or_else(|| panic!("I37 {name}: missing role {role}"));
            assert!(
                matching.next().is_none(),
                "I37 {name}: duplicate role {role}"
            );
            *id
        });
        let roots = I37pShape::default();
        i37p_topology(&initial, ids, roots, false, true, &format!("{name} seed"));
        i37p_apply_shape(&mut s, ids, "main", roots, case.base, name);
        let base = tip(&s, "main").unwrap();
        for lane in [SRC, DST] {
            let reply = s.run(branch(lane, "main"), fresh_on("main"));
            assert_eq!(
                (reply.outcome, reply.exit, &reply.error),
                (Outcome::Ok, 0, &None),
                "I37 {name}: fork {lane}: {reply:?}"
            );
            let Data::BranchCreate(created, id, RefKind::Work, Some(fork)) = reply.data else {
                panic!("I37 {name}: unexpected fork reply {reply:?}");
            };
            assert_eq!(
                (created.as_str(), fork),
                (lane, base),
                "I37 {name}: fork result"
            );
            let observed = s.st.dag.live(lane).unwrap();
            assert_eq!(
                (observed.id, observed.fork, observed.tip),
                (id, Some(base), Some(base)),
                "I37 {name}: fork state"
            );
            assert_eq!(s.st.commit_seq, base, "I37 {name}: fork sequence");
        }
        let src_moves = i37p_apply_shape(&mut s, ids, SRC, case.base, case.src, name);
        let dst_moves = i37p_apply_shape(&mut s, ids, DST, case.base, case.dst, name);
        for (lane, shape) in [("main", case.base), (SRC, case.src), (DST, case.dst)] {
            // In these inputs D is P's only possible descendant and X is a root.
            let implied = shape.parents[1] && shape.blocks[0];
            i37p_topology(
                &state(&s, lane),
                ids,
                shape,
                implied,
                true,
                &format!("{name} {lane}"),
            );
        }
        let src = tip(&s, SRC).unwrap();
        let dst = tip(&s, DST).unwrap();
        assert!(
            src != dst && src != base && dst != base,
            "I37 {name}: diverging input commits"
        );
        if name == "joint-repair" {
            let d_move = &s.st.dag.commits[&src_moves[1].expect("I37 joint source move")];
            let p_move = &s.st.dag.commits[&dst_moves[0].expect("I37 joint destination move")];
            assert!(
                d_move.hlc < p_move.hlc,
                "I37 {name}: source D move must precede destination P move"
            );
            assert_eq!(
                s.st.dag.origin(Some(src), ids[2], &s.st.alloc),
                (d_move.hlc, d_move.id),
                "I37 {name}: D move origin"
            );
            assert_eq!(
                s.st.dag.origin(Some(dst), ids[1], &s.st.alloc),
                (p_move.hlc, p_move.id),
                "I37 {name}: P move origin"
            );
        }

        let before = s.st.commit_seq;
        let reply = s.run(ordinary_merge(SRC, DST), fresh_on(DST));
        let (outcome, exit, kind, stage) = if case.staged {
            (Outcome::Staged, 6, "staged", Some(STAGE))
        } else {
            (Outcome::Ok, 0, "landed", None)
        };
        assert_eq!(
            (reply.outcome, reply.exit),
            (outcome, exit),
            "I37 {name}: merge result {reply:?}"
        );
        let result = data(&reply);
        assert_eq!(
            (
                result.src.as_str(),
                result.into.as_str(),
                result.outcome,
                result.staging_ref.as_deref()
            ),
            (SRC, DST, kind, stage),
            "I37 {name}: merge data"
        );
        assert_eq!(result.lca, [base], "I37 {name}: observed LCA");
        assert!(
            !result.virtual_base && result.sync.is_none(),
            "I37 {name}: direct merge"
        );
        assert!(
            result.conflicts.is_empty() && result.hints.is_empty() && reply.hints.is_empty(),
            "I37 {name}: no conflicts or hints"
        );

        let merged = reply
            .commit
            .unwrap_or_else(|| panic!("I37 {name}: missing merge commit"));
        assert_eq!(
            (reply.branch.as_deref(), reply.rev, reply.rev_new),
            (Some(DST), Some(dst), Some(merged)),
            "I37 {name}: merge reply identity"
        );
        assert_eq!(
            (merged, s.st.commit_seq),
            (before + 1, merged),
            "I37 {name}: global merge sequence"
        );
        let commit = &s.st.dag.commits[&merged];
        assert_eq!(
            (commit.seq, commit.kind, commit.parents.as_slice()),
            (merged, "merge", [dst, src].as_slice()),
            "I37 {name}: stored merge commit"
        );

        let mut expected_refs = vec![
            ("main", RefKind::Work, Some(base)),
            (SRC, RefKind::Work, Some(src)),
        ];
        if case.staged {
            let error = reply.error.as_ref().expect("I37 staged error");
            assert_eq!(
                (
                    error.code.as_str(),
                    error.exit,
                    error.get_str("staging_ref")
                ),
                ("staged", 6, Some(STAGE)),
                "I37 {name}: native staged error"
            );
            assert_eq!(
                error.get("conflicts"),
                Some(&Kv::Int(0)),
                "I37 {name}: native conflict count"
            );
            expected_refs.push((DST, RefKind::Work, Some(dst)));
            expected_refs.push((STAGE, RefKind::Merge, Some(merged)));
        } else {
            assert!(reply.error.is_none(), "I37 {name}: clean merge error");
            expected_refs.push((DST, RefKind::Work, Some(merged)));
        }
        let mut actual_refs: Vec<_> =
            s.st.dag
                .live_refs()
                .map(|r| (r.name.as_str(), r.kind, r.tip))
                .collect();
        actual_refs.sort_unstable();
        expected_refs.sort_unstable();
        assert_eq!(actual_refs, expected_refs, "I37 {name}: complete live refs");
        assert_eq!(
            commit.ref_id,
            s.st.dag.live(stage.unwrap_or(DST)).unwrap().id,
            "I37 {name}: landing ref ID"
        );
        let candidate = s.st.dag.state_at(Some(merged), &s.st.alloc);
        i37p_topology(
            &candidate,
            ids,
            case.candidate,
            case.implied,
            !case.staged,
            name,
        );
        i37p_violations(&case, ids, &commit.violations, &result.violations);
        if let Some(error) = &reply.error {
            let from_data = result
                .violations
                .iter()
                .map(|v| {
                    Kv::Obj(vec![
                        ("key".into(), Kv::Str(v.key.clone())),
                        ("class".into(), Kv::Str(v.class.clone())),
                        ("code".into(), Kv::Int(i64::from(v.code))),
                        ("description".into(), Kv::Str(v.description.clone())),
                        ("suggested".into(), Kv::Str(v.suggested.clone())),
                    ])
                })
                .collect();
            assert_eq!(
                error.get("violations"),
                Some(&Kv::List(from_data)),
                "I37 {name}: native staged violation payload"
            );
        }

        let codes: Vec<_> = result.violations.iter().map(|v| v.code).collect();
        println!("I37 {name}: {kind}, commit {merged}, validator codes {codes:?}");
    }
}

/// The parents of nodes #1 and #2 on a ref.
fn parents_12(s: &S, r: &str) -> (Option<Nid>, Option<Nid>) {
    let st = state(s, r);
    (st.nodes[&Nid(1)].parent, st.nodes[&Nid(2)].parent)
}

/// VBC-10 ([F12 §5.7]): a cycle inside a virtual merge is repaired silently in the base, and the real merge validates
/// its own candidate. L₁ (lane/a) puts #1 under #2 and lane/a moves #1 back; then L₂ (lane/b) puts #2 under #1 and
/// lane/b moves #2 back. Both cross merges are clean: each side touched each key at most once by state (RS-007
/// `threeway`, OQ-A-13 13.2 (a)). Merging lane/b into lane/a has the LCAs {L₁, L₂}, whose virtual merge meets the cycle
/// #1 ↔ #2 and resets #2, whose origin (L₂'s move) is the later, with no record (VB-019). Over that base (#1 under #2,
/// #2 at the root) lane/b holds #1 at the base's value and #2 at the root, so #1 is touched only by lane/a (the root)
/// and #2 only by lane/a (under #1): a forest keeps both one-sided values, and the merge lands with lane/a's hierarchy
/// and no conflict, violation or hint (I25′). The replay staged `#1.parent HierarchyCycle` here, re-asserting
/// lane/b's old move.
#[test]
fn vbc_10_a_cycle_in_the_virtual_base_is_skipped_silently() {
    let mut s = S::base();
    s.ok(tx(vec![task("k", "task k"), task("m", "task m")]), orch());
    for l in ["a", "b"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(mv(1, Some(2)), orch_on("lane/a"));
    s.ok(branch("a1", "lane/a"), orch());
    s.ok(mv(1, None), orch_on("lane/a"));
    s.ok(mv(2, Some(1)), orch_on("lane/b"));
    s.ok(branch("b1", "lane/b"), orch());
    s.ok(mv(2, None), orch_on("lane/b"));
    for (src, into) in [("lane/b1", "lane/a"), ("lane/a1", "lane/b")] {
        let r = s.ok(merge(src, into), orch());
        assert_eq!(data(&r).outcome, "landed", "{src} into {into}");
        assert!(data(&r).violations.is_empty());
    }
    assert_eq!(parents_12(&s, "lane/a"), (None, Some(Nid(1))));
    assert_eq!(parents_12(&s, "lane/b"), (Some(Nid(2)), None));
    // The virtual base: L₁'s move (the earlier origin) kept, L₂'s reset; a forest, and nothing recorded.
    let (a, b) = (tip(&s, "lane/a"), tip(&s, "lane/b"));
    {
        let uid = |n: Nid| s.st.alloc.uids[&n];
        let nid = |_: crate::value::Uid| None;
        let mut bases = crate::vcs::Bases::new(&s.st.dag, &s.st.alloc, &uid, &nid);
        let v = bases.base(a, b, None);
        assert!(v.virtual_base && v.lcas.len() == 2);
        assert_eq!(
            (v.st.nodes[&Nid(1)].parent, v.st.nodes[&Nid(2)].parent),
            (Some(Nid(2)), None)
        );
    }
    // The real merge validates its own candidate: over the virtual base both keys are one-sided, and it lands.
    let r = s.run(merge("lane/b", "lane/a"), orch());
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(
        (d.outcome, d.lca.len(), d.virtual_base),
        ("landed", 2, true)
    );
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty() && d.hints.is_empty(),
        "{:?} {:?} {:?}",
        d.violations,
        d.conflicts,
        d.hints
    );
    assert_eq!(parents_12(&s, "lane/a"), (None, Some(Nid(1))));
    assert!(s.st.dag.live("merge/lane/a/from/lane/b").is_none());
    ids_verify(&s);
}

/// A strict merge into lane/x, staged with a `FieldEdit` on #1.priority and a `HierarchyCycle` on #3.parent, the key
/// RS-007's cycle repair reset: lane/x put #2 under #3 first, main #3 under #2 later, so main's value has the later
/// origin.
fn staged_with_a_cycle() -> S {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    s.ok(branch("x", "main"), orch());
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(3))])]),
        orch_on("lane/x"),
    );
    s.ok(mv(2, Some(3)), orch_on("lane/x"));
    s.ok(tx(vec![set(1, &[("priority", P::Int(1))])]), orch());
    s.ok(mv(3, Some(2)), orch());
    let r = s.run(strict_merge("main", "lane/x"), orch());
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(
        d.conflicts,
        vec![("#1.priority".to_string(), "FieldEdit".to_string())]
    );
    assert_eq!(violations(d), vec![("#3.parent", "HierarchyCycle")]);
    s
}

fn strict_merge(src: &str, into: &str) -> Cmd {
    Cmd::Merge {
        src: src.into(),
        into: Some(into.into()),
        policy: None,
        strict: Some(true),
        base: None,
        message: String::new(),
    }
}

fn continue_(src: &str, into: &str) -> Cmd {
    Cmd::MergeContinue {
        src: Some(src.into()),
        into: Some(into.into()),
    }
}

/// (key, class) of a result's violations.
fn violations(d: &MergeData) -> Vec<(&str, &str)> {
    d.violations
        .iter()
        .map(|v| (v.key.as_str(), v.class.as_str()))
        .collect()
}

/// [F12 §9.4] steps 1–3: resolving #1.priority alone and continuing re-stages on G. The recomputed candidate keeps the
/// typed records and the skipped move of every key no resolution set, so the `HierarchyCycle` of #3.parent stays; the
/// resolved key holds its resolution and no conflict. Then [F12 §6.5] "On a violation's key": #3.parent, a key of G's
/// staged violations, takes lane/x's value (ours: #3 at the root, which the candidate already holds, so the resolve
/// commit changes no value and still names the key); main's value would close a cycle and is refused, and a key no
/// conflict or violation names is `not_found`. The next continue overlays the key, V01 no longer reports it, and the
/// merge lands with lane/x's hierarchy.
#[test]
fn a_partial_resolution_restages() {
    let mut s = staged_with_a_cycle();
    let g = "merge/lane/x/from/main";
    let before = tip(&s, "lane/x");
    s.ok(resolve("#1.priority", Take::Theirs), orch_on(g));
    let r = s.run(continue_("main", "lane/x"), orch());
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "staged");
    assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);
    assert_eq!(violations(d), vec![("#3.parent", "HierarchyCycle")]);
    assert_eq!(d.staging_ref.as_deref(), Some(g));
    assert!(d.notices.is_empty());
    assert_eq!(tip(&s, "lane/x"), before, "dst did not move");
    assert!(s.st.dag.live(g).is_some(), "G stays");
    assert_eq!(field(&s, g, 1, "priority"), prio("P1"));
    let c = &s.st.dag.commits[&tip(&s, g).unwrap()];
    assert_eq!(
        (c.kind, c.parents.clone()),
        ("merge", vec![before.unwrap(), tip(&s, "main").unwrap()])
    );
    assert_eq!(
        c.violations
            .iter()
            .map(|v| (v.class, v.key.clone()))
            .collect::<Vec<_>>(),
        vec![("HierarchyCycle", Some(Key::Node(Nid(3), Aspect::Hierarchy)))],
        "the re-staged commit's `Violation` ops"
    );
    s.refused(resolve("#3.parent", Take::Theirs), fresh_on(g), "E405");
    s.refused(resolve("#2.parent", Take::Ours), fresh_on(g), "not_found");
    let r = s.ok(resolve("3.order", Take::Ours), fresh_on(g));
    let rc = &s.st.dag.commits[&r.commit.expect("the resolve commit")];
    assert!(rc.changeset.is_empty());
    // `--take ours` is choice 0 ([F06 §7.7]).
    assert_eq!(rc.resolves, vec![(Key::Node(Nid(3), Aspect::Hierarchy), 0)]);
    let main_tip = tip(&s, "main").unwrap();
    let r = s.run(continue_("main", "lane/x"), fresh_on("main"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty() && d.notices.is_empty(),
        "{:?} {:?} {:?}",
        d.violations,
        d.conflicts,
        d.notices
    );
    let m = &s.st.dag.commits[&tip(&s, "lane/x").unwrap()];
    assert_eq!(
        (m.kind, m.parents.clone()),
        ("merge", vec![before.unwrap(), main_tip])
    );
    let st = state(&s, "lane/x");
    assert_eq!(
        (st.nodes[&Nid(2)].parent, st.nodes[&Nid(3)].parent),
        (Some(Nid(3)), None),
        "lane/x's hierarchy"
    );
    assert_eq!(field(&s, "lane/x", 1, "priority"), prio("P1"));
    assert!(s.st.dag.live(g).is_none(), "G is deleted");
    ids_verify(&s);
}

/// OQ-A-13 13.4 (a) read by state (R-20): the commit a `merge --continue` lands is walked by the origin rules
/// ([`crate::dag::Dag::origin`]) whatever its resolutions' choices, so its origin follows the value it holds and two
/// stores that hold the same commits compute the same origins ([F12 §5.6]). A resolution whose value equals a
/// parent's passes that parent's origin on, `base` included; one whose value equals neither parent's produces a new
/// origin. (i) and (ii) run one history twice and resolve its staged key two ways to the same value:
/// - (i) b = ours: `staged_with_a_cycle`'s `#3.parent`, to base (A) and to ours (B), `#1.priority` to theirs in both;
///   both pass on the first parent's (lane/x's) origin;
/// - (ii) b = theirs: main puts #2 under #1, lane/x then #1 under #2, `sync lane/x` stages `#1.parent`, resolved to
///   base (A) and to theirs (B); both pass on the second parent's (main's) origin;
/// - (iii) (ii) with a `#3.priority` conflict left unresolved, resolved to base: the continue lands conflicted
///   (LS-003) and passes main's origin on all the same;
/// - (iv) b equal to neither side: main puts #2 under #1 and then deletes #3, lane/x puts #2 under #3, the strict
///   merge stages `#2.parent DanglingEdge`, resolved to base (the root): the landed commit produced the value.
#[test]
fn a_resolutions_origin_follows_the_state_it_lands() {
    let key = |n: u32| Key::Node(Nid(n), Aspect::Hierarchy);
    let id = |s: &S, c: u64| (s.st.dag.commits[&c].hlc, s.st.dag.commits[&c].id);
    let origin = |s: &S, c: u64, n: u32| s.st.dag.origin(Some(c), Nid(n), &s.st.alloc);
    let g = "merge/lane/x/from/main";
    // (i) b = ours.
    let mut a = staged_with_a_cycle();
    let mut b = staged_with_a_cycle();
    let before = tip(&a, "lane/x").unwrap();
    assert_eq!(before, tip(&b, "lane/x").unwrap());
    for (s, take) in [(&mut a, Take::Base), (&mut b, Take::Ours)] {
        s.ok(resolve("#1.priority", Take::Theirs), orch_on(g));
        let rc = s
            .ok(resolve("#3.parent", take.clone()), fresh_on(g))
            .commit
            .unwrap();
        assert_eq!(
            s.st.dag.commits[&rc].resolves,
            vec![(key(3), take.choice())],
            "the resolve commit records its choice"
        );
        let r = s.run(continue_("main", "lane/x"), fresh_on("main"));
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
        assert_eq!(data(&r).outcome, "landed");
        let m = tip(s, "lane/x").unwrap();
        assert_eq!(
            s.st.dag.commits[&m].resolves,
            Vec::<(Key, u8)>::new(),
            "the landed commit records no resolution"
        );
        assert_eq!(
            state(s, "lane/x").nodes[&Nid(3)].parent,
            None,
            "#3 at the root"
        );
    }
    let (ma, mb) = (tip(&a, "lane/x").unwrap(), tip(&b, "lane/x").unwrap());
    assert_eq!(
        origin(&a, ma, 3),
        origin(&a, before, 3),
        "base equal to ours: lane/x's origin, passed on"
    );
    assert_eq!(
        origin(&b, mb, 3),
        origin(&b, before, 3),
        "ours: lane/x's origin, passed on"
    );
    assert_ne!(origin(&a, ma, 3), id(&a, ma));
    assert_ne!(origin(&b, mb, 3), id(&b, mb));
    ids_verify(&a);
    ids_verify(&b);
    // (ii) b = theirs, and (iii) with a value conflict left for the landing.
    let synced = |conflict: bool| {
        let mut s = S::base();
        s.ok(
            tx(vec![
                task("a", "task a"),
                task("b", "task b"),
                task("c", "task c"),
            ]),
            orch(),
        );
        s.ok(branch("x", "main"), orch());
        s.ok(mv(2, Some(1)), orch());
        s.ok(mv(1, Some(2)), orch_on("lane/x"));
        if conflict {
            s.ok(tx(vec![set(3, &[("priority", P::Int(1))])]), orch());
            s.ok(
                tx(vec![set(3, &[("priority", P::Int(3))])]),
                orch_on("lane/x"),
            );
        }
        let r = s.run(
            Cmd::Sync {
                lane: Some("lane/x".into()),
                check: false,
            },
            fresh_on("lane/x"),
        );
        assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
        assert_eq!(violations(data(&r)), vec![("#1.parent", "HierarchyCycle")]);
        s
    };
    let mut a = synced(false);
    let mut b = synced(false);
    for (s, take) in [(&mut a, Take::Base), (&mut b, Take::Theirs)] {
        s.ok(resolve("#1.parent", take), orch_on(g));
        let r = s.run(continue_("main", "lane/x"), fresh_on("main"));
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
        assert_eq!(data(&r).outcome, "landed");
    }
    assert_eq!(
        parents_12(&a, "lane/x"),
        parents_12(&b, "lane/x"),
        "both land one state"
    );
    assert_eq!(parents_12(&a, "lane/x"), (None, Some(Nid(1))));
    for s in [&a, &b] {
        let m = tip(s, "lane/x").unwrap();
        let main_tip = tip(s, "main").unwrap();
        assert_eq!(
            origin(s, m, 1),
            origin(s, main_tip, 1),
            "main's origin, passed on by the second parent"
        );
        assert_ne!(origin(s, m, 1), id(s, m));
        ids_verify(s);
    }
    // (iii)
    let mut c = synced(true);
    c.ok(resolve("#1.parent", Take::Base), orch_on(g));
    let r = c.run(continue_("main", "lane/x"), fresh_on("main"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(
        (d.outcome, d.conflicts.clone()),
        (
            "landed",
            vec![("#3.priority".to_string(), "FieldEdit".to_string())]
        ),
        "a conflicted landing"
    );
    let mc = tip(&c, "lane/x").unwrap();
    assert_eq!(
        c.st.dag.commits[&mc].resolves,
        Vec::<(Key, u8)>::new(),
        "the landed commit records no resolution"
    );
    let main_tip_c = tip(&c, "main").unwrap();
    assert_eq!(
        origin(&c, mc, 1),
        origin(&c, main_tip_c, 1),
        "a conflicted landing: main's origin, passed on by the second parent"
    );
    ids_verify(&c);
    // (iv) b equal to neither side.
    let mut d = S::base();
    d.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    d.ok(branch("x", "main"), orch());
    d.ok(mv(2, Some(1)), orch());
    let x1 = d.ok(mv(2, Some(3)), orch_on("lane/x")).commit.expect("X1");
    let m2 = d.ok(delete(3), orch()).commit.expect("M2");
    let r = d.run(strict_merge("main", "lane/x"), orch());
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let dr = data(&r);
    assert!(dr.conflicts.is_empty(), "{:?}", dr.conflicts);
    assert_eq!(violations(dr), vec![("#2.parent", "DanglingEdge")]);
    d.ok(resolve("#2.parent", Take::Base), fresh_on(g));
    assert_eq!(parents_12(&d, g), (None, None), "base: #2 at the root");
    let r = d.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(data(&r).outcome, "landed");
    let md = tip(&d, "lane/x").unwrap();
    assert_eq!(
        d.st.dag.commits[&md].resolves,
        Vec::<(Key, u8)>::new(),
        "the landed commit records no resolution"
    );
    assert_eq!(d.st.dag.commits[&md].parents, vec![x1, m2]);
    assert_eq!(state(&d, "lane/x").nodes[&Nid(2)].parent, None);
    assert_eq!(
        origin(&d, md, 2),
        id(&d, md),
        "a value equal to neither parent's: a new origin"
    );
    assert_ne!(origin(&d, md, 2), origin(&d, x1, 2));
    assert_ne!(origin(&d, md, 2), origin(&d, m2, 2));
    ids_verify(&d);
}

/// [F12 §5.6]: a merge result depends only on the commit DAG, the states, the canonical hlc and the rule tables, and a
/// `Resolve`'s choice is none of them: it is neither hashed nor exported ([F07 §11]; [F12 §6.7]). Two stores run one
/// history and resolve its staged key two ways to one value. main puts #2 under #1 (M1), lane/x #1 under #2 (X1),
/// lane/y forks at X1 and puts #1 under #3 (Y1), and `sync lane/x` stages `#1.parent HierarchyCycle`, resolved to base
/// in A and to theirs in B, both main's root, and landed as L. Both stores hold the same commits and states and give
/// L's value one origin, the one main passes on (OQ-A-13 13.4 (a) read by state; R-20). They merge lane/y into lane/x
/// alike: over the base X1, #1 is two-sided (L's root, whose origin is C₀'s; Y1's #3), and Y1's move is the later
/// (MR-040), while #2 is one-sided (L's #1). A choice record a store keeps on L changes no origin.
#[test]
fn histories_that_differ_only_in_a_resolutions_choice_merge_alike() {
    let origin = |s: &S, c: u64, n: u32| s.st.dag.origin(Some(c), Nid(n), &s.st.alloc);
    let g = "merge/lane/x/from/main";
    let history = |take: Take| {
        let mut s = S::base();
        s.ok(
            tx(vec![
                task("a", "task a"),
                task("b", "task b"),
                task("c", "task c"),
            ]),
            orch(),
        );
        s.ok(branch("x", "main"), orch());
        s.ok(mv(2, Some(1)), orch());
        s.ok(mv(1, Some(2)), orch_on("lane/x"));
        s.ok(branch("y", "lane/x"), orch());
        s.ok(mv(1, Some(3)), orch_on("lane/y"));
        let r = s.run(
            Cmd::Sync {
                lane: Some("lane/x".into()),
                check: false,
            },
            fresh_on("lane/x"),
        );
        assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
        assert_eq!(violations(data(&r)), vec![("#1.parent", "HierarchyCycle")]);
        s.ok(resolve("#1.parent", take), orch_on(g));
        let r = s.run(continue_("main", "lane/x"), fresh_on("main"));
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
        assert_eq!(data(&r).outcome, "landed");
        assert_eq!(parents_12(&s, "lane/x"), (None, Some(Nid(1))));
        let l = tip(&s, "lane/x").unwrap();
        let main_tip = tip(&s, "main").unwrap();
        (s, l, main_tip)
    };
    let (mut a, la, main_a) = history(Take::Base);
    let (mut b, lb, _) = history(Take::Theirs);
    // 1. The same commits and states.
    let ids = |s: &S| {
        s.st.dag
            .commits
            .values()
            .map(|c| (c.seq, c.id))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&a), ids(&b), "the same commits");
    assert_eq!(la, lb);
    assert_eq!(*state(&a, "lane/x"), *state(&b, "lane/x"), "the same state");
    // 2. One origin.
    assert_eq!(
        origin(&a, la, 1),
        origin(&b, lb, 1),
        "both stores give the landed value one origin"
    );
    assert_eq!(
        origin(&a, la, 1),
        origin(&a, main_a, 1),
        "main's origin, passed on by the second parent"
    );
    // 3. The same following merge.
    for s in [&mut a, &mut b] {
        let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
        let d = data(&r);
        assert_eq!(d.outcome, "landed");
        assert!(
            d.violations.is_empty() && d.conflicts.is_empty() && d.hints.is_empty(),
            "{:?} {:?} {:?}",
            d.violations,
            d.conflicts,
            d.hints
        );
    }
    assert_eq!(tip(&a, "lane/x"), tip(&b, "lane/x"));
    assert_eq!(
        a.st.dag.commits[&tip(&a, "lane/x").unwrap()].id,
        b.st.dag.commits[&tip(&b, "lane/x").unwrap()].id,
        "the same merge commit"
    );
    assert_eq!(*state(&a, "lane/x"), *state(&b, "lane/x"));
    assert_eq!(
        parents_12(&a, "lane/x"),
        (Some(Nid(3)), Some(Nid(1))),
        "lane/y's later move wins over the origin main passed on"
    );
    // 4. A store-local record changes nothing.
    b.st.dag.commits.get_mut(&lb).unwrap().resolves =
        vec![(Key::Node(Nid(1), Aspect::Hierarchy), 2)];
    assert_eq!(
        origin(&b, lb, 1),
        origin(&a, la, 1),
        "a choice record a store keeps changes no origin"
    );
    ids_verify(&a);
    ids_verify(&b);
}

/// [F12 §6.5] "On a violation's key" for `DanglingEdge`: lane/x deletes #3 and #4 while main makes #1 block #3 and #2
/// block #4, so the sync stages with two dangling edges. On G each key resolves on its own, although G's view keeps
/// the other violation (a `RESOLVE` there is refused only for a violation it introduces): #1's edge takes lane/x's
/// value (absent), #2's edge is re-pointed to #1 (`repoint`: the edge to the deleted #4 goes, an edge to #1 of its
/// kind comes). The next continue lands with both.
#[test]
fn dangling_edge_keys_resolve_one_at_a_time() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
            task("d", "task d"),
        ]),
        orch(),
    );
    s.ok(branch("x", "main"), orch());
    for n in [3, 4] {
        s.ok(
            tx(vec![Stmt::Delete {
                target: Target::Id(Nid(n)),
                policy: None,
                replaced_by: None,
                release: false,
                reason: Some("gone".into()),
            }]),
            orch_on("lane/x"),
        );
    }
    s.ok(tx(vec![link(1, "blocks", 3), link(2, "blocks", 4)]), orch());
    let r = s.run(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    // In canonical key order, by uid ([F13 §5] VO-2).
    let mut v = violations(d);
    v.sort();
    assert_eq!(
        v,
        vec![
            ("edge:#1:blocks:#3", "DanglingEdge"),
            ("edge:#2:blocks:#4", "DanglingEdge")
        ]
    );
    let g = "merge/lane/x/from/main";
    s.ok(resolve("edge:1:blocks:3", Take::Ours), fresh_on(g));
    s.refused(
        resolve("edge:#2:blocks:#4", Take::Value(P::Int(1))),
        fresh_on(g),
        "usage",
    );
    s.ok(
        resolve("edge:#2:blocks:#4", Take::Repoint(Target::Id(Nid(1)))),
        fresh_on(g),
    );
    let edges = |s: &S, r: &str, n: u32| -> Vec<(String, u32)> {
        state(s, r).nodes[&Nid(n)]
            .out
            .keys()
            .map(|k| (k.kind.clone(), k.dst.0))
            .collect()
    };
    assert!(edges(&s, g, 1).is_empty());
    assert_eq!(edges(&s, g, 2), vec![("blocks".to_string(), 1)]);
    let r = s.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(d.violations.is_empty(), "{:?}", d.violations);
    assert!(edges(&s, "lane/x", 1).is_empty());
    assert_eq!(edges(&s, "lane/x", 2), vec![("blocks".to_string(), 1)]);
    assert!(s.st.dag.live(g).is_none(), "G is deleted");
    ids_verify(&s);
}

/// The WP-91 review's case for spec finding S1b through the Store API: main has #2 under #1; lane/x restructures over
/// three commits — #2 to the root, #1 under #2, #2 under #3, each state a forest — while main changes only
/// #4.priority. By state only lane/x touched #1 and #2 (RS-007), so `sync lane/x` lands with the lane's hierarchy, #1
/// under #2 under #3, and no `HierarchyCycle`; so does `merge lane/x --into main`, after that sync and without it (its
/// step 0 is the same sync).
#[test]
fn a_restructure_over_three_commits_syncs_and_merges() {
    let setup = || {
        let mut s = S::base();
        s.ok(
            tx(vec![
                task("a", "task a"),
                task("b", "task b"),
                task("c", "task c"),
                task("d", "task d"),
            ]),
            orch(),
        );
        s.ok(mv(2, Some(1)), orch());
        s.ok(branch("x", "main"), orch());
        s.ok(mv(2, None), orch_on("lane/x"));
        s.ok(mv(1, Some(2)), orch_on("lane/x"));
        s.ok(mv(2, Some(3)), orch_on("lane/x"));
        s.ok(tx(vec![set(4, &[("priority", P::Int(1))])]), orch());
        s
    };
    let parents = |s: &S, r: &str| {
        let st = state(s, r);
        let p = |n: u32| st.nodes[&Nid(n)].parent;
        (p(1), p(2), p(3))
    };
    let want = (Some(Nid(2)), Some(Nid(3)), None);
    let mut s = setup();
    let r = s.ok(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        orch(),
    );
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(d.violations.is_empty(), "{:?}", d.violations);
    assert_eq!(parents(&s, "lane/x"), want);
    assert_eq!(field(&s, "lane/x", 4, "priority"), prio("P1"));
    let r = s.ok(merge("lane/x", "main"), orch());
    assert_eq!(data(&r).outcome, "landed");
    assert!(data(&r).violations.is_empty());
    assert_eq!(parents(&s, "main"), want);
    ids_verify(&s);
    let mut s = setup();
    let r = s.ok(merge("lane/x", "main"), orch());
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert_eq!(d.sync.as_ref().map(|x| x.outcome), Some("landed"));
    assert!(d.violations.is_empty(), "{:?}", d.violations);
    assert_eq!(parents(&s, "lane/x"), want);
    assert_eq!(parents(&s, "main"), want);
    assert_eq!(field(&s, "main", 4, "priority"), prio("P1"));
    ids_verify(&s);
}

/// PR-014 ([F12 §9.4] step 2): a resolution made before dst changed its key again is stale — a notice names it, the key
/// keeps the recomputed candidate's value (a new `FieldEdit`) and, under `merge.strict`, the command re-stages on G.
/// Resolved again there, the next continue lands: G's commits are found by their ref, since the re-staged commit's
/// first parent is dst's tip.
#[test]
fn a_stale_resolution_is_named_and_restages() {
    let mut s = two_tasks();
    s.ok(
        Cmd::ConfigSet {
            key: "merge.strict".into(),
            value: "true".into(),
            scope: crate::confcmd::FileScope::Store,
        },
        Ctx::default(),
    );
    s.ok(tx(vec![set(1, &[("priority", P::Int(1))])]), orch());
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(3))])]),
        orch_on("lane/x"),
    );
    let r = s.run(strict_merge("main", "lane/x"), orch());
    assert_eq!(r.outcome, Outcome::Staged);
    let g = "merge/lane/x/from/main";
    s.ok(resolve("#1.priority", Take::Theirs), orch_on(g));
    // dst moves after staging and changes the resolved key again.
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(4))])]),
        orch_on("lane/x"),
    );
    let d1 = tip(&s, "lane/x");
    let r = s.run(continue_("main", "lane/x"), fresh_on("main"));
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.notices.len(), 1, "{:?}", d.notices);
    assert!(d.notices[0].contains("#1.priority"), "{}", d.notices[0]);
    assert_eq!(
        d.conflicts,
        vec![("#1.priority".to_string(), "FieldEdit".to_string())]
    );
    let c = &s.st.dag.commits[&r.commit.unwrap()];
    assert_eq!(c.parents, vec![d1.unwrap(), tip(&s, "main").unwrap()]);
    assert_eq!(tip(&s, g), r.commit);
    // Resolved again on G (lane/x's P4) and continued: the resolution is not stale and lands.
    s.ok(resolve("#1.priority", Take::Ours), fresh_on(g));
    let r = s.run(continue_("main", "lane/x"), fresh_on("main"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(d.notices.is_empty(), "{:?}", d.notices);
    assert_eq!(field(&s, "lane/x", 1, "priority"), prio("P4"));
    assert!(s.st.dag.live(g).is_none(), "G is deleted");
    ids_verify(&s);
}

/// VBC-6: three LCAs are merged in (gen, id) order with the inner bases of [F12 §5.2]; VBC-7: a nested criss-cross
/// recurses; VBC-12: two stores running one history write byte-identical merge commits.
#[test]
fn vbc_6_7_12_three_lcas_nesting_and_determinism() {
    let build = || {
        let mut s = S::base();
        s.ok(tx(vec![task("k", "task k")]), orch());
        for (l, f) in [("a", "estimate"), ("b", "title"), ("c", "priority")] {
            s.ok(branch(l, "main"), orch());
            let v = match f {
                "estimate" => P::Int(5),
                "title" => t("renamed"),
                _ => P::Int(1),
            };
            s.ok(tx(vec![set(1, &[(f, v)])]), orch_on(&format!("lane/{l}")));
            s.ok(branch(&format!("{l}0"), &format!("lane/{l}")), orch());
        }
        // x ⊇ {L1, L2, L3} through a; y ⊇ {L1, L2, L3} through c.
        s.ok(branch("x", "lane/a0"), orch());
        s.ok(merge("lane/b0", "lane/x"), orch());
        s.ok(merge("lane/c0", "lane/x"), orch());
        s.ok(branch("y", "lane/c0"), orch());
        s.ok(merge("lane/b0", "lane/y"), orch());
        s.ok(merge("lane/a0", "lane/y"), orch());
        let r = s.ok(merge("lane/y", "lane/x"), orch());
        (s, r)
    };
    let (s, r) = build();
    let d = data(&r);
    assert_eq!(d.lca.len(), 3, "{:?}", d.lca);
    assert!(d.virtual_base);
    assert!(d.conflicts.is_empty());
    let st = state(&s, "lane/x");
    let x = &st.nodes[&Nid(1)];
    assert_eq!(x.fields.get("estimate"), Some(&Value::Int(5)));
    assert_eq!(x.fields.get("title"), Some(&Value::Text("renamed".into())));
    assert_eq!(x.fields.get("priority"), Some(&Value::Enum("P1".into())));
    ids_verify(&s);
    let (s2, r2) = build();
    assert_eq!(
        s.st.dag.commits[&r.commit.unwrap()].id,
        s2.st.dag.commits[&r2.commit.unwrap()].id,
        "VBC-12"
    );
    // VBC-7: C and D criss-cross A and B, which criss-cross L1 and L2: LCA(C, D) = {A, B} and the inner base of
    // (A, B) is itself a virtual base.
    let mut s = S::base();
    s.ok(tx(vec![task("k", "task k")]), orch());
    for l in ["a", "b"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(
        tx(vec![set(1, &[("estimate", P::Int(1))])]),
        orch_on("lane/a"),
    );
    s.ok(tx(vec![set(1, &[("title", t("t2"))])]), orch_on("lane/b"));
    s.ok(branch("a1", "lane/a"), orch());
    s.ok(branch("b1", "lane/b"), orch());
    s.ok(merge("lane/b1", "lane/a"), orch());
    s.ok(merge("lane/a1", "lane/b"), orch());
    s.ok(branch("a2", "lane/a"), orch());
    s.ok(branch("b2", "lane/b"), orch());
    s.ok(merge("lane/b2", "lane/a"), orch());
    s.ok(merge("lane/a2", "lane/b"), orch());
    let r = s.ok(merge("lane/b", "lane/a"), orch());
    let d = data(&r);
    assert_eq!(
        (d.lca.len(), d.virtual_base, d.outcome),
        (2, true, "landed")
    );
    // The inner base of the two LCAs is itself virtual: their common ancestors have two maximal elements.
    let (x, y) = (
        s.st.dag.ancestors(Some(d.lca[0])),
        s.st.dag.ancestors(Some(d.lca[1])),
    );
    let common: std::collections::BTreeSet<u64> = x.intersection(&y).copied().collect();
    assert_eq!(s.st.dag.maximal(&common).len(), 2);
    assert!(d.conflicts.is_empty());
    ids_verify(&s);
}

/// VBC-11: a `DeleteVsModify` in the virtual base, then both sides resolved it differently: RVB-4 with class
/// `DeleteVsModify` and RS-008's provisional state.
#[test]
fn vbc_11_delete_versus_modify_in_the_virtual_base() {
    let mut s = S::base();
    s.ok(tx(vec![task("k", "task k")]), orch());
    for l in ["a", "b"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(1)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: Some("gone".into()),
        }]),
        orch_on("lane/a"),
    );
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(0))])]),
        orch_on("lane/b"),
    );
    s.ok(branch("a1", "lane/a"), orch());
    s.ok(branch("b1", "lane/b"), orch());
    s.ok(merge("lane/b1", "lane/a"), orch());
    s.ok(merge("lane/a1", "lane/b"), orch());
    // lane/a keeps the deletion (ours), lane/b restores the modified node (ours).
    s.ok(resolve("#1.existence", Take::Ours), fresh_on("lane/a"));
    s.ok(resolve("#1.existence", Take::Ours), fresh_on("lane/b"));
    let r = s.ok(merge("lane/b", "lane/a"), orch());
    assert!(data(&r).virtual_base);
    assert_eq!(
        data(&r).conflicts,
        vec![("#1.existence".to_string(), "DeleteVsModify".to_string())]
    );
    let st = state(&s, "lane/a");
    let c = &st.nodes[&Nid(1)].conflicts[&Aspect::Existence];
    assert_eq!(
        c.prov,
        Some(crate::state::Side::Ours),
        "delete-wins: the deleting side, ours"
    );
    assert!(!st.nodes[&Nid(1)].live());
    ids_verify(&s);
}

/// The history of examples E2 and E3 of [RULES/merge-table] open point 35 case (v), the WP-91 closure's P7. lane/x puts
/// #2 under #1 (Y), then main puts #1 under #2 (X); `sync lane/x` meets the cycle of two one-sided keys, resets #1
/// (main's, the later origin) and stages `#1.parent HierarchyCycle`, which is resolved to `ours` and continued (N: #1
/// at the root, #2 under #1; its first-parent changeset has no hierarchy entry). lane/x then moves #1 under #3 (Z).
fn synced_to_ours_then_moved() -> S {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    s.ok(branch("x", "main"), orch());
    s.ok(mv(2, Some(1)), orch_on("lane/x"));
    s.ok(mv(1, Some(2)), orch());
    let r = s.run(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    assert_eq!(violations(data(&r)), vec![("#1.parent", "HierarchyCycle")]);
    let g = "merge/lane/x/from/main";
    s.ok(resolve("#1.parent", Take::Ours), fresh_on(g));
    let r = s.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(parents_12(&s, "lane/x"), (None, Some(Nid(1))));
    let sync = &s.st.dag.commits[&tip(&s, "lane/x").unwrap()];
    assert_eq!(sync.kind, "sync");
    assert!(
        !sync
            .changeset
            .keys()
            .any(|k| matches!(k, Key::Node(_, Aspect::Hierarchy))),
        "the sync kept its first parent's hierarchy"
    );
    s.ok(mv(1, Some(3)), fresh_on("lane/x"));
    s
}

/// Example E2 of [RULES/merge-table] open point 35 case (v) ([RULES/merge-table] RS-007; decided by [AR §11] OQ-A-11
/// 11.1 (A), which OQ-A-13 13.2 (a) keeps). On [`synced_to_ours_then_moved`]'s history, `merge lane/x --into main`,
/// with main unchanged since the sync, has the base X = tip(main): main touched no key, so every hierarchy key takes
/// lane/x's value, and the merge lands with #1 under #3 and #2 under #1.
#[test]
fn a_sync_resolved_to_ours_then_merged_into_an_unmoved_main_lands_the_lane() {
    let mut s = synced_to_ours_then_moved();
    let lane = parents_12(&s, "lane/x");
    assert_eq!(lane, (Some(Nid(3)), Some(Nid(1))));
    let x = tip(&s, "main").unwrap();
    let r = s.run(merge("lane/x", "main"), fresh_on("main"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert!(d.sync.is_none(), "main did not move since the sync");
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    assert_eq!(d.lca, vec![x], "the base is X = tip(main)");
    assert_eq!(parents_12(&s, "main"), lane);
    ids_verify(&s);
}

/// Example E3 of [RULES/merge-table] open point 35 case (v), the daily path "sync, resolve, keep working, sync"
/// ([RULES/merge-table] RS-007; decided by [AR §11] OQ-A-13 13.2 (a)). On [`synced_to_ours_then_moved`]'s history, main
/// sets #3.priority (W, no hierarchy entry) and lane/x syncs again. The base is X, which holds #1 under #2; main holds
/// every hierarchy key at X's value, so each of lane/x's keys is one-sided (#1 under #3, #2 under #1) and the sync
/// lands with lane/x's hierarchy.
#[test]
fn a_second_sync_after_a_sync_resolved_to_ours_lands_clean() {
    let mut s = synced_to_ours_then_moved();
    let x = tip(&s, "main").unwrap();
    let lane = parents_12(&s, "lane/x");
    s.ok(tx(vec![set(3, &[("priority", P::Int(1))])]), orch());
    let r = s.run(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        fresh_on("lane/x"),
    );
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert_eq!(d.lca, vec![x], "the base is X, main's first move");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    assert_eq!(parents_12(&s, "lane/x"), lane);
    assert_eq!(field(&s, "lane/x", 3, "priority"), prio("P1"));
    ids_verify(&s);
}

/// The WP-91 closure's P1, the example of [RULES/merge-table] open point 35 case (ii) ([RULES/merge-table] RS-007;
/// DM-003; [AR §11] OQ-A-13). lane/a put #1 under #2 and then set #4.priority (C); main put #2 under #1 and then #1
/// under #3. The pick's base b = state(p₁(C)) and src t = state(C) agree on every hierarchy key, so each key is at most
/// one-sided on dst: the pick lands main's hierarchy with C's priority and changes no hierarchy key (a revert or a
/// cherry-pick of a commit with no hierarchy entry lands o's hierarchy).
#[test]
fn a_cherry_pick_of_a_commit_with_no_move_keeps_dsts_hierarchy() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
            task("d", "task d"),
        ]),
        orch(),
    );
    s.ok(branch("a", "main"), orch());
    s.ok(mv(1, Some(2)), orch_on("lane/a"));
    let c = s
        .ok(
            tx(vec![set(4, &[("priority", P::Int(0))])]),
            orch_on("lane/a"),
        )
        .commit
        .expect("C");
    s.ok(mv(2, Some(1)), orch());
    s.ok(mv(1, Some(3)), orch());
    let before = tip(&s, "main");
    let r = s.run(
        Cmd::CherryPick {
            commit: format!("s{c}"),
            onto: Some("main".into()),
            message: String::new(),
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    assert_eq!(parents_12(&s, "main"), (Some(Nid(3)), Some(Nid(1))));
    assert_eq!(field(&s, "main", 4, "priority"), prio("P0"));
    let m = &s.st.dag.commits[&tip(&s, "main").unwrap()];
    assert_eq!(
        (m.kind, m.parents.clone(), m.origin),
        ("cherry-pick", vec![before.unwrap()], Some(c))
    );
    assert!(
        !m.changeset
            .keys()
            .any(|k| matches!(k, Key::Node(_, Aspect::Hierarchy))),
        "the pick changes no hierarchy key"
    );
    ids_verify(&s);
}

/// RS-007 for a revert or a cherry-pick of a move ([RULES/merge-table] RS-007, MR-040, DM-003 to DM-005; [AR §11]
/// OQ-A-13 13.4 (a)): src's value has C's origin, and dst's the origin of the commit that produced it.
/// - A cherry-pick of a lane commit that puts #1 under #2, over a main commit with no hierarchy entry, lands the move:
///   only src changed #1.
/// - A revert of main's commit that put #1 under #2 puts #1 back at the root, src's (state(p₁(C))'s) value.
/// - When a later main commit put #1 under #3, the revert's key is two-sided and main's later move wins (MR-040): the
///   revert lands with #1 under #3, no violation and no hierarchy change.
/// - A cherry-pick of a lane move of #1 that main moved after C: main's later move wins the same way, #1 stays under
///   #3.
/// - A cherry-pick of a lane move of #1 under #2 onto a main that put #2 under #1 after C: the two one-sided keys close
///   a cycle, and for a pick the cycle repair resets the key only C changed first, so the pick stages `#1.parent
///   HierarchyCycle`, the picked move's own key, although main's move is the later.
#[test]
fn a_revert_or_cherry_pick_of_a_move_takes_the_later_origin() {
    let three = || {
        let mut s = S::base();
        s.ok(
            tx(vec![
                task("a", "task a"),
                task("b", "task b"),
                task("c", "task c"),
            ]),
            orch(),
        );
        s.ok(branch("x", "main"), orch());
        s
    };
    let parent = |s: &S, n: u32| state(s, "main").nodes[&Nid(n)].parent;
    let revert = |c: u64| Cmd::Revert {
        commit: format!("s{c}"),
        onto: Some("main".into()),
        mainline: None,
        message: String::new(),
    };
    let landed = |r: &crate::api::Reply| {
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
        let d = data(r);
        assert_eq!(d.outcome, "landed");
        assert!(
            d.violations.is_empty() && d.conflicts.is_empty(),
            "{:?} {:?}",
            d.violations,
            d.conflicts
        );
    };
    // A cherry-pick of a lane move.
    let mut s = three();
    let c = s.ok(mv(1, Some(2)), orch_on("lane/x")).commit.unwrap();
    s.ok(tx(vec![set(3, &[("priority", P::Int(1))])]), orch());
    let r = s.run(
        Cmd::CherryPick {
            commit: format!("s{c}"),
            onto: Some("main".into()),
            message: String::new(),
        },
        orch(),
    );
    landed(&r);
    assert_eq!(parent(&s, 1), Some(Nid(2)), "C's move lands");
    assert_eq!(field(&s, "main", 3, "priority"), prio("P1"));
    ids_verify(&s);
    // A revert of main's move.
    let mut s = three();
    let c = s.ok(mv(1, Some(2)), orch()).commit.unwrap();
    s.ok(tx(vec![set(3, &[("priority", P::Int(1))])]), orch());
    let r = s.run(revert(c), orch());
    landed(&r);
    assert_eq!(parent(&s, 1), None, "the revert puts #1 back at the root");
    assert_eq!(field(&s, "main", 3, "priority"), prio("P1"));
    ids_verify(&s);
    // A revert of main's move after main moved #1 again: main's later move wins (MR-040).
    let mut s = three();
    let c = s.ok(mv(1, Some(2)), orch()).commit.unwrap();
    s.ok(mv(1, Some(3)), orch());
    let r = s.run(revert(c), orch());
    landed(&r);
    assert_eq!(parent(&s, 1), Some(Nid(3)), "main's later move decides");
    let rc = &s.st.dag.commits[&r.commit.expect("the revert commit")];
    assert_eq!((rc.kind, rc.origin), ("revert", Some(c)));
    assert!(
        !rc.changeset
            .keys()
            .any(|k| matches!(k, Key::Node(_, Aspect::Hierarchy))),
        "the revert changes no hierarchy key"
    );
    ids_verify(&s);
    let pick = |c: u64| Cmd::CherryPick {
        commit: format!("s{c}"),
        onto: Some("main".into()),
        message: String::new(),
    };
    // A cherry-pick of a lane move whose key main moved after C: main's later move stands.
    let mut s = three();
    let c = s.ok(mv(1, Some(2)), orch_on("lane/x")).commit.unwrap();
    s.ok(mv(1, Some(3)), orch());
    let r = s.run(pick(c), orch());
    landed(&r);
    assert_eq!(parent(&s, 1), Some(Nid(3)), "main's later move stands");
    ids_verify(&s);
    // A cherry-pick whose move closes a cycle on dst's state stages the picked key.
    let mut s = three();
    let c = s.ok(mv(1, Some(2)), orch_on("lane/x")).commit.unwrap();
    s.ok(mv(2, Some(1)), orch());
    let before = tip(&s, "main");
    let r = s.run(pick(c), orch());
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);
    assert_eq!(violations(d), vec![("#1.parent", "HierarchyCycle")]);
    let g = d.staging_ref.clone().expect("G");
    assert_eq!(
        parents_12(&s, &g),
        (None, Some(Nid(1))),
        "the staged candidate"
    );
    assert_eq!(tip(&s, "main"), before, "dst did not move");
    ids_verify(&s);
}

/// [RULES/merge-table] open point 35 (v), example E1: the default path into `main`, with no resolution
/// ([RULES/merge-table] RS-007; decided by [AR §11] OQ-A-11 11.1 (A), which OQ-A-13 13.2 (a) keeps). lane/x puts #2
/// under #3, then #1 under #2, then #2 back at the root; main then puts #3 under #1. `merge lane/x --into main` runs
/// step 0's sync: by state lane/x touched only #1 (under #2) and main only #3 (under #1), so the sync lands clean (#1
/// under #2, #3 under #1). The merge itself has the base tip(main), where main touched no key, so it lands with
/// lane/x's hierarchy.
#[test]
fn a_clean_sync_first_merge_into_main_takes_the_lanes_hierarchy() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    s.ok(branch("x", "main"), orch());
    s.ok(mv(2, Some(3)), orch_on("lane/x"));
    s.ok(mv(1, Some(2)), orch_on("lane/x"));
    s.ok(mv(2, None), orch_on("lane/x"));
    s.ok(mv(3, Some(1)), orch());
    let r = s.run(merge("lane/x", "main"), fresh_on("main"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    let sync = d.sync.as_ref().expect("step 0's sync");
    assert_eq!(sync.outcome, "landed");
    assert!(sync.violations.is_empty() && sync.conflicts.is_empty());
    let lane = state(&s, "lane/x");
    let want = vec![Some(Nid(2)), None, Some(Nid(1))];
    assert_eq!(
        (1..=3)
            .map(|n| lane.nodes[&Nid(n)].parent)
            .collect::<Vec<_>>(),
        want
    );
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    let main = state(&s, "main");
    assert_eq!(
        (1..=3)
            .map(|n| main.nodes[&Nid(n)].parent)
            .collect::<Vec<_>>(),
        want
    );
    ids_verify(&s);
}

/// Example E4 of [RULES/merge-table] open point 35 case (v), a history whose commits all descend from the base
/// ([RULES/merge-table] RS-007, MR-040; decided by [AR §11] OQ-A-13 13.2 (a) and 13.4 (a)). lane/b puts #1 under #2
/// (B1); lane/a, forked at the same commit F, then puts #2 under #1 (A1) and later #1 under #3 (A2). `merge lane/b
/// --into lane/a` lands clean with no hint: #1 is two-sided (lane/a's #3, lane/b's #2), and lane/a's value has the later
/// origin (A2 after B1, MR-040); #2 is one-sided (lane/a's #1); the result #1 under #3, #2 under #1 is a forest.
/// Merging lane/a into an unmoved `main` is one-sided (its base is tip(main)) and lands with lane/a's hierarchy. The
/// replay staged `#2.parent HierarchyCycle` at the first merge, which a forest of the allowed values avoids.
#[test]
fn a_merge_that_lands_the_later_move_then_merged_into_an_unmoved_main_lands_the_lane() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    let f = tip(&s, "main");
    for l in ["a", "b"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(mv(1, Some(2)), orch_on("lane/b"));
    s.ok(mv(2, Some(1)), orch_on("lane/a"));
    s.ok(mv(1, Some(3)), orch_on("lane/a"));
    let r = s.run(merge("lane/b", "lane/a"), fresh_on("lane/a"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty() && d.hints.is_empty(),
        "{:?} {:?} {:?}",
        d.violations,
        d.conflicts,
        d.hints
    );
    let m = tip(&s, "lane/a").unwrap();
    assert_eq!(s.st.dag.commits[&m].parents.len(), 2);
    let lane = parents_12(&s, "lane/a");
    assert_eq!(lane, (Some(Nid(3)), Some(Nid(1))));
    let r = s.run(merge("lane/a", "main"), fresh_on("main"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert!(d.sync.is_none(), "main did not move since the fork");
    assert_eq!(d.outcome, "landed");
    assert_eq!(d.lca, f.into_iter().collect::<Vec<_>>());
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    assert_eq!(parents_12(&s, "main"), lane);
    ids_verify(&s);
}

/// E5 of [RULES/merge-table] open point 35 (v), E4's history on a two-sided sync ([RULES/merge-table] RS-007, MR-040;
/// decided by [AR §11] OQ-A-13 13.2 (a) and 13.4 (a)). lane/b puts #1 under #2; lane/a, forked at the same commit F,
/// puts #2 under #1 and later #1 under #3; `merge lane/b --into lane/a` lands clean, as in
/// [`a_merge_that_lands_the_later_move_then_merged_into_an_unmoved_main_lands_the_lane`], with lane/a's later move of
/// #1. main then sets #3.priority, a commit with no hierarchy entry, and lane/a syncs: over the base F, main holds every
/// hierarchy key at F's value, so each of lane/a's keys is one-sided and the sync lands with lane/a's hierarchy. The
/// replay staged the merge, and only the resolved key's re-assertion (OQ-A-12 (c)) kept the sync from staging again.
#[test]
fn a_sync_after_a_merge_that_landed_the_later_move_lands_the_lane() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    let f = tip(&s, "main");
    for l in ["a", "b"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(mv(1, Some(2)), orch_on("lane/b"));
    s.ok(mv(2, Some(1)), orch_on("lane/a"));
    s.ok(mv(1, Some(3)), orch_on("lane/a"));
    let r = s.run(merge("lane/b", "lane/a"), fresh_on("lane/a"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert!(
        d.violations.is_empty() && d.hints.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.hints
    );
    let lane = parents_12(&s, "lane/a");
    assert_eq!(lane, (Some(Nid(3)), Some(Nid(1))));
    s.ok(tx(vec![set(3, &[("priority", P::Int(1))])]), orch());
    let r = s.run(
        Cmd::Sync {
            lane: Some("lane/a".into()),
            check: false,
        },
        fresh_on("lane/a"),
    );
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert_eq!(d.lca, f.into_iter().collect::<Vec<_>>());
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    assert_eq!(parents_12(&s, "lane/a"), lane);
    ids_verify(&s);
}

/// E5 of [RULES/merge-table] open point 35 (v) on the path "sync, resolve to `ours`, sync", in the order where the
/// lane's own move is the later one (`wave-3c-arbiter.md` W3C-ARB-2; RS-007, MR-040; decided by [AR §11] OQ-A-13
/// 13.2 (a) and 13.4 (a)). main puts #2 under #1 (X); lane/x puts #1 under #2 (Y), then #2 under #3 (Y2). The first
/// `sync lane/x` lands clean with no hint: #2 is two-sided and lane/x's value has the later origin (Y2 after X,
/// MR-040), #1 is one-sided (lane/x's #2), and #1 under #2, #2 under #3 is a forest. Each later sync, after main makes a
/// commit with no hierarchy entry, has a base that moves on, where every key lane/x holds is one-sided: it lands with
/// lane/x's hierarchy. The first sync keeps the lane's later move by MR-040's original origins. The replay staged
/// `#1.parent HierarchyCycle` at the first sync, which a forest of the allowed values avoids.
#[test]
fn a_sync_after_a_sync_that_kept_the_lanes_later_move_lands_every_later_sync() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    let f = tip(&s, "main");
    s.ok(branch("x", "main"), orch());
    s.ok(mv(2, Some(1)), orch());
    s.ok(mv(1, Some(2)), orch_on("lane/x"));
    s.ok(mv(2, Some(3)), orch_on("lane/x"));
    let sync = |s: &mut S| {
        s.run(
            Cmd::Sync {
                lane: Some("lane/x".into()),
                check: false,
            },
            fresh_on("lane/x"),
        )
    };
    for round in 0..3 {
        if round > 0 {
            s.ok(
                tx(vec![set(3, &[("priority", P::Int(round))])]),
                fresh_on("main"),
            );
        }
        let r = sync(&mut s);
        assert_eq!(r.outcome, Outcome::Ok, "round {round}: {:?}", r.error);
        let d = data(&r);
        assert_eq!(d.outcome, "landed", "round {round}");
        if round == 0 {
            assert_eq!(d.lca, f.into_iter().collect::<Vec<_>>());
        } else {
            assert_ne!(
                d.lca,
                f.into_iter().collect::<Vec<_>>(),
                "the base moves on"
            );
        }
        assert!(
            d.violations.is_empty() && d.conflicts.is_empty() && d.hints.is_empty(),
            "round {round}: {:?} {:?} {:?}",
            d.violations,
            d.conflicts,
            d.hints
        );
        assert_eq!(parents_12(&s, "lane/x"), (Some(Nid(2)), Some(Nid(3))));
    }
    ids_verify(&s);
}

/// E6 of [RULES/merge-table] open point 35 (v) (`wave-3c-arbiter.md` W3C-ARB-1; RS-007, MR-039; [F12 §7.2]; decided
/// by [AR §11] OQ-A-13 13.2 (a)). Tasks #1 to #4; lane/y puts #2 under #3 (Y1); lane/x puts #1 under #3 (X1); main puts
/// #4 under #2 (M1); lane/x puts #3 under #4 (X2); main puts #2 under #1 (M2); `merge lane/x --into lane/y` lands (MY);
/// `sync lane/x` meets the cycle #1 → #3 → #4 → #2 → #1 of one-sided keys, resets #2 (the latest origin, M2) and stages
/// `#2.parent`, which is resolved to `ours` (N). `merge lane/y --into lane/x` has the base X2, where #1 and #3 are
/// untouched (#3 under #4 in b, o and t); lane/y alone moved #2 (under #3) and lane/x alone #4 (under #2, M1's), which
/// closes #2 → #3 → #4 → #2: a genuine cycle. RS-007 resets #4, whose origin M1 is later than Y1's, and the merge
/// stages `#4.parent HierarchyCycle` with #4 at the root and #3 still under #4, the key all three states hold (it is
/// never reset, [F12 §7.2]). `--take ours` (#4 under #2) would re-close the cycle and is refused; `--take theirs`
/// (lane/y's root) resolves it, and the merge lands. The replay landed this merge (OQ-A-12's "E6 lands", which OQ-A-13
/// withdraws).
#[test]
fn a_cross_lane_merge_after_a_resolved_sync_keeps_a_key_all_three_states_hold() {
    let mut s = S::base();
    s.ok(
        tx((1..=4)
            .map(|i| task(&format!("t{i}"), &format!("task {i}")))
            .collect()),
        orch(),
    );
    for l in ["x", "y"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(mv(2, Some(3)), orch_on("lane/y"));
    s.ok(mv(1, Some(3)), orch_on("lane/x"));
    s.ok(mv(4, Some(2)), orch());
    let x2 = s.ok(mv(3, Some(4)), orch_on("lane/x")).commit.expect("X2");
    s.ok(mv(2, Some(1)), orch());
    let r = s.ok(merge("lane/x", "lane/y"), fresh_on("lane/y"));
    assert_eq!(data(&r).outcome, "landed");
    let r = s.run(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        fresh_on("lane/x"),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    assert_eq!(violations(data(&r)), vec![("#2.parent", "HierarchyCycle")]);
    s.ok(
        resolve("#2.parent", Take::Ours),
        fresh_on("merge/lane/x/from/main"),
    );
    let r = s.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let three = |s: &S, r: &str| state(s, r).nodes[&Nid(3)].parent;
    assert_eq!(three(&s, "lane/x"), Some(Nid(4)));
    assert_eq!(three(&s, "lane/y"), Some(Nid(4)));
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.lca, vec![x2]);
    assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);
    assert_eq!(violations(d), vec![("#4.parent", "HierarchyCycle")]);
    assert_eq!(
        state(&s, "main").nodes[&Nid(3)].parent,
        None,
        "main never moved #3"
    );
    let g = "merge/lane/x/from/lane/y";
    let four = |s: &S, r: &str| state(s, r).nodes[&Nid(4)].parent;
    assert_eq!(
        (three(&s, g), four(&s, g)),
        (Some(Nid(4)), None),
        "the staged candidate: #4 reset to b, the key all three states hold kept"
    );
    s.refused(resolve("#4.parent", Take::Ours), fresh_on(g), "E405");
    s.ok(resolve("#4.parent", Take::Theirs), fresh_on(g));
    let r = s.run(continue_("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    assert_eq!(
        (three(&s, "lane/x"), four(&s, "lane/x")),
        (Some(Nid(4)), None),
        "the kept key keeps its value"
    );
    assert!(s.st.dag.live(g).is_none(), "G is deleted");
    ids_verify(&s);
}

/// A store with tasks #1–#4 on `main` and lanes `lane/x` and `lane/y` forked from it at one commit.
fn four_tasks_two_lanes() -> S {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
            task("d", "task d"),
        ]),
        orch(),
    );
    s.ok(branch("x", "main"), orch());
    s.ok(branch("y", "main"), orch());
    assert_eq!(tip(&s, "lane/x"), tip(&s, "lane/y"));
    s
}

/// [RULES/merge-table] open point 35 case (i), its example ([RULES/merge-table] RS-007, MR-040; [AR §11] OQ-A-13 13.2
/// (a) and 13.4 (a)). lane/x puts #2 under #1; lane/y, forked before main's move, puts #2 under #4; main then puts #1
/// under #2; `sync lane/x` resets #1 (main's, the later origin) and stages `#1.parent HierarchyCycle`, which is
/// resolved to `ours` (#1 at the root, #2 under #1). `merge lane/x --into lane/y` has the fork as its base: #1 is at
/// the root in b, o and t, so it keeps it, and #2 is two-sided, where lane/y's move is later than lane/x's (the sync
/// passes lane/x's origin on). The merge lands #1 at the root and #2 under #4. A rule that re-applied main's move of #1
/// would land #1 under #2, which neither lane holds.
#[test]
fn a_key_a_sync_resolved_to_ours_keeps_its_value_in_a_later_merge() {
    let mut s = four_tasks_two_lanes();
    s.ok(mv(2, Some(1)), orch_on("lane/x"));
    s.ok(mv(2, Some(4)), orch_on("lane/y"));
    s.ok(mv(1, Some(2)), orch());
    let r = s.run(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    assert_eq!(violations(data(&r)), vec![("#1.parent", "HierarchyCycle")]);
    let g = "merge/lane/x/from/main";
    s.ok(resolve("#1.parent", Take::Ours), fresh_on(g));
    let r = s.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(parents_12(&s, "lane/x"), (None, Some(Nid(1))));
    let sync = tip(&s, "lane/x").unwrap();
    assert_eq!(s.st.dag.commits[&sync].kind, "sync");
    let r = s.run(merge("lane/x", "lane/y"), fresh_on("lane/y"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    assert_eq!(parents_12(&s, "lane/y"), (None, Some(Nid(4))));
    ids_verify(&s);
}

/// MR-040 with the original origins ([RULES/merge-table] RS-007, MR-040; [AR §11] OQ-A-13 13.4 (a)): a sync passes a
/// value's origin on, so a side's own earlier move keeps its own (hlc, commit id) against a third branch. lane/x puts
/// #2 under #1; lane/y, a third branch, then puts #2 under #3; main then puts #3 under #4, and `sync lane/x` lands
/// clean. `merge lane/x --into lane/y` lands with #2 under #3: lane/y's move, later than lane/x's, still wins. Timing
/// lane/x's value at the sync would have beaten lane/y's move.
#[test]
fn a_third_branchs_later_move_still_wins_over_a_synced_lanes_earlier_one() {
    let mut s = four_tasks_two_lanes();
    s.ok(mv(2, Some(1)), orch_on("lane/x"));
    s.ok(mv(2, Some(3)), orch_on("lane/y"));
    s.ok(mv(3, Some(4)), orch());
    let r = s.ok(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        orch(),
    );
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(d.violations.is_empty(), "{:?}", d.violations);
    let sync = tip(&s, "lane/x").unwrap();
    assert_eq!(s.st.dag.commits[&sync].kind, "sync");
    let lane = state(&s, "lane/x");
    assert_eq!(
        (lane.nodes[&Nid(2)].parent, lane.nodes[&Nid(3)].parent),
        (Some(Nid(1)), Some(Nid(4)))
    );
    assert_eq!(state(&s, "main").nodes[&Nid(2)].parent, None);
    let r = s.run(merge("lane/x", "lane/y"), fresh_on("lane/y"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    let y = state(&s, "lane/y");
    assert_eq!(
        (y.nodes[&Nid(2)].parent, y.nodes[&Nid(3)].parent),
        (Some(Nid(3)), Some(Nid(4))),
        "lane/y's later move of #2 wins"
    );
    ids_verify(&s);
}

/// A sync that holds main's value of a key passes its origin on ([RULES/merge-table] RS-007, MR-040; [AR §11] OQ-A-13
/// 13.4 (a)). lane/x and main both put #2 under #3; lane/y, a third branch, then puts #2 under #4; `sync lane/x` lands
/// clean, holding #2 at the value both parents hold. `merge lane/x --into lane/y` lands with #2 under #4: lane/y's move
/// is later than lane/x's own move to #3, whose origin the sync passes on. Timing the value at the sync would have
/// beaten lane/y's move.
#[test]
fn a_sync_that_holds_mains_value_of_a_key_passes_its_origin_on() {
    let mut s = four_tasks_two_lanes();
    s.ok(mv(2, Some(3)), orch_on("lane/x"));
    let m = s.ok(mv(2, Some(3)), orch()).commit.expect("main's move");
    s.ok(mv(2, Some(4)), orch_on("lane/y"));
    let r = s.ok(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        orch(),
    );
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    let sync = tip(&s, "lane/x").unwrap();
    let sc = &s.st.dag.commits[&sync];
    assert_eq!((sc.kind, sc.parents.len()), ("sync", 2));
    assert_eq!(sc.parents[1], m);
    for b in ["lane/x", "main"] {
        assert_eq!(state(&s, b).nodes[&Nid(2)].parent, Some(Nid(3)), "{b}");
    }
    let r = s.run(merge("lane/x", "lane/y"), fresh_on("lane/y"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    assert_eq!(
        state(&s, "lane/y").nodes[&Nid(2)].parent,
        Some(Nid(4)),
        "lane/y's later move of #2 wins"
    );
    ids_verify(&s);
}

/// RS-007 for a cherry-pick of C takes the later origin of a key both C and dst moved ([RULES/merge-table] RS-007,
/// MR-040; decided by [AR §11] OQ-A-13 13.4 (a)): src's value has C's origin, and dst's the origin of the commit that
/// produced it, which a `sync` passes on.
/// - dst moved the picked key before C: main puts #1 under #3, then lane/x puts #1 under #2 (C). Picking C onto main
///   lands #1 under #2, C's later move (MR-040).
/// - dst holds the key through a sync: main puts #1 under #3 (M); lane/x then puts #1 under #4 (X); lane/y puts #1
///   under #2 (C); `sync lane/x` lands clean with #1 under #4 (X is later than M), and its net changeset has no
///   hierarchy entry, so X's origin passes on. Picking C onto lane/x lands #1 under #2: C is later than X. `merge lane/y
///   --into lane/x` then lands #1 under #2 too, both sides alike. The replay re-timed X's move at the sync, as a
///   second-parent step key, and kept #1 under #4.
#[test]
fn a_cherry_pick_takes_the_later_origin_of_a_key_dst_moved() {
    let pick = |c: u64, onto: &str| Cmd::CherryPick {
        commit: format!("s{c}"),
        onto: Some(onto.into()),
        message: String::new(),
    };
    let landed = |r: &crate::api::Reply| {
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
        let d = data(r);
        assert_eq!(d.outcome, "landed");
        assert!(
            d.violations.is_empty() && d.conflicts.is_empty(),
            "{:?} {:?}",
            d.violations,
            d.conflicts
        );
    };
    let parent = |s: &S, r: &str| state(s, r).nodes[&Nid(1)].parent;
    // dst moved the key before C.
    let mut s = four_tasks_two_lanes();
    s.ok(mv(1, Some(3)), orch());
    let c = s.ok(mv(1, Some(2)), orch_on("lane/x")).commit.expect("C");
    let r = s.run(pick(c, "main"), fresh_on("main"));
    landed(&r);
    assert_eq!(parent(&s, "main"), Some(Nid(2)), "C's later move lands");
    ids_verify(&s);
    // dst holds the key through a sync, which passes X's origin on.
    let mut s = four_tasks_two_lanes();
    s.ok(mv(1, Some(3)), orch());
    s.ok(mv(1, Some(4)), orch_on("lane/x"));
    let c = s.ok(mv(1, Some(2)), orch_on("lane/y")).commit.expect("C");
    let r = s.ok(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        orch(),
    );
    assert_eq!(data(&r).outcome, "landed");
    assert!(data(&r).violations.is_empty(), "{:?}", data(&r).violations);
    let sync = tip(&s, "lane/x").unwrap();
    let sc = &s.st.dag.commits[&sync];
    assert_eq!((sc.kind, sc.parents.len()), ("sync", 2));
    assert!(
        !sc.changeset
            .keys()
            .any(|k| matches!(k, Key::Node(_, Aspect::Hierarchy))),
        "the sync kept lane/x's hierarchy"
    );
    assert_eq!(parent(&s, "lane/x"), Some(Nid(4)), "X is later than M");
    let r = s.run(pick(c, "lane/x"), fresh_on("lane/x"));
    landed(&r);
    assert!(data(&r).hints.is_empty(), "{:?}", data(&r).hints);
    assert_eq!(parent(&s, "lane/x"), Some(Nid(2)), "C is later than X");
    let pc = &s.st.dag.commits[&tip(&s, "lane/x").unwrap()];
    assert_eq!((pc.kind, pc.origin), ("cherry-pick", Some(c)));
    assert!(
        pc.changeset
            .keys()
            .any(|k| *k == Key::Node(Nid(1), Aspect::Hierarchy)),
        "the pick moves #1"
    );
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    landed(&r);
    assert_eq!(parent(&s, "lane/x"), Some(Nid(2)), "the merge agrees");
    ids_verify(&s);
}

/// [RULES/merge-table] open point 35 case (iii) through the Store API ([RULES/merge-table] RS-007, MR-039, CS-013; [AR
/// §11] OQ-A-13): RS-007's cycle repair resets a one-sided key before a key both sides set alike, even when the
/// both-same key's origin is the latest. Of #1 and #2, `lo` is the node with the lower uid and `hi` the other. lane/x,
/// in one commit X, puts #3 under `hi` and `lo` under #3; lane/y then puts `hi` under `lo` (Y₁) and, in a later commit
/// Y₂, `lo` under #3 too. `merge lane/y --into lane/x` meets the cycle `hi` → `lo` → #3 → `hi`: `lo` is both-same with
/// the origin Y₂, the later of X and Y₂; `hi` is one-sided with Y₁ and #3 one-sided with X; and every b parent is a
/// root. Without the tie-break the latest origin would reset `lo`, so the tie-break alone resets `hi`, the later
/// one-sided key, and only `hi.parent` stages. After `merge --abort`, lane/x puts `hi` under #4 in a still later
/// commit: `hi` is two-sided and lane/x's later value wins, and the merge lands with nothing staged: `lo` under #3, #3
/// under `hi`, `hi` under #4.
#[test]
fn a_key_both_sides_set_alike_is_not_reset_before_a_one_sided_one() {
    let mut s = four_tasks_two_lanes();
    let uid = |s: &S, n: u32| s.st.alloc.uids[&Nid(n)];
    let (lo, hi) = if uid(&s, 1) < uid(&s, 2) {
        (1, 2)
    } else {
        (2, 1)
    };
    let mv2 = |a: (u32, u32), b: (u32, u32)| {
        tx(vec![
            Stmt::Move {
                target: Target::Id(Nid(a.0)),
                under: Some(Target::Id(Nid(a.1))),
                position: None,
            },
            Stmt::Move {
                target: Target::Id(Nid(b.0)),
                under: Some(Target::Id(Nid(b.1))),
                position: None,
            },
        ])
    };
    s.ok(mv2((3, hi), (lo, 3)), orch_on("lane/x"));
    s.ok(mv(hi, Some(lo)), fresh_on("lane/y"));
    s.ok(mv(lo, Some(3)), fresh_on("lane/y"));
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);
    let hi_key = format!("#{hi}.parent");
    assert_eq!(violations(d), vec![(hi_key.as_str(), "HierarchyCycle")]);
    let g = d.staging_ref.clone().expect("G");
    let st = state(&s, &g);
    let parent = |n: u32| st.nodes[&Nid(n)].parent;
    assert_eq!(
        (parent(lo), parent(hi), parent(3)),
        (Some(Nid(3)), None, Some(Nid(hi))),
        "the staged candidate"
    );
    s.ok(
        Cmd::MergeAbort {
            src: Some("lane/y".into()),
            into: Some("lane/x".into()),
        },
        fresh_on("lane/x"),
    );
    s.ok(mv(hi, Some(4)), fresh_on("lane/x"));
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    let st = state(&s, "lane/x");
    let parent = |n: u32| st.nodes[&Nid(n)].parent;
    assert_eq!(
        (parent(lo), parent(hi), parent(3)),
        (Some(Nid(3)), Some(Nid(4)), Some(Nid(hi)))
    );
    ids_verify(&s);
}

/// A merge resolved to `ours` inside the merged branch passes the kept value's origin on ([RULES/merge-table] RS-007,
/// MR-040; [AR §11] OQ-A-13 13.4 (a), R-20). Lanes a, b and c fork from main at F. lane/c puts #3 under #1 (C₁);
/// lane/b then puts #1 under #3 (Z); lane/a sets #4.priority and merges lane/b, taking Z's move. `merge lane/b --into
/// lane/c` meets the cycle of C₁'s and Z's moves and resets #1 (Z's, the later origin); `#1.parent` is resolved to
/// `ours`, so the merge M_z keeps #1 at the root. lane/a then puts #1 under #2. `merge lane/c --into lane/a` has the
/// base Z: #1 is two-sided (lane/a's #2, lane/c's root, whose origin M_z passes on to the commit that made it), and
/// lane/a's move is the later; #3 is one-sided (lane/c's #1). The merge lands clean with #1 under #2 and #3 under #1.
#[test]
fn a_merge_resolved_to_ours_inside_the_merged_branch_passes_its_origin_on() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
            task("d", "task d"),
        ]),
        orch(),
    );
    for l in ["a", "b", "c"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(mv(3, Some(1)), orch_on("lane/c"));
    let z = s.ok(mv(1, Some(3)), orch_on("lane/b")).commit.expect("Z");
    s.ok(
        tx(vec![set(4, &[("priority", P::Int(0))])]),
        orch_on("lane/a"),
    );
    let r = s.ok(merge("lane/b", "lane/a"), fresh_on("lane/a"));
    assert_eq!(data(&r).outcome, "landed");
    assert_eq!(parents_12(&s, "lane/a"), (Some(Nid(3)), None));
    let r = s.run(merge("lane/b", "lane/c"), fresh_on("lane/c"));
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    assert_eq!(violations(data(&r)), vec![("#1.parent", "HierarchyCycle")]);
    let g = "merge/lane/c/from/lane/b";
    s.ok(resolve("#1.parent", Take::Ours), fresh_on(g));
    let r = s.run(continue_("lane/b", "lane/c"), fresh_on("lane/c"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let mz = tip(&s, "lane/c").unwrap();
    assert_eq!(s.st.dag.commits[&mz].parents.len(), 2);
    assert_eq!(state(&s, "lane/c").nodes[&Nid(3)].parent, Some(Nid(1)));
    assert_eq!(state(&s, "lane/c").nodes[&Nid(1)].parent, None);
    s.ok(mv(1, Some(2)), fresh_on("lane/a"));
    let r = s.run(merge("lane/c", "lane/a"), fresh_on("lane/a"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.lca, vec![z]);
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty(),
        "{:?} {:?}",
        d.violations,
        d.conflicts
    );
    let m = tip(&s, "lane/a").unwrap();
    assert_eq!(s.st.dag.commits[&m].parents[1], mz);
    let a = state(&s, "lane/a");
    assert_eq!(
        (a.nodes[&Nid(1)].parent, a.nodes[&Nid(3)].parent),
        (Some(Nid(2)), Some(Nid(1)))
    );
    ids_verify(&s);
}

/// The WP-91 closure's P2 ([F06 §4.4.16]; [F12 §9.4] step 1): a `--strict` merge staged by a `FieldEdit` alone records
/// `strict` in its `stage` group, and `merge --continue`, under `merge.strict` false, recomputes with it: nothing
/// resolved re-stages, and the re-staged commit copies the group; resolved, it lands. A revert or cherry-pick records
/// no group: `merge.strict` does not govern them, and a `DATA` case lands a conflict value.
#[test]
fn a_strict_merge_continues_with_its_recorded_strict() {
    use crate::dag::Stage;
    let mut s = two_tasks();
    s.ok(tx(vec![set(1, &[("priority", P::Int(1))])]), orch());
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(3))])]),
        orch_on("lane/x"),
    );
    let r = s.run(strict_merge("main", "lane/x"), orch());
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let g = "merge/lane/x/from/main";
    let want = Some(Stage {
        base: None,
        policy: None,
        strict: true,
    });
    assert_eq!(s.st.dag.commits[&tip(&s, g).unwrap()].stage, want);
    let r = s.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    assert_eq!(
        data(&r).conflicts,
        vec![("#1.priority".to_string(), "FieldEdit".to_string())]
    );
    assert_eq!(
        s.st.dag.commits[&tip(&s, g).unwrap()].stage,
        want,
        "a re-stage copies the group"
    );
    s.ok(resolve("#1.priority", Take::Theirs), fresh_on(g));
    let r = s.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(field(&s, "lane/x", 1, "priority"), prio("P1"));
    ids_verify(&s);
    // A cherry-pick under `merge.strict` true lands its `DATA` case as a conflict value.
    let mut s = two_tasks();
    s.ok(
        Cmd::ConfigSet {
            key: "merge.strict".into(),
            value: "true".into(),
            scope: crate::confcmd::FileScope::Store,
        },
        Ctx::default(),
    );
    let c = s
        .ok(
            tx(vec![set(1, &[("priority", P::Int(3))])]),
            orch_on("lane/x"),
        )
        .commit
        .unwrap();
    s.ok(tx(vec![set(1, &[("priority", P::Int(1))])]), orch());
    let r = s.run(
        Cmd::CherryPick {
            commit: format!("s{c}"),
            onto: Some("main".into()),
            message: String::new(),
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(
        data(&r).conflicts,
        vec![("#1.priority".to_string(), "FieldEdit".to_string())]
    );
    ids_verify(&s);
}

/// The WP-91 closure's P4b ([F06 §4.4.16]; [F12 §9.4] step 1): `merge main --into lane/x --base s2` stages with a
/// `FieldEdit` on #1.priority (over s2: P1, P2, P4) and a `HierarchyCycle` on #3.parent. With #3.parent resolved, the
/// continue recomputes over the recorded base, so the `FieldEdit` lands as a conflict value; over the LCA (P2 on both
/// base and dst) main's P4 would land silently.
#[test]
fn a_based_merge_continues_over_its_recorded_base() {
    use crate::dag::Stage;
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    let s2 = s
        .ok(tx(vec![set(1, &[("priority", P::Int(1))])]), orch())
        .commit
        .unwrap();
    s.ok(tx(vec![set(1, &[("priority", P::Int(2))])]), orch());
    s.ok(branch("x", "main"), orch());
    s.ok(mv(2, Some(3)), orch_on("lane/x"));
    s.ok(tx(vec![set(1, &[("priority", P::Int(4))])]), orch());
    s.ok(mv(3, Some(2)), orch());
    let r = s.run(
        Cmd::Merge {
            src: "main".into(),
            into: Some("lane/x".into()),
            policy: None,
            strict: None,
            base: Some(format!("s{s2}")),
            message: String::new(),
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(
        d.conflicts,
        vec![("#1.priority".to_string(), "FieldEdit".to_string())]
    );
    assert_eq!(violations(d), vec![("#3.parent", "HierarchyCycle")]);
    let g = "merge/lane/x/from/main";
    assert_eq!(
        s.st.dag.commits[&tip(&s, g).unwrap()].stage,
        Some(Stage {
            base: Some(s2),
            policy: None,
            strict: false,
        })
    );
    s.ok(resolve("#3.parent", Take::Ours), fresh_on(g));
    let r = s.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert_eq!(
        d.conflicts,
        vec![("#1.priority".to_string(), "FieldEdit".to_string())]
    );
    assert!(matches!(
        field(&s, "lane/x", 1, "priority"),
        KState::Conflict(_)
    ));
    ids_verify(&s);
}

/// Deletes node #n with a reason.
fn delete(n: u32) -> Cmd {
    tx(vec![Stmt::Delete {
        target: Target::Id(Nid(n)),
        policy: None,
        replaced_by: None,
        release: false,
        reason: Some("gone".into()),
    }])
}

/// [F06 §7.4]; [F08 §4]: a destination that first takes a verdict as a tombstone keeps the original creator,
/// just like the live verdict created beside it. The deletion and merge have a different actor and role.
#[test]
fn a_merged_create_deleted_retains_the_original_creator() {
    use crate::state::{Creator, State};

    let mut s = S::base();
    s.ok(
        Cmd::RunOpen {
            name: "r1".into(),
            fields: vec![],
        },
        fresh_on("main"),
    );
    let main_parent = tip(&s, "main").unwrap();
    s.ok(branch("x", "main"), fresh_on("main"));
    assert_eq!(tip(&s, "lane/x"), Some(main_parent));

    let claim = s.ok(
        Cmd::Claim {
            ids: vec![],
            next: false,
            scope: None,
            role: Some("code-reviewer".into()),
            agent: Some("review-author".into()),
            ttl: Some(t("run")),
            start: false,
            run: Some("r1".into()),
            session: false,
        },
        fresh_on("lane/x"),
    );
    let lease = claim.yields[0].rows[0]
        .iter()
        .find(|(key, _)| key == "lease")
        .expect("the code reviewer claim grants a lease")
        .1
        .clone();
    let verdict = |name, title| {
        node(
            name,
            "verdict",
            &[
                ("title", t(title)),
                ("role", t("code-reviewer")),
                ("outcome", t("pass")),
            ],
        )
    };
    let created = s.ok(
        tx(vec![
            verdict("deleted", "verdict to delete"),
            verdict("live", "verdict to keep"),
        ]),
        Ctx {
            lease: Some(lease),
            ..fresh_on("lane/x")
        },
    );
    let creation = created.commit.expect("the verdicts were committed");
    assert_eq!(tip(&s, "lane/x"), Some(creation));
    let creator = Creator {
        actor: "review-author".into(),
        role: "code-reviewer".into(),
    };
    let create = &s.st.dag.commits[&creation];
    assert_eq!(
        (&create.actor, &create.role),
        (&creator.actor, &creator.role)
    );

    let deleted = created.statements[0].targets[0];
    let live = created.statements[1].targets[0];
    let created_state = state(&s, "lane/x");
    let deleted_uid = created_state.live(deleted).unwrap().uid;
    let live_uid = created_state.live(live).unwrap().uid;
    assert_ne!(deleted_uid, live_uid);
    for (n, uid) in [(deleted, deleted_uid), (live, live_uid)] {
        assert_eq!(created_state.nodes[&n].creator, creator);
        let (allocated_uid, allocated_creator, ..) = &s.st.alloc.rows[&n];
        assert_eq!((allocated_uid, allocated_creator), (&uid, &creator));
    }

    let deletion = s
        .ok(delete(deleted.0), fresh_on("lane/x"))
        .commit
        .expect("the verdict deletion was committed");
    assert_eq!(tip(&s, "lane/x"), Some(deletion));
    let delete_commit = &s.st.dag.commits[&deletion];
    assert_eq!(delete_commit.parents, [creation]);
    assert_eq!(
        (delete_commit.actor.as_str(), delete_commit.role.as_str()),
        ("orch", "orchestrator")
    );
    assert_eq!(tip(&s, "main"), Some(main_parent));
    let main_state = state(&s, "main");
    assert!(!main_state.nodes.contains_key(&deleted));
    assert!(!main_state.nodes.contains_key(&live));

    let deleted_state = KState::Plain(Some(KVal::Deleted {
        kind: "verdict".into(),
        reason: Some("gone".into()),
        replaced_by: None,
    }));
    let live_state = KState::Plain(Some(KVal::Live("verdict".into())));
    let verdicts = [
        ("live sibling", live, live_uid, live_state),
        ("tombstone", deleted, deleted_uid, deleted_state),
    ];
    let assert_verdicts = |view: &State, view_name: &str| {
        for (verdict_name, n, uid, existence) in &verdicts {
            let node = &view.nodes[n];
            assert_eq!(
                view.kstate(&Key::Node(*n, Aspect::Existence)),
                *existence,
                "{view_name} {verdict_name} existence"
            );
            assert_eq!(node.uid, *uid, "{view_name} {verdict_name} uid");
            assert_eq!(node.creator, creator, "{view_name} {verdict_name} creator");
        }
    };
    assert_verdicts(&state(&s, "lane/x"), "source");

    let merged = s.run(merge("lane/x", "main"), fresh_on("main"));
    assert_eq!(merged.outcome, Outcome::Ok, "{:?}", merged.error);
    let merge_data = data(&merged);
    assert_eq!(merge_data.outcome, "landed");
    assert!(merge_data.conflicts.is_empty());
    assert!(merge_data.violations.is_empty());
    let landed = merged.commit.expect("the merge was committed");
    assert_eq!(tip(&s, "main"), Some(landed));
    assert_eq!(tip(&s, "lane/x"), Some(deletion));
    let commit = &s.st.dag.commits[&landed];
    assert_eq!(commit.kind, "merge");
    assert_eq!(commit.parents, [main_parent, deletion]);
    assert_eq!(
        (commit.actor.as_str(), commit.role.as_str()),
        ("orch", "orchestrator")
    );
    for (verdict_name, n, uid, existence) in &verdicts {
        let key = Key::Node(*n, Aspect::Existence);
        assert_eq!(
            commit.changeset.get(&key),
            Some(&(KState::ABSENT, existence.clone()))
        );
        let (allocated_uid, allocated_creator, ..) = &s.st.alloc.rows[n];
        assert_eq!(*allocated_uid, *uid, "allocated {verdict_name} uid");
        assert_eq!(
            *allocated_creator, creator,
            "allocated {verdict_name} creator"
        );
    }

    let folded = s.st.dag.state_from_scratch(Some(landed), &s.st.alloc);
    assert_verdicts(&folded, "first-parent fold");
    assert_verdicts(&state(&s, "main"), "landed cached");
    ids_verify(&s);
}

/// [F08 §4], WT-004 and WS-007/WS-008: after merge, a finding's creator role controls who can withdraw it.
#[test]
fn a_merged_findings_creator_role_controls_withdrawal() {
    use crate::err::Kv;
    use crate::state::Creator;

    let mut s = S::base();
    s.ok(
        Cmd::RunOpen {
            name: "r1".into(),
            fields: vec![],
        },
        fresh_on("main"),
    );
    let main_parent = tip(&s, "main").unwrap();
    s.ok(branch("x", "main"), fresh_on("main"));
    assert_eq!(tip(&s, "lane/x"), Some(main_parent));

    let claim = |s: &mut S, branch: &str, holder: &str, role: &str| {
        let reply = s.ok(
            Cmd::Claim {
                ids: vec![],
                next: false,
                scope: None,
                role: Some(role.into()),
                agent: Some(holder.into()),
                ttl: Some(t("run")),
                start: false,
                run: Some("r1".into()),
                session: false,
            },
            fresh_on(branch),
        );
        let [grant] = reply.yields[0].rows.as_slice() else {
            panic!("expected one run lease grant for {role}");
        };
        let value = |key| grant.iter().find(|(k, _)| k == key).unwrap().1.as_str();
        assert_eq!((value("branch"), value("run")), (branch, "r1"));
        assert_eq!((value("holder"), value("role")), (holder, role));
        let ctx = Ctx {
            branch: Some(branch.into()),
            lease: Some(value("lease").into()),
            no_dedupe: true,
            ..Ctx::default()
        };
        let caller = s.st.resolve(&ctx, false).unwrap();
        assert_eq!(caller.lease, crate::tx::parse_lease(value("lease")));
        assert_eq!(
            (
                caller.branch.as_str(),
                caller.actor.as_str(),
                caller.role.as_str()
            ),
            (branch, holder, role)
        );
        assert_eq!(caller.actor_src, "lease");
        assert!(caller.label.is_none());
        ctx
    };
    let reviewer = claim(&mut s, "lane/x", "review-author", "code-reviewer");
    let created = s.ok(
        tx(vec![node(
            "f",
            "finding",
            &[
                ("title", t("review finding")),
                ("failure_scenario", t("synthetic")),
                ("f_kind", t("perf")),
            ],
        )]),
        reviewer,
    );
    let creation = created.commit.expect("the finding was committed");
    assert_eq!(tip(&s, "lane/x"), Some(creation));
    let [finding] = created.statements[0].targets.as_slice() else {
        panic!("CREATE must return exactly one finding");
    };
    let finding = *finding;
    let creator = Creator {
        actor: "review-author".into(),
        role: "code-reviewer".into(),
    };
    let capture = &s.st.dag.commits[&creation];
    assert_eq!(
        (&capture.actor, &capture.role),
        (&creator.actor, &creator.role)
    );
    let source = state(&s, "lane/x");
    let uid = source.live(finding).unwrap().uid;
    let allocation = (uid, creator.clone(), "lane/x".into(), creation);
    let assert_finding = |s: &S, branch, status| {
        let view = state(s, branch);
        let node = view.live(finding).expect("the finding is live");
        assert_eq!(node.uid, uid);
        assert_eq!(node.creator, creator);
        assert_eq!(
            (node.status.as_str(), node.resolution.as_str()),
            (status, "none")
        );
        assert_eq!(s.st.alloc.rows[&finding], allocation);
    };
    assert_finding(&s, "lane/x", "open");
    assert_eq!(tip(&s, "main"), Some(main_parent));
    assert!(!state(&s, "main").nodes.contains_key(&finding));

    let merged = s.ok(merge("lane/x", "main"), fresh_on("main"));
    assert_eq!(merged.outcome, Outcome::Ok);
    assert_eq!(data(&merged).outcome, "landed");
    let landed = merged.commit.expect("the merge was committed");
    assert_eq!(tip(&s, "main"), Some(landed));
    let commit = &s.st.dag.commits[&landed];
    assert_eq!(commit.kind, "merge");
    assert_eq!(commit.parents, [main_parent, creation]);
    assert_eq!(
        (commit.actor.as_str(), commit.role.as_str()),
        ("orch", "orchestrator")
    );
    assert_eq!(
        commit.changeset.get(&Key::Node(finding, Aspect::Existence)),
        Some(&(
            KState::ABSENT,
            KState::Plain(Some(KVal::Live("finding".into())))
        ))
    );
    assert_finding(&s, "main", "open");

    let critic = claim(&mut s, "main", "review-author", "architecture-critic");
    let peer = claim(&mut s, "main", "peer-reviewer", "code-reviewer");
    let rules = crate::rules::rules().table("role-status");
    for role in ["architecture-critic", "code-reviewer"] {
        assert!(
            rules.rows.iter().any(|r| {
                r.tok("role") == role
                    && r.tok("kind") == "finding"
                    && r.tok("scope") == "own-role"
                    && r.toks("from").contains(&"open")
                    && r.tok("to") == "withdrawn"
                    && r.tok("via") == "set"
            }),
            "{role} has an own-role withdrawal row"
        );
    }
    let withdraw = tx(vec![set(finding.0, &[("status", t("withdrawn"))])]);
    let refused = s.run(withdraw.clone(), critic);
    assert_eq!(
        (refused.outcome, refused.exit),
        (Outcome::Refused, 6),
        "same actor with a different role must receive the E406 role-status refusal"
    );
    let error = refused.error.unwrap();
    assert_eq!((error.code.as_str(), error.exit), ("E406", 6));
    assert_eq!(error.get("statement"), Some(&Kv::Int(1)));
    assert_eq!(error.get("written"), Some(&Kv::Bool(false)));
    assert!(
        error.detail.contains(
            "no role-status row lets architecture-critic finding open -> withdrawn via set-status"
        ),
        "{error:?}"
    );
    assert_eq!(refused.rev_new, None);
    assert_eq!(tip(&s, "main"), Some(landed));
    assert_finding(&s, "main", "open");

    let accepted = s.ok(withdraw, peer);
    assert_eq!(accepted.outcome, Outcome::Ok);
    let withdrawn = accepted.commit.expect("the withdrawal was committed");
    assert_eq!(
        (accepted.rev, accepted.rev_new),
        (Some(landed), Some(withdrawn))
    );
    assert_eq!(tip(&s, "main"), Some(withdrawn));
    let commit = &s.st.dag.commits[&withdrawn];
    assert_eq!(commit.kind, "ordinary");
    assert_eq!(commit.parents, [landed]);
    assert_eq!(
        (commit.actor.as_str(), commit.role.as_str()),
        ("peer-reviewer", "code-reviewer")
    );
    assert_finding(&s, "main", "withdrawn");
    assert_finding(&s, "lane/x", "open");
    ids_verify(&s);

    // [F07 §6.3]: the default open status with no resolution is canonically absent.
    assert_eq!(
        commit.changeset.get(&Key::Node(finding, Aspect::Status)),
        Some(&(KState::ABSENT, plain_status("withdrawn"))),
        "the withdrawal commit records the finding status change"
    );
    let folded = s.st.dag.state_from_scratch(Some(withdrawn), &s.st.alloc);
    let node = folded.live(finding).expect("the folded finding is live");
    assert_eq!(node.uid, uid);
    assert_eq!(node.creator, creator);
    assert_eq!(
        (node.status.as_str(), node.resolution.as_str()),
        ("withdrawn", "none")
    );
}

/// [F06 §4.4.16]; [F12 §9.4] step 1 (spec sync 2b, S2B-F-1, S2B-M-3): a `--policy resurrect` merge records the override
/// in its `stage` group, and `merge --continue` recomputes with it, whatever dst's configuration says by then. lane/x
/// edits #1 and puts #2 under #3; main deletes #1 and puts #3 under #2. `merge main --into lane/x --policy resurrect`
/// stages `#3.parent HierarchyCycle`, and its `DeleteVsModify` on #1.existence lands provisionally on the modifying
/// side (AP-005: #1 live), where task's EP-001 `delete-wins` would delete it. lane/x then writes `merge.policy.task =
/// delete-wins` (AP-004 for every task merged into it). With #3.parent resolved, the continue keeps the recorded
/// override (`--policy` over `merge.policy.<kind>`, [CFG §10.13]): #1 stays live, provisional on ours.
#[test]
fn a_policy_merge_continues_with_its_recorded_override() {
    use crate::dag::Stage;
    use crate::state::Side;
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    s.ok(branch("x", "main"), orch());
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(3))])]),
        orch_on("lane/x"),
    );
    s.ok(mv(2, Some(3)), orch_on("lane/x"));
    s.ok(delete(1), orch());
    s.ok(mv(3, Some(2)), orch());
    let r = s.run(
        Cmd::Merge {
            src: "main".into(),
            into: Some("lane/x".into()),
            policy: Some("resurrect".into()),
            strict: None,
            base: None,
            message: String::new(),
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(violations(d), vec![("#3.parent", "HierarchyCycle")]);
    let dvm = vec![("#1.existence".to_string(), "DeleteVsModify".to_string())];
    assert_eq!(d.conflicts, dvm);
    let g = "merge/lane/x/from/main";
    assert_eq!(
        s.st.dag.commits[&tip(&s, g).unwrap()].stage,
        Some(Stage {
            base: None,
            policy: Some("resurrect".into()),
            strict: false,
        })
    );
    let provisional = |s: &S, r: &str| {
        let st = state(s, r);
        let x = &st.nodes[&Nid(1)];
        (x.live(), x.conflicts[&Aspect::Existence].prov)
    };
    assert_eq!(provisional(&s, g), (true, Some(Side::Ours)));
    s.ok(
        policy_cmd("merge.policy.task", Some("delete-wins")),
        fresh_on("lane/x"),
    );
    s.ok(resolve("#3.parent", Take::Ours), fresh_on(g));
    let r = s.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(d.violations.is_empty() && d.notices.is_empty(), "{d:?}");
    assert_eq!(d.conflicts, dvm);
    assert_eq!(provisional(&s, "lane/x"), (true, Some(Side::Ours)));
    assert_eq!(
        state(&s, "lane/x").schema.policy("merge.policy.task"),
        Some("delete-wins")
    );
    assert!(s.st.dag.live(g).is_none(), "G is deleted");
    ids_verify(&s);
}

/// The WP-91 closure's P3 ([F12 §6.5] "On a violation's key"; [F07 §6.4]): a `resolve` never writes a value key onto
/// a tombstone. A cherry-pick of a commit that set #1.priority, onto main after main deleted #1, stages `NotFound` on
/// #1.priority; `theirs` (P0) and `value` are `not_found` as a `SET` on the node is, and `base` (absent) is taken. A
/// revert of main's own priority commit after the delete refuses `base` (its P0) the same way.
#[test]
fn a_resolve_puts_no_value_on_a_tombstone() {
    let del = || {
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(1)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: Some("gone".into()),
        }])
    };
    let mut s = two_tasks();
    let c = s
        .ok(
            tx(vec![set(1, &[("priority", P::Int(0))])]),
            orch_on("lane/x"),
        )
        .commit
        .unwrap();
    s.ok(del(), orch());
    let r = s.run(
        Cmd::CherryPick {
            commit: format!("s{c}"),
            onto: Some("main".into()),
            message: String::new(),
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    assert!(
        violations(data(&r)).contains(&("#1.priority", "NotFound")),
        "{:?}",
        data(&r).violations
    );
    let g = data(&r).staging_ref.clone().unwrap();
    s.refused(
        resolve("#1.priority", Take::Theirs),
        fresh_on(&g),
        "not_found",
    );
    s.refused(
        resolve("#1.priority", Take::Value(P::Int(2))),
        fresh_on(&g),
        "not_found",
    );
    s.ok(resolve("#1.priority", Take::Base), fresh_on(&g));
    assert_eq!(field(&s, &g, 1, "priority"), KState::ABSENT);
    ids_verify(&s);
    // A revert: its base is the reverted commit's state.
    let mut s = two_tasks();
    let c = s
        .ok(tx(vec![set(1, &[("priority", P::Int(0))])]), orch())
        .commit
        .unwrap();
    s.ok(del(), orch());
    let r = s.run(
        Cmd::Revert {
            commit: format!("s{c}"),
            onto: Some("main".into()),
            mainline: None,
            message: String::new(),
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let g = data(&r).staging_ref.clone().unwrap();
    s.refused(
        resolve("#1.priority", Take::Base),
        fresh_on(&g),
        "not_found",
    );
    ids_verify(&s);
}

/// [F12 §6.5] "On a violation's key", the choices besides `ours`: a `HierarchyCycle` key takes `base` (the fork's
/// value, #3 at the root) and the merge lands; a `PlanMask` field key takes a `value` checked against its type, which
/// the continue re-validates; a `repoint` on G that would close a precedence cycle is E405 (VO-3: the view before it
/// had no cycle).
#[test]
fn violation_keys_take_base_value_and_a_checked_repoint() {
    // base on a HierarchyCycle key.
    let mut s = staged_with_a_cycle();
    let g = "merge/lane/x/from/main";
    s.ok(resolve("#1.priority", Take::Theirs), fresh_on(g));
    s.ok(resolve("#3.parent", Take::Base), fresh_on(g));
    let r = s.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(data(&r).outcome, "landed");
    let st = state(&s, "lane/x");
    assert_eq!(
        (st.nodes[&Nid(2)].parent, st.nodes[&Nid(3)].parent),
        (Some(Nid(3)), None)
    );
    ids_verify(&s);
    // value on a PlanMask key: plan/p holds assignee ann, main sets bob.
    let mut s = S::base();
    s.ok(
        tx(vec![node(
            "a",
            "task",
            &[("title", t("task a")), ("assignee", t("ann"))],
        )]),
        orch(),
    );
    s.ok(
        Cmd::BranchCreate {
            name: "plan/p".into(),
            from: Some("main".into()),
            kind: None,
        },
        orch(),
    );
    s.ok(tx(vec![set(1, &[("assignee", t("bob"))])]), orch());
    let r = s.run(merge("main", "plan/p"), orch());
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    assert_eq!(violations(data(&r)), vec![("#1.assignee", "PlanMask")]);
    let g = "merge/plan/p/from/main";
    s.refused(
        resolve("#1.assignee", Take::Value(P::Int(3))),
        fresh_on(g),
        "E103",
    );
    s.ok(resolve("#1.assignee", Take::Value(t("ann"))), fresh_on(g));
    let r = s.run(continue_("main", "plan/p"), fresh_on("plan/p"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(data(&r).outcome, "landed");
    ids_verify(&s);
    // repoint closing a precedence cycle: #1 blocks #2, and #2's dangling edge to the deleted #4 re-pointed to #1.
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
            task("d", "task d"),
        ]),
        orch(),
    );
    s.ok(branch("x", "main"), orch());
    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(4)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: Some("gone".into()),
        }]),
        orch_on("lane/x"),
    );
    s.ok(tx(vec![link(2, "blocks", 4), link(1, "blocks", 2)]), orch());
    let r = s.run(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    assert_eq!(
        violations(data(&r)),
        vec![("edge:#2:blocks:#4", "DanglingEdge")]
    );
    let g = "merge/lane/x/from/main";
    s.refused(
        resolve("edge:#2:blocks:#4", Take::Repoint(Target::Id(Nid(1)))),
        fresh_on(g),
        "E405",
    );
    s.ok(
        resolve("edge:#2:blocks:#4", Take::Repoint(Target::Id(Nid(3)))),
        fresh_on(g),
    );
    // Anything but a `Resolve` is refused on G ([F12 §9.3]).
    s.refused(mv(3, Some(1)), fresh_on(g), "E305");
    ids_verify(&s);
}

/// VO-3 on a re-staged view that holds a cycle ([F13 §5] VO-3, third bullet; [F12 §9.4] steps 2–3).
///
/// Part A: lane/x puts #1 under #2, main then puts #2 under #1, and lane/x moves #1 back to the root. By state lane/x
/// never touched #1, and only main touched #2 (RS-007 `threeway`, OQ-A-13 13.2 (a)), so `merge main --into lane/x`
/// lands with #1 at the root and #2 under #1. The replay staged `#2.parent HierarchyCycle` here, re-asserting lane/x's
/// first move.
///
/// Part B reaches the re-staged view under RS-007 `threeway`: tasks #1 to #3; main puts #2 under #1 (M1); lane/x puts #2
/// under #3 (X1, later); main deletes #3. `merge main --into lane/x --strict` takes lane/x's later #2 under #3 (MR-040)
/// and, under strict, keeps it there although main deleted #3 (13.3 (b)): it stages `#2.parent DanglingEdge` (V04). On
/// G, `theirs` (#2 under #1) is valid; then lane/x moves #1 under #2. The resolution is not stale (lane/x never changed
/// #2.parent again), so the continue overlays it onto a candidate with #1 under #2, which closes #1 ↔ #2: V03 and V05
/// re-stage, keyed by the least uid on the cycle. On the re-staged G a `RESOLVE` of that key that leaves the cycle as it
/// was (the side whose value the view holds: `ours` for #1.parent, `theirs` for #2.parent) makes no node its own
/// ancestor and is taken, while a `MOVE` stays E305; a resolution that breaks the cycle (`theirs`, the root, for
/// #1.parent; `base`, the root, for #2.parent, whose `ours` is under the deleted #3) is taken, and the next continue
/// lands.
#[test]
fn a_restaged_cycle_takes_a_resolve_that_makes_no_new_one() {
    // Part A.
    let mut s = S::base();
    s.ok(tx(vec![task("a", "task a"), task("b", "task b")]), orch());
    s.ok(branch("x", "main"), orch());
    s.ok(mv(1, Some(2)), orch_on("lane/x"));
    s.ok(mv(2, Some(1)), orch());
    s.ok(mv(1, None), orch_on("lane/x"));
    let r = s.run(merge("main", "lane/x"), orch());
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(
        d.violations.is_empty() && d.conflicts.is_empty() && d.hints.is_empty(),
        "{:?} {:?} {:?}",
        d.violations,
        d.conflicts,
        d.hints
    );
    assert_eq!(parents_12(&s, "lane/x"), (None, Some(Nid(1))));
    ids_verify(&s);
    // Part B.
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    s.ok(branch("x", "main"), orch());
    s.ok(mv(2, Some(1)), orch());
    s.ok(mv(2, Some(3)), orch_on("lane/x"));
    s.ok(delete(3), orch());
    let r = s.run(strict_merge("main", "lane/x"), orch());
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    assert!(d.conflicts.is_empty(), "{:?}", d.conflicts);
    assert_eq!(violations(d), vec![("#2.parent", "DanglingEdge")]);
    let g = "merge/lane/x/from/main";
    assert_eq!(
        parents_12(&s, g),
        (None, Some(Nid(3))),
        "the staged candidate"
    );
    s.ok(resolve("#2.parent", Take::Theirs), fresh_on(g));
    assert_eq!(parents_12(&s, g), (None, Some(Nid(1))));
    s.ok(mv(1, Some(2)), fresh_on("lane/x"));
    let r = s.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    assert!(d.notices.is_empty(), "{:?}", d.notices);
    // (the key V05 names, the side the view holds, a side that breaks the cycle, the landed parents of #1 and #2)
    let (least, keep, break_, landed) = if s.st.alloc.uids[&Nid(1)] < s.st.alloc.uids[&Nid(2)] {
        ("#1.parent", Take::Ours, Take::Theirs, (None, Some(Nid(1))))
    } else {
        ("#2.parent", Take::Theirs, Take::Base, (Some(Nid(2)), None))
    };
    // V03 reports the cycle too, child → parent edges being precedence edges (I5′), its witness the least edge.
    assert_eq!(
        violations(d),
        vec![(least, "Cycle"), (least, "HierarchyCycle")]
    );
    assert_eq!(
        parents_12(&s, g),
        (Some(Nid(2)), Some(Nid(1))),
        "the re-staged candidate holds the cycle"
    );
    let r = s.ok(resolve(least, keep), fresh_on(g));
    let rc = &s.st.dag.commits[&r.commit.expect("the resolve commit")];
    assert!(rc.changeset.is_empty(), "the value stays as it was");
    s.refused(mv(1, None), fresh_on(g), "E305");
    s.ok(resolve(least, break_), fresh_on(g));
    assert_eq!(parents_12(&s, g), landed);
    let r = s.run(continue_("main", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(d.violations.is_empty(), "{:?}", d.violations);
    assert_eq!(parents_12(&s, "lane/x"), landed);
    assert!(s.st.dag.live(g).is_none(), "G is deleted");
    ids_verify(&s);
}

/// [API §11.7] "Sync first" (spec sync 2b, S2B-F-1, S2B-F-12): step 0 runs with the merge's `policy` and `strict`,
/// never its `base`, and a staged step-0 sync records the override and `strict` but no base. When the sync stages no
/// merge is computed: the top-level `conflicts`, `violations`, `markers` and `lca` are empty, `virtual_base` is false,
/// `staging_ref` names the sync's staging ref, and the staged items are reported once, in `sync`.
#[test]
fn a_merge_staged_by_its_sync_reports_the_sync_once() {
    use crate::dag::Stage;
    let mut s = two_tasks();
    let first = tip(&s, "main").unwrap();
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(3))])]),
        orch_on("lane/x"),
    );
    s.ok(tx(vec![set(1, &[("priority", P::Int(1))])]), orch());
    let r = s.run(
        Cmd::Merge {
            src: "lane/x".into(),
            into: Some("main".into()),
            policy: Some("delete-wins".into()),
            strict: Some(true),
            base: Some(format!("s{first}")),
            message: String::new(),
        },
        orch(),
    );
    assert_eq!((r.outcome, r.exit), (Outcome::Staged, 6), "{:?}", r.error);
    let g = "merge/lane/x/from/main";
    let d = data(&r);
    assert_eq!(d.outcome, "staged");
    assert_eq!(d.staging_ref.as_deref(), Some(g));
    assert!(d.conflicts.is_empty() && d.violations.is_empty() && d.markers.is_empty());
    assert!(d.lca.is_empty() && !d.virtual_base);
    let sync = d.sync.as_ref().expect("the step-0 sync");
    assert_eq!(sync.outcome, "staged");
    assert_eq!(
        sync.conflicts,
        vec![("#1.priority".to_string(), "FieldEdit".to_string())]
    );
    let e = r.error.as_ref().unwrap();
    assert_eq!(e.code, "staged");
    assert!(
        e.detail.starts_with(
            "sync of lane/x staged on merge/lane/x/from/main: 0 violations, 1 conflicts"
        ),
        "{}",
        e.detail
    );
    let c = &s.st.dag.commits[&tip(&s, g).unwrap()];
    assert_eq!(c.kind, "sync");
    assert_eq!(
        c.stage,
        Some(Stage {
            base: None,
            policy: Some("delete-wins".into()),
            strict: true,
        }),
        "the merge's override and strict, never its base"
    );
    ids_verify(&s);
}

/// [API §11.7] "Sync first" (spec sync 2b, S2B-F-1): step 0 applies the merge's `--policy`, not only records it. lane/x
/// edits #1 while main deletes it, and `merge lane/x --into main` syncs lane/x first. With `--policy resurrect` the
/// sync's `DeleteVsModify` on #1.existence is provisional on the modifying side, lane/x's (AP-005): #1 stays live on
/// the lane. Without it, task's EP-001 `delete-wins` makes it provisional on main's deleting side (RS-008). Either sync
/// lands its conflict value, so the merge is refused `conflicted_src` (S2B-F-11) and main does not move.
#[test]
fn a_sync_first_step_applies_the_merges_policy() {
    use crate::state::Side;
    for (policy, live, prov) in [
        (Some("resurrect"), true, Side::Ours),
        (None, false, Side::Theirs),
    ] {
        let mut s = two_tasks();
        s.ok(
            tx(vec![set(1, &[("priority", P::Int(3))])]),
            orch_on("lane/x"),
        );
        s.ok(delete(1), orch());
        let main_before = tip(&s, "main");
        let r = s.run(
            Cmd::Merge {
                src: "lane/x".into(),
                into: Some("main".into()),
                policy: policy.map(str::to_string),
                strict: None,
                base: None,
                message: String::new(),
            },
            orch(),
        );
        assert_eq!(r.exit, 6, "{policy:?}: {:?}", r.error);
        assert_eq!(r.error.as_ref().unwrap().code, "conflicted_src");
        assert_eq!(tip(&s, "main"), main_before, "main did not move");
        let sync = &s.st.dag.commits[&tip(&s, "lane/x").unwrap()];
        assert_eq!(sync.kind, "sync");
        let st = state(&s, "lane/x");
        let x = &st.nodes[&Nid(1)];
        let c = &x.conflicts[&Aspect::Existence];
        assert_eq!(
            (x.live(), c.class.as_str(), c.prov),
            (live, "DeleteVsModify", Some(prov)),
            "{policy:?}"
        );
        ids_verify(&s);
    }
}

/// [API §11.7] "Sync first with conflict values" (spec sync 2b, S2B-F-11): a step-0 sync that lands conflict values is
/// appended on src alone, with no idempotency pair, and the merge is refused `conflicted_src` (exit 6), whose error
/// carries `sync` and `keys` ([F19 §10.3]); main does not move. A retry meets PR-003 before any sync: `sync` is null.
#[test]
fn a_sync_first_merge_that_lands_conflicts_appends_the_sync_and_refuses() {
    let mut s = two_tasks();
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(3))])]),
        orch_on("lane/x"),
    );
    s.ok(tx(vec![set(1, &[("priority", P::Int(1))])]), orch());
    let main_before = tip(&s, "main");
    let ctx = Ctx {
        key: Some("m-conflicted".into()),
        ..orch()
    };
    let r = s.run(merge("lane/x", "main"), ctx.clone());
    assert_eq!(r.exit, 6);
    let e = r.error.as_ref().unwrap();
    assert_eq!(e.code, "conflicted_src");
    let sc = tip(&s, "lane/x").unwrap();
    let c = &s.st.dag.commits[&sc];
    assert_eq!(c.kind, "sync");
    assert_eq!(c.idem, None, "the sync carries no idempotency pair");
    assert_eq!(tip(&s, "main"), main_before, "main did not move");
    use crate::err::Kv;
    let sync = e.get("sync").expect("the sync member");
    assert_eq!(sync.member("commit"), Some(&Kv::Commit(sc)));
    assert_eq!(sync.member("outcome").and_then(Kv::as_str), Some("landed"));
    assert_eq!(sync.member("violations"), Some(&Kv::List(Vec::new())));
    match sync.member("conflicts") {
        Some(Kv::List(v)) => {
            assert_eq!(v.len(), 1);
            assert_eq!(v[0].member("key").and_then(Kv::as_str), Some("#1.priority"));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        e.get("keys"),
        Some(&Kv::List(vec![Kv::Str("#1.priority".into())]))
    );
    // The retry, with the same key: nothing was recorded, and src is conflicted before any sync.
    let n = s.st.commit_seq;
    let r = s.run(merge("lane/x", "main"), ctx);
    let e = r.error.as_ref().unwrap();
    assert_eq!(e.code, "conflicted_src");
    assert_eq!(e.get("sync"), Some(&Kv::Null));
    assert_eq!(s.st.commit_seq, n);
    ids_verify(&s);
}

/// R29 through the Store API ([RULES/merge-table] RS-007): a lane that swaps a parent and its child in one commit (#1
/// under #2, #2 at the root) merges into main with the swap and no `HierarchyCycle`: main touched neither key, so both
/// take the lane's values, which form a forest.
#[test]
fn a_swap_in_one_commit_merges_clean() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    s.ok(mv(2, Some(1)), orch());
    s.ok(branch("x", "main"), orch());
    s.ok(
        tx(vec![
            Stmt::Move {
                target: Target::Id(Nid(2)),
                under: None,
                position: None,
            },
            Stmt::Move {
                target: Target::Id(Nid(1)),
                under: Some(Target::Id(Nid(2))),
                position: None,
            },
        ]),
        orch_on("lane/x"),
    );
    s.ok(tx(vec![set(3, &[("priority", P::Int(1))])]), orch());
    let r = s.run(merge("lane/x", "main"), orch());
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(d.violations.is_empty(), "{:?}", d.violations);
    assert_eq!(parents_12(&s, "main"), (Some(Nid(2)), None));
    ids_verify(&s);
}

/// [F12 §6.5] "A `live` existence side": resolving a provisionally deleted node's `DeleteVsModify` to the live side
/// restores its value keys from the side's node image and its hierarchy key from that side's state at M, the merge that
/// made the conflict value.
#[test]
fn a_live_existence_side_restores_the_node() {
    let mut s = S::base();
    s.ok(tx(vec![task("p", "parent"), task("k", "task k")]), orch());
    s.ok(mv(2, Some(1)), orch());
    s.ok(branch("x", "main"), orch());
    s.ok(
        tx(vec![set(2, &[("priority", P::Int(0))])]),
        orch_on("lane/x"),
    );
    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(2)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: Some("gone".into()),
        }]),
        orch(),
    );
    let r = s.run(merge("main", "lane/x"), orch());
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(
        data(&r).conflicts,
        vec![("#2.existence".to_string(), "DeleteVsModify".to_string())]
    );
    assert!(!state(&s, "lane/x").nodes[&Nid(2)].live(), "delete-wins");
    s.ok(resolve("#2.existence", Take::Ours), fresh_on("lane/x"));
    let st = state(&s, "lane/x");
    let x = &st.nodes[&Nid(2)];
    assert!(x.live() && x.conflicts.is_empty());
    assert_eq!(x.parent, Some(Nid(1)), "the hierarchy of ours at the merge");
    assert_eq!(field(&s, "lane/x", 2, "priority"), prio("P0"));
    ids_verify(&s);
}

/// [F12 §6.5] and I4: restoring a live side checks its hierarchy before a later Move can repair it.
#[test]
fn i4_resolve_restoration_refuses_before_later_detach() {
    use crate::state::Side;

    const DST: &str = "lane/depth-dst";
    const SRC: &str = "lane/depth-src";
    const SHALLOW: &str = "lane/depth-shallow";
    const TITLE: &str = "selected source title";

    let (mut s, chain, outer) = super::checks::i4_depth_twelve_forest();
    let root = chain[0];
    let parent = chain[11];
    let leaf = chain[12];
    for lane in [DST, SRC] {
        s.ok(branch(lane, "main"), orch());
        assert_eq!(tip(&s, lane), tip(&s, "main"));
    }
    s.ok(delete(leaf.0), fresh_on(DST));
    s.ok(mv(root.0, Some(outer.0)), fresh_on(DST));
    s.ok(tx(vec![set(leaf.0, &[("title", t(TITLE))])]), fresh_on(SRC));
    let source = state(&s, SRC);
    assert_eq!(source.nodes[&leaf].parent, Some(parent));

    let merged = s.ok(
        Cmd::Merge {
            src: SRC.into(),
            into: Some(DST.into()),
            policy: Some("delete-wins".into()),
            strict: Some(false),
            base: None,
            message: String::new(),
        },
        fresh_on(DST),
    );
    let key = format!("{leaf}.existence");
    let merge_data = data(&merged);
    assert_eq!(merge_data.outcome, "landed");
    assert!(merge_data.violations.is_empty() && merge_data.staging_ref.is_none());
    assert_eq!(
        merge_data.conflicts,
        [(key.clone(), "DeleteVsModify".into())]
    );
    let conflicted = state(&s, DST);
    let mut ancestor = Some(parent);
    for expected in chain[..12].iter().rev().copied().chain([outer]) {
        assert_eq!(ancestor, Some(expected));
        let node = &conflicted.nodes[&expected];
        assert!(node.live());
        ancestor = node.parent;
    }
    assert_eq!(ancestor, None);
    assert!(!conflicted.nodes[&leaf].live());
    let conflict = &conflicted.nodes[&leaf].conflicts[&Aspect::Existence];
    assert_eq!(
        (conflict.class.as_str(), conflict.prov),
        ("DeleteVsModify", Some(Side::Ours))
    );

    let detach = |id| Stmt::Move {
        target: Target::Id(id),
        under: None,
        position: None,
    };
    let take_source = || Stmt::Resolve {
        key: key.clone(),
        take: Take::Theirs,
    };
    s.ok(branch(SHALLOW, DST), orch());
    assert_eq!(tip(&s, SHALLOW), merged.commit);
    let fixed = s.ok(tx(vec![detach(root), take_source()]), fresh_on(SHALLOW));
    assert_eq!(
        tip(&s, SHALLOW),
        Some(fixed.commit.expect("the resolution lands"))
    );
    let shallow = state(&s, SHALLOW);
    assert_eq!(shallow.nodes[&root].parent, None);
    let restored = &shallow.nodes[&leaf];
    assert!(restored.live() && restored.conflicts.is_empty());
    assert_eq!(restored.parent, Some(parent));
    assert_eq!(restored.fields["title"], Value::Text(TITLE.into()));

    let commit_seq = s.st.commit_seq;
    let reply = s.refused(tx(vec![take_source(), detach(leaf)]), fresh_on(DST), "E405");
    assert_eq!((reply.exit, reply.commit), (6, None));
    assert_eq!(s.st.commit_seq, commit_seq);
    assert_eq!(tip(&s, DST), merged.commit);
    assert_eq!(state(&s, DST), conflicted);
    ids_verify(&s);
}

/// Every commit from seq `from` on has a cached state ([`crate::dag::Dag::state_at`]: a merge's candidate as the merge
/// remembered it) equal to its definition, the fold of the net changesets along its first-parent chain from the empty
/// state ([`crate::dag::Dag::state_from_scratch`]); the first commit whose two states differ is the error.
fn states_verify(s: &S, from: u64) -> Result<(), String> {
    for seq in s.st.dag.commits.keys().filter(|q| **q >= from) {
        let cached = s.st.dag.state_at(Some(*seq), &s.st.alloc);
        if *cached != s.st.dag.state_from_scratch(Some(*seq), &s.st.alloc) {
            return Err(format!(
                "s{seq}: the cached state differs from the fold of its changesets"
            ));
        }
    }
    Ok(())
}

/// [RULES/merge-table] MR-003 with [F12 §6.3] "The provisional side is a stored byte" (ADV-C-2): a merge that takes a
/// side's `DeleteVsModify` value carries it unchanged, its `prov` naming a side of the merge that made it, and the node
/// keeps the provisional state that side holds it in, its other keys merged key by key ([F12 §6.3] "The node's other
/// keys"; here src left them all as the base holds them). lane/y deletes #5 while lane/x puts it under #1; `merge lane/y
/// --into lane/x` lands `#5.existence DeleteVsModify` provisional on theirs, the deleting side (task's EP-001
/// `delete-wins`), so #5 is a tombstone on lane/x. main sets #6.priority, and `sync lane/x`, whose src (main) holds #5
/// live and untouched since the base, keeps lane/x's value (MR-003): the sync's net changeset is #6.priority alone, #5
/// stays a tombstone with the same conflict value, and a `SET` of #5 on lane/x is `not_found`. Before the fix the sync
/// copied #5 whole from main, the side the carried `prov` named in the sync's own frame: its cached state held #5 live
/// while the fold of its changesets held the tombstone, and lane/x accepted the `SET`.
#[test]
fn a_sync_that_carries_a_delete_versus_modify_keeps_its_provisional_tombstone() {
    use crate::state::Side;
    let mut s = S::base();
    s.ok(
        tx((1..=6)
            .map(|i| task(&format!("t{i}"), &format!("task {i}")))
            .collect()),
        orch(),
    );
    s.ok(branch("x", "main"), orch());
    s.ok(branch("y", "main"), orch());
    s.ok(delete(5), fresh_on("lane/y"));
    s.ok(mv(5, Some(1)), fresh_on("lane/x"));
    s.ok(
        tx(vec![set(6, &[("priority", P::Int(1))])]),
        fresh_on("main"),
    );
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(
        data(&r).conflicts,
        vec![("#5.existence".to_string(), "DeleteVsModify".to_string())]
    );
    let held = |s: &S| {
        let st = state(s, "lane/x");
        let x = &st.nodes[&Nid(5)];
        (x.live(), x.conflicts[&Aspect::Existence].clone())
    };
    let (live, c) = held(&s);
    assert_eq!(
        (live, c.class.as_str(), c.prov),
        (false, "DeleteVsModify", Some(Side::Theirs))
    );
    let r = s.run(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        fresh_on("lane/x"),
    );
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let d = data(&r);
    assert_eq!(d.outcome, "landed");
    assert!(d.conflicts.is_empty(), "a carried value is no new conflict");
    let sync = &s.st.dag.commits[&tip(&s, "lane/x").unwrap()];
    assert_eq!(sync.kind, "sync");
    assert_eq!(
        sync.changeset.keys().collect::<Vec<_>>(),
        vec![&Key::Node(Nid(6), Aspect::Field("priority".into()))]
    );
    assert_eq!(held(&s), (false, c), "the tombstone and its value are kept");
    states_verify(&s, 1).unwrap();
    s.refused(
        tx(vec![set(5, &[("priority", P::Int(3))])]),
        fresh_on("lane/x"),
        "not_found",
    );
    ids_verify(&s);
}

/// The other direction of ADV-C-2, MR-004 ([RULES/merge-table]; [F12 §6.3]): lane/x retitles note #1 while lane/y
/// deletes it, and `merge lane/y --into lane/x` lands `#1.existence DeleteVsModify` provisional on ours, the modifying
/// side (note's EP-003 `resurrect`), so #1 is live on lane/x with lane/x's title. `merge lane/x --into lane/y`, whose
/// base is tip(lane/y), takes lane/x's value (MR-004) with #1 as lane/x holds it: live, lane/x's title, writable on
/// lane/y. Before the fix the merge copied #1 from lane/y's tombstone, the side the carried `prov` named in its own
/// frame, so its cached state held a tombstone that the fold of its changesets held live with the old title.
#[test]
fn a_merge_that_carries_a_resurrected_delete_versus_modify_keeps_the_live_node() {
    use crate::state::Side;
    let mut s = S::base();
    s.ok(tx(vec![node("n", "note", &[("title", t("old"))])]), orch());
    s.ok(branch("x", "main"), orch());
    s.ok(branch("y", "main"), orch());
    s.ok(tx(vec![set(1, &[("title", t("new"))])]), fresh_on("lane/x"));
    s.ok(delete(1), fresh_on("lane/y"));
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(
        data(&r).conflicts,
        vec![("#1.existence".to_string(), "DeleteVsModify".to_string())]
    );
    let r = s.run(merge("lane/x", "lane/y"), fresh_on("lane/y"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(
        data(&r).conflicts,
        vec![("#1.existence".to_string(), "DeleteVsModify".to_string())],
        "the carried value lands on lane/y ([F12 §6.3]: its commit carries the `Conflict` op)"
    );
    for b in ["lane/x", "lane/y"] {
        let st = state(&s, b);
        let x = &st.nodes[&Nid(1)];
        assert_eq!(
            (
                x.live(),
                x.text("title"),
                x.conflicts[&Aspect::Existence].prov
            ),
            (true, Some("new"), Some(Side::Ours)),
            "{b}"
        );
    }
    states_verify(&s, 1).unwrap();
    s.ok(
        tx(vec![set(1, &[("title", t("newer"))])]),
        fresh_on("lane/y"),
    );
    ids_verify(&s);
}

/// The branches of [`every_cached_state_equals_the_fold_of_its_changesets`]: `main` and two lanes forked from it at the
/// commit that creates the nodes.
const CACHE_BRANCHES: [&str; 3] = ["main", "lane/x", "lane/y"];

/// The values a step of [`every_cached_state_equals_the_fold_of_its_changesets`] writes to `merge.policy.<kind>`
/// ([RULES/merge-table] AP-001 to AP-005); `None` writes the default.
const AUTO_POLICIES: [Option<&str>; 5] = [
    None,
    Some("ours"),
    Some("theirs"),
    Some("delete-wins"),
    Some("resurrect"),
];

/// The `--policy` of a merge in [`every_cached_state_equals_the_fold_of_its_changesets`] (AP-004, AP-005).
const MERGE_POLICIES: [Option<&str>; 3] = [None, Some("delete-wins"), Some("resurrect")];

/// One step of [`every_cached_state_equals_the_fold_of_its_changesets`]. A branch is an index into [`CACHE_BRANCHES`]
/// and a node is one of [`cache_store`]'s #1 to #4. A merge-family step that stages is resolved on every key it names
/// to `ours` (`true`) or `theirs` and continued, and aborted when the continue does not land.
#[derive(Clone, Debug)]
enum CacheOp {
    /// On a branch, #n under #p, or to the root.
    Move(usize, u32, Option<u32>),
    /// On a branch, #n's title.
    Title(usize, u32, u8),
    /// On a branch, #n deleted.
    Delete(usize, u32),
    /// On a branch, `merge.policy.task` (`true`) or `merge.policy.note` set to an [`AUTO_POLICIES`] value.
    Auto(usize, bool, usize),
    /// On a branch, `resolve #n.existence` to `ours` (`true`) or `theirs`.
    Resolve(usize, u32, bool),
    /// `sync` of lane 1 or 2.
    Sync(usize, bool),
    /// `merge` of lane 1 or 2 into the other lane, with a [`MERGE_POLICIES`] `--policy`.
    Cross(usize, usize, bool),
    /// `merge` of lane 1 or 2 into `main`, with a [`MERGE_POLICIES`] `--policy`.
    IntoMain(usize, usize, bool),
}

/// The store of [`every_cached_state_equals_the_fold_of_its_changesets`]: tasks #1 to #3 (EP-001 `delete-wins`) and
/// note #4 (EP-003 `resurrect`) on `main`, and lane/x and lane/y forked from it.
fn cache_store() -> S {
    let mut s = S::base();
    let mut nodes: Vec<Stmt> = (1..=3)
        .map(|i| task(&format!("t{i}"), &format!("task {i}")))
        .collect();
    nodes.push(node("n4", "note", &[("title", t("note 4"))]));
    s.ok(tx(nodes), orch());
    s.ok(branch("x", "main"), orch());
    s.ok(branch("y", "main"), orch());
    s
}

fn cache_op() -> impl proptest::strategy::Strategy<Value = CacheOp> {
    use proptest::prelude::*;
    let (b, n) = (0usize..3, 1u32..=4);
    prop_oneof![
        2 => (b.clone(), n.clone(), prop::option::of(n.clone()))
            .prop_map(|(b, n, p)| CacheOp::Move(b, n, p.filter(|p| *p != n))),
        2 => (b.clone(), n.clone(), any::<u8>()).prop_map(|(b, n, k)| CacheOp::Title(b, n, k)),
        3 => (b.clone(), n.clone()).prop_map(|(b, n)| CacheOp::Delete(b, n)),
        1 => (b.clone(), any::<bool>(), 0..AUTO_POLICIES.len())
            .prop_map(|(b, k, v)| CacheOp::Auto(b, k, v)),
        1 => (b, n, any::<bool>()).prop_map(|(b, n, o)| CacheOp::Resolve(b, n, o)),
        3 => (1usize..3, any::<bool>()).prop_map(|(l, o)| CacheOp::Sync(l, o)),
        4 => (1usize..3, 0..MERGE_POLICIES.len(), any::<bool>())
            .prop_map(|(l, p, o)| CacheOp::Cross(l, p, o)),
        1 => (1usize..3, 0..MERGE_POLICIES.len(), any::<bool>())
            .prop_map(|(l, p, o)| CacheOp::IntoMain(l, p, o)),
    ]
}

/// Runs a command and checks every commit it appended with [`states_verify`].
fn run_checked(s: &mut S, cmd: Cmd, ctx: Ctx) -> Result<Reply, String> {
    let from = s.st.dag.commits.keys().next_back().map_or(0, |q| q + 1);
    let r = s.run(cmd.clone(), ctx);
    states_verify(s, from).map_err(|e| format!("{e}, after {cmd:?}"))?;
    Ok(r)
}

/// Runs one step of [`every_cached_state_equals_the_fold_of_its_changesets`], checking each command's commits.
fn run_cache_op(s: &mut S, op: &CacheOp) -> Result<(), String> {
    let on = |b: usize| fresh_on(CACHE_BRANCHES[b]);
    let with = |src: &str, into: &str, p: usize| Cmd::Merge {
        src: src.into(),
        into: Some(into.into()),
        policy: MERGE_POLICIES[p].map(str::to_string),
        strict: None,
        base: None,
        message: String::new(),
    };
    let (cmd, dst, ours) = match op {
        CacheOp::Move(b, n, p) => return run_checked(s, mv(*n, *p), on(*b)).map(drop),
        CacheOp::Title(b, n, k) => {
            let cmd = tx(vec![set(*n, &[("title", t(&format!("title {k}")))])]);
            return run_checked(s, cmd, on(*b)).map(drop);
        }
        CacheOp::Delete(b, n) => return run_checked(s, delete(*n), on(*b)).map(drop),
        CacheOp::Auto(b, task, v) => {
            let name = if *task {
                "merge.policy.task"
            } else {
                "merge.policy.note"
            };
            return run_checked(s, policy_cmd(name, AUTO_POLICIES[*v]), on(*b)).map(drop);
        }
        CacheOp::Resolve(b, n, ours) => {
            let take = if *ours { Take::Ours } else { Take::Theirs };
            return run_checked(s, resolve(&format!("#{n}.existence"), take), on(*b)).map(drop);
        }
        CacheOp::Sync(l, ours) => (
            Cmd::Sync {
                lane: Some(CACHE_BRANCHES[*l].into()),
                check: false,
            },
            CACHE_BRANCHES[*l],
            *ours,
        ),
        CacheOp::Cross(l, p, ours) => (
            with(CACHE_BRANCHES[*l], CACHE_BRANCHES[3 - *l], *p),
            CACHE_BRANCHES[3 - *l],
            *ours,
        ),
        CacheOp::IntoMain(l, p, ours) => (with(CACHE_BRANCHES[*l], "main", *p), "main", *ours),
    };
    let r = run_checked(s, cmd, fresh_on(dst))?;
    if r.outcome != Outcome::Staged {
        return Ok(());
    }
    let d = data(&r);
    let g = d
        .staging_ref
        .clone()
        .expect("a staged merge names its staging ref");
    let keys: Vec<String> = d
        .violations
        .iter()
        .map(|v| v.key.clone())
        .chain(d.conflicts.iter().map(|c| c.0.clone()))
        .chain(
            d.sync
                .iter()
                .flat_map(|x| x.violations.iter().map(|v| v.key.clone())),
        )
        .filter(|k| k != "-")
        .collect();
    let (gd, gs) = g
        .strip_prefix("merge/")
        .and_then(|x| x.split_once("/from/"))
        .expect("merge/<dst>/from/<src>");
    let take = if ours { Take::Ours } else { Take::Theirs };
    for k in keys {
        run_checked(s, resolve(&k, take.clone()), fresh_on(&g))?;
    }
    let r = run_checked(s, continue_(gs, gd), fresh_on(gd))?;
    if r.outcome != Outcome::Ok {
        let abort = Cmd::MergeAbort {
            src: Some(gs.into()),
            into: Some(gd.into()),
        };
        run_checked(s, abort, fresh_on(gd))?;
    }
    Ok(())
}

// spec: [F13 §3.3] I9
#[test]
fn i9_landed_merge_recomputes_derived_rows_from_both_parents() {
    use crate::dag::RefKind;
    use crate::derived::recompute_all;
    use crate::state::EdgeKey;

    let dst = "lane/dst";
    let src = "lane/src";
    let mut s = S::base();
    let base = s
        .ok(
            tx(vec![
                task("parent", "Parent"),
                task("child", "Child"),
                task("blocker", "Blocker"),
                task("control", "Untouched task"),
            ]),
            fresh_on("main"),
        )
        .commit
        .expect("the common base creates four tasks");
    let (parent, child, blocker, control) = (Nid(1), Nid(2), Nid(3), Nid(4));
    let control_row = s.st.rows[&base][&control].clone();
    for lane in [dst, src] {
        s.ok(branch(lane, "main"), fresh_on("main"));
        let branch = s.st.dag.live(lane).expect("ordinary work lane");
        assert_eq!(branch.kind, RefKind::Work);
        assert_eq!(branch.tip, Some(base));
    }

    let dst_tip = s
        .ok(mv(child.0, Some(parent.0)), fresh_on(dst))
        .commit
        .expect("the destination lands the move");
    let src_tip = s
        .ok(tx(vec![link(blocker.0, "blocks", parent.0)]), fresh_on(src))
        .commit
        .expect("the source lands the block");
    let blocks_parent = EdgeKey {
        kind: "blocks".into(),
        dst: parent,
        disc: None,
    };
    for (lane, seq, child_parent, depth, blockers) in [
        (dst, dst_tip, Some(parent), 1, 0),
        (src, src_tip, None, 0, 1),
    ] {
        assert_eq!(tip(&s, lane), Some(seq));
        assert_eq!(s.st.dag.commits[&seq].parents.as_slice(), &[base]);
        let st = state(&s, lane);
        assert_eq!(st.nodes[&child].parent, child_parent, "{lane}");
        assert_eq!(
            st.nodes[&blocker].out.contains_key(&blocks_parent),
            blockers == 1,
            "{lane}"
        );
        let rows = &s.st.rows[&seq];
        assert_eq!(
            rows[&parent].children_total,
            u32::from(child_parent.is_some()),
            "{lane}"
        );
        assert_eq!(rows[&parent].open_blockers, blockers, "{lane}");
        assert_eq!(rows[&parent].open_blockers_exo, blockers, "{lane}");
        assert_eq!(rows[&child].depth, depth, "{lane}");
        assert_eq!(rows[&child].open_blockers, 0, "{lane}");
        assert!(!rows[&child].blocked && rows[&child].unblocked, "{lane}");
        assert_eq!(rows[&control], control_row, "{lane}");
    }
    let src_rows = s.st.rows[&src_tip].clone();

    let reply = s.ok(ordinary_merge(src, dst), fresh_on(dst));
    let merged = reply.commit.expect("the merge lands a new commit");
    // Observe the eager entry before any view lookup can fill it.
    let cached = s.st.rows.get(&merged).expect("eager rows at the merge tip");
    let result = data(&reply);
    assert_eq!(result.outcome, "landed");
    assert!(result.staging_ref.is_none() && result.sync.is_none());
    assert!(result.conflicts.is_empty() && result.violations.is_empty());
    assert_eq!(result.lca, vec![base]);
    assert_eq!(tip(&s, dst), Some(merged));
    assert_eq!(tip(&s, src), Some(src_tip));
    assert_eq!(tip(&s, "main"), Some(base));
    let commit = &s.st.dag.commits[&merged];
    assert_eq!(commit.kind, "merge");
    assert_eq!(commit.parents.as_slice(), &[dst_tip, src_tip]);

    let replayed = s.st.dag.state_from_scratch(Some(merged), &s.st.alloc);
    let replayed_child = replayed.live(child).expect("the child remains live");
    assert_eq!(replayed_child.parent, Some(parent));
    assert_eq!(replayed_child.status, "open");
    assert!(replayed.nodes[&blocker].out.contains_key(&blocks_parent));
    assert!(replayed.nodes.values().all(|node| {
        node.parent != Some(child)
            && !node
                .out
                .keys()
                .any(|edge| edge.kind == "blocks" && edge.dst == child)
    }));
    assert_eq!(cached[&control], control_row);
    assert_eq!(s.st.rows[&src_tip], src_rows);

    assert!(
        cached[&child].blocked,
        "merged child inherits the open block on its parent"
    );
    assert!(!cached[&child].unblocked);
    assert_eq!(cached[&child].depth, 1);
    assert_eq!(cached[&child].open_blockers, 0);
    assert_eq!(cached[&parent].children_total, 1);
    assert_eq!(cached[&parent].open_blockers, 1);
    assert_eq!(cached[&parent].open_blockers_exo, 1);
    assert_eq!(cached.as_ref(), &recompute_all(&replayed));
}

/// The cached state of every commit equals the fold of the net changesets along its first-parent chain
/// ([`states_verify`]; [AR §4.6] "Net changeset = state diff"; [60 §4.2] `state_at`), over random histories of moves,
/// title edits, deletes, existence resolutions, `merge.policy.<kind>` writes, syncs, cross-lane merges and merges into
/// `main` with and without `--policy`, so that `DeleteVsModify` values land under every existence policy and are
/// carried into later merges (ADV-C-2); every commit id equals its definition too ([`ids_verify`]).
#[test]
fn every_cached_state_equals_the_fold_of_its_changesets() {
    use proptest::prelude::*;
    let cases = match std::env::var("MOIRAI_TEST_TIER").as_deref() {
        Ok("nightly") => 1280,
        Ok("exit") => 12800,
        _ => 128,
    };
    let mut runner = proptest::test_runner::TestRunner::new_with_rng(
        ProptestConfig {
            cases,
            failure_persistence: None,
            ..ProptestConfig::default()
        },
        proptest::test_runner::TestRng::from_seed(
            proptest::test_runner::RngAlgorithm::ChaCha,
            b"moirai-model/vcs/cached-states-1",
        ),
    );
    let result = runner.run(&proptest::collection::vec(cache_op(), 1..28), |ops| {
        let mut s = cache_store();
        for op in &ops {
            run_cache_op(&mut s, op).map_err(TestCaseError::fail)?;
        }
        states_verify(&s, 0).map_err(TestCaseError::fail)?;
        s.st.dag
            .verify_ids(&s.st.alloc)
            .map_err(TestCaseError::fail)?;
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}

/// [F12 §6.5] "A flagged edge" (spec sync 2b, S2B-F-10): on a work branch a flagged `blocks` out-edge of a tombstone is
/// re-pointed (I5′ checked) or dropped; `ours`, `theirs`, `base` and `value` are usage there, and `drop` is usage on
/// every other key.
#[test]
fn a_flagged_edge_takes_repoint_or_drop_only() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            task("c", "task c"),
        ]),
        orch(),
    );
    s.ok(tx(vec![link(1, "blocks", 2), link(2, "blocks", 3)]), orch());
    // #1, an open blocker, deleted: its retained `blocks` edge is flagged (FL-003).
    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(1)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: Some("gone".into()),
        }]),
        orch(),
    );
    let key = "edge:#1:blocks:#2";
    for take in [Take::Ours, Take::Theirs, Take::Base, Take::Value(P::Int(1))] {
        s.refused(resolve(key, take), fresh_on("main"), "usage");
    }
    s.refused(
        resolve("#2.priority", Take::Drop),
        fresh_on("main"),
        "usage",
    );
    // #3 blocking #2 would close a cycle with #2 blocks #3.
    s.refused(
        resolve(key, Take::Repoint(Target::Id(Nid(3)))),
        fresh_on("main"),
        "E405",
    );
    let r = s.ok(resolve(key, Take::Drop), fresh_on("main"));
    assert!(r.commit.is_some());
    assert!(
        state(&s, "main").nodes[&Nid(1)].out.is_empty(),
        "the flagged edge is gone"
    );
    ids_verify(&s);
}

/// The store-side premise of [F13] I39′: the tombstone retains a flagged structural edge and an unchanged historical
/// edge. Both remain visible in reverse adjacency. The `blocks` flag gives its destination `has_dangling`.
#[test]
fn i39_tombstone_retains_flagged_and_historical_out_edges() {
    use crate::derived::{Index, has_dangling};
    use crate::state::EdgeKey;

    let mut s = S::base();
    s.ok(
        tx(vec![
            task("source", "source task"),
            task("blocked", "blocked task"),
            node("note", "note", &[("title", t("cited note"))]),
        ]),
        fresh_on("main"),
    );
    let (src, blocked, cited) = (Nid(1), Nid(2), Nid(3));
    s.ok(
        tx(vec![
            link(1, "blocks", 2),
            Stmt::Link {
                src: Target::Id(src),
                kind: "cites".into(),
                dst: Target::Id(cited),
                pinned: Some("main".into()),
            },
        ]),
        fresh_on("main"),
    );
    let before_tip = tip(&s, "main").expect("links committed");
    let before = state(&s, "main");
    let before_out = &before.live(src).expect("source starts live").out;
    let blocks = EdgeKey {
        kind: "blocks".into(),
        dst: blocked,
        disc: None,
    };
    let cites = EdgeKey {
        kind: "cites".into(),
        dst: cited,
        disc: None,
    };
    let mut flagged_blocks = before_out[&blocks].clone();
    let original_cites = &before_out[&cites];
    assert!(!flagged_blocks.flagged && !original_cites.flagged);
    assert!(
        original_cites.pinned.is_some(),
        "citation starts with a pin"
    );
    flagged_blocks.flagged = true;

    let deletion = s.ok(delete(1), fresh_on("main"));
    assert_eq!(deletion.outcome, Outcome::Ok);
    let deletion_commit = deletion.commit.expect("delete committed");
    assert_ne!(deletion_commit, before_tip);
    assert_eq!(tip(&s, "main"), Some(deletion_commit));

    let after = state(&s, "main");
    let source = &after.nodes[&src];
    assert!(!source.live(), "source is a tombstone");
    let (blocks_key, blocks_props) = source
        .out
        .get_key_value(&blocks)
        .expect("retained blocks out-edge");
    let (cites_key, cites_props) = source
        .out
        .get_key_value(&cites)
        .expect("retained cites out-edge");
    assert_eq!(source.out.len(), 2);
    assert_eq!(blocks_props, &flagged_blocks);
    assert_eq!(cites_props, original_cites);

    let ix = Index::new(&after);
    for (key, props) in [(blocks_key, blocks_props), (cites_key, cites_props)] {
        assert!(
            after.live(key.dst).is_some(),
            "{} destination stays live",
            key.kind
        );
        assert_eq!(
            ix.inn.get(&key.dst).map(Vec::as_slice),
            Some([(src, key, props)].as_slice()),
            "{} reverse adjacency matches the retained out-edge",
            key.kind
        );
        assert_eq!(
            has_dangling(&ix, key.dst),
            props.flagged,
            "{} destination",
            key.kind
        );
    }
}

/// One lane commit of [`a_lane_merged_into_an_unmoved_main_takes_its_hierarchy`]: a move of #n (1–5) under #p (`None`:
/// to the root), or a priority edit of #n, a commit with no hierarchy entry.
#[derive(Clone, Debug)]
enum LaneStep {
    Move(u32, Option<u32>),
    Priority(u32, i64),
}

/// A move of #n (1–3) under #p, or to the root with `None`.
fn hmove() -> impl proptest::strategy::Strategy<Value = (u32, Option<u32>)> {
    use proptest::prelude::*;
    (1u32..=3, prop::option::of(1u32..=3))
}

fn lane_step() -> impl proptest::strategy::Strategy<Value = LaneStep> {
    use proptest::prelude::*;
    prop_oneof![
        3 => hmove().prop_map(|(n, p)| LaneStep::Move(n, p)),
        1 => (1u32..=5, 0i64..4).prop_map(|(n, k)| LaneStep::Priority(n, k)),
    ]
}

/// One step of [`a_lane_merged_into_an_unmoved_main_takes_its_hierarchy`] on lane/x or lane/y, both forked from main at
/// one commit.
#[derive(Clone, Debug)]
enum LaneOp {
    /// A commit on lane/x.
    X(LaneStep),
    /// A commit on lane/y.
    Y(LaneStep),
    /// A cherry-pick onto lane/x of a priority commit of lane/y's that lane/x does not hold: the k-th, modulo their
    /// number.
    Pick(usize),
    /// A revert on lane/x of one of its own priority commits: the k-th, modulo their number.
    Revert(usize),
    /// `merge lane/y --into lane/x`; when it stages, each violation's key is resolved to `ours` and the merge
    /// continued, and aborted if it stages again.
    MergeY,
}

fn lane_op() -> impl proptest::strategy::Strategy<Value = LaneOp> {
    use proptest::prelude::*;
    prop_oneof![
        4 => lane_step().prop_map(LaneOp::X),
        3 => lane_step().prop_map(LaneOp::Y),
        1 => (0usize..8).prop_map(LaneOp::Pick),
        1 => (0usize..8).prop_map(LaneOp::Revert),
        1 => Just(LaneOp::MergeY),
    ]
}

/// What RS-007 guarantees a lane merged into an unmoved `main` ([RULES/merge-table] RS-007; [AR §11] OQ-A-13 13.2 (a)).
/// lane/x and lane/y fork from main at one commit B; main's history before the fork is any sequence of moves, and main
/// makes no commit after it (o = b).
/// - A cherry-pick of one of lane/y's commits with no hierarchy entry, and a revert of one of lane/x's, lands with no
///   violation and leaves lane/x's hierarchy as it was: b and t agree on every hierarchy key, so each key is at most
///   one-sided on dst.
/// - lane/x merges lane/y any number of times; a merge that stages is resolved to `ours` on every violation's key and
///   continued (aborted if it stages again), so lane/x's history can hold merges that kept a cycle-closing move of
///   lane/x's against lane/y's (open point 35 (v), E4).
///
/// `merge lane/x --into main` has the base tip(main), where main touched no key, so it takes lane/x's hierarchy and
/// lands with no `HierarchyCycle` whatever lane/x's history holds.
#[test]
fn a_lane_merged_into_an_unmoved_main_takes_its_hierarchy() {
    use proptest::prelude::*;
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
        cases: 48,
        ..ProptestConfig::default()
    });
    let steps = (
        proptest::collection::vec(hmove(), 0..8),
        proptest::collection::vec(lane_op(), 1..16),
    );
    let result = runner.run(&steps, |(before, ops)| {
        let mut s = S::base();
        s.ok(
            tx((0..5)
                .map(|i| task(&format!("t{i}"), &format!("task {i}")))
                .collect()),
            orch(),
        );
        // A move its own branch refuses (a cycle there) is skipped.
        let mv_on = |s: &mut S, b: &str, n: u32, p: Option<u32>| {
            if p != Some(n) {
                let _ = s.run(mv(n, p), fresh_on(b));
            }
        };
        let parents = |s: &S, r: &str| -> Vec<Option<Nid>> {
            let st = state(s, r);
            (1..=5).map(|n| st.nodes[&Nid(n)].parent).collect()
        };
        for (n, p) in before {
            mv_on(&mut s, "main", n, p);
        }
        s.ok(branch("x", "main"), orch());
        s.ok(branch("y", "main"), orch());
        let base = tip(&s, "main");
        prop_assert_eq!(tip(&s, "lane/x"), base);
        prop_assert_eq!(tip(&s, "lane/y"), base);
        // The priority commits of lane/x and of lane/y, by seq.
        let (mut x_prio, mut y_prio): (Vec<u64>, Vec<u64>) = (Vec::new(), Vec::new());
        // lane/x ends by merging lane/y, so its last commit is often a merge resolved to `ours`.
        for op in ops.into_iter().chain([LaneOp::MergeY]) {
            match op {
                LaneOp::X(LaneStep::Move(n, p)) => mv_on(&mut s, "lane/x", n, p),
                LaneOp::Y(LaneStep::Move(n, p)) => mv_on(&mut s, "lane/y", n, p),
                LaneOp::X(LaneStep::Priority(n, k)) | LaneOp::Y(LaneStep::Priority(n, k)) => {
                    let (b, list) = if matches!(op, LaneOp::X(_)) {
                        ("lane/x", &mut x_prio)
                    } else {
                        ("lane/y", &mut y_prio)
                    };
                    // An edit that changes nothing makes no commit.
                    let was = tip(&s, b);
                    s.ok(tx(vec![set(n, &[("priority", P::Int(k))])]), fresh_on(b));
                    let now = tip(&s, b);
                    if now != was {
                        list.extend(now);
                    }
                }
                LaneOp::Pick(k) | LaneOp::Revert(k) => {
                    let pick = matches!(op, LaneOp::Pick(_));
                    let held = s.st.dag.ancestors(tip(&s, "lane/x"));
                    let pool: Vec<u64> = if pick {
                        y_prio
                            .iter()
                            .copied()
                            .filter(|c| !held.contains(c))
                            .collect()
                    } else {
                        x_prio.clone()
                    };
                    if pool.is_empty() {
                        continue;
                    }
                    let c = pool[k % pool.len()];
                    let hier = parents(&s, "lane/x");
                    let cmd = if pick {
                        Cmd::CherryPick {
                            commit: format!("s{c}"),
                            onto: Some("lane/x".into()),
                            message: String::new(),
                        }
                    } else {
                        Cmd::Revert {
                            commit: format!("s{c}"),
                            onto: Some("lane/x".into()),
                            mainline: None,
                            message: String::new(),
                        }
                    };
                    let r = s.run(cmd, fresh_on("lane/x"));
                    // A revert of a commit that later commits depend on is refused (DM-008).
                    if !pick && r.outcome == Outcome::Refused {
                        prop_assert_eq!(
                            r.error.as_ref().map(|e| e.code.as_str()),
                            Some("revert_refused")
                        );
                        continue;
                    }
                    prop_assert!(r.outcome == Outcome::Ok, "{:?}", r.error);
                    let d = data(&r);
                    prop_assert_eq!(d.outcome, "landed");
                    prop_assert!(d.violations.is_empty(), "{:?}", d.violations);
                    prop_assert_eq!(parents(&s, "lane/x"), hier);
                }
                LaneOp::MergeY => {
                    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
                    match r.outcome {
                        Outcome::Ok => {}
                        Outcome::Staged => {
                            let d = data(&r);
                            let g = d.staging_ref.clone().expect("G");
                            let keys: Vec<String> = d
                                .violations
                                .iter()
                                .filter(|v| v.key != "-")
                                .map(|v| v.key.clone())
                                .collect();
                            // A resolution the write path refuses (a cycle it would close) leaves the merge
                            // staged.
                            let mut ok = true;
                            for k in keys {
                                ok &= s.run(resolve(&k, Take::Ours), fresh_on(&g)).outcome
                                    == Outcome::Ok;
                            }
                            let landed = ok
                                && s.run(continue_("lane/y", "lane/x"), fresh_on("lane/x"))
                                    .outcome
                                    == Outcome::Ok;
                            if !landed {
                                s.ok(
                                    Cmd::MergeAbort {
                                        src: Some("lane/y".into()),
                                        into: Some("lane/x".into()),
                                    },
                                    fresh_on("lane/x"),
                                );
                            }
                        }
                        _ => prop_assert!(false, "{:?}", r.error),
                    }
                }
            }
        }
        // A merge into main needs lane/x free of unresolved conflicts (`conflicted_src`): each conflict value a pick, a
        // revert or the merge of lane/y landed is resolved to ours first, a commit with no hierarchy entry.
        let st = state(&s, "lane/x");
        let uid = |n: Nid| s.st.alloc.uids[&n];
        let keys: Vec<String> = st
            .nodes
            .iter()
            .flat_map(|(n, x)| {
                x.conflicts
                    .keys()
                    .map(|a| crate::merge::key_text(&Key::Node(*n, a.clone()), &uid))
            })
            .collect();
        for k in keys {
            s.ok(resolve(&k, Take::Ours), fresh_on("lane/x"));
        }
        let lane = parents(&s, "lane/x");
        let r = s.run(merge("lane/x", "main"), fresh_on("main"));
        prop_assert!(r.outcome == Outcome::Ok, "{:?}", r.error);
        let d = data(&r);
        prop_assert!(d.sync.is_none(), "main did not move since the fork");
        // A lane whose steps all changed nothing made no commit: the merge is `up-to-date`.
        if d.outcome != "up-to-date" {
            prop_assert_eq!(d.outcome, "landed");
            prop_assert_eq!(d.lca.clone(), base.into_iter().collect::<Vec<_>>());
        }
        prop_assert!(d.violations.is_empty(), "{:?}", d.violations);
        prop_assert_eq!(parents(&s, "main"), lane);
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}

/// The family of example E4 of [RULES/merge-table] open point 35 case (v) ([RULES/merge-table] RS-007; [AR §11] OQ-A-13
/// 13.2 (a)). lane/y and lane/x fork from main at B; lane/y makes moves, then lane/x makes moves (each later than every
/// move of lane/y's), so lane/x's moves are the ones that close cycles; lane/x merges lane/y, resolving every
/// violation's key to `ours`, which keeps lane/x's cycle-closing moves; a merge that a refused resolution or a
/// re-staging leaves staged is aborted. `merge lane/x --into main`, with main unmoved, has the base tip(main), where
/// main touched no key, and lands with lane/x's hierarchy.
#[test]
fn a_lane_that_kept_its_own_moves_against_a_merged_lane_lands_on_an_unmoved_main() {
    use proptest::prelude::*;
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
        cases: 64,
        ..ProptestConfig::default()
    });
    // A move of #n (1–3) under another of the three, or now and then to the root: moves that often close cycles.
    let dense = || {
        (
            1u32..=3,
            prop_oneof![4 => (1u32..=2).prop_map(Some), 1 => Just(None)],
        )
            .prop_map(|(n, d)| (n, d.map(|d| (n - 1 + d) % 3 + 1)))
    };
    let moves = (
        proptest::collection::vec(dense(), 1..5),
        proptest::collection::vec(dense(), 1..5),
    );
    let result = runner.run(&moves, |(ys, xs)| {
        let mut s = S::base();
        s.ok(
            tx((0..3)
                .map(|i| task(&format!("t{i}"), &format!("task {i}")))
                .collect()),
            orch(),
        );
        s.ok(branch("x", "main"), orch());
        s.ok(branch("y", "main"), orch());
        let base = tip(&s, "main");
        for (b, list) in [("lane/y", &ys), ("lane/x", &xs)] {
            for (n, p) in list {
                // A move its own branch refuses (a cycle there) is skipped.
                let _ = s.run(mv(*n, *p), fresh_on(b));
            }
        }
        let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
        if r.outcome == Outcome::Staged {
            let d = data(&r);
            let g = d.staging_ref.clone().expect("G");
            let keys: Vec<String> = d
                .violations
                .iter()
                .filter(|v| v.key != "-")
                .map(|v| v.key.clone())
                .collect();
            let mut ok = true;
            for k in keys {
                ok &= s.run(resolve(&k, Take::Ours), fresh_on(&g)).outcome == Outcome::Ok;
            }
            let landed = ok
                && s.run(continue_("lane/y", "lane/x"), fresh_on("lane/x"))
                    .outcome
                    == Outcome::Ok;
            if !landed {
                s.ok(
                    Cmd::MergeAbort {
                        src: Some("lane/y".into()),
                        into: Some("lane/x".into()),
                    },
                    fresh_on("lane/x"),
                );
            }
        } else {
            prop_assert!(r.outcome == Outcome::Ok, "{:?}", r.error);
        }
        let lane: Vec<Option<Nid>> = {
            let st = state(&s, "lane/x");
            (1..=3).map(|n| st.nodes[&Nid(n)].parent).collect()
        };
        let r = s.run(merge("lane/x", "main"), fresh_on("main"));
        prop_assert!(r.outcome == Outcome::Ok, "{:?}", r.error);
        let d = data(&r);
        prop_assert!(d.sync.is_none(), "main did not move since the fork");
        if d.outcome != "up-to-date" {
            prop_assert_eq!(d.outcome, "landed");
            prop_assert_eq!(d.lca.clone(), base.into_iter().collect::<Vec<_>>());
        }
        prop_assert!(d.violations.is_empty(), "{:?}", d.violations);
        let st = state(&s, "main");
        prop_assert_eq!(
            (1..=3)
                .map(|n| st.nodes[&Nid(n)].parent)
                .collect::<Vec<_>>(),
            lane
        );
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}

/// [RULES/merge-table] open point 35 case (ii)'s guarantee ([RULES/merge-table] RS-007; DM-003; [AR §11] OQ-A-13): a
/// cherry-pick of a commit with no hierarchy entry leaves every hierarchy key at o's value. lane/y makes moves and then
/// C, a priority edit; lane/x, forked at the same commit, makes its own moves; picking C onto lane/x lands with no
/// violation, with C's priority and lane/x's hierarchy. The moves draw from three nodes, so lane/x's moves often close
/// a cycle with lane/y's; b = state(p₁(C)) and t = state(C) hold lane/y's moves alike, so no key is two-sided or
/// one-sided on src, and none is reset.
#[test]
fn a_cherry_pick_of_a_commit_with_no_move_lands_on_dsts_hierarchy() {
    use proptest::prelude::*;
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
        cases: 64,
        ..ProptestConfig::default()
    });
    // A move of one of #1–#3 under another of them.
    let move3 = || (1u32..=3, 1u32..=2).prop_map(|(n, d)| (n, Some((n - 1 + d) % 3 + 1)));
    let steps = (
        proptest::collection::vec(move3(), 1..6),
        proptest::collection::vec(move3(), 2..9),
    );
    let result = runner.run(&steps, |(on_y, on_x)| {
        let mut s = S::base();
        s.ok(
            tx((0..4)
                .map(|i| task(&format!("t{i}"), &format!("task {i}")))
                .collect()),
            orch(),
        );
        s.ok(branch("x", "main"), orch());
        s.ok(branch("y", "main"), orch());
        // A move its own branch refuses (a cycle there) is skipped.
        for (b, moves) in [("lane/y", on_y), ("lane/x", on_x)] {
            for (n, p) in moves {
                let _ = s.run(mv(n, p), fresh_on(b));
            }
        }
        let c = s
            .ok(
                tx(vec![set(4, &[("priority", P::Int(0))])]),
                fresh_on("lane/y"),
            )
            .commit
            .expect("C");
        let parents = |s: &S| -> Vec<Option<Nid>> {
            let st = state(s, "lane/x");
            (1..=4).map(|n| st.nodes[&Nid(n)].parent).collect()
        };
        let hier = parents(&s);
        let r = s.run(
            Cmd::CherryPick {
                commit: format!("s{c}"),
                onto: Some("lane/x".into()),
                message: String::new(),
            },
            fresh_on("lane/x"),
        );
        prop_assert!(r.outcome == Outcome::Ok, "{:?}", r.error);
        let d = data(&r);
        prop_assert_eq!(d.outcome, "landed");
        prop_assert!(
            d.violations.is_empty() && d.conflicts.is_empty(),
            "{:?} {:?}",
            d.violations,
            d.conflicts
        );
        prop_assert_eq!(parents(&s), hier);
        prop_assert_eq!(field(&s, "lane/x", 4, "priority"), prio("P0"));
        Ok(())
    });
    if let Err(e) = result {
        panic!("{e}");
    }
}

/// [F11 §3.8], §7 "Retention"; [API §8.5] (spec sync 2b, S2B-R-5, S2B-F-92): a merged, deleted ref's `REFS` row and
/// its entries in the other refs' absorbed vectors are dropped at a `gc` run past the reflog window once no marker row
/// names it as origin ref, and not before: first the run's inertness move and `MARKERS_OLD` retention drop the
/// `deleted` marker it originated, then the row expires. While lane/z, forked before the merge, has not absorbed the
/// marker, the marker stays in `MARKERS` and the row stays too.
#[test]
fn a_merged_deleted_ref_expires_at_a_gc_once_its_markers_are_gone() {
    use crate::clock::EnvClock;
    let mut s = two_tasks();
    s.ok(branch("z", "main"), orch());
    s.ok(
        tx(vec![Stmt::Delete {
            target: Target::Id(Nid(1)),
            policy: None,
            replaced_by: None,
            release: false,
            reason: Some("gone".into()),
        }]),
        orch_on("lane/x"),
    );
    s.ok(merge("lane/x", "main"), orch());
    let x = s.st.dag.live("lane/x").unwrap().id;
    s.ok(
        Cmd::BranchDelete {
            name: "lane/x".into(),
            force: false,
        },
        orch(),
    );
    let gc = || Cmd::Gc {
        reflog_expire_ms: Some(60_000),
        cruft_delay_ms: None,
        force: false,
    };
    let names_x = |s: &S| s.st.markers.rows().any(|m| m.key.1 == x);
    let in_absorbed = |s: &S| s.st.markers.absorbed.values().any(|v| v.contains_key(&x));
    // Inside the reflog window: nothing expires.
    s.ok(gc(), Ctx::default());
    assert!(s.st.dag.refs.contains_key(&x) && names_x(&s) && in_absorbed(&s));
    // Past the window, lane/z has not absorbed the marker, so it is not inert: the row stays.
    s.ok(
        Cmd::EnvClock(EnvClock {
            advance_ms: Some(3_600_000),
            ..Default::default()
        }),
        Ctx::default(),
    );
    s.ok(gc(), Ctx::default());
    assert!(s.st.dag.refs.contains_key(&x) && names_x(&s) && in_absorbed(&s));
    assert!(
        s.st.runtime().refs.iter().any(|r| r.name == "lane/x"),
        "the deleted row is listed"
    );
    // lane/z goes; the next gc moves the absorbed marker to MARKERS_OLD, drops it as older than the window, then drops
    // lane/x's row and absorbed entries.
    s.ok(
        Cmd::BranchDelete {
            name: "lane/z".into(),
            force: true,
        },
        orch(),
    );
    s.ok(gc(), Ctx::default());
    assert!(!names_x(&s), "the marker is dropped by the retention");
    assert!(!s.st.dag.refs.contains_key(&x), "lane/x's row expired");
    assert!(!in_absorbed(&s));
    assert!(!s.st.runtime().refs.iter().any(|r| r.name == "lane/x"));
    // The moves older than the window are no longer held ([F12 §3.5]): main's reflog is empty, and `op restore` of a
    // seq older than main's newest dropped move is E301, nothing moved ([API §11.11]).
    assert!(s.st.dag.live("main").unwrap().moves.is_empty());
    let tip_main = tip(&s, "main");
    s.refused(Cmd::OpRestore { seq: 1 }, orch(), "E301");
    assert_eq!(tip(&s, "main"), tip_main);
}

/// A `Schema` command's `policy` item ([API §9.8]; [F08 §8.5.6]).
fn policy_cmd(name: &str, value: Option<&str>) -> Cmd {
    Cmd::Schema {
        items: vec![crate::schema::Item::Policy(crate::schema::PolicyItem {
            name: name.into(),
            value: value.map(str::to_string),
        })],
        message: String::new(),
    }
}

/// Policy rows as schema items ([F08 §8.5.6]; [API §9.8]; [RULES/merge-table] MC-013, MR-055; spec sync 2b, S2B-F-21):
/// `Schema` writes a row's value in canonical form, and its default or `null` removes the item (absence is the
/// default's one form); a row that names nothing or a value of another type is `bad_value`. Two branches that change
/// one row differently stage a `SchemaConflict` on its key, never a conflict value; one side's change merges.
#[test]
fn policy_rows_are_schema_items_that_merge_atomically() {
    use crate::schema::ItemKey;
    let mut s = two_tasks();
    let key = ItemKey::Policy("policy.self-claim-roles".into());
    s.ok(
        policy_cmd(
            "policy.self-claim-roles",
            Some(" tester , developer , architect"),
        ),
        fresh_on("main"),
    );
    assert_eq!(
        state(&s, "main").schema.policy("policy.self-claim-roles"),
        Some("architect,developer,tester"),
        "the canonical form: sorted, joined by ,"
    );
    s.ok(
        policy_cmd("policy.self-claim-roles", Some("developer,tester")),
        fresh_on("main"),
    );
    assert!(
        !state(&s, "main").schema.items.contains_key(&key),
        "the default removes the item"
    );
    s.refused(
        policy_cmd("merge.policy.task", Some("maybe")),
        fresh_on("main"),
        "bad_value",
    );
    s.refused(
        policy_cmd("policy.nosuch", Some("yes")),
        fresh_on("main"),
        "bad_value",
    );
    // One side's change merges; two different changes stage `SchemaConflict` on the row's key.
    s.ok(
        policy_cmd("merge.policy.task", Some("ours")),
        fresh_on("lane/x"),
    );
    let r = s.run(merge("lane/x", "main"), fresh_on("main"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(
        state(&s, "main").schema.policy("merge.policy.task"),
        Some("ours")
    );
    s.ok(
        policy_cmd("merge.policy.task", Some("theirs")),
        fresh_on("lane/x"),
    );
    s.ok(policy_cmd("merge.policy.task", None), fresh_on("main"));
    let r = s.run(merge("lane/x", "main"), fresh_on("main"));
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    let d = data(&r);
    let sync = d.sync.as_ref().expect("the step-0 sync");
    assert_eq!(
        sync.violations
            .iter()
            .map(|v| (v.key.as_str(), v.class.as_str()))
            .collect::<Vec<_>>(),
        vec![("schema:policy:merge.policy.task", "SchemaConflict")]
    );
    assert!(sync.conflicts.is_empty(), "never a conflict value");
    ids_verify(&s);
}

/// [F12 §6.5] `SupersedeFork` (V06, I6; spec sync 2b): main and a lane each supersede one note; merging main into the
/// lane puts the conflict value on the src side's (main's) `supersedes` edge. `value` is usage; `theirs` keeps that
/// edge and removes every other active `supersedes` edge to the target by `RemoveEdge` in the same commit, so one
/// superseder remains.
#[test]
fn a_supersede_fork_resolved_theirs_keeps_one_superseder() {
    let mut s = S::base();
    s.ok(tx(vec![node("a", "note", &[("title", t("old"))])]), orch());
    s.ok(branch("x", "main"), orch());
    let supersede = |v: &str, title: &str| {
        tx(vec![
            node(v, "note", &[("title", t(title))]),
            Stmt::Link {
                src: Target::Var(v.into()),
                kind: "supersedes".into(),
                dst: Target::Id(Nid(1)),
                pinned: None,
            },
        ])
    };
    s.ok(supersede("x", "lane"), orch_on("lane/x"));
    s.ok(supersede("y", "main"), orch());
    let r = s.run(merge("main", "lane/x"), orch());
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let key = "edge:#3:supersedes:#1";
    assert_eq!(
        data(&r).conflicts,
        vec![(key.to_string(), "SupersedeFork".to_string())]
    );
    s.refused(
        resolve(key, Take::Value(P::Int(1))),
        fresh_on("lane/x"),
        "usage",
    );
    let r = s.ok(resolve(key, Take::Theirs), fresh_on("lane/x"));
    assert!(r.commit.is_some());
    let st = state(&s, "lane/x");
    let superseders: Vec<Nid> = st
        .nodes
        .iter()
        .filter(|(_, x)| {
            x.out
                .keys()
                .any(|k| k.kind == "supersedes" && k.dst == Nid(1))
        })
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(
        superseders,
        vec![Nid(3)],
        "theirs keeps main's #3 edge and drops the lane's #2 edge"
    );
    assert!(st.nodes[&Nid(3)].conflicts.is_empty());
    ids_verify(&s);
}

/// [RULES/merge-table] AP-004, EP-003 and RS-008: `--policy delete-wins` keeps the existence conflict and selects the
/// tombstone, while the note's default `resurrect` keeps the retitled note live.
#[test]
fn a_delete_wins_override_keeps_the_note_conflict_and_selects_the_tombstone() {
    use crate::state::Side;

    let mut s = S::base();
    s.ok(tx(vec![node("n", "note", &[("title", t("old"))])]), orch());
    s.ok(branch("x", "main"), orch());
    s.ok(branch("y", "main"), orch());
    s.ok(delete(1), fresh_on("lane/x"));
    s.ok(tx(vec![set(1, &[("title", t("new"))])]), fresh_on("lane/y"));

    for (src, dst, deleting, modifying) in [
        ("lane/y", "lane/x", Side::Ours, Side::Theirs),
        ("lane/x", "lane/y", Side::Theirs, Side::Ours),
    ] {
        let mut default = S { st: s.st.clone() };
        let mut override_store = S { st: s.st.clone() };
        let default_reply = default.run(merge(src, dst), fresh_on(dst));
        let override_reply = override_store.run(merge_p(src, dst, "delete-wins"), fresh_on(dst));
        for reply in [&default_reply, &override_reply] {
            assert_eq!(reply.outcome, Outcome::Ok, "{:?}", reply.error);
            assert_eq!(
                data(reply).conflicts,
                [("#1.existence".into(), "DeleteVsModify".into())]
            );
        }

        let default_state = state(&default, dst);
        let default_note = &default_state.nodes[&Nid(1)];
        assert_eq!(
            (default_note.live(), default_note.text("title")),
            (true, Some("new"))
        );
        assert_eq!(default_note.conflicts.len(), 1);
        let default_conflict = &default_note.conflicts[&Aspect::Existence];
        assert_eq!(default_conflict.class, "DeleteVsModify");
        assert_eq!(default_conflict.prov, Some(modifying));

        let override_state = state(&override_store, dst);
        let override_note = &override_state.nodes[&Nid(1)];
        assert!(
            !override_note.live(),
            "delete-wins must land a tombstone ({src} into {dst})"
        );
        assert_eq!(override_note.conflicts.len(), 1);
        assert_eq!(
            override_note.conflicts[&Aspect::Existence],
            Conflict {
                prov: Some(deleting),
                ..default_conflict.clone()
            }
        );
    }
}

/// The history of [`a_merge_over_an_existence_value_both_sides_hold_lands_a_change_only_src_made`]: note #1 deleted on
/// `deleter` and retitled `new` on the other lane; `merge lane/y --into lane/x` lands `#1.existence DeleteVsModify`
/// (note EP-003 `resurrect`: provisional on the modifying side, so #1 is live with the title `new`), and `merge lane/x
/// --into lane/y` carries it (MR-004), so both lanes hold the value.
fn both_lanes_hold_a_resurrected_note(deleter: &str) -> S {
    let mut s = S::base();
    s.ok(tx(vec![node("n", "note", &[("title", t("old"))])]), orch());
    s.ok(branch("x", "main"), orch());
    s.ok(branch("y", "main"), orch());
    let modifier = if deleter == "lane/x" {
        "lane/y"
    } else {
        "lane/x"
    };
    s.ok(delete(1), fresh_on(deleter));
    s.ok(tx(vec![set(1, &[("title", t("new"))])]), fresh_on(modifier));
    for (src, dst) in [("lane/y", "lane/x"), ("lane/x", "lane/y")] {
        let r = s.run(merge(src, dst), fresh_on(dst));
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    }
    s
}

/// [RULES/merge-table] PR-007 ("All other keys follow") with [F12 §6.3]: when b, o and t hold the same `DeleteVsModify`
/// value on #1.existence, every side holds #1 in the value's provisional state, and a key only src changed since the
/// base lands (I25′). After [`both_lanes_hold_a_resurrected_note`], lane/y retitles #1 `newer` and `merge lane/y
/// --into lane/x`, one-sided (its base is tip(lane/x)), lands the title, whichever side the value's `prov` names: a
/// side of the first merge, not of this one (theirs when lane/x deleted #1, ours when lane/y did). Copying the side
/// `prov` names dropped the title in the second case, copying ours in both.
#[test]
fn a_merge_over_an_existence_value_both_sides_hold_lands_a_change_only_src_made() {
    use crate::state::Side;
    for (deleter, prov) in [("lane/x", Side::Theirs), ("lane/y", Side::Ours)] {
        let mut s = both_lanes_hold_a_resurrected_note(deleter);
        s.ok(
            tx(vec![set(1, &[("title", t("newer"))])]),
            fresh_on("lane/y"),
        );
        let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
        assert!(data(&r).conflicts.is_empty(), "{:?}", data(&r).conflicts);
        let st = state(&s, "lane/x");
        let x = &st.nodes[&Nid(1)];
        assert_eq!(
            (
                x.live(),
                x.text("title"),
                x.conflicts[&Aspect::Existence].prov
            ),
            (true, Some("newer"), Some(prov)),
            "{deleter} deleted #1"
        );
        states_verify(&s, 1).unwrap();
        ids_verify(&s);
    }
}

/// As [`a_merge_over_an_existence_value_both_sides_hold_lands_a_change_only_src_made`], with the change on dst: lane/x
/// retitles #1 `newer` after [`both_lanes_hold_a_resurrected_note`] (lane/x the deleter, so `prov` names theirs), and
/// `merge lane/y --into lane/x` keeps it, a key only dst changed since the base (I25′; PR-007).
#[test]
fn a_merge_over_an_existence_value_both_sides_hold_keeps_a_change_only_dst_made() {
    let mut s = both_lanes_hold_a_resurrected_note("lane/x");
    s.ok(
        tx(vec![set(1, &[("title", t("newer"))])]),
        fresh_on("lane/x"),
    );
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let st = state(&s, "lane/x");
    let x = &st.nodes[&Nid(1)];
    assert_eq!((x.live(), x.text("title")), (true, Some("newer")));
    states_verify(&s, 1).unwrap();
    ids_verify(&s);
}

/// `merge src --into dst --policy P`.
fn merge_p(src: &str, into: &str, policy: &str) -> Cmd {
    Cmd::Merge {
        src: src.into(),
        into: Some(into.into()),
        policy: Some(policy.into()),
        strict: None,
        base: None,
        message: String::new(),
    }
}

/// `sync` of a lane.
fn sync(lane: &str) -> Cmd {
    Cmd::Sync {
        lane: Some(lane.into()),
        check: false,
    }
}

/// [F12 §6.3] "The node's other keys" with MR-003, P live (W3D-SF-2 (b); the owner's ruling R-43 of 2026-10-13,
/// OI-1g): lane/x sets #1's priority while lane/y deletes it, and `merge lane/y --into lane/x --policy resurrect`
/// lands `#1.existence DeleteVsModify` provisional on the live side. main retitles #1, and `sync lane/x` takes
/// lane/x's value unchanged (MR-003: main left #1's existence key as the base holds it) and merges #1's other keys key
/// by key: main's one-sided retitle lands, lane/x's priority stays, and the value stays on #1, carried, so the sync
/// emits no new conflict.
#[test]
fn a_sync_keeps_a_carried_live_existence_value_and_lands_mains_one_sided_change() {
    let mut s = S::base();
    s.ok(tx(vec![task("k", "task k")]), orch());
    s.ok(branch("x", "main"), orch());
    s.ok(branch("y", "main"), orch());
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(0))])]),
        fresh_on("lane/x"),
    );
    s.ok(delete(1), fresh_on("lane/y"));
    let r = s.run(merge_p("lane/y", "lane/x", "resurrect"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let before = state(&s, "lane/x").nodes[&Nid(1)].clone();
    assert!(before.live(), "resurrect: P live");
    let c = before.conflicts[&Aspect::Existence].clone();
    s.ok(
        tx(vec![set(1, &[("title", t("main title"))])]),
        fresh_on("main"),
    );
    let r = s.run(sync("lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert!(
        data(&r).conflicts.is_empty(),
        "a carried value is no new conflict"
    );
    let st = state(&s, "lane/x");
    let x = &st.nodes[&Nid(1)];
    assert!(x.live());
    assert_eq!(
        x.text("title"),
        Some("main title"),
        "main's one-sided retitle lands"
    );
    assert_eq!(field(&s, "lane/x", 1, "priority"), prio("P0"));
    assert_eq!(
        x.conflicts.get(&Aspect::Existence),
        Some(&c),
        "the value is carried unchanged"
    );
    states_verify(&s, 1).unwrap();
    ids_verify(&s);
}

/// [F12 §6.3] "The node's other keys" with MR-003, P deleted: lane/x holds #1's `DeleteVsModify` provisional on the
/// deleting side (task's EP-001 `delete-wins`), so #1 is a tombstone there. main retitles #1 and adds a historical
/// out-edge (`cites` to note #2) and a structural one (`blocks` to #3). `sync lane/x` takes lane/x's value unchanged and
/// merges the tombstone key by key ([AR §3.4] I39′; PR-007): main's title and its historical edge land, the structural
/// edge, no key of a tombstone, does not, and the existence key keeps its conflict value.
#[test]
fn a_sync_keeps_a_carried_deleted_existence_value_and_merges_its_tombstone_key_by_key() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("k", "task k"),
            node("a", "note", &[("title", t("a"))]),
            task("b", "b"),
        ]),
        orch(),
    );
    s.ok(branch("x", "main"), orch());
    s.ok(branch("y", "main"), orch());
    s.ok(delete(1), fresh_on("lane/y"));
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(0))])]),
        fresh_on("lane/x"),
    );
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let before = state(&s, "lane/x").nodes[&Nid(1)].clone();
    assert!(!before.live(), "delete-wins: P deleted");
    let c = before.conflicts[&Aspect::Existence].clone();
    s.ok(
        tx(vec![
            set(1, &[("title", t("main title"))]),
            link(1, "cites", 2),
            link(1, "blocks", 3),
        ]),
        fresh_on("main"),
    );
    let r = s.run(sync("lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let st = state(&s, "lane/x");
    let x = &st.nodes[&Nid(1)];
    assert!(!x.live());
    assert_eq!(
        x.text("title"),
        Some("main title"),
        "the tombstone's title merges key by key"
    );
    let kinds: Vec<(&str, Nid)> = x.out.keys().map(|k| (k.kind.as_str(), k.dst)).collect();
    assert_eq!(kinds, vec![("cites", Nid(2))], "only the retained out-edge");
    assert_eq!(
        x.conflicts.get(&Aspect::Existence),
        Some(&c),
        "the value stays on the tombstone"
    );
    states_verify(&s, 1).unwrap();
    ids_verify(&s);
}

/// [F12 §6.3] "The node's other keys" over b ≈ o ≈ t: lane/x and lane/y hold the same `DeleteVsModify` value on #1
/// (lane/x deleted #1, lane/y set its priority, and the two lanes merged each other under `resurrect`); lane/x then
/// retitles #1 and lane/y sets its priority again. `merge lane/y --into lane/x` keeps the value and merges #1's other
/// keys key by key, so both one-sided changes land.
#[test]
fn a_merge_over_an_existence_value_both_sides_hold_lands_both_sides_changes() {
    let mut s = S::base();
    s.ok(tx(vec![task("k", "task k")]), orch());
    s.ok(branch("x", "main"), orch());
    s.ok(branch("y", "main"), orch());
    s.ok(delete(1), fresh_on("lane/x"));
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(0))])]),
        fresh_on("lane/y"),
    );
    for (src, dst) in [("lane/y", "lane/x"), ("lane/x", "lane/y")] {
        let r = s.run(merge_p(src, dst, "resurrect"), fresh_on(dst));
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    }
    let c = state(&s, "lane/x").nodes[&Nid(1)].conflicts[&Aspect::Existence].clone();
    s.ok(
        tx(vec![set(1, &[("title", t("x title"))])]),
        fresh_on("lane/x"),
    );
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(3))])]),
        fresh_on("lane/y"),
    );
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let st = state(&s, "lane/x");
    let x = &st.nodes[&Nid(1)];
    assert_eq!((x.live(), x.text("title")), (true, Some("x title")));
    assert_eq!(
        field(&s, "lane/x", 1, "priority"),
        prio("P3"),
        "theirs' one-sided change lands"
    );
    assert_eq!(x.conflicts.get(&Aspect::Existence), Some(&c));
    states_verify(&s, 1).unwrap();
    ids_verify(&s);
}

/// RS-015's case outside the one-live case ([F12 §5.4]; [F12 §6.3]; RS-010's last two sentences): lane/x and lane/y
/// each hold their own `DeleteVsModify` on #1, provisional on the live side under `resurrect` (lane/x set #1's
/// priority, lane/y retitled it). `merge lane/y --into lane/x` makes a new `DeleteVsModify` over two live flat sides
/// (MR-005), provisional on `ours`, which fixes none of #1's other keys: they merge key by key, so #1 holds lane/x's
/// priority and lane/y's title.
#[test]
fn a_new_delete_versus_modify_over_two_live_provisional_sides_merges_key_by_key() {
    use crate::state::Side;
    let mut s = S::base();
    s.ok(tx(vec![task("k", "task k")]), orch());
    for l in ["x", "y", "z", "w"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(0))])]),
        fresh_on("lane/x"),
    );
    s.ok(delete(1), fresh_on("lane/z"));
    s.ok(
        tx(vec![set(1, &[("title", t("y title"))])]),
        fresh_on("lane/y"),
    );
    s.ok(delete(1), fresh_on("lane/w"));
    for (src, dst) in [("lane/z", "lane/x"), ("lane/w", "lane/y")] {
        let r = s.run(merge_p(src, dst, "resurrect"), fresh_on(dst));
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
        assert!(state(&s, dst).nodes[&Nid(1)].live());
    }
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(
        data(&r).conflicts,
        vec![("#1.existence".to_string(), "DeleteVsModify".to_string())]
    );
    let st = state(&s, "lane/x");
    let x = &st.nodes[&Nid(1)];
    let c = &x.conflicts[&Aspect::Existence];
    assert_eq!(c.prov, Some(Side::Ours));
    assert!(
        matches!(c.ours, Some(KVal::Live(_))) && matches!(c.theirs, Some(KVal::Live(_))),
        "two live flat sides"
    );
    assert!(x.live());
    assert_eq!(
        x.text("title"),
        Some("y title"),
        "theirs' one-sided retitle lands"
    );
    assert_eq!(field(&s, "lane/x", 1, "priority"), prio("P0"));
    states_verify(&s, 1).unwrap();
    ids_verify(&s);
}

/// [RULES/merge-table] PR-007 and AP-002 with [F12 §6.3]: an automatic side's existence value over two live flat sides
/// fixes none of the node's other keys. lane/x and lane/y each hold their own `DeleteVsModify` on #1, provisional on
/// the live side under `resurrect` (lane/x set #1's priority, lane/y retitled it); lane/x then sets
/// `merge.policy.task = ours`. `merge lane/y --into lane/x` (MR-005 over a plain live base) takes lane/x's value
/// unchanged and merges #1's other keys key by key: lane/y's one-sided retitle lands, lane/x's priority stays, and the
/// merge makes no conflict value.
#[test]
fn an_automatic_ours_over_two_live_existence_values_lands_a_change_only_src_made() {
    let mut s = S::base();
    s.ok(tx(vec![task("k", "task k")]), orch());
    for l in ["x", "y", "z", "w"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(0))])]),
        fresh_on("lane/x"),
    );
    s.ok(delete(1), fresh_on("lane/z"));
    s.ok(
        tx(vec![set(1, &[("title", t("y title"))])]),
        fresh_on("lane/y"),
    );
    s.ok(delete(1), fresh_on("lane/w"));
    for (src, dst) in [("lane/z", "lane/x"), ("lane/w", "lane/y")] {
        let r = s.run(merge_p(src, dst, "resurrect"), fresh_on(dst));
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
        assert!(state(&s, dst).nodes[&Nid(1)].live());
    }
    let cx = state(&s, "lane/x").nodes[&Nid(1)].conflicts[&Aspect::Existence].clone();
    let cy = state(&s, "lane/y").nodes[&Nid(1)].conflicts[&Aspect::Existence].clone();
    assert_ne!(cx, cy);
    s.ok(
        policy_cmd("merge.policy.task", Some("ours")),
        fresh_on("lane/x"),
    );
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let lca = &data(&r).lca;
    assert_eq!(lca.len(), 1);
    let b = s.st.dag.state_at(Some(lca[0]), &s.st.alloc);
    assert!(b.nodes[&Nid(1)].live() && b.nodes[&Nid(1)].conflicts.is_empty());
    let st = state(&s, "lane/x");
    let x = &st.nodes[&Nid(1)];
    assert!(x.live());
    assert_eq!(
        x.text("title"),
        Some("y title"),
        "theirs' one-sided retitle lands"
    );
    assert_eq!(field(&s, "lane/x", 1, "priority"), prio("P0"));
    assert_eq!(
        x.conflicts.get(&Aspect::Existence),
        Some(&cx),
        "ours' value, unchanged"
    );
    assert!(data(&r).conflicts.is_empty(), "{:?}", data(&r).conflicts);
    states_verify(&s, 1).unwrap();
    ids_verify(&s);
}

/// As [`an_automatic_ours_over_two_live_existence_values_lands_a_change_only_src_made`] under
/// `merge.policy.task = theirs`, with the change on dst: lane/x moves #1 under task #2 before its own `resurrect`
/// merge. `merge lane/y --into lane/x` takes lane/y's value and merges #1's other keys key by key ([RULES/merge-table]
/// PR-007, AP-003; [F12 §6.3]): the move only lane/x made stays (RS-007), lane/y's retitle and lane/x's priority land,
/// and the value, new to lane/x, is reported as the one conflict landed (PR-011).
#[test]
fn an_automatic_theirs_over_two_live_existence_values_keeps_a_move_only_dst_made() {
    let mut s = S::base();
    s.ok(tx(vec![task("k", "task k"), task("m", "task m")]), orch());
    for l in ["x", "y", "z", "w"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(0))])]),
        fresh_on("lane/x"),
    );
    s.ok(mv(1, Some(2)), fresh_on("lane/x"));
    s.ok(delete(1), fresh_on("lane/z"));
    s.ok(
        tx(vec![set(1, &[("title", t("y title"))])]),
        fresh_on("lane/y"),
    );
    s.ok(delete(1), fresh_on("lane/w"));
    for (src, dst) in [("lane/z", "lane/x"), ("lane/w", "lane/y")] {
        let r = s.run(merge_p(src, dst, "resurrect"), fresh_on(dst));
        assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
        assert!(state(&s, dst).nodes[&Nid(1)].live());
    }
    let cx = state(&s, "lane/x").nodes[&Nid(1)].conflicts[&Aspect::Existence].clone();
    let cy = state(&s, "lane/y").nodes[&Nid(1)].conflicts[&Aspect::Existence].clone();
    assert_ne!(cx, cy);
    s.ok(
        policy_cmd("merge.policy.task", Some("theirs")),
        fresh_on("lane/x"),
    );
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let lca = &data(&r).lca;
    assert_eq!(lca.len(), 1);
    let b = s.st.dag.state_at(Some(lca[0]), &s.st.alloc);
    let b1 = &b.nodes[&Nid(1)];
    assert!(b1.live() && b1.conflicts.is_empty() && b1.parent.is_none());
    let st = state(&s, "lane/x");
    let x = &st.nodes[&Nid(1)];
    assert_eq!(x.parent, Some(Nid(2)), "the move only dst made stays");
    assert!(x.live());
    assert_eq!(x.text("title"), Some("y title"));
    assert_eq!(field(&s, "lane/x", 1, "priority"), prio("P0"));
    assert_eq!(
        x.conflicts.get(&Aspect::Existence),
        Some(&cy),
        "theirs' value, unchanged"
    );
    assert_eq!(
        data(&r).conflicts,
        vec![("#1.existence".to_string(), "DeleteVsModify".to_string())]
    );
    states_verify(&s, 1).unwrap();
    ids_verify(&s);
}

/// [RULES/merge-table] PR-007 and AP-002 with [F12 §6.3] and [AR §3.4] I39′: an automatic side's existence value over
/// two deleted flat sides fixes none of the node's other keys, and the tombstone merges key by key. lane/x holds #1's
/// `DeleteVsModify` provisional on the deleting side (task's EP-001 `delete-wins`), a tombstone. main retitles #1, adds
/// a historical out-edge (`cites` to note #2) and then deletes #1; lane/x sets `merge.policy.task = ours`. `sync
/// lane/x` (MR-005) takes lane/x's value unchanged and merges the tombstone: main's title and its retained edge land.
#[test]
fn an_automatic_ours_over_two_deleted_flat_sides_merges_the_tombstone_key_by_key() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("k", "task k"),
            node("a", "note", &[("title", t("a"))]),
            task("b", "b"),
        ]),
        orch(),
    );
    s.ok(branch("x", "main"), orch());
    s.ok(branch("y", "main"), orch());
    s.ok(delete(1), fresh_on("lane/y"));
    s.ok(
        tx(vec![set(1, &[("priority", P::Int(0))])]),
        fresh_on("lane/x"),
    );
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let before = state(&s, "lane/x").nodes[&Nid(1)].clone();
    assert!(!before.live(), "delete-wins: P deleted");
    let cx = before.conflicts[&Aspect::Existence].clone();
    s.ok(
        tx(vec![
            set(1, &[("title", t("main title"))]),
            link(1, "cites", 2),
        ]),
        fresh_on("main"),
    );
    s.ok(delete(1), fresh_on("main"));
    let main1 = state(&s, "main").nodes[&Nid(1)].clone();
    assert!(!main1.live() && main1.conflicts.is_empty());
    s.ok(
        policy_cmd("merge.policy.task", Some("ours")),
        fresh_on("lane/x"),
    );
    let r = s.run(sync("lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    let lca = &data(&r).lca;
    assert_eq!(lca.len(), 1);
    let b = s.st.dag.state_at(Some(lca[0]), &s.st.alloc);
    assert!(b.nodes[&Nid(1)].live() && b.nodes[&Nid(1)].conflicts.is_empty());
    let st = state(&s, "lane/x");
    let x = &st.nodes[&Nid(1)];
    assert!(!x.live());
    assert_eq!(
        x.text("title"),
        Some("main title"),
        "the tombstone's title merges key by key"
    );
    let kinds: Vec<(&str, Nid)> = x.out.keys().map(|k| (k.kind.as_str(), k.dst)).collect();
    assert_eq!(kinds, vec![("cites", Nid(2))], "main's retained out-edge");
    assert_eq!(
        x.conflicts.get(&Aspect::Existence),
        Some(&cx),
        "ours' value, unchanged"
    );
    assert!(data(&r).conflicts.is_empty(), "{:?}", data(&r).conflicts);
    states_verify(&s, 1).unwrap();
    ids_verify(&s);
}

/// [F12 §6.5] (W3D-SF-3): a value a merge carried unchanged from a side restores from M, the merge that made it. lane/x
/// puts #3 under #2 while lane/y deletes it, and `merge lane/y --into lane/x` makes `#3.existence DeleteVsModify`
/// (task's EP-001 `delete-wins`: #3 a tombstone). `merge lane/x --into lane/z` carries the value unchanged (MR-004). On
/// each lane, `resolve #3.existence --take ours` restores #3's hierarchy key from the state of M's first parent, where
/// lane/x put #3 under #2: the walk from lane/z's tip passes to its merge's second parent, which holds the value.
#[test]
fn a_carried_conflict_restores_from_the_merge_that_made_it() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("p1", "p1"),
            task("p2", "p2"),
            child("k", "k", Target::Var("p1".into())),
        ]),
        orch(),
    );
    for l in ["x", "y", "z"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(mv(3, Some(2)), fresh_on("lane/x"));
    s.ok(delete(3), fresh_on("lane/y"));
    let r = s.run(merge("lane/y", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(
        data(&r).conflicts,
        vec![("#3.existence".to_string(), "DeleteVsModify".to_string())]
    );
    let r = s.run(merge("lane/x", "lane/z"), fresh_on("lane/z"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    for l in ["lane/x", "lane/z"] {
        let st = state(&s, l);
        let x = &st.nodes[&Nid(3)];
        assert!(
            !x.live() && x.conflicts.contains_key(&Aspect::Existence),
            "{l}"
        );
    }
    s.ok(resolve("#3.existence", Take::Ours), fresh_on("lane/x"));
    s.ok(resolve("#3.existence", Take::Ours), fresh_on("lane/z"));
    for l in ["lane/x", "lane/z"] {
        let st = state(&s, l);
        let x = &st.nodes[&Nid(3)];
        assert!(x.live() && x.conflicts.is_empty(), "{l}");
        assert_eq!(x.parent, Some(Nid(2)), "{l}: the hierarchy of ours at M");
    }
    ids_verify(&s);
}

/// [F12 §6.5] (W3D-SF-3): the walk to M takes the first parent when both parents hold the value. lane/x puts #3 under
/// #2, lane/w moves it to the root, and lane/y deletes it; `merge lane/y` into lane/x and into lane/w makes two equal
/// `#3.existence DeleteVsModify` values, by two merges whose first parents differ in #3's hierarchy key. `merge lane/w
/// --into lane/x` lands with both parents holding the value, so `resolve #3.existence --take ours` on lane/x walks to
/// lane/x's merge and puts #3 under #2; on lane/w the same resolve puts #3 at the root, its merge's first parent.
#[test]
fn a_carried_conflict_held_by_both_parents_walks_the_first() {
    let mut s = S::base();
    s.ok(
        tx(vec![
            task("p1", "p1"),
            task("p2", "p2"),
            child("k", "k", Target::Var("p1".into())),
        ]),
        orch(),
    );
    for l in ["x", "y", "w"] {
        s.ok(branch(l, "main"), orch());
    }
    s.ok(mv(3, Some(2)), fresh_on("lane/x"));
    s.ok(mv(3, None), fresh_on("lane/w"));
    s.ok(delete(3), fresh_on("lane/y"));
    for dst in ["lane/x", "lane/w"] {
        let r = s.run(merge("lane/y", dst), fresh_on(dst));
        assert_eq!(r.outcome, Outcome::Ok, "{dst}: {:?}", r.error);
        assert_eq!(
            data(&r).conflicts,
            vec![("#3.existence".to_string(), "DeleteVsModify".to_string())],
            "{dst}"
        );
    }
    let cx = state(&s, "lane/x").nodes[&Nid(3)].conflicts[&Aspect::Existence].clone();
    let cw = state(&s, "lane/w").nodes[&Nid(3)].conflicts[&Aspect::Existence].clone();
    assert_eq!(cx, cw, "two equal conflict values, one on each parent");
    let r = s.run(merge("lane/w", "lane/x"), fresh_on("lane/x"));
    assert_eq!(r.outcome, Outcome::Ok, "{:?}", r.error);
    assert_eq!(
        state(&s, "lane/x").nodes[&Nid(3)]
            .conflicts
            .get(&Aspect::Existence),
        Some(&cx),
        "the merge carries the value both parents hold"
    );
    s.ok(resolve("#3.existence", Take::Ours), fresh_on("lane/x"));
    s.ok(resolve("#3.existence", Take::Ours), fresh_on("lane/w"));
    for (l, under) in [("lane/x", Some(Nid(2))), ("lane/w", None)] {
        let st = state(&s, l);
        let x = &st.nodes[&Nid(3)];
        assert!(x.live() && x.conflicts.is_empty(), "{l}");
        assert_eq!(x.parent, under, "{l}: the hierarchy of ours at M");
    }
    ids_verify(&s);
}

/// [RULES/delete-policy-matrix] UD-001 (R-52, u06p F-1): a revert of a delete brings the hierarchy key back by its own
/// `Move` ([F06 §7.10]), which V05 checks ([F13] V05). #1 to #12 form a chain, #12 at depth 11 (a root at depth 0);
/// #14 is a child of the root #13. #14 is deleted, then #13 moves under #12, to depth 12, the bound. A revert of the
/// delete puts #14 back under #13, at depth 13, so it stages `DepthExceeded` on `#14.parent` ([F12 §7.9]).
#[test]
fn a_revert_of_a_delete_under_a_parent_moved_to_depth_12_stages_depth_exceeded() {
    let mut s = S::base();
    let mut stmts = vec![task("a1", "a1")];
    for i in 2..=12u32 {
        stmts.push(child(
            &format!("a{i}"),
            &format!("a{i}"),
            Target::Var(format!("a{}", i - 1)),
        ));
    }
    stmts.push(task("p", "p"));
    stmts.push(child("c", "c", Target::Var("p".into())));
    s.ok(tx(stmts), orch());
    assert_eq!(state(&s, "main").nodes[&Nid(14)].parent, Some(Nid(13)));
    let d = s.ok(delete(14), orch()).commit.expect("a commit");
    s.ok(mv(13, Some(12)), orch());
    let r = s.run(
        Cmd::Revert {
            commit: format!("s{d}"),
            onto: Some("main".into()),
            mainline: None,
            message: String::new(),
        },
        orch(),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{:?}", r.error);
    assert_eq!(violations(data(&r)), vec![("#14.parent", "DepthExceeded")]);
    ids_verify(&s);
}
#[test]
fn i8_reopen_history_carries_recorded_effects_without_new_ancestors() {
    let mut s = S::base();
    let close = |id| set(id, &[("done", P::Bool(true))]);
    let move_child = || Stmt::Move {
        target: Target::Id(Nid(2)),
        under: Some(Target::Id(Nid(3))),
        position: Some(Position::Last),
    };
    s.ok(
        tx(vec![
            task("p", "Former parent"),
            child("c", "Child", Target::Var("p".into())),
            task("q", "New parent"),
        ]),
        fresh_on("main"),
    );
    s.ok(tx(vec![close(2), close(1), close(3)]), fresh_on("main"));
    let base = tip(&s, "main");
    for lane in ["lane/event", "lane/pick"] {
        s.ok(branch(lane, "main"), fresh_on("main"));
    }
    let event = s.ok(
        tx(vec![Stmt::Reopen {
            target: Target::Id(Nid(2)),
            reason: "Reopen the original child".into(),
        }]),
        fresh_on("lane/event"),
    );
    let event_seq = event.commit.unwrap();

    let assert_recorded = |st: &crate::state::State, parent| {
        let count = |n| st.kstate(&Key::Node(Nid(n), Aspect::Counter("reopen_count".into())));
        for n in [1, 2] {
            let node = &st.nodes[&Nid(n)];
            assert_eq!(
                (node.status.as_str(), node.resolution.as_str()),
                ("reopened", "none")
            );
            assert_eq!(
                count(n),
                KState::Plain(Some(KVal::Value(Value::Counter(1))))
            );
        }
        let q = &st.nodes[&Nid(3)];
        assert_eq!(
            (q.status.as_str(), q.resolution.as_str()),
            ("done", "completed")
        );
        assert_eq!(count(3), KState::ABSENT);
        assert_eq!(st.nodes[&Nid(2)].parent, Some(parent));
    };
    assert_recorded(&s.st.dag.state_at(Some(event_seq), &s.st.alloc), Nid(1));
    for dst in ["main", "lane/pick"] {
        s.ok(tx(vec![move_child()]), fresh_on(dst));
        let applied = if dst == "main" {
            s.ok(ordinary_merge("lane/event", dst), fresh_on(dst))
        } else {
            s.ok(
                Cmd::CherryPick {
                    commit: format!("s{event_seq}"),
                    onto: Some(dst.into()),
                    message: String::new(),
                },
                fresh_on(dst),
            )
        };
        assert_recorded(&state(&s, dst), Nid(3));
        assert_recorded(&s.st.dag.state_at(applied.commit, &s.st.alloc), Nid(3));
        assert!(applied.markers.iter().all(|m| m.id != Nid(3)));
        assert!(
            !applied
                .diff
                .keys()
                .any(|k| matches!(k, Key::Node(Nid(3), Aspect::Status | Aspect::Counter(_))))
        );
    }
    let before = s.st.dag.state_at(base, &s.st.alloc);
    assert_eq!(before.nodes[&Nid(1)].status, "done");
    assert_eq!(before.nodes[&Nid(2)].parent, Some(Nid(1)));

    // Only the implicitly reopened parent closes later.
    if state(&s, "lane/event").nodes[&Nid(2)].parent != Some(Nid(3)) {
        s.ok(tx(vec![move_child()]), fresh_on("lane/event"));
    }
    let parent_close = s
        .ok(tx(vec![close(1)]), fresh_on("lane/event"))
        .commit
        .unwrap();
    let runtime = s.st.runtime();
    let feed = s.st.feed.rows.clone();
    let e = s
        .refused(
            Cmd::Revert {
                commit: format!("s{event_seq}"),
                onto: Some("lane/event".into()),
                mainline: None,
                message: String::new(),
            },
            fresh_on("lane/event"),
            "revert_refused",
        )
        .error
        .unwrap();
    assert_eq!(e.get_str("case"), Some("dependents"));
    assert_eq!(
        e.get("dependents"),
        Some(&crate::err::Kv::List(vec![crate::err::Kv::Commit(
            parent_close
        )]))
    );
    assert_eq!(s.st.runtime(), runtime);
    assert_eq!(s.st.feed.rows, feed);
    ids_verify(&s);
}

/// F13 I33′: exercise the independent Plan-mask fixture through ordinary Store commands.
#[test]
fn i33p_plan_mask_independent_fixture() {
    i33p_fixture::replay();
}

mod i33p_fixture {
    use super::*;
    use crate::api::Store;
    use crate::dag::{Commit, RefKind};
    use crate::derived::{Index, precedence_edges};
    use crate::err::Kv;
    use crate::state::{EdgeKey, Node, State};
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::path::Path;

    const PLAN: &str = "plan/mask";
    const MASK_WORK: &str = "lane/mask-work";
    const GRAPH_WORK: &str = "lane/graph-control";
    const ROWS: [&str; 23] = [
        "i33-plan-mask-v1",
        "base",
        "status",
        "work-status",
        "claim",
        "work-claim",
        "combined",
        "resolution-plan",
        "resolution-work",
        "work",
        "assignee",
        "work-assignee",
        "graph",
        "graph",
        "graph",
        "cycle-root",
        "cycle",
        "self",
        "bad-gates",
        "source",
        "stage",
        "destination",
        "clean-merge",
    ];

    fn input() -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/canonical/i33-plan-mask-v1.cases");
        let file = File::open(&path).unwrap_or_else(|err| {
            if err.kind() == ErrorKind::NotFound {
                panic!("I33P_INPUT_ABSENT: pinned independent fixture");
            }
            panic!("I33′ open {}: {err}", path.display())
        });
        let mut bytes = Vec::new();
        file.take(1537)
            .read_to_end(&mut bytes)
            .expect("I33′ fixture read");
        assert!(bytes.len() <= 1536, "I33′ fixture exceeds 1536 bytes");
        String::from_utf8(bytes).expect("I33′ fixture UTF-8")
    }

    fn records(text: &str) -> [&str; 23] {
        assert!(text.ends_with('\n'), "I33′ fixture final LF");
        let mut lines = text.split_terminator('\n');
        assert_eq!(lines.next(), Some(ROWS[0]), "I33′ fixture version");
        let mut payloads = [""; 23];
        for (index, label) in ROWS.into_iter().enumerate().skip(1) {
            let line = lines
                .next()
                .unwrap_or_else(|| panic!("I33′ missing {label}"));
            assert!(line.len() <= 128, "I33′ {label}: row exceeds 128 bytes");
            let ascii = if label == "cycle" {
                line.strip_suffix(" (I5′)")
                    .expect("I33′ cycle prime suffix")
            } else {
                line
            };
            assert!(
                ascii.bytes().all(|c| c.is_ascii_graphic() || c == b' ')
                    && !line.starts_with(' ')
                    && !line.ends_with(' ')
                    && !line.contains("  "),
                "I33′ {label}: invalid row bytes"
            );
            let (found, payload) = line.split_once(' ').expect("I33′ label and payload");
            assert_eq!(found, label, "I33′ row {}", index + 1);
            payloads[index] = payload;
        }
        assert!(lines.next().is_none(), "I33′ unexpected trailing record");
        payloads
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Role {
        Task,
        Parent,
        Verdict,
    }

    impl Role {
        fn parse(word: &str) -> Self {
            match word {
                "T" => Self::Task,
                "P" => Self::Parent,
                "V" => Self::Verdict,
                _ => panic!("I33′ invalid role {word}"),
            }
        }

        fn id(self, ids: [Nid; 3]) -> Nid {
            ids[self as usize]
        }
    }

    fn words<const N: usize>(row: &str) -> [&str; N] {
        row.split(' ')
            .collect::<Vec<_>>()
            .try_into()
            .unwrap_or_else(|_| panic!("I33′ expected {N} tokens in {row}"))
    }

    fn number<T: std::str::FromStr>(word: &str) -> T {
        assert!(
            !word.is_empty()
                && word.bytes().all(|c| c.is_ascii_digit())
                && (word == "0" || !word.starts_with('0')),
            "I33′ invalid decimal {word}"
        );
        word.parse()
            .unwrap_or_else(|_| panic!("I33′ decimal out of range {word}"))
    }

    fn name(word: &str) -> &str {
        assert!(
            (1..=12).contains(&word.len()) && word.bytes().all(|c| c.is_ascii_lowercase()),
            "I33′ invalid person name {word}"
        );
        word
    }

    fn status_pair<'a>(status: &'a str, resolution: &'a str) -> (&'a str, &'a str) {
        assert!(matches!(
            status,
            "open" | "in_progress" | "done" | "cancelled"
        ));
        assert!(matches!(resolution, "none" | "completed" | "wontdo"));
        (status, resolution)
    }

    fn take_word<'a>(rest: &mut &'a str) -> &'a str {
        let (word, remaining) = rest.split_once(' ').expect("I33′ missing row field");
        *rest = remaining;
        word
    }

    struct ExpectedRefusal<'a> {
        code: &'a str,
        exit: u8,
        keys: Vec<(String, Kv)>,
        detail: &'a str,
    }

    fn refusal<'a, const N: usize>(
        label: &str,
        mut rest: &'a str,
    ) -> (ExpectedRefusal<'a>, [&'a str; N]) {
        let code = take_word(&mut rest);
        assert!(
            code.len() == 4
                && code.starts_with('E')
                && code.as_bytes()[1..].iter().all(u8::is_ascii_digit),
            "I33′ {label}: bad error code"
        );
        let exit = number(take_word(&mut rest));
        let metadata = take_word(&mut rest);
        let keys = if metadata == "-" {
            Vec::new()
        } else {
            let written = match take_word(&mut rest) {
                "true" => true,
                "false" => false,
                _ => panic!("I33′ {label}: invalid written flag"),
            };
            vec![
                ("statement".into(), Kv::Int(number(metadata))),
                ("written".into(), Kv::Bool(written)),
            ]
        };
        let fields = std::array::from_fn(|_| take_word(&mut rest));
        let slots: Vec<_> = rest
            .split(' ')
            .enumerate()
            .filter(|(_, word)| word.contains('@'))
            .collect();
        let allowed: &[(usize, &str)] = match label {
            "cycle" => &[(1, "@P@"), (3, "@T@")],
            "self" => &[(0, "@T@")],
            "bad-gates" => &[(5, "\x60@P@\x60"), (7, "\x60@T@\x60")],
            _ => &[],
        };
        assert_eq!(slots, allowed, "I33′ {label}: invalid node slots");
        (
            ExpectedRefusal {
                code,
                exit,
                keys,
                detail: rest,
            },
            fields,
        )
    }

    fn graph_edge([relation, source, destination]: [&str; 3]) -> (Role, Role, &str) {
        assert!(matches!(relation, "parent" | "blocks" | "gates"));
        (Role::parse(source), Role::parse(destination), relation)
    }

    fn bind((src, dst, kind): (Role, Role, &str), ids: [Nid; 3]) -> (Nid, Nid, &str) {
        (src.id(ids), dst.id(ids), kind)
    }

    fn outcome(word: &str) -> Outcome {
        match word {
            "staged" => Outcome::Staged,
            "landed" => Outcome::Ok,
            _ => panic!("I33′ invalid merge outcome {word}"),
        }
    }

    fn fork(s: &mut S, name: &str, from: &str, kind: RefKind) {
        let base = tip(s, from).expect("I33′ fork source tip");
        let before = s.st.commit_seq;
        let reply = s.run(branch(name, from), fresh_on(from));
        assert_eq!(
            (reply.outcome, reply.exit, &reply.error),
            (Outcome::Ok, 0, &None)
        );
        let Data::BranchCreate(created, id, actual_kind, Some(fork)) = reply.data else {
            panic!("I33′ {name}: unexpected fork reply {reply:?}");
        };
        assert_eq!((created.as_str(), actual_kind, fork), (name, kind, base));
        let stored = s.st.dag.live(name).expect("I33′ live fork");
        assert_ne!(stored.id, s.st.dag.live(from).unwrap().id);
        assert_eq!(
            (stored.id, stored.kind, stored.fork, stored.tip),
            (id, kind, Some(base), Some(base))
        );
        assert_eq!(s.st.commit_seq, before, "I33′ {name}: fork commit sequence");
    }

    fn committed<'a>(
        s: &'a S,
        reply: &Reply,
        lane: &str,
        before: u64,
        parents: &[u64],
    ) -> &'a Commit {
        let seq = reply
            .commit
            .unwrap_or_else(|| panic!("I33′ {lane}: missing commit {reply:?}"));
        let commit = &s.st.dag.commits[&seq];
        let reference = s.st.dag.live(lane).unwrap();
        assert_eq!(
            (reply.rev_new, reference.tip, commit.ref_id),
            (Some(seq), Some(seq), reference.id)
        );
        assert_eq!(
            (seq, s.st.commit_seq, commit.parents.as_slice()),
            (before + 1, seq, parents)
        );
        commit
    }

    fn write(s: &mut S, operation: Cmd, ctx: Ctx, lane: &str) -> Reply {
        let before = s.st.commit_seq;
        let parent = tip(s, lane);
        let reply = s.run(operation, ctx);
        assert_eq!(
            (reply.outcome, reply.exit, &reply.error),
            (Outcome::Ok, 0, &None),
            "I33′ {lane}: {reply:?}"
        );
        committed(s, &reply, lane, before, parent.as_slice());
        reply
    }

    fn preserved(s: &S, before: &Store, changed_ref: Option<&str>, row: &str) {
        for reference in before.dag.live_refs() {
            if Some(reference.name.as_str()) != changed_ref {
                assert_eq!(
                    s.st.dag.live(&reference.name),
                    Some(reference),
                    "I33′ {row}: live ref {}",
                    reference.name
                );
                assert_eq!(
                    state(s, &reference.name),
                    before.dag.state_at(reference.tip, &before.alloc),
                    "I33′ {row}: stored state {}",
                    reference.name
                );
                assert_eq!(
                    s.st.snapshot(&reference.name, tip(s, &reference.name)),
                    before.snapshot(&reference.name, reference.tip),
                    "I33′ {row}: native versioned snapshot {}",
                    reference.name
                );
            }
        }
        assert!(
            before
                .dag
                .commits
                .iter()
                .all(|(seq, commit)| s.st.dag.commits.get(seq) == Some(commit)),
            "I33′ {row}: original commits"
        );
    }

    fn refuse(
        s: &mut S,
        operation: Cmd,
        ctx: Ctx,
        expected: &ExpectedRefusal<'_>,
        ids: [Nid; 3],
        row: &str,
    ) {
        let before = s.st.clone();
        let reply = s.run(operation, ctx);
        assert_eq!(
            (reply.outcome, reply.exit),
            (Outcome::Refused, expected.exit),
            "I33′ {row}: {reply:?}"
        );
        let error = reply.error.as_ref().expect("I33′ native refusal");
        assert_eq!(
            (error.code.as_str(), error.exit, &error.keys),
            (expected.code, expected.exit, &expected.keys),
            "I33′ {row}: error envelope"
        );
        let detail = expected
            .detail
            .replace("@T@", &ids[0].to_string())
            .replace("@P@", &ids[1].to_string());
        assert_eq!(error.detail, detail, "I33′ {row}: detail");
        assert!(
            error.more.is_none()
                && reply.branch.is_none()
                && reply.rev.is_none()
                && reply.key.is_none()
                && reply.lease.is_none(),
            "I33′ {row}: unexpected refusal identity or extra diagnostic: {reply:?}"
        );
        assert_eq!(
            (reply.commit, reply.rev_new, &reply.data),
            (None, None, &Data::None),
            "I33′ {row}: no committed output"
        );
        assert!(
            reply.statements.is_empty()
                && reply.diff.is_empty()
                && reply.yields.is_empty()
                && reply.markers.is_empty()
                && reply.ready.is_empty()
                && reply.other.is_empty()
                && reply.warnings.is_empty()
                && reply.hints.is_empty()
                && reply.targets.is_none(),
            "I33′ {row}: unexpected reply payload"
        );
        assert_eq!(
            s.st.runtime(),
            before.runtime(),
            "I33′ {row}: runtime/fork/lease effects"
        );
        assert_eq!(s.st.leases, before.leases, "I33′ {row}: lease table");
        assert_eq!(
            s.st.dag.commits, before.dag.commits,
            "I33′ {row}: commit inventory"
        );
        assert_eq!(
            s.st.feed.rows, before.feed.rows,
            "I33′ {row}: committed feed"
        );
        preserved(s, &before, None, row);
        println!(
            "I33′ {row}: {} / {} / {}",
            error.code, error.exit, error.detail
        );
    }

    fn live(st: &State, id: Nid) -> &Node {
        st.live(id)
            .unwrap_or_else(|| panic!("I33′ {id}: missing live node"))
    }

    fn observe_status(node: &Node, pair: (&str, &str), row: &str) {
        assert_eq!(
            (node.status.as_str(), node.resolution.as_str()),
            pair,
            "I33′ {row}: stored status/resolution"
        );
    }

    fn observe_assignee(node: &Node, assignee: &str, row: &str) {
        assert_eq!(
            node.fields.get("assignee"),
            Some(&Value::Text(assignee.into())),
            "I33′ {row}: stored assignee"
        );
    }

    fn edge(dst: Nid, kind: &str) -> Aspect {
        Aspect::Edge(EdgeKey {
            kind: kind.into(),
            dst,
            disc: None,
        })
    }

    fn graph(st: &State, expected: &[(Nid, Nid, &str)], row: &str) {
        let mut actual = precedence_edges(&Index::new(st));
        actual.sort_unstable();
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        assert_eq!(actual, expected, "I33′ {row}: complete precedence graph");
        for (src, dst, kind) in expected {
            let from = live(st, src);
            live(st, dst);
            if kind == "parent" {
                assert_eq!(from.parent, Some(dst), "I33′ {row}: stored parent");
            } else {
                let key = EdgeKey {
                    kind: kind.into(),
                    dst,
                    disc: None,
                };
                let props = &from.out[&key];
                assert!(
                    !props.flagged && props.pinned.is_none() && props.anchor.is_none(),
                    "I33′ {row}: stored ordinary {kind}"
                );
            }
        }
    }

    fn keys(commit: &Commit, expected: &[Key], row: &str) {
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        assert_eq!(
            commit.changeset.keys().collect::<Vec<_>>(),
            expected.iter().collect::<Vec<_>>(),
            "I33′ {row}: typed changeset keys"
        );
    }

    fn claim(target: Nid) -> Cmd {
        Cmd::Claim {
            ids: vec![Target::Id(target)],
            next: false,
            scope: None,
            role: Some("developer".into()),
            agent: None,
            ttl: None,
            start: false,
            run: None,
            session: false,
        }
    }

    fn claim_ctx(lane: &str) -> Ctx {
        Ctx {
            branch: Some(lane.into()),
            agent: Some("ann".into()),
            no_dedupe: true,
            ..Ctx::default()
        }
    }

    fn observe_claim(s: &S, reply: &Reply, expected: (Nid, &str, &str)) {
        let (task, holder, role) = expected;
        let [grants] = reply.yields.as_slice() else {
            panic!("I33′ work-claim: expected one grant yield")
        };
        let [grant] = grants.rows.as_slice() else {
            panic!("I33′ work-claim: expected one grant row")
        };
        let field = |key| grant.iter().find(|(k, _)| k == key).unwrap().1.as_str();
        let lease_id = number::<u64>(
            field("lease")
                .strip_prefix("L-")
                .expect("I33′ work-claim: lease ID"),
        );
        assert_eq!(
            (
                field("task"),
                field("holder"),
                field("role"),
                field("branch"),
                field("reused")
            ),
            (task.to_string().as_str(), holder, role, "main", "false"),
            "I33′ work-claim: granted row"
        );
        let lease = &s.st.leases[&lease_id];
        assert_eq!(
            (
                lease.id,
                lease.task,
                lease.kind,
                lease.holder.as_str(),
                lease.role.as_str(),
                lease.branch.as_str(),
                lease.ended
            ),
            (
                lease_id,
                Some(task),
                crate::lease::LeaseKind::Task,
                holder,
                role,
                "main",
                None
            ),
            "I33′ work-claim: actual lease"
        );
        assert!(
            s.st.runtime()
                .leases
                .iter()
                .any(|entry| &entry.lease == lease && entry.live.is_live()),
            "I33′ work-claim: live runtime grant"
        );
        println!(
            "I33′ work-claim: #{}, {holder}, {role}, L-{lease_id}",
            task.0
        );
    }

    fn native_merge(s: &mut S, from: &str, expected: (&str, u8)) -> Reply {
        let source = s.st.dag.live(from).unwrap();
        let base = source.fork.unwrap();
        let old_plan = tip(s, PLAN).unwrap();
        let reply = s.run(ordinary_merge(from, PLAN), fresh_on(PLAN));
        assert_eq!(
            (reply.outcome, reply.exit),
            (outcome(expected.0), expected.1),
            "I33′ {from}: native merge outcome {reply:?}"
        );
        assert_eq!(
            (reply.branch.as_deref(), reply.rev),
            (Some(PLAN), Some(old_plan))
        );
        let merge = data(&reply);
        assert_eq!(
            (
                merge.src.as_str(),
                merge.into.as_str(),
                merge.outcome,
                merge.lca.as_slice()
            ),
            (from, PLAN, expected.0, [base].as_slice()),
            "I33′ {from}: native merge data"
        );
        assert!(
            !merge.virtual_base
                && merge.sync.is_none()
                && merge.conflicts.is_empty()
                && merge.hints.is_empty()
                && reply.hints.is_empty(),
            "I33′ {from}: direct conflict-free merge"
        );
        reply
    }

    fn observe_stage(
        reply: &Reply,
        commit: &Commit,
        role: Nid,
        field: &str,
        code: u8,
        class: &str,
        stage: &str,
    ) {
        let [stored] = commit.violations.as_slice() else {
            panic!("I33′ stage: expected one stored violation")
        };
        let observed_field = match stored.key.as_ref() {
            Some(Key::Node(n, Aspect::Status)) if *n == role => "status",
            Some(Key::Node(n, Aspect::Field(name))) if *n == role => name,
            other => panic!("I33′ stage: wrong typed key {other:?} for {role}.{field}"),
        };
        assert_eq!(observed_field, field, "I33′ stage: typed key for {role}");
        assert_eq!(
            (stored.code, stored.class),
            (code, class),
            "I33′ stage: stored code and class"
        );

        let key = format!("{role}.{field}");
        let description = format!("{key} is masked on plan branches");
        let suggested = format!("moirai resolve '{key}' --take ours");
        assert_eq!(
            (&stored.description, &stored.suggested),
            (&description, &suggested),
            "I33′ stage: stored violation detail"
        );
        let merge = data(reply);
        let [rendered] = merge.violations.as_slice() else {
            panic!("I33′ stage: expected one rendered violation")
        };
        assert_eq!(
            (
                &rendered.key,
                rendered.class.as_str(),
                rendered.code,
                &rendered.description,
                &rendered.suggested
            ),
            (&key, class, code, &description, &suggested),
            "I33′ stage: rendered violation"
        );

        let native_error = reply
            .error
            .as_ref()
            .expect("I33′ stage: missing native error");
        assert_eq!(
            (
                native_error.code.as_str(),
                native_error.exit,
                &native_error.more
            ),
            ("staged", reply.exit, &None),
            "I33′ stage: native error envelope"
        );
        assert_eq!(
            native_error.detail,
            format!(
                "merge of {MASK_WORK} into {PLAN} staged on {stage}: 1 violations, 0 conflicts; {PLAN} did not move"
            ),
            "I33′ stage: native error detail"
        );
        let violations = Kv::List(vec![Kv::Obj(vec![
            ("key".into(), Kv::Str(key)),
            ("class".into(), Kv::from(class)),
            ("code".into(), Kv::Int(i64::from(code))),
            ("description".into(), Kv::Str(description)),
            ("suggested".into(), Kv::Str(suggested)),
        ])]);
        assert_eq!(
            native_error.keys,
            [
                ("staging_ref".into(), Kv::from(stage)),
                ("violations".into(), violations),
                ("conflicts".into(), Kv::Int(0)),
            ],
            "I33′ stage: native ordered error keys"
        );
    }

    pub(super) fn replay() {
        let input = input();
        let [
            _,
            base,
            status,
            work_status,
            claim_row,
            work_claim,
            combined,
            resolution_plan,
            resolution_work,
            work,
            assignee,
            work_assignee,
            parent,
            blocks,
            gates,
            cycle_root,
            cycle,
            self_row,
            bad_gates,
            source,
            stage,
            destination,
            clean_merge,
        ] = records(&input);
        let [
            base_role,
            initial_status,
            initial_resolution,
            initial_assignee,
        ] = words(base);
        let base_role = Role::parse(base_role);
        let base_pair = status_pair(initial_status, initial_resolution);
        let base_assignee = name(initial_assignee);
        let (status, []) = refusal("status", status);
        let [work_status_role, changed_status, changed_resolution] = words(work_status);
        let work_status_role = Role::parse(work_status_role);
        let work_status_pair = status_pair(changed_status, changed_resolution);
        let (claim_row, []) = refusal("claim", claim_row);
        let [claim_role, holder, granted_role] = words(work_claim);
        let (claim_role, holder) = (Role::parse(claim_role), name(holder));
        assert!(
            granted_role
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c == b'-'),
            "I33′ work-claim: invalid role"
        );
        let (combined, []) = refusal("combined", combined);
        let (resolution_plan, []) = refusal("resolution-plan", resolution_plan);
        let (resolution_work, []) = refusal("resolution-work", resolution_work);
        let [work_role, done, reason] = words(work);
        let (work_role, done_pair) = (Role::parse(work_role), status_pair(done, reason));
        let (assignee, []) = refusal("assignee", assignee);
        let [assignee_role, changed_assignee] = words(work_assignee);
        let (assignee_role, changed_assignee) =
            (Role::parse(assignee_role), name(changed_assignee));
        let declared_graph = [parent, blocks, gates].map(|row| graph_edge(words(row)));
        let [root_role, root_parent] = words(cycle_root);
        let root_role = Role::parse(root_role);
        let root_parent = (root_parent != "-").then(|| Role::parse(root_parent));
        let (cycle, cycle_edge) = refusal("cycle", cycle);
        let cycle_edge = graph_edge(cycle_edge);
        let (self_parent, [self_role]) = refusal("self", self_row);
        let self_role = Role::parse(self_role);
        let (bad_gates, [bad_from, bad_to]) = refusal("bad-gates", bad_gates);
        let bad_roles = [bad_from, bad_to].map(Role::parse);
        let [source_role, source_name] = words(source);
        let (source_role, source_name) = (Role::parse(source_role), name(source_name));
        let [
            stage_outcome,
            stage_exit,
            violation_code,
            class,
            stage_role,
            field,
        ] = words(stage);
        let stage_expected = (stage_outcome, number(stage_exit));
        let stage_role = Role::parse(stage_role);
        let violation_code = number::<u8>(violation_code);
        outcome(stage_outcome);
        assert_eq!(class, "PlanMask", "I33′ stage: invalid class token");
        assert!(
            matches!(field, "assignee" | "status" | "resolution"),
            "I33′ stage: invalid field token"
        );
        let [destination_role, destination_name] = words(destination);
        let (destination_role, destination_name) =
            (Role::parse(destination_role), name(destination_name));
        let [clean_outcome, clean_exit, relation, from, to, presence] = words(clean_merge);
        let clean_expected = (clean_outcome, number(clean_exit));
        outcome(clean_outcome);
        let expected_added_edge = graph_edge([relation, from, to]);
        let presence = match presence {
            "present" => true,
            "absent" => false,
            _ => panic!("I33′ clean-merge: invalid presence"),
        };

        let mut s = S::base();
        write(
            &mut s,
            tx(vec![
                node("t", "task", &[("title", t("T")), ("assignee", t("ann"))]),
                task("p", "P"),
                node(
                    "v",
                    "verdict",
                    &[
                        ("title", t("V")),
                        ("role", t("architecture-critic")),
                        ("outcome", t("fail_fixable")),
                    ],
                ),
            ]),
            fresh_on("main"),
            "main",
        );
        let seed = state(&s, "main");
        let ids = ["T", "P", "V"].map(|role| {
            let matching: Vec<_> = seed
                .nodes
                .iter()
                .filter(|(_, node)| node.live() && node.text("title") == Some(role))
                .collect();
            let [(id, _)] = matching.as_slice() else {
                panic!("I33′ seed: expected one live {role}")
            };
            **id
        });
        let [target, parent, verdict] = ids;
        let observe_base = |st: &State, row| {
            assert_eq!(base_role.id(ids), target, "I33′ {row}: target role");
            observe_status(live(st, target), base_pair, row);
            observe_assignee(live(st, target), base_assignee, row);
        };
        observe_base(&seed, "base main");
        fork(&mut s, PLAN, "main", RefKind::Plan);
        observe_base(&state(&s, PLAN), "base Plan");
        let pre_graph = s.st.clone();
        let matched_work = || S {
            st: pre_graph.clone(),
        };

        let set_status = || tx(vec![set(target.0, &[("status", t("in_progress"))])]);
        refuse(&mut s, set_status(), fresh_on(PLAN), &status, ids, "status");
        let mut work_s = matched_work();
        write(&mut work_s, set_status(), fresh_on("main"), "main");
        assert_eq!(
            work_status_role.id(ids),
            target,
            "I33′ work-status: target role"
        );
        observe_status(
            live(&state(&work_s, "main"), target),
            work_status_pair,
            "work-status",
        );
        preserved(&work_s, &pre_graph, Some("main"), "work-status");

        refuse(
            &mut s,
            claim(target),
            claim_ctx(PLAN),
            &claim_row,
            ids,
            "claim",
        );
        let mut work_s = matched_work();
        let before_claim = tip(&work_s, "main");
        let grant = work_s.run(claim(target), claim_ctx("main"));
        assert_eq!(
            (grant.outcome, grant.exit, &grant.error, &grant.data),
            (Outcome::Ok, 0, &None, &Data::None),
            "I33′ work-claim: native outcome"
        );
        assert_eq!(
            (
                grant.branch.as_deref(),
                grant.rev,
                grant.commit,
                grant.rev_new
            ),
            (Some("main"), before_claim, before_claim, None),
            "I33′ work-claim: lease-only envelope"
        );
        assert!(grant.diff.is_empty(), "I33′ work-claim: unchanged graph");
        assert_eq!(claim_role.id(ids), target, "I33′ work-claim: target role");
        observe_claim(&work_s, &grant, (target, holder, granted_role));
        assert_eq!(
            (
                work_s.st.commit_seq,
                &work_s.st.dag.commits,
                &work_s.st.dag.refs
            ),
            (
                pre_graph.commit_seq,
                &pre_graph.dag.commits,
                &pre_graph.dag.refs
            ),
            "I33′ work-claim: unchanged graph history and tips"
        );
        preserved(&work_s, &pre_graph, None, "work-claim");

        let set_combined = || {
            tx(vec![set(
                target.0,
                &[("status", t("cancelled")), ("resolution", t("wontdo"))],
            )])
        };
        let set_resolution = || tx(vec![set(target.0, &[("resolution", t("wontdo"))])]);
        refuse(
            &mut s,
            set_combined(),
            fresh_on(PLAN),
            &combined,
            ids,
            "combined",
        );
        refuse(
            &mut s,
            set_resolution(),
            fresh_on(PLAN),
            &resolution_plan,
            ids,
            "resolution-plan",
        );
        let mut work_s = matched_work();
        refuse(
            &mut work_s,
            set_resolution(),
            fresh_on("main"),
            &resolution_work,
            ids,
            "resolution-work",
        );
        let mut work_s = matched_work();
        write(&mut work_s, set_combined(), fresh_on("main"), "main");
        assert_eq!(work_role.id(ids), target, "I33′ work: target role");
        observe_status(live(&state(&work_s, "main"), target), done_pair, "work");
        preserved(&work_s, &pre_graph, Some("main"), "work");

        let set_assignee = || tx(vec![set(target.0, &[("assignee", t("bob"))])]);
        refuse(
            &mut s,
            set_assignee(),
            fresh_on(PLAN),
            &assignee,
            ids,
            "assignee",
        );
        let mut work_s = matched_work();
        write(&mut work_s, set_assignee(), fresh_on("main"), "main");
        assert_eq!(
            assignee_role.id(ids),
            target,
            "I33′ work-assignee: target role"
        );
        observe_assignee(
            live(&state(&work_s, "main"), target),
            changed_assignee,
            "work-assignee",
        );
        preserved(&work_s, &pre_graph, Some("main"), "work-assignee");
        println!(
            "I33′ Work stored status {work_status_pair:?}, combined {done_pair:?}, assignee {changed_assignee}"
        );

        let graph_ops = vec![
            Stmt::Move {
                target: Target::Id(target),
                under: Some(Target::Id(parent)),
                position: None,
            },
            link(target.0, "blocks", parent.0),
            link(verdict.0, "gates", target.0),
        ];
        let hierarchy = Key::Node(target, Aspect::Hierarchy);
        let graph_reply = write(&mut s, tx(graph_ops), fresh_on(PLAN), PLAN);
        let plan_tip = graph_reply.commit.unwrap();
        keys(
            &s.st.dag.commits[&plan_tip],
            &[
                hierarchy.clone(),
                Key::Node(target, edge(parent, "blocks")),
                Key::Node(verdict, edge(target, "gates")),
            ],
            "graph",
        );
        let expected_graph = declared_graph.map(|spec| bind(spec, ids));
        let plan_graph = state(&s, PLAN);
        graph(&plan_graph, &expected_graph, "graph");
        observe_base(&plan_graph, "graph retained masks");
        assert_eq!(s.st.leases, pre_graph.leases, "I33′ graph: leases");
        preserved(&s, &pre_graph, Some(PLAN), "graph");
        println!("I33′ graph: {expected_graph:?}, Plan s{plan_tip}");

        let mut detached = S { st: s.st.clone() };
        assert_eq!(live(&plan_graph, target).parent, Some(parent));
        assert_eq!(live(&plan_graph, parent).parent, None);
        let root_reply = write(&mut detached, mv(target.0, None), fresh_on(PLAN), PLAN);
        keys(
            &detached.st.dag.commits[&root_reply.commit.unwrap()],
            &[hierarchy],
            "cycle-root",
        );
        let root_graph = state(&detached, PLAN);
        assert_eq!(
            root_role.id(ids),
            target,
            "I33′ cycle-root: actual detached task"
        );
        assert_eq!(
            live(&root_graph, target).parent,
            root_parent.map(|role| role.id(ids)),
            "I33′ cycle-root: resulting parent"
        );
        assert_eq!(
            live(&root_graph, parent).parent,
            None,
            "I33′ cycle-root: already-root P"
        );
        let retained: Vec<_> = expected_graph
            .into_iter()
            .filter(|edge| *edge != (target, parent, "parent"))
            .collect();
        graph(&root_graph, &retained, "cycle-root");
        assert_eq!(
            bind(cycle_edge, ids),
            (parent, target, "blocks"),
            "I33′ cycle: explicit witness"
        );
        refuse(
            &mut detached,
            tx(vec![link(parent.0, "blocks", target.0)]),
            fresh_on(PLAN),
            &cycle,
            ids,
            "cycle",
        );
        assert_eq!(
            self_role.id(ids),
            target,
            "I33′ self: actual request identity"
        );
        refuse(
            &mut s,
            mv(target.0, Some(target.0)),
            fresh_on(PLAN),
            &self_parent,
            ids,
            "self",
        );
        assert_eq!(
            bad_roles.map(|role| role.id(ids)),
            [parent, target],
            "I33′ bad-gates: actual endpoints"
        );
        refuse(
            &mut s,
            tx(vec![link(parent.0, "gates", target.0)]),
            fresh_on(PLAN),
            &bad_gates,
            ids,
            "bad-gates",
        );

        let mut staged = S { st: s.st.clone() };
        fork(&mut staged, MASK_WORK, PLAN, RefKind::Work);
        let source_reply = write(&mut staged, set_assignee(), fresh_on(MASK_WORK), MASK_WORK);
        let source_tip = source_reply.commit.unwrap();
        let assignee_key = Key::Node(target, Aspect::Field("assignee".into()));
        keys(
            &staged.st.dag.commits[&source_tip],
            std::slice::from_ref(&assignee_key),
            "source",
        );
        let source_state = state(&staged, MASK_WORK);
        assert_eq!(source_role.id(ids), target, "I33′ source: target role");
        observe_assignee(live(&source_state, target), source_name, "source");
        let before = staged.st.clone();
        let stage_reply = native_merge(&mut staged, MASK_WORK, stage_expected);
        let stage_name = format!("merge/{PLAN}/from/{MASK_WORK}");
        let stage_ref = staged
            .st
            .dag
            .live(&stage_name)
            .expect("I33′ live staging ref");
        assert_eq!(
            (stage_ref.kind, stage_ref.fork),
            (RefKind::Merge, Some(plan_tip))
        );
        assert_eq!(
            data(&stage_reply).staging_ref.as_deref(),
            Some(stage_name.as_str())
        );
        let stage_commit = committed(
            &staged,
            &stage_reply,
            &stage_name,
            before.commit_seq,
            &[plan_tip, source_tip],
        );
        observe_stage(
            &stage_reply,
            stage_commit,
            stage_role.id(ids),
            field,
            violation_code,
            class,
            &stage_name,
        );
        assert_eq!(
            (stage_commit.kind, stage_commit.sync_base),
            ("merge", None),
            "I33′ stage: ordinary stored merge"
        );
        let stage_state = state(&staged, &stage_name);
        let mut expected_stage = plan_graph.as_ref().clone();
        expected_stage
            .nodes
            .get_mut(&target)
            .unwrap()
            .fields
            .insert("assignee".into(), Value::Text(source_name.into()));
        assert_eq!(
            stage_state.as_ref(),
            &expected_stage,
            "I33′ stage: full candidate state"
        );
        graph(&stage_state, &expected_graph, "stage");
        observe_assignee(live(&stage_state, target), source_name, "staged assignee");
        assert_eq!(
            stage_commit.changeset,
            std::collections::BTreeMap::from([(
                assignee_key.clone(),
                (
                    plan_graph.kstate(&assignee_key),
                    source_state.kstate(&assignee_key)
                )
            ),]),
            "I33′ exact staged changeset"
        );
        assert_eq!(
            destination_role.id(ids),
            target,
            "I33′ destination: target role"
        );
        observe_assignee(
            live(&state(&staged, PLAN), target),
            destination_name,
            "destination",
        );
        assert_eq!(staged.st.leases, before.leases, "I33′ stage: leases");
        preserved(&staged, &before, None, "stage");
        assert_eq!(
            staged.st.dag.refs.len(),
            before.dag.refs.len() + 1,
            "I33′ one stage ref"
        );
        assert_eq!(
            staged.st.dag.commits.len(),
            before.dag.commits.len() + 1,
            "I33′ one stage commit"
        );
        println!(
            "I33′ stage: s{} {:?}, {class}/{violation_code}, {target}.{field}, {source_name}/{destination_name}",
            stage_commit.seq, stage_commit.parents
        );

        fork(&mut s, GRAPH_WORK, PLAN, RefKind::Work);
        let graph_src = write(
            &mut s,
            tx(vec![link(verdict.0, "gates", parent.0)]),
            fresh_on(GRAPH_WORK),
            GRAPH_WORK,
        );
        let graph_tip = graph_src.commit.unwrap();
        let added_edge = EdgeKey {
            kind: "gates".into(),
            dst: parent,
            disc: None,
        };
        let added_key = Key::Node(verdict, Aspect::Edge(added_edge.clone()));
        keys(
            &s.st.dag.commits[&graph_tip],
            std::slice::from_ref(&added_key),
            "clean source",
        );
        let before = s.st.clone();
        let merged = native_merge(&mut s, GRAPH_WORK, clean_expected);
        let merge = data(&merged);
        assert!(
            merged.error.is_none() && merge.staging_ref.is_none() && merge.violations.is_empty(),
            "I33′ clean-merge: no staged reply"
        );
        let landed = committed(&s, &merged, PLAN, before.commit_seq, &[plan_tip, graph_tip]);
        assert_eq!(
            (landed.kind, landed.sync_base),
            ("merge", None),
            "I33′ clean-merge: ordinary stored merge"
        );
        keys(landed, &[added_key], "clean-merge");
        let added = bind(expected_added_edge, ids);
        let after = state(&s, PLAN);
        assert_eq!(
            added,
            (verdict, parent, "gates"),
            "I33′ clean-merge: actual added edge"
        );
        assert_eq!(
            precedence_edges(&Index::new(&after)).contains(&added),
            presence,
            "I33′ clean-merge: expected edge presence"
        );
        let mut expected_landing = plan_graph.as_ref().clone();
        expected_landing
            .nodes
            .get_mut(&verdict)
            .unwrap()
            .out
            .insert(added_edge, crate::state::EdgeProps::default());
        assert_eq!(
            after.as_ref(),
            &expected_landing,
            "I33′ clean-merge: full Plan state"
        );
        let mut landed_graph = expected_graph.to_vec();
        landed_graph.push(added);
        graph(&after, &landed_graph, "clean-merge");
        observe_base(&after, "clean-merge retained masks");
        assert_eq!(s.st.leases, before.leases, "I33′ clean-merge: leases");
        preserved(&s, &before, Some(PLAN), "clean-merge");
        let mut refs = before.dag.refs.clone();
        i41p_append_to(refs.get_mut(&landed.ref_id).unwrap(), landed);
        assert_eq!(
            s.st.dag.refs, refs,
            "I33′ clean-merge: exact ref advancement"
        );
        assert_eq!(
            s.st.dag.commits.len(),
            before.dag.commits.len() + 1,
            "I33′ one landed merge commit"
        );
        println!(
            "I33′ clean-merge: Plan s{} {:?}, {added:?}",
            landed.seq, landed.parents
        );
    }
}

#[test]
fn i34p_directional_apply_independent_fixture() {
    i34_directional::check();
}

mod i34_directional {
    use super::*;
    use crate::dag::{MoveReason, Provenance, RefKind};
    use std::fmt::Debug;
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::path::Path;

    const MAIN: &str = "main";
    const LANE: &str = "lane/x";

    #[derive(Clone, Copy)]
    enum Case {
        PickStructural,
        RevertStructural,
        PickData,
        RevertData,
    }

    impl Case {
        fn reverts(self) -> bool {
            matches!(self, Self::RevertStructural | Self::RevertData)
        }

        fn structural(self) -> bool {
            matches!(self, Self::PickStructural | Self::RevertStructural)
        }

        fn operation(self) -> &'static str {
            if self.reverts() {
                "revert"
            } else {
                "cherry-pick"
            }
        }

        fn category(self) -> &'static str {
            if self.structural() {
                "not-found"
            } else {
                "data"
            }
        }
    }

    struct Expected<'a> {
        aspect: Aspect,
        exit: u8,
        class: &'a str,
        seqs: [u64; 3],
        values: Values,
    }

    enum Values {
        Structural { code: u8, retained: Option<KVal> },
        Data(Box<DataSides>),
    }

    struct DataSides {
        old: Option<KVal>,
        base: Option<KVal>,
        ours: Option<KVal>,
        theirs: Option<KVal>,
    }

    fn input() -> String {
        const MAX_BYTES: usize = 355;
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/canonical/i34-directional-v1.cases");
        let file = File::open(&path).unwrap_or_else(|error| {
            if error.kind() == ErrorKind::NotFound {
                panic!("I34P_INPUT_ABSENT: open {}: {error}", path.display());
            }
            panic!("I34P_INPUT_OPEN: {}: {error}", path.display());
        });
        let mut bytes = Vec::new();
        file.take((MAX_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .unwrap_or_else(|error| panic!("I34P_INPUT_READ: {}: {error}", path.display()));
        assert!(
            bytes.len() <= MAX_BYTES,
            "I34P_INPUT_SIZE: at most {MAX_BYTES} bytes"
        );
        assert!(
            bytes
                .iter()
                .all(|b| *b == b'\n' || (b' '..=b'~').contains(b)),
            "I34P_INPUT_BYTES: expected printable ASCII and LF"
        );
        assert_eq!(
            bytes.last(),
            Some(&b'\n'),
            "I34P_INPUT_RECORDS: missing terminal LF"
        );
        let text = String::from_utf8(bytes).expect("I34P_INPUT_BYTES: ASCII text");
        assert_eq!(
            text.lines().count(),
            5,
            "I34P_INPUT_RECORDS: expected five records"
        );
        for (index, line) in text.lines().enumerate() {
            assert!(
                !line.is_empty()
                    && line.len() <= 90
                    && line.split(' ').all(|token| !token.is_empty()),
                "I34P_INPUT_LINE: record {} requires 1–90 bytes and single spaces",
                index + 1
            );
        }
        assert_eq!(
            text.lines().next(),
            Some("i34-directional-v1"),
            "I34P_INPUT_VERSION"
        );
        text
    }

    fn expected<'a>(case: Case, line: &'a str) -> Expected<'a> {
        let row = format!("{} {}", case.operation(), case.category());
        let tokens: Vec<_> = line.split(' ').collect();
        let [operation, category, key, outcome, exit, class, tail @ ..] = tokens.as_slice() else {
            panic!("I34P_INPUT_RECORD {row}: wrong arity");
        };
        assert_eq!(
            (*operation, *category),
            (case.operation(), case.category()),
            "I34P_INPUT_ORDER"
        );
        let number = |token: &str, low: u8, high: u8, field| {
            let value = token
                .parse::<u8>()
                .unwrap_or_else(|_| panic!("I34P_INPUT_TOKEN {row}: invalid {field} {token:?}"));
            assert!(
                (low..=high).contains(&value) && token == value.to_string(),
                "I34P_INPUT_TOKEN {row}: invalid {field} {token:?}"
            );
            value
        };
        let priority = |token: &str, field| match token {
            "absent" => None,
            "P0" | "P1" | "P2" | "P3" | "P4" => Some(KVal::Value(Value::Enum(token.into()))),
            _ => panic!("I34P_INPUT_TOKEN {row}: invalid {field} {token:?}"),
        };
        let (seqs, values) = match (*outcome, *class, tail) {
            ("staged", "NotFound", [code, before, origin, written, retained])
                if case.structural() =>
            {
                (
                    [*before, *origin, *written],
                    Values::Structural {
                        code: number(code, 1, 255, "violation code"),
                        retained: priority(retained, "retained"),
                    },
                )
            }
            ("ok", "FieldEdit", [before, origin, written, old, base, ours, theirs])
                if !case.structural() =>
            {
                (
                    [*before, *origin, *written],
                    Values::Data(Box::new(DataSides {
                        old: priority(old, "old"),
                        base: priority(base, "base"),
                        ours: priority(ours, "ours"),
                        theirs: priority(theirs, "theirs"),
                    })),
                )
            }
            _ => panic!("I34P_INPUT_RECORD {row}: wrong outcome, class, or arity"),
        };
        let aspect = match *key {
            "task.field.priority" => Aspect::Field("priority".into()),
            "task.field.title" => Aspect::Field("title".into()),
            "task.existence" => Aspect::Existence,
            _ => panic!("I34P_INPUT_TOKEN {row}: invalid key {key:?}"),
        };
        let fields = ["beforeSeq", "originSeq", "writtenSeq"];
        let seqs = std::array::from_fn(|i| u64::from(number(seqs[i], 1, 99, fields[i])));
        Expected {
            aspect,
            exit: number(exit, 0, 255, "exit code"),
            class,
            seqs,
            values,
        }
    }

    struct Row<'a> {
        label: String,
        failures: &'a mut Vec<String>,
    }

    impl Row<'_> {
        fn eq<T: Debug + PartialEq>(&mut self, field: &str, actual: T, expected: T) {
            if actual != expected {
                self.failures.push(format!(
                    "I34P_{field} {}: expected {expected:?}, actual {actual:?}",
                    self.label
                ));
            }
        }
    }

    fn history(case: Case) -> (S, Nid, u64, u64) {
        let mut s = S::base();
        let title = "directional apply task";
        let seed = s.ok(tx(vec![task("a", title)]), orch());
        let [id] = seed.statements[0].targets.as_slice() else {
            panic!("I34P_SETUP: expected one allocated task");
        };
        let id = *id;
        let seeded = state(&s, MAIN);
        let task = seeded.live(id).expect("I34P_SETUP: live seeded task");
        assert_eq!(
            (task.kind.as_str(), task.text("title")),
            ("task", Some(title))
        );
        assert_eq!(field(&s, MAIN, id.0, "priority"), KState::ABSENT);

        let set_priority = |s: &mut S, reference, priority| {
            s.ok(
                tx(vec![set(id.0, &[("priority", P::Int(priority))])]),
                fresh_on(reference),
            )
            .commit
            .expect("I34P_SETUP: committed priority write")
        };
        let source = if case.reverts() { MAIN } else { LANE };
        if !case.reverts() {
            s.ok(branch("x", MAIN), orch());
        }
        if matches!(case, Case::RevertData) {
            set_priority(&mut s, MAIN, 1);
        }
        let parent = tip(&s, source).expect("I34P_SETUP: origin's first parent");
        let origin = set_priority(
            &mut s,
            source,
            if matches!(case, Case::PickData) { 3 } else { 0 },
        );
        if case.structural() {
            s.ok(
                tx(vec![Stmt::Delete {
                    target: Target::Id(id),
                    policy: None,
                    replaced_by: None,
                    release: false,
                    reason: Some("directional apply deletion".into()),
                }]),
                orch(),
            );
        } else {
            set_priority(&mut s, MAIN, if case.reverts() { 3 } else { 1 });
        }
        (s, id, parent, origin)
    }

    fn exercise(case: Case, wanted: Expected<'_>, row: &mut Row<'_>) {
        let prior_failures = row.failures.len();
        // The input supplies observations to compare. Case selection and the writes are fixed here.
        let (mut s, id, parent, origin) = history(case);
        let original = s.st.clone();
        let old_main = original.dag.live(MAIN).unwrap();
        let before = old_main.tip.unwrap();
        let origin_commit = &original.dag.commits[&origin];
        let source_ref = original
            .dag
            .live(if case.reverts() { MAIN } else { LANE })
            .unwrap();
        row.eq("SOURCE_REF", origin_commit.ref_id, source_ref.id);
        row.eq(
            "SOURCE_PARENT",
            origin_commit.parents.as_slice(),
            [parent].as_slice(),
        );
        row.eq(
            "SOURCE_KIND",
            (
                origin_commit.provenance,
                origin_commit.stmt_origin,
                origin_commit.origin,
            ),
            (Provenance::Local, "tx", None),
        );
        if case.reverts() {
            row.eq(
                "REVERT_DEST_PARENT",
                original.dag.commits[&before].parents.as_slice(),
                [origin].as_slice(),
            );
        } else {
            row.eq(
                "PICK_SOURCE",
                (source_ref.fork, source_ref.tip),
                (Some(parent), Some(origin)),
            );
        }
        let parent_view = original
            .dag
            .state_from_scratch(Some(parent), &original.alloc);
        let origin_view = original
            .dag
            .state_from_scratch(Some(origin), &original.alloc);
        let destination = state(&s, MAIN);
        row.eq(
            "SOURCE_TASK",
            (
                parent_view.live(id).is_some(),
                origin_view.live(id).is_some(),
            ),
            (true, true),
        );
        let aspect = Aspect::Field("priority".into());
        let key = Key::Node(id, aspect.clone());
        let (parent_priority, selected_priority, old_priority) = match case {
            Case::PickStructural => (KState::ABSENT, prio("P0"), KState::ABSENT),
            Case::RevertStructural => (KState::ABSENT, prio("P0"), prio("P0")),
            Case::PickData => (KState::ABSENT, prio("P3"), prio("P1")),
            Case::RevertData => (prio("P1"), prio("P0"), prio("P3")),
        };
        row.eq(
            "SOURCE_PARENT_VALUE",
            parent_view.kstate(&key),
            parent_priority.clone(),
        );
        row.eq(
            "SOURCE_VALUE",
            origin_view.kstate(&key),
            selected_priority.clone(),
        );
        row.eq(
            "SOURCE_EDIT",
            origin_commit.changeset.get(&key),
            Some(&(parent_priority, selected_priority)),
        );
        row.eq("DESTINATION_VALUE", destination.kstate(&key), old_priority);
        let (base_view, source_view) = if case.reverts() {
            (&origin_view, &parent_view)
        } else {
            (&parent_view, &origin_view)
        };

        let operation = case.operation();
        let selected = format!("c{}", crate::value::hex(&origin_commit.id));
        let staging = format!("merge/{MAIN}/from/{selected}");
        row.eq(
            "NO_PRIOR_STAGE",
            original.dag.live(&staging).is_none(),
            true,
        );
        let onto = Some(MAIN.into());
        let command = if case.reverts() {
            Cmd::Revert {
                commit: selected.clone(),
                onto,
                mainline: None,
                message: String::new(),
            }
        } else {
            Cmd::CherryPick {
                commit: selected.clone(),
                onto,
                message: String::new(),
            }
        };
        let reply = s.run(command, fresh_on(MAIN));
        let (outcome, merge_outcome) = if case.structural() {
            (Outcome::Staged, "staged")
        } else {
            (Outcome::Ok, "landed")
        };
        assert_eq!(
            reply.outcome, outcome,
            "I34P_OUTCOME {}: {:?}",
            row.label, reply.error
        );
        row.eq(
            "OUTCOME_EXIT",
            reply.exit,
            if case.structural() { 6 } else { 0 },
        );
        row.eq("EXIT", reply.exit, wanted.exit);
        let written = reply
            .commit
            .expect("I34P_COMMIT: expected an appended commit");
        row.eq(
            "REPLY",
            (reply.branch.as_deref(), reply.rev, reply.rev_new),
            (Some(MAIN), Some(before), Some(written)),
        );
        let merged = data(&reply);
        row.eq(
            "MERGE_REPLY",
            (
                merged.outcome,
                merged.src.as_str(),
                merged.into.as_str(),
                merged.origin,
            ),
            (merge_outcome, selected.as_str(), MAIN, Some(origin)),
        );

        let dag = &s.st.dag;
        let commit = &dag.commits[&written];
        row.eq(
            "COMMIT_LINKAGE",
            (commit.kind, commit.origin, commit.parents.as_slice()),
            (operation, Some(origin), [before].as_slice()),
        );
        row.eq(
            "COMMIT_LOCAL",
            (commit.provenance, commit.seq),
            (Provenance::Local, written),
        );
        row.eq(
            "COMMIT_IDS",
            (dag.seq_of(&origin_commit.id), dag.seq_of(&commit.id)),
            (Some(origin), Some(written)),
        );
        row.eq(
            "APPEND",
            (s.st.commit_seq, written, dag.commits.len()),
            (
                original.commit_seq + 1,
                original.commit_seq + 1,
                original.dag.commits.len() + 1,
            ),
        );
        for (seq, old) in &original.dag.commits {
            row.eq("PRESERVED_COMMIT", &dag.commits[seq], old);
        }
        let actual_seqs = [
            dag.commits[&before].seq,
            dag.commits[&origin].seq,
            commit.seq,
        ];
        let fields = ["BEFORE_SEQ", "ORIGIN_SEQ", "WRITTEN_SEQ"];
        for i in 0..fields.len() {
            row.eq(fields[i], actual_seqs[i], wanted.seqs[i]);
        }
        row.eq("ALLOCATOR", s.st.next_id, original.next_id);
        row.eq("ALLOCATED_ROWS", &s.st.alloc.rows, &original.alloc.rows);
        row.eq("LEASES", &s.st.leases, &original.leases);
        for (ref_id, old) in &original.dag.refs {
            if *ref_id != old_main.id || case.structural() {
                row.eq("PRESERVED_REF", &dag.refs[ref_id], old);
            }
        }

        let main = dag.live(MAIN).expect("I34P_REF: main survives");
        row.eq("MAIN_ID", main.id, old_main.id);
        let expected_key = Key::Node(id, wanted.aspect);
        match wanted.values {
            Values::Structural { code, retained } => {
                let staged = dag
                    .live(&staging)
                    .expect("I34P_STAGE: actual origin-named ref");
                row.eq(
                    "STAGE_REPLY",
                    merged.staging_ref.as_deref(),
                    Some(staging.as_str()),
                );
                row.eq(
                    "STAGE_REF",
                    (
                        staged.kind,
                        staged.fork,
                        staged.tip,
                        staged.id,
                        staged.ref_seq_next,
                    ),
                    (
                        RefKind::Merge,
                        Some(before),
                        Some(written),
                        original.next_ref_id,
                        2,
                    ),
                );
                row.eq(
                    "STAGE_APPEND",
                    (commit.ref_id, commit.ref_seq),
                    (staged.id, 1),
                );
                row.eq(
                    "STAGE_REF_COUNT",
                    (s.st.next_ref_id, dag.refs.len()),
                    (original.next_ref_id + 1, original.dag.refs.len() + 1),
                );
                row.eq("STAGE_MAIN_TIP", main.tip, Some(before));
                row.eq(
                    "STAGE_MAIN_SNAPSHOT",
                    s.st.snapshot(MAIN, main.tip),
                    original.snapshot(MAIN, Some(before)),
                );

                let stage_view = state(&s, &staging);
                row.eq(
                    "STAGE_TOMBSTONE",
                    (
                        destination.nodes[&id].tomb.is_some(),
                        stage_view.nodes[&id].tomb.is_some(),
                    ),
                    (true, true),
                );
                let priority = stage_view.kstate(&key);
                row.eq(
                    "STAGE_DESTINATION_PRIORITY",
                    &priority,
                    &destination.kstate(&key),
                );
                row.eq("RETAINED", priority, KState::Plain(retained));
                let [violation] = commit.violations.as_slice() else {
                    panic!(
                        "I34P_SAVED_VIOLATION {}: expected exactly one saved violation",
                        row.label
                    );
                };
                let saved_key = violation
                    .key
                    .as_ref()
                    .expect("I34P_SAVED_KEY: typed violation key");
                row.eq("SAVED_KEY", saved_key, &expected_key);
                row.eq("SAVED_CLASS", violation.class, wanted.class);
                row.eq("SAVED_CODE", violation.code, code);

                let carrier = match saved_key {
                    Key::Node(owner, Aspect::Field(field)) => format!("{owner}.{field}"),
                    Key::Node(owner, Aspect::Existence) => format!("{owner}.existence"),
                    _ => panic!(
                        "I34P_SAVED_DESCRIPTION {}: unexpected key {saved_key:?}",
                        row.label
                    ),
                };
                row.eq(
                    "SAVED_DESCRIPTION",
                    &violation.description,
                    &format!("the {operation} changes {carrier}, whose node is gone on {MAIN}"),
                );
                row.eq(
                    "REPLY_CONTEXT",
                    merged
                        .conflicts
                        .contains(&(format!("{id}.existence"), "DeleteVsModify".into())),
                    true,
                );
            }
            Values::Data(sides) => {
                let DataSides {
                    old,
                    base,
                    ours,
                    theirs,
                } = *sides;
                row.eq(
                    "DATA_STAGE",
                    (merged.staging_ref.as_deref(), dag.live(&staging)),
                    (None, None),
                );
                row.eq(
                    "DATA_VIOLATIONS",
                    (commit.violations.len(), merged.violations.len()),
                    (0, 0),
                );
                row.eq(
                    "DATA_REF_COUNT",
                    (s.st.next_ref_id, dag.refs.len()),
                    (original.next_ref_id, original.dag.refs.len()),
                );
                row.eq(
                    "DATA_MAIN_REF",
                    (main.kind, main.fork, main.tip),
                    (old_main.kind, old_main.fork, Some(written)),
                );
                row.eq(
                    "DATA_APPEND",
                    (commit.ref_id, commit.ref_seq, main.ref_seq_next),
                    (main.id, old_main.ref_seq_next, old_main.ref_seq_next + 1),
                );
                let (last_move, earlier_moves) =
                    main.moves.split_last().expect("I34P_DATA: main ref move");
                row.eq(
                    "DATA_EARLIER_MOVES",
                    earlier_moves,
                    old_main.moves.as_slice(),
                );
                row.eq(
                    "DATA_MOVE",
                    (last_move.reason, last_move.old, last_move.new),
                    (MoveReason::Commit, Some(before), Some(written)),
                );

                let (saved_key, (saved_old, saved_after)) = commit
                    .changeset
                    .get_key_value(&key)
                    .expect("I34P_SAVED_KEY: actual priority changeset entry");
                let KState::Conflict(conflict) = saved_after else {
                    panic!(
                        "I34P_SAVED_DATA {}: after-value must be a conflict",
                        row.label
                    );
                };
                row.eq("SAVED_KEY", saved_key, &expected_key);
                row.eq("SAVED_CLASS", conflict.class.as_str(), wanted.class);
                row.eq("SAVED_OLD_WITNESS", saved_old, &destination.kstate(&key));
                row.eq(
                    "SAVED_BASE_WITNESS",
                    KState::Plain(conflict.base.clone()),
                    base_view.kstate(&key),
                );
                row.eq("SAVED_PROVENANCE", conflict.prov.as_ref(), None);

                let cached = dag.state_at(main.tip, &s.st.alloc);
                let cold = dag.state_from_scratch(Some(written), &s.st.alloc);
                row.eq("COLD_FOLD", cached.as_ref(), &cold);
                for view in [cached.as_ref(), &cold] {
                    row.eq("SAVED_MATERIALIZED", &view.kstate(&key), saved_after);
                    let node = view.live(id).expect("I34P_DATA: live conflicted task");
                    row.eq(
                        "PROVISIONAL",
                        &node.get(&view.schema, &aspect),
                        &conflict.ours,
                    );
                }

                row.eq("SAVED_OLD", saved_old, &KState::Plain(old));
                row.eq("SAVED_BASE", &conflict.base, &base);
                let observed = (&conflict.ours, &conflict.theirs);
                let directional = (destination.kstate(&key), source_view.kstate(&key));
                if observed != (&ours, &theirs)
                    || (
                        KState::Plain(conflict.ours.clone()),
                        KState::Plain(conflict.theirs.clone()),
                    ) != directional
                {
                    // A side mismatch qualifies only after the actual landing and
                    // saved-state controls pass. Keep the typed mismatch visible in either case.
                    let diagnostic = if row.failures.len() == prior_failures {
                        "I34P_SAVED_SIDES"
                    } else {
                        "I34P_DATA_SIDES_WITH_CONTROL_FAILURE"
                    };
                    row.failures.push(format!(
                        "{diagnostic} {}: ours/theirs expected ({ours:?}, {theirs:?}), actual {observed:?}, committed directional values {directional:?}",
                        row.label
                    ));
                }
            }
        }
    }

    pub(super) fn check() {
        let text = input();
        let cases = [
            Case::PickStructural,
            Case::RevertStructural,
            Case::PickData,
            Case::RevertData,
        ];
        let mut lines = text.lines().skip(1);
        let records = cases.map(|case| expected(case, lines.next().expect("I34P_INPUT_RECORDS")));
        let mut failures = Vec::new();
        for (case, wanted) in cases.into_iter().zip(records) {
            let prior = failures.len();
            let label = format!("{} {}", case.operation(), case.category());
            exercise(
                case,
                wanted,
                &mut Row {
                    label: label.clone(),
                    failures: &mut failures,
                },
            );
            let status = if failures.len() == prior {
                "pass"
            } else {
                "mismatch"
            };
            println!("I34P_ROW {label}: {status}");
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}

#[test]
fn i25p_mr042_ordinary_outgoing_ownership() {
    mr042_ordinary::check(mr042_ordinary::Family::Outgoing);
}

#[test]
fn i25p_mr042_ordinary_incoming_ownership() {
    mr042_ordinary::check(mr042_ordinary::Family::Incoming);
}

#[test]
fn i25p_mr042_ordinary_historical_incoming() {
    mr042_ordinary::check(mr042_ordinary::Family::Historical);
}

#[test]
fn i25p_mr042_ordinary_unchanged_target() {
    mr042_ordinary::check(mr042_ordinary::Family::Unchanged);
}

#[test]
fn i25p_mr042_ordinary_task_priority_policies() {
    mr042_ordinary::check(mr042_ordinary::Family::TaskPriority);
}

#[test]
fn i25p_mr042_ordinary_note_title_policies() {
    mr042_ordinary::check(mr042_ordinary::Family::NoteTitle);
}

mod mr042_ordinary {
    use super::*;
    use crate::canon::{self, CKey};
    use crate::merge::{Op, Violation, i25p};
    use crate::state::{Alloc, Changeset, EdgeKey, EdgeProps, Image, Side, State, Tomb};
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs::File;
    use std::io::Read;
    use std::path::Path;
    use std::rc::Rc;

    const TARGET: Nid = Nid(1);
    const PEER: Nid = Nid(2);
    const DELETE_LANE: &str = "lane/x";
    const SURVIVE_LANE: &str = "lane/y";
    const CONFLICT: &str = "DeleteVsModify";
    const VIOLATION: (&str, u8) = ("DanglingEdge", 66);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Family {
        Outgoing,
        Incoming,
        Historical,
        Unchanged,
        TaskPriority,
        NoteTitle,
    }

    impl Family {
        const ALL: [Self; 6] = [
            Self::Outgoing,
            Self::Incoming,
            Self::Historical,
            Self::Unchanged,
            Self::TaskPriority,
            Self::NoteTitle,
        ];

        fn token(self) -> &'static str {
            match self {
                Self::Outgoing => "outgoing",
                Self::Incoming => "incoming",
                Self::Historical => "historical",
                Self::Unchanged => "unchanged",
                Self::TaskPriority => "task-priority",
                Self::NoteTitle => "note-title",
            }
        }

        fn target_kind(self) -> &'static str {
            match self {
                Self::Historical | Self::NoteTitle => "note",
                _ => "task",
            }
        }

        fn edge(self) -> Option<(Nid, &'static str, Nid)> {
            match self {
                Self::Outgoing => Some((TARGET, "blocks", PEER)),
                Self::Incoming => Some((PEER, "blocks", TARGET)),
                Self::Historical => Some((PEER, "cites", TARGET)),
                _ => None,
            }
        }

        fn edge_key(self) -> Option<Key> {
            self.edge().map(|(src, kind, dst)| {
                Key::Node(
                    src,
                    Aspect::Edge(EdgeKey {
                        kind: kind.into(),
                        dst,
                        disc: None,
                    }),
                )
            })
        }

        fn edited_key(self) -> Member {
            match self {
                Self::Outgoing | Self::Incoming | Self::Historical => Member::Edge,
                Self::Unchanged => Member::PeerTitle,
                Self::TaskPriority | Self::NoteTitle => Member::TargetField,
            }
        }

        fn selected(self, policy: Policy) -> Parent {
            match (self, policy) {
                (Self::Outgoing | Self::TaskPriority, Policy::Resurrect)
                | (Self::NoteTitle, Policy::Default | Policy::Resurrect) => Parent::Survivor,
                _ => Parent::Delete,
            }
        }

        fn has_conflict(self) -> bool {
            matches!(self, Self::Outgoing | Self::TaskPriority | Self::NoteTitle)
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Parent {
        Delete,
        Survivor,
    }

    #[derive(Clone, Copy)]
    enum Direction {
        DstDelete,
        SrcDelete,
    }

    impl Direction {
        const ALL: [Self; 2] = [Self::DstDelete, Self::SrcDelete];

        fn token(self) -> &'static str {
            match self {
                Self::DstDelete => "dst-delete",
                Self::SrcDelete => "src-delete",
            }
        }

        fn parents(self) -> [Parent; 2] {
            match self {
                Self::DstDelete => [Parent::Delete, Parent::Survivor],
                Self::SrcDelete => [Parent::Survivor, Parent::Delete],
            }
        }

        fn refs(self) -> [&'static str; 2] {
            match self {
                Self::DstDelete => [DELETE_LANE, SURVIVE_LANE],
                Self::SrcDelete => [SURVIVE_LANE, DELETE_LANE],
            }
        }
    }

    #[derive(Clone, Copy)]
    enum Policy {
        Default,
        DeleteWins,
        Resurrect,
    }

    impl Policy {
        const ALL: [Self; 3] = [Self::Default, Self::DeleteWins, Self::Resurrect];

        fn flag(self) -> Option<&'static str> {
            match self {
                Self::Default => None,
                Self::DeleteWins => Some("delete-wins"),
                Self::Resurrect => Some("resurrect"),
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    enum Member {
        Existence,
        Edge,
        TargetField,
        PeerTitle,
    }

    impl Member {
        fn key(self, family: Family) -> Key {
            match self {
                Self::Existence => Key::Node(TARGET, Aspect::Existence),
                Self::Edge => family.edge_key().expect("family has a directed edge"),
                Self::TargetField => {
                    let field = if family.target_kind() == "task" {
                        "priority"
                    } else {
                        "title"
                    };
                    Key::Node(TARGET, Aspect::Field(field.into()))
                }
                Self::PeerTitle => Key::Node(PEER, Aspect::Field("title".into())),
            }
        }
    }

    struct Case {
        label: String,
        family: Family,
        direction: Direction,
        policy: Policy,
        staged: bool,
        commit_ref: String,
        live: bool,
        provisional: Option<Side>,
        selected: Parent,
        edge_present: bool,
        peer_title: &'static str,
        typed_conflict: bool,
        typed_violation: bool,
        validated_conflict: bool,
        validated_violation: bool,
        canonical_keys: Vec<Member>,
    }

    impl Case {
        fn parse(
            line_no: usize,
            line: &str,
            family: Family,
            direction: Direction,
            policy: Policy,
        ) -> Self {
            let label = format!(
                "row {line_no} ({}/{}/{})",
                family.token(),
                direction.token(),
                policy.flag().unwrap_or("default")
            );
            let fields: Vec<_> = line.split('\t').collect();
            let [
                family_token,
                direction_token,
                policy_token,
                outcome,
                commit_ref,
                existence,
                provisional,
                selected,
                edge,
                title,
                typed_conflict,
                typed_violation,
                validated_conflict,
                validated_violation,
                keys,
            ] = fields.as_slice()
            else {
                panic!("malformed fixture {label}: expected 15 tab-separated columns");
            };
            assert_eq!(
                [*family_token, *direction_token, *policy_token],
                [
                    family.token(),
                    direction.token(),
                    policy.flag().unwrap_or("default")
                ],
                "malformed fixture {label}: unexpected case identity"
            );
            let invalid = |field: &str, value: &str| -> ! {
                panic!("malformed fixture {label}: invalid {field} {value:?}")
            };
            let pair = |field, value, yes, no| match value {
                value if value == yes => true,
                value if value == no => false,
                _ => invalid(field, value),
            };
            let commit_ref = match *commit_ref {
                DELETE_LANE
                | SURVIVE_LANE
                | "merge/lane/x/from/lane/y"
                | "merge/lane/y/from/lane/x" => commit_ref.to_string(),
                _ => invalid("commit_ref", commit_ref),
            };
            let mut canonical_keys = Vec::new();
            if *keys != "-" {
                for token in keys.split(',') {
                    let key = match token {
                        "existence" => Member::Existence,
                        "edge" if family.edge().is_some() => Member::Edge,
                        "target_field" => Member::TargetField,
                        "peer_title" if family == Family::Unchanged => Member::PeerTitle,
                        _ => invalid("first_parent_keys token", token),
                    };
                    assert!(
                        canonical_keys.last().is_none_or(|last| *last < key),
                        "malformed fixture {label}: duplicate or unordered first_parent_keys token {token}"
                    );
                    canonical_keys.push(key);
                }
            }
            Self {
                label: label.clone(),
                family,
                direction,
                policy,
                staged: pair("outcome", outcome, "staged", "landed"),
                commit_ref,
                live: pair("target_existence", existence, "live", "deleted"),
                provisional: match *provisional {
                    "ours" => Some(Side::Ours),
                    "theirs" => Some(Side::Theirs),
                    "-" => None,
                    _ => invalid("provisional", provisional),
                },
                selected: if pair("target_value_side", selected, "S", "D") {
                    Parent::Survivor
                } else {
                    Parent::Delete
                },
                edge_present: pair("edge_present", edge, "yes", "no"),
                peer_title: if pair("peer_title", title, "edit", "base") {
                    "peer edit"
                } else {
                    "peer"
                },
                typed_conflict: pair(
                    "typed_conflicts",
                    typed_conflict,
                    "T.existence/DeleteVsModify",
                    "-",
                ),
                typed_violation: pair(
                    "typed_violations",
                    typed_violation,
                    "P:blocks:T/DanglingEdge/66",
                    "-",
                ),
                validated_conflict: pair(
                    "validated_conflicts",
                    validated_conflict,
                    "T.existence/DeleteVsModify",
                    "-",
                ),
                validated_violation: pair(
                    "validated_violations",
                    validated_violation,
                    "P:blocks:T/DanglingEdge/66",
                    "-",
                ),
                canonical_keys,
            }
        }
    }

    fn fixture() -> Vec<Case> {
        const BYTES: usize = 4_643;
        const HEADER: &str = concat!(
            "family\tdirection\tpolicy\toutcome\tcommit_ref\ttarget_existence\tprovisional\ttarget_value_side\t",
            "edge_present\tpeer_title\ttyped_conflicts\ttyped_violations\tvalidated_conflicts\tvalidated_violations\t",
            "first_parent_keys"
        );
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/canonical/i25-mr042-ordinary-v1.cases");
        let file = File::open(&path).unwrap_or_else(|error| {
            panic!(
                "fixture open {}: {:?}: {error}",
                path.display(),
                error.kind()
            )
        });
        let metadata = file.metadata().expect("malformed fixture: metadata");
        assert!(
            metadata.is_file(),
            "malformed fixture: expected a regular file"
        );
        let mut bytes = Vec::new();
        file.take((BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .expect("malformed fixture: read failure");
        assert_eq!(bytes.len(), BYTES, "malformed fixture: byte length");
        let text = std::str::from_utf8(&bytes).expect("malformed fixture: UTF-8");
        let mut lines = text
            .strip_suffix('\n')
            .expect("malformed fixture: final LF")
            .split('\n');
        assert_eq!(
            lines.next(),
            Some("i25-mr042-ordinary-v1"),
            "malformed fixture: version"
        );
        assert_eq!(lines.next(), Some(HEADER), "malformed fixture: header");
        let mut rows = Vec::with_capacity(36);
        for family in Family::ALL {
            for direction in Direction::ALL {
                for policy in Policy::ALL {
                    let line_no = rows.len() + 3;
                    let line = lines
                        .next()
                        .unwrap_or_else(|| panic!("malformed fixture: missing row {line_no}"));
                    rows.push(Case::parse(line_no, line, family, direction, policy));
                }
            }
        }
        assert!(
            lines.next().is_none(),
            "malformed fixture: unexpected trailing row"
        );
        rows
    }

    fn field_value(name: &str, value: Value) -> (Aspect, KVal) {
        (Aspect::Field(name.into()), KVal::Value(value))
    }

    fn seed(kind: &str, title: &str) -> S {
        let mut s = S::base();
        s.ok(
            tx(vec![
                node("t", kind, &[("title", t(title))]),
                node("p", "task", &[("title", t("peer"))]),
            ]),
            orch(),
        );
        if kind == "task" {
            s.ok(
                tx(vec![set(TARGET.0, &[("priority", P::Int(1))])]),
                fresh_on("main"),
            );
        }
        s.ok(branch("x", "main"), orch());
        s.ok(branch("y", "main"), orch());
        s.ok(delete(TARGET.0), fresh_on(DELETE_LANE));
        s
    }

    fn survivor_edit(family: Family) -> Stmt {
        match family.edge() {
            Some((src, kind, dst)) => link(src.0, kind, dst.0),
            None => match family {
                Family::Unchanged => set(PEER.0, &[("title", t("peer edit"))]),
                Family::TaskPriority => set(TARGET.0, &[("priority", P::Int(0))]),
                Family::NoteTitle => set(TARGET.0, &[("title", t("new"))]),
                _ => unreachable!("edge families have an edge"),
            },
        }
    }

    fn raw_pairs(
        keys: impl IntoIterator<Item = Key>,
        before: &State,
        after: &State,
        label: &str,
    ) -> Changeset {
        let mut expected = BTreeMap::new();
        for key in keys {
            let pair = (before.kstate(&key), after.kstate(&key));
            assert_ne!(pair.0, pair.1, "{label}: expected stored no-op at {key:?}");
            assert!(
                expected.insert(key, pair).is_none(),
                "{label}: duplicate expected stored key"
            );
        }
        expected
    }

    struct Held {
        base_seq: u64,
        delete_seq: u64,
        survivor_seq: u64,
        base: Rc<State>,
        delete: Rc<State>,
        survivor: Rc<State>,
    }

    impl Held {
        fn seq(&self, parent: Parent) -> u64 {
            match parent {
                Parent::Delete => self.delete_seq,
                Parent::Survivor => self.survivor_seq,
            }
        }

        fn view(&self, parent: Parent) -> &State {
            match parent {
                Parent::Delete => &self.delete,
                Parent::Survivor => &self.survivor,
            }
        }

        fn check(s: &S, case: &Case) -> Self {
            let label = &case.label;
            let family = case.family;
            let base_seq = tip(s, "main").expect("held base");
            let delete_seq = tip(s, DELETE_LANE).expect("held deletion");
            let survivor_seq = tip(s, SURVIVE_LANE).expect("held survivor");
            let base = state(s, "main");
            let delete = state(s, DELETE_LANE);
            let survivor = state(s, SURVIVE_LANE);
            assert_ne!(delete_seq, survivor_seq, "{label}: distinct held tips");
            for seq in [delete_seq, survivor_seq] {
                assert_eq!(
                    s.st.dag.commits[&seq].parents,
                    [base_seq],
                    "{label}: held parent of s{seq}"
                );
            }

            let kind = family.target_kind();
            let base_target = &base.nodes[&TARGET];
            let base_peer = &base.nodes[&PEER];
            assert_eq!(base.nodes.len(), 2, "{label}: two held nodes");
            assert_ne!(
                base_target.uid, base_peer.uid,
                "{label}: distinct held UIDs"
            );
            assert!(base.schema_conflicts.is_empty(), "{label}: plain schema");
            for (id, node, kind, title) in [
                (
                    TARGET,
                    base_target,
                    kind,
                    if kind == "task" { "target" } else { "old" },
                ),
                (PEER, base_peer, "task", "peer"),
            ] {
                assert_eq!(node.uid, s.st.alloc.uid(id), "{label}: UID for {id:?}");
                assert_eq!(node.kind, kind, "{label}: kind for {id:?}");
                assert!(
                    node.live()
                        && node.parent.is_none()
                        && node.order.is_none()
                        && node.body.is_none()
                        && node.conflicts.is_empty()
                        && node.out.is_empty(),
                    "{label}: plain root with no edges, body or conflicts at {id:?}"
                );
                assert_eq!(
                    node.get(&base.schema, &Aspect::Status),
                    None,
                    "{label}: initial status"
                );
                let mut fields = BTreeMap::from([("title".into(), Value::Text(title.into()))]);
                if id == TARGET && kind == "task" {
                    fields.insert("priority".into(), Value::Enum("P1".into()));
                }
                assert_eq!(node.fields, fields, "{label}: held fields at {id:?}");
            }

            let tomb = Tomb {
                reason: Some("gone".into()),
                replaced_by: None,
            };
            let mut expected_delete = (*base).clone();
            expected_delete.nodes.get_mut(&TARGET).unwrap().tomb = Some(tomb);
            assert_eq!(
                *delete, expected_delete,
                "{label}: plain deletion and all retained values"
            );
            let existence = Member::Existence.key(family);
            assert_eq!(
                s.st.dag.commits[&delete_seq].changeset,
                raw_pairs([existence.clone()], &base, &expected_delete, label),
                "{label}: exact held deletion operation"
            );

            let mut expected_survivor = (*base).clone();
            let edited = family.edited_key().key(family);
            let value = match family {
                Family::Outgoing | Family::Incoming | Family::Historical => {
                    KVal::Edge(EdgeProps::default())
                }
                Family::Unchanged => KVal::Value(Value::Text("peer edit".into())),
                Family::TaskPriority => KVal::Value(Value::Enum("P0".into())),
                Family::NoteTitle => KVal::Value(Value::Text("new".into())),
            };
            let Key::Node(owner, aspect) = &edited else {
                unreachable!("ordinary node key")
            };
            expected_survivor.nodes.get_mut(owner).unwrap().set_kstate(
                &expected_survivor.schema,
                aspect,
                KState::Plain(Some(value)),
            );
            assert_eq!(
                *survivor, expected_survivor,
                "{label}: plain survivor with precisely the declared edit"
            );
            assert_eq!(
                s.st.dag.commits[&survivor_seq].changeset,
                raw_pairs([edited], &base, &expected_survivor, label),
                "{label}: exact held survivor operation"
            );
            let live = KState::Plain(Some(KVal::Live(kind.into())));
            assert_eq!(base.kstate(&existence), live, "{label}: base existence");
            assert_eq!(
                survivor.kstate(&existence),
                live,
                "{label}: survivor existence stayed live and equal to base"
            );
            Self {
                base_seq,
                delete_seq,
                survivor_seq,
                base,
                delete,
                survivor,
            }
        }
    }

    fn image(family: Family, survivor: bool) -> Image {
        let title = match (
            family.target_kind(),
            survivor && family == Family::NoteTitle,
        ) {
            ("task", _) => "target",
            ("note", true) => "new",
            _ => "old",
        };
        let mut image = BTreeMap::from([field_value("title", Value::Text(title.into()))]);
        if family.target_kind() == "task" {
            let priority = if survivor && family == Family::TaskPriority {
                "P0"
            } else {
                "P1"
            };
            let (field, value) = field_value("priority", Value::Enum(priority.into()));
            image.insert(field, value);
        }
        image
    }

    fn candidate(case: &Case, held: &Held) -> State {
        let family = case.family;
        let selected = family.selected(case.policy);
        assert_eq!(
            selected, case.selected,
            "{}: selected whole-node side",
            case.label
        );
        let mut candidate = (*held.base).clone();
        let mut target = held.view(selected).nodes[&TARGET].clone();
        if family.has_conflict() {
            let live = KVal::Live(family.target_kind().into());
            let side = |parent| match parent {
                Parent::Delete => KVal::Deleted {
                    kind: family.target_kind().into(),
                    reason: Some("gone".into()),
                    replaced_by: None,
                },
                Parent::Survivor => live.clone(),
            };
            let side_image = |parent| (parent == Parent::Survivor).then(|| image(family, true));
            let [ours, theirs] = case.direction.parents();
            target.conflicts.insert(
                Aspect::Existence,
                Conflict {
                    class: CONFLICT.into(),
                    base: Some(live.clone()),
                    ours: Some(side(ours)),
                    theirs: Some(side(theirs)),
                    prov: Some(if selected == ours {
                        Side::Ours
                    } else {
                        Side::Theirs
                    }),
                    images: [
                        Some(image(family, false)),
                        side_image(ours),
                        side_image(theirs),
                    ],
                },
            );
        }
        candidate.nodes.insert(TARGET, target);
        candidate
            .nodes
            .insert(PEER, held.survivor.nodes[&PEER].clone());
        candidate
    }

    // The raw map uses actual row members, including the cold priority retained by a deleted Task.
    // The fixture instead pins the keys of the canonical comparison, where that priority is absent.
    fn stored_members(case: &Case, first: Parent) -> &'static [Member] {
        use Member::{Edge, Existence, PeerTitle, TargetField};
        let moved = case.family.selected(case.policy) != first;
        match (case.family, first, moved) {
            (Family::Outgoing, _, true) => &[Existence, Edge],
            (Family::Incoming | Family::Historical, Parent::Delete, _) => &[Edge],
            (Family::Unchanged, Parent::Delete, _) => &[PeerTitle],
            (Family::TaskPriority | Family::NoteTitle, _, true) => &[Existence, TargetField],
            _ => &[Existence],
        }
    }

    fn canonical_key(state: &State, key: &Key) -> CKey {
        let Key::Node(n, aspect) = key else {
            unreachable!("ordinary node key")
        };
        canon::node_ckey(
            state.nodes[n].uid,
            aspect,
            &|dst| state.nodes[&dst].uid,
            false,
        )
    }

    fn canonical_delta(s: &S, case: &Case, first: &State, child: &State) {
        let project = |state: &State| {
            let uid = |n| {
                state
                    .nodes
                    .get(&n)
                    .map_or_else(|| s.st.alloc.uid(n), |node| node.uid)
            };
            canon::canonical_state(state, &uid)
        };
        let before = project(first);
        let after = project(child);
        let changed: BTreeSet<_> = before
            .keys()
            .chain(after.keys())
            .filter(|&key| before.get(key) != after.get(key))
            .cloned()
            .collect();
        let wanted: BTreeSet<_> = case
            .canonical_keys
            .iter()
            .map(|&member| canonical_key(first, &member.key(case.family)))
            .collect();
        assert_eq!(
            wanted.len(),
            case.canonical_keys.len(),
            "{}: canonical key binding is injective",
            case.label
        );
        assert_eq!(
            changed, wanted,
            "{}: canonical first-parent key set",
            case.label
        );
    }

    fn check_phase(
        case: &Case,
        phase: &str,
        actual: &i25p::Result,
        expected: &i25p::Projection,
        expected_conflicts: bool,
        expected_violations: bool,
        held: &Held,
    ) {
        let label = &case.label;
        let existence = Member::Existence.key(case.family);
        let conflicts: Vec<_> = expected_conflicts
            .then(|| {
                (
                    canonical_key(&held.base, &existence),
                    existence,
                    CONFLICT.into(),
                )
            })
            .into_iter()
            .collect();
        assert_eq!(actual.conflicts, conflicts, "{label}: {phase} conflicts");

        let violations: Vec<_> = expected_violations
            .then(|| {
                let key = Family::Incoming.edge_key().unwrap();
                (Some(canonical_key(&held.base, &key)), Some(key), VIOLATION)
            })
            .into_iter()
            .collect();
        let observed: Vec<_> = actual
            .violations
            .iter()
            .map(|(key, violation)| {
                (
                    key.clone(),
                    violation.key.clone(),
                    (violation.class, violation.code),
                )
            })
            .collect();
        assert_eq!(observed, violations, "{label}: {phase} violations");

        let target = &actual.state.nodes[&held.base.nodes[&TARGET].uid];
        assert_eq!(target.live, case.live, "{label}: {phase} target existence");
        let (value, provisional) = match actual.state.values.get(&canonical_key(
            &held.base,
            &Member::Existence.key(case.family),
        )) {
            Some(canon::CVal::Conflict { prov, .. }) => ("conflict", *prov),
            Some(canon::CVal::Plain(_)) => ("plain", None),
            other => panic!("{label}: {phase} missing target existence: {other:?}"),
        };
        assert_eq!(
            provisional, case.provisional,
            "{label}: {phase} provisional side ({value})"
        );
        let edge_present = case.family.edge_key().is_some_and(|edge| {
            actual
                .state
                .values
                .contains_key(&canonical_key(&held.base, &edge))
        });
        assert_eq!(
            edge_present, case.edge_present,
            "{label}: {phase} family edge"
        );
        assert_eq!(
            actual.state, *expected,
            "{label}: {phase} complete projection (including ordered sides and images)"
        );
    }

    fn check_reply(case: &Case, reply: &Reply, validated: &i25p::Result, base_seq: u64) {
        let label = &case.label;
        let [dst, src] = case.direction.refs();
        let (outcome, exit, disposition, stage) = if case.staged {
            (Outcome::Staged, 6, "staged", Some(case.commit_ref.as_str()))
        } else {
            (Outcome::Ok, 0, "landed", None)
        };
        assert_eq!(
            reply.outcome, outcome,
            "{label}: command disposition {:?}",
            reply.error
        );
        assert_eq!(reply.exit, exit, "{label}: command exit");
        assert_eq!(
            reply.branch.as_deref(),
            Some(dst),
            "{label}: outer reply branch"
        );
        let result = data(reply);
        assert_eq!(
            (result.src.as_str(), result.into.as_str()),
            (src, dst),
            "{label}: command ref names"
        );
        assert_eq!(result.outcome, disposition, "{label}: reported disposition");
        assert_eq!(result.lca, [base_seq], "{label}: reported single base");
        assert!(
            !result.virtual_base && result.sync.is_none(),
            "{label}: standalone direct command"
        );
        assert_eq!(result.staging_ref.as_deref(), stage, "{label}: stage name");
        let conflicts: Vec<_> = case
            .validated_conflict
            .then(|| (format!("#{}.existence", TARGET.0), CONFLICT.into()))
            .into_iter()
            .collect();
        assert_eq!(result.conflicts, conflicts, "{label}: reported conflicts");
        let violations: Vec<_> = result
            .violations
            .iter()
            .map(|v| (&v.key, (v.class.as_str(), v.code)))
            .collect();
        let edge = format!("edge:#{}:blocks:#{}", PEER.0, TARGET.0);
        let expected: Vec<_> = case
            .validated_violation
            .then_some((&edge, VIOLATION))
            .into_iter()
            .collect();
        assert_eq!(violations, expected, "{label}: reported violations");
        assert_eq!(
            result
                .violations
                .iter()
                .map(|v| (&v.description, &v.suggested))
                .collect::<Vec<_>>(),
            validated
                .violations
                .iter()
                .map(|(_, v)| (&v.description, &v.suggested))
                .collect::<Vec<_>>(),
            "{label}: reported diagnostic details"
        );
    }

    fn refs(s: &S) -> BTreeMap<String, Option<u64>> {
        s.st.dag
            .live_refs()
            .map(|r| (r.name.clone(), r.tip))
            .collect()
    }

    fn exercise(mut s: S, case: &Case) {
        let label = &case.label;
        let held = Held::check(&s, case);
        let parents = case.direction.parents();
        let [dst_seq, src_seq] = parents.map(|parent| held.seq(parent));
        let [dst, src] = case.direction.refs();
        let first = held.view(parents[0]);
        let second = held.view(parents[1]);
        let policy = case.policy.flag();
        let cmd = policy.map_or_else(|| merge(src, dst), |flag| merge_p(src, dst, flag));
        let mut expected_refs = refs(&s);
        let stage = format!("merge/{dst}/from/{src}");
        assert!(
            !expected_refs.contains_key(&stage),
            "{label}: no preexisting stage"
        );
        let mut expected_ids: BTreeSet<_> = s.st.dag.commits.keys().copied().collect();
        let expected = candidate(case, &held);

        let (reply, frames) = i25p::capture(|| s.run(cmd, fresh_on(dst)));
        let [frame] = frames.as_slice() else {
            panic!(
                "{label}: expected one direct merge frame, got {}",
                frames.len()
            );
        };
        assert_eq!(
            frame.context.op,
            Op::Merge,
            "{label}: direct merge operation"
        );
        assert_eq!(
            frame.context.policy.as_deref(),
            policy,
            "{label}: actual policy flag"
        );
        assert!(
            !frame.context.strict && !frame.context.dst_main && !frame.context.dst_plan,
            "{label}: ordinary non-strict lane merge"
        );
        assert!(
            frame.context.auto.is_empty(),
            "{label}: no configured automatic overrides"
        );
        let project = |state: &State| i25p::project(state, &|n| s.st.alloc.uid(n));
        assert_eq!(
            frame.raw,
            [&*held.base, first, second].map(project),
            "{label}: ordered held inputs"
        );
        assert_eq!(
            frame.effective.as_ref(),
            Some(&frame.raw),
            "{label}: unchanged effective inputs"
        );

        let typed = frame.typed.as_ref().expect("EP-MG typed result");
        let validated = frame.validated.as_ref().expect("EP-WD validated result");
        let projected = project(&expected);
        check_phase(
            case,
            "EP-MG",
            typed,
            &projected,
            case.typed_conflict,
            case.typed_violation,
            &held,
        );
        assert!(
            typed.violations.is_empty(),
            "{label}: validation diagnostics are absent at EP-MG"
        );
        assert_eq!(
            frame.validation_entry.as_ref(),
            Some(typed),
            "{label}: EP-WD entry"
        );
        check_phase(
            case,
            "EP-WD",
            validated,
            &projected,
            case.validated_conflict,
            case.validated_violation,
            &held,
        );
        assert_eq!(
            validated.conflicts, typed.conflicts,
            "{label}: EP-WD preserves conflict set"
        );
        check_reply(case, &reply, validated, held.base_seq);

        let actual_ref = if case.staged { stage.as_str() } else { dst };
        assert_eq!(case.commit_ref, actual_ref, "{label}: specified commit ref");
        let child_seq = reply
            .commit
            .unwrap_or_else(|| panic!("{label}: no merge commit"));
        assert_eq!(
            reply.rev_new,
            Some(child_seq),
            "{label}: reported new revision"
        );
        assert!(
            expected_ids.insert(child_seq),
            "{label}: new commit identity"
        );
        assert_eq!(
            s.st.dag.commits.keys().copied().collect::<BTreeSet<_>>(),
            expected_ids,
            "{label}: exactly one new commit"
        );
        expected_refs.insert(actual_ref.into(), Some(child_seq));
        assert_eq!(refs(&s), expected_refs, "{label}: exact ref names and tips");
        let commit = &s.st.dag.commits[&child_seq];
        assert_eq!(commit.kind, "merge", "{label}: new commit kind");
        assert_eq!(
            commit.parents,
            [dst_seq, src_seq],
            "{label}: ordered commit parents"
        );
        assert_eq!(
            commit.ref_id,
            s.st.dag.live(actual_ref).unwrap().id,
            "{label}: commit ref identity"
        );

        let materialized_first = s.st.dag.state_at(Some(commit.parents[0]), &s.st.alloc);
        assert_eq!(
            *materialized_first, *first,
            "{label}: materialized first parent is held destination"
        );
        let child = state(&s, actual_ref);
        assert_eq!(*child, expected, "{label}: complete materialized child");
        assert_eq!(
            project(&child),
            validated.state,
            "{label}: materialized / validated projection"
        );
        assert_eq!(
            child.nodes[&PEER].text("title"),
            Some(case.peer_title),
            "{label}: peer title"
        );

        let members = stored_members(case, parents[0]);
        let wanted = raw_pairs(
            members.iter().map(|member| member.key(case.family)),
            first,
            &expected,
            label,
        );
        assert_eq!(
            commit.changeset, wanted,
            "{label}: stored first-parent operation map"
        );
        let records: Vec<Violation> = validated
            .violations
            .iter()
            .map(|(_, v)| v.clone())
            .collect();
        assert_eq!(
            commit.violations, records,
            "{label}: separate persisted violations"
        );
        canonical_delta(&s, case, &materialized_first, &child);
    }

    pub(super) fn check(family: Family) {
        let cases = fixture();
        let cases: Vec<_> = cases.iter().filter(|case| case.family == family).collect();
        assert_eq!(cases.len(), 6, "{}: fixture family product", family.token());
        let kind = family.target_kind();
        let mut held = seed(kind, if kind == "task" { "target" } else { "old" });
        held.ok(tx(vec![survivor_edit(family)]), fresh_on(SURVIVE_LANE));
        for case in cases {
            exercise(
                S {
                    st: held.st.clone(),
                },
                case,
            );
        }
    }

    const ORIGINAL_TASK_BODY: &str = "Original task body.\n";
    const EDITED_TASK_BODY: &str = "Edited task body.\nSecond line.\n";

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(super) enum Nonfield {
        Hierarchy,
        Body,
        Status,
        Counter,
    }

    impl Nonfield {
        fn token(self) -> &'static str {
            match self {
                Self::Hierarchy => "hierarchy",
                Self::Body => "body",
                Self::Status => "status",
                Self::Counter => "counter",
            }
        }

        fn target(self) -> Nid {
            if self == Self::Hierarchy {
                Nid(3)
            } else {
                TARGET
            }
        }

        fn write(self, target: Nid) -> Cmd {
            match self {
                Self::Hierarchy => tx(vec![Stmt::Move {
                    target: Target::Id(target),
                    under: Some(Target::Id(PEER)),
                    position: Some(crate::tx::Position::First),
                }]),
                Self::Body => tx(vec![task_body(target, EDITED_TASK_BODY)]),
                Self::Status => tx(vec![set(target.0, &[("status", t("in_progress"))])]),
                Self::Counter => tx(vec![Stmt::Set {
                    target: Target::Id(target),
                    fields: vec![],
                    incr: vec![("reopen_count".into(), 1)],
                    body: None,
                    guard: None,
                }]),
            }
        }

        fn edit(self, target: Nid, survivor: &State) -> (Key, KVal) {
            let (aspect, value) = match self {
                Self::Hierarchy => {
                    let order = survivor.nodes[&target].order.clone();
                    assert!(order.is_some(), "hierarchy: survivor child has an order");
                    (
                        Aspect::Hierarchy,
                        KVal::Hierarchy {
                            parent: Some(PEER),
                            order,
                        },
                    )
                }
                Self::Body => (Aspect::Body, task_text(EDITED_TASK_BODY)),
                Self::Status => (Aspect::Status, edited_status()),
                Self::Counter => (
                    Aspect::Counter("reopen_count".into()),
                    KVal::Value(Value::Counter(1)),
                ),
            };
            (Key::Node(target, aspect), value)
        }

        fn image(self, edited: bool) -> Image {
            let mut image = Image::from([field_value("title", Value::Text("target".into()))]);
            match (self, edited) {
                (Self::Body, false) => image.insert(Aspect::Body, task_text(ORIGINAL_TASK_BODY)),
                (Self::Body, true) => image.insert(Aspect::Body, task_text(EDITED_TASK_BODY)),
                (Self::Status, true) => image.insert(Aspect::Status, edited_status()),
                (Self::Counter, true) => image.insert(
                    Aspect::Counter("reopen_count".into()),
                    KVal::Value(Value::Counter(1)),
                ),
                _ => None,
            };
            image
        }
    }

    fn task_body(target: Nid, text: &str) -> Stmt {
        Stmt::Set {
            target: Target::Id(target),
            fields: vec![],
            incr: vec![],
            body: Some(Some(text.into())),
            guard: None,
        }
    }

    fn task_text(text: &str) -> KVal {
        KVal::Body(crate::state::Body::Text(text.into()))
    }

    fn edited_status() -> KVal {
        KVal::Status {
            status: "in_progress".into(),
            resolution: "none".into(),
        }
    }

    fn task_tomb() -> Tomb {
        Tomb {
            reason: Some("gone".into()),
            replaced_by: None,
        }
    }

    fn task_existence(side: Parent) -> KVal {
        match side {
            Parent::Survivor => KVal::Live("task".into()),
            Parent::Delete => {
                let Tomb {
                    reason,
                    replaced_by,
                } = task_tomb();
                KVal::Deleted {
                    kind: "task".into(),
                    reason,
                    replaced_by,
                }
            }
        }
    }

    fn nonfield_fork(family: Nonfield) -> (S, Held, (Key, KVal)) {
        let label = family.token();
        let target = family.target();
        let mut s = S::base();
        let old_parent = Nid(1);
        let mut nodes = BTreeMap::from([(target, "target"), (PEER, "peer")]);
        let create = if family == Nonfield::Hierarchy {
            nodes.insert(old_parent, "parent");
            vec![
                task("p1", "parent"),
                task("p2", "peer"),
                Stmt::Create {
                    name: Some("t".into()),
                    kind: "task".into(),
                    fields: vec![("title".into(), t("target"))],
                    body: None,
                    under: Some(Target::Var("p1".into())),
                    position: None,
                    edges_out: vec![],
                    edges_in: vec![],
                },
            ]
        } else {
            vec![task("t", "target"), task("p", "peer")]
        };
        s.ok(tx(create), orch());
        if family == Nonfield::Body {
            s.ok(
                tx(vec![task_body(target, ORIGINAL_TASK_BODY)]),
                fresh_on("main"),
            );
        }
        let base_seq = tip(&s, "main").expect("held base");
        let base = state(&s, "main");
        assert_eq!(
            base.nodes.keys().copied().collect::<Vec<_>>(),
            nodes.keys().copied().collect::<Vec<_>>(),
            "{label}: held node set"
        );
        let mut uids = BTreeSet::new();
        for (nid, title) in nodes {
            let node = &base.nodes[&nid];
            assert_eq!(node.uid, s.st.alloc.uid(nid), "{label}: UID for {nid:?}");
            assert!(uids.insert(node.uid), "{label}: distinct UIDs");
            assert_eq!(node.kind, "task", "{label}: kind for {nid:?}");
            assert!(
                node.tomb.is_none() && node.out.is_empty() && node.conflicts.is_empty(),
                "{label}: plain live Task at {nid:?}"
            );
            assert_eq!(
                (node.status.as_str(), node.resolution.as_str()),
                ("open", "none"),
                "{label}: semantic default status at {nid:?}"
            );
            assert_eq!(
                node.fields,
                BTreeMap::from([("title".into(), Value::Text(title.into()))]),
                "{label}: title and no stored counter or other field at {nid:?}"
            );
            let has_parent = family == Nonfield::Hierarchy && nid == target;
            assert_eq!(
                node.parent,
                has_parent.then_some(old_parent),
                "{label}: base parent at {nid:?}"
            );
            assert_eq!(
                node.order, None,
                "{label}: unpositioned base Task at {nid:?}"
            );
            let body = (family == Nonfield::Body && nid == target)
                .then(|| crate::state::Body::Text(ORIGINAL_TASK_BODY.into()));
            assert_eq!(node.body, body, "{label}: base body at {nid:?}");
        }
        assert!(base.schema_conflicts.is_empty(), "{label}: plain schema");

        s.ok(branch("x", "main"), orch());
        s.ok(branch("y", "main"), orch());
        s.ok(delete(target.0), fresh_on(DELETE_LANE));
        s.ok(family.write(target), fresh_on(SURVIVE_LANE));
        let delete_seq = tip(&s, DELETE_LANE).expect("held deletion");
        let survivor_seq = tip(&s, SURVIVE_LANE).expect("held survivor");
        assert_ne!(delete_seq, survivor_seq, "{label}: distinct tips");
        assert_eq!(tip(&s, "main"), Some(base_seq), "{label}: stable base ref");
        for seq in [delete_seq, survivor_seq] {
            assert_eq!(
                s.st.dag.commits[&seq].parents,
                [base_seq],
                "{label}: sibling tip s{seq}"
            );
        }
        let delete = state(&s, DELETE_LANE);
        let survivor = state(&s, SURVIVE_LANE);
        let mut expected_delete = (*base).clone();
        let deleted = expected_delete.nodes.get_mut(&target).unwrap();
        deleted.tomb = Some(task_tomb());
        deleted.body = None;
        deleted.parent = None;
        deleted.order = None;
        assert_eq!(
            *delete, expected_delete,
            "{label}: exact plain deletion and unchanged peers"
        );
        let existence = Key::Node(target, Aspect::Existence);
        let live = KState::Plain(Some(task_existence(Parent::Survivor)));
        assert_eq!(
            base.kstate(&existence),
            live,
            "{label}: base plain existence"
        );
        assert_eq!(
            survivor.kstate(&existence),
            live,
            "{label}: survivor plain existence"
        );
        assert_eq!(
            delete.kstate(&existence),
            KState::Plain(Some(task_existence(Parent::Delete))),
            "{label}: plain tombstone and deletion metadata"
        );
        let cleared = match family {
            Nonfield::Hierarchy => Some(Aspect::Hierarchy),
            Nonfield::Body => Some(Aspect::Body),
            Nonfield::Status | Nonfield::Counter => None,
        };
        let deletion_keys = std::iter::once(existence.clone())
            .chain(cleared.map(|aspect| Key::Node(target, aspect)));
        assert_eq!(
            s.st.dag.commits[&delete_seq].changeset,
            raw_pairs(deletion_keys, &base, &expected_delete, label),
            "{label}: exact raw deletion key changes"
        );

        let edit = family.edit(target, &survivor);
        let (key, value) = &edit;
        assert_eq!(
            survivor.kstate(key),
            KState::Plain(Some(value.clone())),
            "{label}: exact held survivor value"
        );
        let Key::Node(owner, aspect) = key else {
            unreachable!("ordinary node edit");
        };
        let mut expected_survivor = (*base).clone();
        expected_survivor.nodes.get_mut(owner).unwrap().set_kstate(
            &expected_survivor.schema,
            aspect,
            KState::Plain(Some(value.clone())),
        );
        assert_eq!(
            *survivor, expected_survivor,
            "{label}: exact raw survivor and unchanged remainder"
        );
        assert_eq!(
            s.st.dag.commits[&survivor_seq].changeset,
            raw_pairs([key.clone()], &base, &expected_survivor, label),
            "{label}: exact raw survivor operation"
        );

        let project = |state: &State| canon::canonical_state(state, &|nid| s.st.alloc.uid(nid));
        let before = project(&base);
        let after = project(&survivor);
        let expected = project(&expected_survivor);
        let existence = canonical_key(&base, &existence);
        let deleted = project(&delete);
        let retained_title =
            canonical_key(&base, &Key::Node(target, Aspect::Field("title".into())));
        let deleted_target_keys: BTreeSet<_> = deleted
            .keys()
            .filter(|key| matches!(key, CKey::Node { uid, .. } if *uid == base.nodes[&target].uid))
            .cloned()
            .collect();
        assert_eq!(
            deleted_target_keys,
            BTreeSet::from([existence.clone(), retained_title]),
            "{label}: canonical tombstone keeps only existence and title"
        );
        assert!(
            matches!(before.get(&existence), Some(canon::CVal::Plain(_))),
            "{label}: canonical plain existence"
        );
        assert_eq!(
            before[&existence], after[&existence],
            "{label}: equal canonical live existence"
        );
        assert_ne!(
            before[&existence], deleted[&existence],
            "{label}: canonical tombstone"
        );
        let edited_key = canonical_key(&base, key);
        let changed: BTreeSet<_> = before
            .keys()
            .chain(after.keys())
            .filter(|&key| before.get(key) != after.get(key))
            .cloned()
            .collect();
        assert_eq!(
            changed,
            BTreeSet::from([edited_key.clone()]),
            "{label}: singleton canonical survivor delta"
        );
        match aspect {
            Aspect::Status | Aspect::Counter(_) => {
                assert!(
                    !before.contains_key(&edited_key),
                    "{label}: canonical default omitted"
                );
            }
            _ => assert!(
                before.contains_key(&edited_key),
                "{label}: canonical base edit key"
            ),
        }
        assert_eq!(
            after.get(&edited_key),
            expected.get(&edited_key),
            "{label}: exact canonical survivor value"
        );
        if matches!(aspect, Aspect::Counter(_)) {
            assert_eq!(
                after.get(&edited_key),
                Some(&canon::CVal::Counter(1)),
                "{label}: canonical counter total"
            );
        }
        (
            s,
            Held {
                base_seq,
                delete_seq,
                survivor_seq,
                base,
                delete,
                survivor,
            },
            edit,
        )
    }

    #[derive(Clone, Copy)]
    struct TaskPolicyRow {
        direction: Direction,
        policy: Policy,
        selected: Parent,
        provisional: Side,
    }

    impl TaskPolicyRow {
        const ALL: [Self; 4] = [
            Self {
                direction: Direction::DstDelete,
                policy: Policy::Default,
                selected: Parent::Delete,
                provisional: Side::Ours,
            },
            Self {
                direction: Direction::DstDelete,
                policy: Policy::Resurrect,
                selected: Parent::Survivor,
                provisional: Side::Theirs,
            },
            Self {
                direction: Direction::SrcDelete,
                policy: Policy::Default,
                selected: Parent::Delete,
                provisional: Side::Theirs,
            },
            Self {
                direction: Direction::SrcDelete,
                policy: Policy::Resurrect,
                selected: Parent::Survivor,
                provisional: Side::Ours,
            },
        ];
    }

    fn check_task_phase(
        label: &str,
        phase: &str,
        actual: &i25p::Result,
        expected: &i25p::Projection,
        conflict: &(CKey, Key, String),
    ) {
        assert_eq!(
            actual.conflicts.as_slice(),
            std::slice::from_ref(conflict),
            "{label} {phase} conflicts"
        );
        assert!(actual.violations.is_empty(), "{label} {phase} violations");
        assert_eq!(
            &actual.state, expected,
            "{label} {phase} complete projection (ordered sides, images and provisional state)"
        );
    }

    fn exercise_nonfield(
        mut s: S,
        held: &Held,
        family: Nonfield,
        row: TaskPolicyRow,
        edit: &(Key, KVal),
    ) {
        let policy = row.policy.flag();
        let label = format!(
            "{} {}/{}",
            family.token(),
            row.direction.token(),
            policy.unwrap_or("default")
        );
        let target = family.target();
        let key = Key::Node(target, Aspect::Existence);
        let conflict_key = canonical_key(&held.base, &key);
        let [ours, theirs] = row.direction.parents();
        let side_image = |side| (side == Parent::Survivor).then(|| family.image(true));
        let conflict = Conflict {
            class: CONFLICT.into(),
            base: Some(task_existence(Parent::Survivor)),
            ours: Some(task_existence(ours)),
            theirs: Some(task_existence(theirs)),
            prov: Some(row.provisional),
            images: [
                Some(family.image(false)),
                side_image(ours),
                side_image(theirs),
            ],
        };
        let mut expected = (*held.base).clone();
        let mut node = held.view(row.selected).nodes[&target].clone();
        node.conflicts.insert(Aspect::Existence, conflict.clone());
        expected.nodes.insert(target, node);
        let conflicts = (conflict_key, key, CONFLICT.into());

        let [dst, src] = row.direction.refs();
        let mut expected_refs = refs(&s);
        assert!(
            !expected_refs.contains_key(&format!("merge/{dst}/from/{src}")),
            "{label}: no preexisting stage"
        );
        let mut expected_ids: BTreeSet<_> = s.st.dag.commits.keys().copied().collect();
        let cmd = policy.map_or_else(|| merge(src, dst), |flag| merge_p(src, dst, flag));
        let (reply, frames) = i25p::capture(|| s.run(cmd, fresh_on(dst)));
        let [frame] = frames.as_slice() else {
            panic!(
                "{label}: expected one direct merge frame, got {}",
                frames.len()
            );
        };
        assert_eq!(frame.context.op, Op::Merge, "{label}: merge operation");
        assert_eq!(
            frame.context.policy.as_deref(),
            policy,
            "{label}: actual policy flag"
        );
        assert!(
            !frame.context.strict && !frame.context.dst_main && !frame.context.dst_plan,
            "{label}: ordinary non-strict lane merge"
        );
        assert!(
            frame.context.auto.is_empty(),
            "{label}: no configured automatic overrides"
        );
        let project = |state: &State| i25p::project(state, &|nid| s.st.alloc.uid(nid));
        assert_eq!(
            frame.raw,
            [&*held.base, held.view(ours), held.view(theirs)].map(project),
            "{label}: ordered base/destination/source"
        );
        assert_eq!(
            frame.effective.as_ref(),
            Some(&frame.raw),
            "{label}: no re-key substitution"
        );
        let typed = frame
            .typed
            .as_ref()
            .unwrap_or_else(|| panic!("{label}: missing EP-MG result"));
        let validated = frame
            .validated
            .as_ref()
            .unwrap_or_else(|| panic!("{label}: missing EP-WD result"));
        let projection = project(&expected);
        check_task_phase(&label, "EP-MG", typed, &projection, &conflicts);
        assert_eq!(
            frame.validation_entry.as_ref(),
            Some(typed),
            "{label}: EP-WD entry"
        );
        check_task_phase(&label, "EP-WD", validated, &projection, &conflicts);

        assert_eq!(
            reply.outcome,
            Outcome::Ok,
            "{label}: command disposition {:?}",
            reply.error
        );
        assert_eq!(reply.exit, 0, "{label}: command exit");
        assert_eq!(reply.branch.as_deref(), Some(dst), "{label}: reply branch");
        let result = data(&reply);
        assert_eq!(
            (result.into.as_str(), result.src.as_str()),
            (dst, src),
            "{label}: reply refs"
        );
        assert_eq!(result.outcome, "landed", "{label}: merge disposition");
        assert_eq!(result.lca, [held.base_seq], "{label}: one held LCA");
        assert!(
            !result.virtual_base && result.sync.is_none(),
            "{label}: real base without sync"
        );
        assert_eq!(
            result.conflicts,
            [(format!("#{}.existence", target.0), CONFLICT.into())],
            "{label}: reply conflict"
        );
        assert!(
            result.violations.is_empty() && result.staging_ref.is_none(),
            "{label}: no violations or stage"
        );

        let seq = reply
            .commit
            .unwrap_or_else(|| panic!("{label}: no merge commit"));
        assert_eq!(reply.rev_new, Some(seq), "{label}: reported new revision");
        assert!(expected_ids.insert(seq), "{label}: new commit identity");
        assert_eq!(
            s.st.dag.commits.keys().copied().collect::<BTreeSet<_>>(),
            expected_ids,
            "{label}: exactly one new commit"
        );
        expected_refs.insert(dst.into(), Some(seq));
        assert_eq!(
            refs(&s),
            expected_refs,
            "{label}: only destination ref advances"
        );
        let commit = &s.st.dag.commits[&seq];
        assert_eq!(commit.kind, "merge", "{label}: commit kind");
        assert_eq!(
            commit.parents,
            [held.seq(ours), held.seq(theirs)],
            "{label}: ordered commit parents"
        );
        assert_eq!(
            commit.ref_id,
            s.st.dag.live(dst).unwrap().id,
            "{label}: commit ref identity"
        );
        assert!(
            commit.violations.is_empty(),
            "{label}: persisted violations"
        );

        let child = state(&s, dst);
        assert_eq!(
            child.nodes.keys().collect::<Vec<_>>(),
            held.base.nodes.keys().collect::<Vec<_>>(),
            "{label}: materialized node set"
        );
        for (nid, peer) in held.base.nodes.iter().filter(|(nid, _)| **nid != target) {
            assert_eq!(
                &child.nodes[nid], peer,
                "{label}: exact materialized peer {nid:?}"
            );
        }
        let node = &child.nodes[&target];
        assert_eq!(
            node.conflicts,
            BTreeMap::from([(Aspect::Existence, conflict)]),
            "{label}: materialized ordered sides, images and provisional side"
        );
        if row.selected == Parent::Survivor {
            assert!(node.tomb.is_none(), "{label}: selected live Task");
            assert_eq!(
                child.kstate(&edit.0),
                KState::Plain(Some(edit.1.clone())),
                "{label}: materialized live {} value",
                family.token()
            );
        } else {
            assert_eq!(
                node.tomb,
                Some(task_tomb()),
                "{label}: selected tombstone metadata"
            );
        }
        assert_eq!(
            project(&child),
            validated.state,
            "{label}: materialized / EP-WD projection"
        );
    }

    pub(super) fn check_nonfield(family: Nonfield) {
        let (s, held, edit) = nonfield_fork(family);
        for row in TaskPolicyRow::ALL {
            exercise_nonfield(S { st: s.st.clone() }, &held, family, row, &edit);
        }
    }
}

#[test]
fn i25p_mr042_ordinary_task_hierarchy_policies() {
    mr042_ordinary::check_nonfield(mr042_ordinary::Nonfield::Hierarchy);
}

#[test]
fn i25p_mr042_ordinary_task_body_policies() {
    mr042_ordinary::check_nonfield(mr042_ordinary::Nonfield::Body);
}

#[test]
fn i25p_mr042_ordinary_task_status_policies() {
    mr042_ordinary::check_nonfield(mr042_ordinary::Nonfield::Status);
}

#[test]
fn i25p_mr042_ordinary_task_counter_policies() {
    mr042_ordinary::check_nonfield(mr042_ordinary::Nonfield::Counter);
}

fn retained_delete(n: u32, replacement: Option<Nid>) -> Cmd {
    tx(vec![Stmt::Delete {
        target: Target::Id(Nid(n)),
        policy: None,
        replaced_by: replacement.map(Target::Id),
        release: false,
        reason: Some("superseded".into()),
    }])
}

fn retained_revert(id: &[u8; 32], dst: &str) -> Cmd {
    Cmd::Revert {
        commit: format!("c{}", crate::value::hex(id)),
        onto: Some(dst.into()),
        mainline: None,
        message: String::new(),
    }
}

fn retained_body(n: u32, text: &str) -> Stmt {
    Stmt::Set {
        target: Target::Id(Nid(n)),
        fields: Vec::new(),
        incr: Vec::new(),
        body: Some(Some(text.into())),
        guard: None,
    }
}

pub(super) fn retained_history_commit(s: &mut S, seq: u64) -> crate::dag::Commit {
    let reply = s.ok(
        Cmd::History {
            ref_: None,
            since_seq: seq - 1,
        },
        Ctx::default(),
    );
    let Data::History(commits, _) = reply.data else {
        panic!("{reply:?}")
    };
    let written = commits.into_iter().find(|c| c.seq == seq).unwrap();
    assert_eq!(s.st.dag.seq_of(&written.id), Some(seq));
    written
}

pub(super) fn record_retained_history_form(s: &S, c: &crate::dag::Commit, case: &str) {
    use crate::value::hex;
    use crate::{canon, state};

    let alloc = &s.st.alloc;
    let before =
        s.st.dag
            .state_from_scratch(c.parents.first().copied(), alloc);
    let after = s.st.dag.state_from_scratch(Some(c.seq), alloc);
    assert_eq!(c.changeset, state::diff(&before, &after));
    let uid = |n| alloc.uid(n);
    let p = canon::canonical_state(&before, &uid);
    let q = canon::canonical_state(&after, &uid);
    let entries = canon::entries(&p, &q);
    let header = s.st.dag.header(c);
    assert_eq!(canon::digest_of(&entries), c.digest);
    assert_eq!(canon::commit_id(&header, &c.digest), c.id);
    let form = entries.iter().map(|e| hex(e)).collect::<Vec<_>>();
    println!(
        "WP91_FORM {case} {:?} {header:?} {form:?} {} {} {}",
        c.changeset,
        hex(&canon::commit_input(&header, &c.digest)),
        hex(&c.digest),
        hex(&c.id)
    );
}

fn retained_value_fixture() -> (S, u64, u64) {
    let mut s = two_tasks();
    let before = s
        .ok(
            tx(vec![
                retained_body(1, "The original body.\n"),
                set(1, &[("priority", P::Int(1)), ("estimate", P::Int(23))]),
            ]),
            fresh_on("main"),
        )
        .commit
        .unwrap();
    let deleted = s
        .ok(retained_delete(1, Some(Nid(2))), fresh_on("main"))
        .commit
        .unwrap();
    (s, before, deleted)
}

fn expected_retained_image() -> crate::dag::RetainedImage {
    crate::dag::RetainedImage {
        values: [
            (
                Aspect::Field("title".into()),
                KVal::Value(Value::Text("task a".into())),
            ),
            (
                Aspect::Field("priority".into()),
                KVal::Value(Value::Enum("P1".into())),
            ),
            (
                Aspect::Field("estimate".into()),
                KVal::Value(Value::Int(23)),
            ),
        ]
        .into(),
        body: Some(crate::canon::body_hash(&crate::state::Body::Text(
            "The original body.\n".into(),
        ))),
    }
}

#[test]
fn retained_delete_uses_the_first_parent_value_image() {
    use crate::dag::RetainedOp;

    let (mut s, before, deleted) = retained_value_fixture();
    let written = retained_history_commit(&mut s, deleted);
    let n = Nid(1);
    let exist = Key::Node(n, Aspect::Existence);
    assert_eq!(written.parents, [before]);
    assert!(matches!(written.changeset[&exist], (
        KState::Plain(Some(KVal::Live(_))),
        KState::Plain(Some(KVal::Deleted { ref reason, replaced_by: Some(Nid(2)), .. })),
    ) if reason.as_deref() == Some("superseded")));
    let d = s.st.dag.state_from_scratch(Some(deleted), &s.st.alloc);
    assert!(d.live(n).is_none());
    assert_eq!(
        d.nodes[&n].fields.keys().collect::<Vec<_>>(),
        ["priority", "title"]
    );
    assert!(d.nodes[&n].body.is_none());
    record_retained_history_form(&s, &written, "delete");
    assert_eq!(
        s.st.retained_operations(&written.id)
            .expect("RETAINED_DELETE_MISSING"),
        [RetainedOp::Delete {
            owner: n,
            reason: Some("superseded".into()),
            replaced_by: Some(Nid(2)),
            before: expected_retained_image(),
        }],
    );
    assert!(
        s.st.retained_operations(&s.st.dag.commits[&before].id)
            .is_none()
    );
    let mut wrong = written.id;
    wrong[31] ^= 1;
    assert!(s.st.retained_operations(&wrong).is_none());
}

#[test]
fn retained_delete_revert_restores_saved_value_image() {
    use crate::dag::RetainedOp;

    let (mut s, before, deleted) = retained_value_fixture();
    let origin = retained_history_commit(&mut s, deleted);
    let mut changed = S { st: s.st.clone() };
    let cmd = retained_revert(&origin.id, "main");
    let reply = s.ok(cmd.clone(), fresh_on("main"));
    let written = retained_history_commit(&mut s, reply.commit.unwrap());
    let n = Nid(1);
    let exist = Key::Node(n, Aspect::Existence);
    assert_eq!(written.kind, "revert");
    assert_eq!(written.origin, Some(deleted));
    assert_eq!(written.parents, [deleted]);
    assert!(matches!(
        written.changeset[&exist],
        (
            KState::Plain(Some(KVal::Deleted { .. })),
            KState::Plain(Some(KVal::Live(_))),
        )
    ));
    let p = s.st.dag.state_from_scratch(Some(before), &s.st.alloc);
    let q = s.st.dag.state_from_scratch(Some(written.seq), &s.st.alloc);
    assert_eq!(p.live(n), q.live(n));
    record_retained_history_form(&s, &written, "direct-undelete");
    let ops =
        s.st.retained_operations(&written.id)
            .expect("RETAINED_UNDELETE_MISSING");
    assert_eq!(
        ops,
        [RetainedOp::Undelete {
            owner: n,
            reason: Some("superseded".into()),
            replaced_by: Some(Nid(2)),
            image: expected_retained_image(),
        }]
    );
    let [RetainedOp::Delete { before: saved, .. }] = s.st.retained_operations(&origin.id).unwrap()
    else {
        panic!("one origin Delete");
    };
    let [RetainedOp::Undelete { image, .. }] = ops else {
        panic!("one inverse Undelete")
    };
    assert_eq!(saved, image);
    retained_change_saved_field(
        &mut changed,
        deleted,
        "estimate",
        23,
        24,
        "RETAINED_UNDELETE_SOURCE_MISSING",
    );
    assert_eq!(changed.st.dag.commits[&deleted], origin);
    assert_eq!(
        changed
            .st
            .dag
            .state_from_scratch(Some(before), &changed.st.alloc)
            .live(n),
        p.live(n)
    );
    let reply = changed.ok(cmd, fresh_on("main"));
    assert_eq!(
        field(&changed, "main", 1, "estimate"),
        KState::Plain(Some(KVal::Value(Value::Int(24))))
    );
    let actual = retained_history_commit(&mut changed, reply.commit.unwrap());
    let [RetainedOp::Undelete { image, .. }] = changed.st.retained_operations(&actual.id).unwrap()
    else {
        panic!("one inverse Undelete after changing its input");
    };
    assert_eq!(
        image.values[&Aspect::Field("estimate".into())],
        KVal::Value(Value::Int(24))
    );

    // An inverse of that Undelete must restore its saved tombstone metadata.
    let reply = s.ok(retained_revert(&written.id, "main"), fresh_on("main"));
    let again = retained_history_commit(&mut s, reply.commit.unwrap());
    let [
        RetainedOp::Delete {
            reason,
            replaced_by,
            before,
            ..
        },
    ] = s.st.retained_operations(&again.id).unwrap()
    else {
        panic!("one inverse Delete");
    };
    assert_eq!(
        (reason.as_deref(), *replaced_by, before),
        (Some("superseded"), Some(Nid(2)), &expected_retained_image())
    );
}

fn retained_change_saved_field(
    s: &mut S,
    origin: u64,
    name: &str,
    old: i64,
    new: i64,
    missing: &str,
) {
    use crate::dag::RetainedOp;
    let [RetainedOp::Delete { before, .. }] = s.st.dag.retained_at_mut(origin).expect(missing)
    else {
        panic!("one saved Delete");
    };
    let value = before.values.get_mut(&Aspect::Field(name.into())).unwrap();
    assert_eq!(*value, KVal::Value(Value::Int(old)));
    *value = KVal::Value(Value::Int(new));
}

fn retained_field_range(s: &mut S, dst: &str, max: i64) -> u64 {
    use crate::schema::{FieldPatch, ItemEdit, Patch};
    s.ok(
        Cmd::Migrate {
            items: vec![ItemEdit::Field(
                "task".into(),
                "restore_score".into(),
                Patch::Edit(FieldPatch {
                    range_min: Some(Some(0)),
                    range_max: Some(Some(max)),
                    ..Default::default()
                }),
            )],
            stmts: Vec::new(),
            message: String::new(),
        },
        fresh_on(dst),
    )
    .commit
    .unwrap()
}

fn retained_stage_fixture() -> (S, u64, u64, crate::api::Reply) {
    use crate::schema::{FieldItem, Item, Shape, Storage, Ty};

    let mut s = S::base();
    s.ok(
        Cmd::Schema {
            items: vec![Item::Field(FieldItem {
                kind: Some("task".into()),
                name: "restore_score".into(),
                ty: Ty::Int,
                class: "scalar",
                storage: Storage::Field,
                decl: 0,
                optional: true,
                default: None,
                range: Some((0, 100)),
                one_line: false,
                ascii: false,
                shape: Shape::Plain,
                index: "none",
                coerce: "none",
                retired: false,
            })],
            message: String::new(),
        },
        fresh_on("main"),
    );
    s.ok(
        tx(vec![
            task("a", "task a"),
            task("b", "task b"),
            Stmt::Set {
                target: Target::Var("a".into()),
                fields: vec![("restore_score".into(), P::Int(8))],
                incr: Vec::new(),
                body: None,
                guard: None,
            },
        ]),
        fresh_on("main"),
    );
    for b in ["src", "dst", "last"] {
        s.ok(branch(b, "main"), orch());
    }
    let origin = s
        .ok(retained_delete(1, None), fresh_on("lane/src"))
        .commit
        .unwrap();
    s.ok(retained_delete(1, None), fresh_on("lane/dst"));
    let d0 = retained_field_range(&mut s, "lane/dst", 4);
    let id = s.st.dag.commits[&origin].id;
    let staged = s.run(retained_revert(&id, "lane/dst"), fresh_on("lane/dst"));
    assert_eq!(staged.outcome, Outcome::Staged, "{staged:?}");
    assert_eq!(
        violations(data(&staged)),
        [("#1.restore_score", "SchemaConflict")]
    );
    let g = data(&staged).staging_ref.as_deref().unwrap();
    assert_eq!(
        field(&s, g, 1, "restore_score"),
        KState::Plain(Some(KVal::Value(Value::Int(8))))
    );
    assert_eq!(s.st.dag.commits[&tip(&s, g).unwrap()].parents, [d0]);
    (s, origin, d0, staged)
}

fn retained_stage_image(s: &mut S, seq: u64, score: i64, missing: &str) {
    use crate::dag::{RetainedImage, RetainedOp};
    use crate::{canon, state};

    let written = retained_history_commit(s, seq);
    let alloc = &s.st.alloc;
    let parent =
        s.st.dag
            .state_from_scratch(written.parents.first().copied(), alloc);
    let landed = s.st.dag.state_from_scratch(Some(written.seq), alloc);
    let owner = Nid(1);
    let original_uid = alloc.uid(owner);
    let uid = |n| alloc.uid(n);
    let existence = Key::Node(owner, Aspect::Existence);
    let reason = Some("superseded".into());
    let deleted = KState::Plain(Some(KVal::Deleted {
        kind: "task".into(),
        reason: reason.clone(),
        replaced_by: None,
    }));
    let live = KState::Plain(Some(KVal::Live("task".into())));
    assert_eq!(parent.kstate(&existence), deleted);
    assert_eq!(landed.kstate(&existence), live);
    assert_eq!(parent.nodes[&owner].uid, original_uid);
    let node = landed.live(owner).unwrap();
    assert_eq!(node.uid, original_uid);

    let fields = [
        ("title".into(), Value::Text("task a".into())),
        ("restore_score".into(), Value::Int(score)),
    ];
    assert_eq!(
        node.fields,
        std::collections::BTreeMap::from(fields.clone())
    );
    assert_eq!(
        Some(node.status.as_str()),
        landed.schema.initial_status("task").as_deref()
    );
    assert_eq!(node.resolution, "none");
    assert!(node.body.is_none());

    let key = canon::CKey::Node {
        uid: original_uid,
        class: 1,
        name: String::new(),
        dst: None,
        disc: None,
    };
    let p_value = canon::kstate_cval(&Aspect::Existence, &deleted, &uid).unwrap();
    let q_value = canon::kstate_cval(&Aspect::Existence, &live, &uid).unwrap();
    let expected_entry = canon::entry(&key, Some(&p_value), Some(&q_value));
    let p = canon::canonical_state(&parent, &uid);
    let q = canon::canonical_state(&landed, &uid);
    assert_eq!(p.get(&key), Some(&p_value), "CONTINUE_CANONICAL_PARENT");
    assert_eq!(q.get(&key), Some(&q_value), "CONTINUE_CANONICAL_LANDING");
    let entries = canon::entries(&p, &q);
    assert!(
        entries.contains(&expected_entry),
        "CONTINUE_CANONICAL_EXISTENCE"
    );
    assert_eq!(written.changeset, state::diff(&parent, &landed));
    assert_eq!(written.digest, canon::digest_of(&entries));
    assert_eq!(
        written.id,
        canon::commit_id(&s.st.dag.header(&written), &written.digest)
    );

    let ops = s.st.retained_operations(&written.id).expect(missing);
    assert_eq!(
        ops,
        [RetainedOp::Undelete {
            owner,
            reason,
            replaced_by: None,
            image: RetainedImage {
                values: fields
                    .map(|(name, value)| (Aspect::Field(name), KVal::Value(value)))
                    .into(),
                body: None,
            },
        }],
        "CONTINUE_STALE_RETAINED_IMAGE"
    );
}

#[test]
fn a_plain_staged_resolve_does_not_store_an_undelete() {
    let mut s = two_tasks();
    let origin = s
        .ok(retained_delete(1, None), fresh_on("lane/x"))
        .commit
        .unwrap();
    s.ok(retained_delete(1, None), fresh_on("main"));
    let r = s.run(
        Cmd::CherryPick {
            commit: format!("c{}", crate::value::hex(&s.st.dag.commits[&origin].id)),
            onto: Some("main".into()),
            message: String::new(),
        },
        fresh_on("main"),
    );
    assert_eq!(r.outcome, Outcome::Staged, "{r:?}");
    assert_eq!(violations(data(&r)), [("#1.existence", "NotFound")]);
    let g = data(&r).staging_ref.as_deref().unwrap();
    let old = tip(&s, g).unwrap();
    let key = Key::Node(Nid(1), Aspect::Existence);
    assert!(matches!(
        state(&s, g).kstate(&key),
        KState::Plain(Some(KVal::Deleted { .. }))
    ));
    let r = s.ok(resolve("#1.existence", Take::Base), fresh_on(g));
    let written = retained_history_commit(&mut s, r.commit.unwrap());
    assert_eq!(written.parents, [old]);
    assert_eq!(written.resolves, [(key.clone(), 2)]);
    assert!(matches!(
        written.changeset[&key],
        (
            KState::Plain(Some(KVal::Deleted { .. })),
            KState::Plain(Some(KVal::Live(_))),
        )
    ));
    record_retained_history_form(&s, &written, "plain-resolve");
    assert!(
        s.st.retained_operations(&written.id).is_none(),
        "RETAINED_RESOLVE_MISTAGGED"
    );
}

fn retained_expire(s: &mut S) -> Reply {
    s.ok(
        Cmd::EnvClock(crate::clock::EnvClock {
            advance_ms: Some(3_600_000),
            ..Default::default()
        }),
        Ctx::default(),
    );
    retained_gc(s)
}

fn retained_gc(s: &mut S) -> Reply {
    s.ok(
        Cmd::Gc {
            reflog_expire_ms: Some(60_000),
            cruft_delay_ms: Some(60_000),
            force: true,
        },
        Ctx::default(),
    )
}

#[test]
fn a_live_staged_revert_reads_a_privately_retained_pruned_origin() {
    let (mut s, origin, d0, staged) = retained_stage_fixture();
    let id = retained_history_commit(&mut s, origin).id;
    let g = data(&staged).staging_ref.as_deref().unwrap();
    let first = tip(&s, g).unwrap();
    assert_eq!(s.st.dag.commits[&first].origin, Some(origin));
    assert_eq!(s.st.dag.commits[&first].parents, [d0]);
    record_retained_history_form(&s, &s.st.dag.commits[&first], "stage-for-gc");

    let mut multi = S { st: s.st.clone() };
    multi.ok(retained_delete(1, None), fresh_on("lane/last"));
    retained_field_range(&mut multi, "lane/last", 4);
    let second_stage = multi.run(retained_revert(&id, "lane/last"), fresh_on("lane/last"));
    assert_eq!(second_stage.outcome, Outcome::Staged, "{second_stage:?}");
    let other = data(&second_stage).staging_ref.as_deref().unwrap();

    for run in [&mut s, &mut multi] {
        run.ok(
            Cmd::BranchDelete {
                name: "lane/src".into(),
                force: true,
            },
            orch(),
        );
        assert!(
            run.st
                .dag
                .live_refs()
                .all(|r| !run.st.dag.ancestors(r.tip).contains(&origin))
        );
        let gc = retained_expire(run);
        assert!(matches!(gc.data, Data::Gc(_, pruned) if pruned > 0));
        assert!(run.st.pruned.contains(&origin));
        run.refused(
            Cmd::State {
                ref_: None,
                at: Some(origin),
                parts: None,
            },
            Ctx::default(),
            "E301",
        );
        assert!(run.st.retained_operations(&id).is_none());
        let reply = run.ok(
            Cmd::History {
                ref_: None,
                since_seq: origin - 1,
            },
            Ctx::default(),
        );
        let Data::History(commits, _) = reply.data else {
            panic!("{reply:?}")
        };
        assert!(!commits.iter().any(|c| c.seq == origin || c.id == id));
        run.refused(
            retained_revert(&id, "lane/dst"),
            fresh_on("lane/dst"),
            "commit_pruned",
        );
        assert_eq!(tip(run, g), Some(first));
    }
    let mut resolved = S { st: s.st.clone() };
    retained_change_saved_field(
        &mut resolved,
        origin,
        "restore_score",
        8,
        3,
        "STAGED_ORIGIN_PAYLOAD_MISSING",
    );
    retained_stage_image(&mut s, first, 8, "STAGED_ORIGIN_PAYLOAD_MISSING");
    let resolve_key = "wp91-pruned-origin-resolve";
    let before = tip(&resolved, g).unwrap();
    let watermark = resolved.st.commit_seq;
    let reply = resolved.ok(
        resolve("#1.restore_score", Take::Theirs),
        Ctx {
            key: Some(resolve_key.into()),
            ..orch_on(g)
        },
    );
    let seq = reply.commit.unwrap();
    assert_eq!(reply.outcome, Outcome::Ok);
    assert_eq!(reply.branch.as_deref(), Some(g));
    assert_eq!(reply.rev, Some(before));
    assert_eq!(reply.rev_new, Some(seq));
    assert!(seq > watermark);
    assert_eq!(tip(&resolved, g), Some(seq));
    let written = retained_history_commit(&mut resolved, seq);
    assert_eq!(written.parents, [before]);
    assert_eq!(
        written.idem.map(|(key, _)| key),
        Some(crate::idem::explicit_key(resolve_key)),
        "STAGED_RESOLVE_KEY_MISSING"
    );
    assert_eq!(reply.key.as_deref(), Some(resolve_key));
    let key = Key::Node(Nid(1), Aspect::Field("restore_score".into()));
    assert_eq!(written.resolves, [(key.clone(), 1)]);
    assert_eq!(
        written.changeset[&key].1,
        KState::Plain(Some(KVal::Value(Value::Int(3))))
    );
    assert_eq!(s.st.dag.commits[&origin], resolved.st.dag.commits[&origin]);

    let abort = |dst: &str| Cmd::MergeAbort {
        src: None,
        into: Some(dst.into()),
    };
    s.ok(abort("lane/dst"), fresh_on("lane/dst"));
    assert!(s.st.dag.live(g).is_none());
    retained_gc(&mut s);
    assert!(s.st.dag.retained_at(origin).is_none());
    multi.ok(abort("lane/dst"), fresh_on("lane/dst"));
    retained_gc(&mut multi);
    assert!(multi.st.dag.retained_at(origin).is_some());
    assert!(multi.st.dag.live(other).is_some());
    multi.ok(abort("lane/last"), fresh_on("lane/last"));
    retained_gc(&mut multi);
    assert!(multi.st.dag.retained_at(origin).is_none());
}

fn retained_continue_run(s: &mut S, origin: u64, d0: u64, g: &str, alter: bool) -> (u64, u64) {
    let initial = tip(s, g).unwrap();
    let d1 = s
        .ok(
            tx(vec![set(2, &[("title", t("changed on the destination"))])]),
            fresh_on("lane/dst"),
        )
        .commit
        .unwrap();
    assert_ne!(d1, initial);
    assert_ne!(d1, d0);
    if alter {
        retained_change_saved_field(
            s,
            origin,
            "restore_score",
            8,
            9,
            "CONTINUE_RETAINED_SOURCE_MISSING",
        );
    }
    let call = || Cmd::MergeContinue {
        src: None,
        into: Some("lane/dst".into()),
    };
    let r = s.run(call(), fresh_on("lane/dst"));
    assert_eq!(r.outcome, Outcome::Staged, "{r:?}");
    assert_eq!(
        violations(data(&r)),
        [("#1.restore_score", "SchemaConflict")]
    );
    let restaged = tip(s, g).unwrap();
    assert_ne!(restaged, initial);
    let c = &s.st.dag.commits[&restaged];
    assert_eq!((c.parents.as_slice(), c.origin), (&[d1][..], Some(origin)));
    assert_eq!(
        s.st.dag.live(g).unwrap().moves.last().unwrap().old,
        Some(initial)
    );
    let score = if alter { 9 } else { 8 };
    assert_eq!(
        field(s, g, 1, "restore_score"),
        KState::Plain(Some(KVal::Value(Value::Int(score)))),
        "CONTINUE_STALE_RETAINED_IMAGE"
    );
    if !alter {
        record_retained_history_form(s, c, "continue-restaged");
    }
    let d2 = retained_field_range(s, "lane/dst", 100);
    assert_ne!(d2, restaged);
    if alter {
        retained_change_saved_field(
            s,
            origin,
            "restore_score",
            9,
            3,
            "CONTINUE_RETAINED_SOURCE_MISSING",
        );
    }
    let r = s.ok(call(), fresh_on("lane/dst"));
    let landed = r.commit.unwrap();
    let c = &s.st.dag.commits[&landed];
    assert_eq!((c.parents.as_slice(), c.origin), (&[d2][..], Some(origin)));
    assert_eq!(tip(s, "lane/dst"), Some(landed));
    assert!(s.st.dag.live(g).is_none());
    let score = if alter { 3 } else { 8 };
    assert_eq!(
        field(s, "lane/dst", 1, "restore_score"),
        KState::Plain(Some(KVal::Value(Value::Int(score)))),
        "CONTINUE_STALE_RETAINED_IMAGE"
    );
    if !alter {
        record_retained_history_form(s, c, "continue-landed");
    }
    (restaged, landed)
}

#[test]
fn continue_recomputes_retained_restore_at_the_written_first_parent() {
    let (mut plain, origin, d0, staged) = retained_stage_fixture();
    let g = data(&staged).staging_ref.as_deref().unwrap();
    let initial = tip(&plain, g).unwrap();
    let mut controlled = S {
        st: plain.st.clone(),
    };
    let (plain_stage, plain_landed) = retained_continue_run(&mut plain, origin, d0, g, false);
    let (changed_stage, changed_landed) =
        retained_continue_run(&mut controlled, origin, d0, g, true);
    retained_stage_image(
        &mut plain,
        plain_stage,
        8,
        "CONTINUE_RETAINED_SOURCE_MISSING",
    );
    retained_stage_image(
        &mut controlled,
        initial,
        8,
        "CONTINUE_RETAINED_SOURCE_MISSING",
    );
    retained_stage_image(
        &mut controlled,
        changed_stage,
        9,
        "CONTINUE_RETAINED_SOURCE_MISSING",
    );
    retained_stage_image(
        &mut plain,
        plain_landed,
        8,
        "CONTINUE_RETAINED_SOURCE_MISSING",
    );
    retained_stage_image(
        &mut controlled,
        changed_landed,
        3,
        "CONTINUE_RETAINED_SOURCE_MISSING",
    );
}

fn retained_payload_bytes(dag: &crate::dag::Dag) -> usize {
    let mut no_payload = dag.clone();
    let with_payload = no_payload.commit_bytes();
    no_payload.clear_retained_ops();
    with_payload - no_payload.commit_bytes()
}

fn retained_compound_sync() {
    use crate::dag::RetainedOp;

    let mut s = two_tasks();
    s.ok(
        tx(vec![set(2, &[("priority", P::Int(3))])]),
        fresh_on("lane/x"),
    );
    let base = tip(&s, "lane/x").unwrap();
    s.ok(retained_delete(1, None), fresh_on("main"));
    let old_seq = s.st.commit_seq;
    let mut probe = S { st: s.st.clone() };
    let reply = probe.ok(
        Cmd::Sync {
            lane: Some("lane/x".into()),
            check: false,
        },
        fresh_on("lane/x"),
    );
    let sync = retained_history_commit(&mut probe, reply.commit.unwrap());
    assert_eq!(sync.kind, "sync");
    assert_eq!(sync.seq, old_seq + 1);
    let [RetainedOp::Delete { owner: Nid(1), .. }] =
        probe.st.retained_operations(&sync.id).unwrap()
    else {
        panic!("step-0 sync must write a retained Delete");
    };
    let payload = probe.st.retained_operations(&sync.id).unwrap().to_vec();
    let mut forced = merge("lane/x", "main");
    let Cmd::Merge { base: at, .. } = &mut forced else {
        unreachable!()
    };
    *at = Some(format!("s{base}"));
    let old_refs = s.st.dag.refs.clone();
    let old_hlc = (s.st.hlc.seq, s.st.hlc.commit);
    let old_retained_bytes = retained_payload_bytes(&s.st.dag);
    let published_id = sync.id;
    crate::history::AFTER_FORCED_SYNC.with(|hook| {
        assert!(
            hook.replace(Some(Box::new(move |store, landed| {
                assert_eq!(landed, sync.seq);
                assert_eq!(store.dag.commits[&landed].id, published_id);
                assert_eq!(
                    store.retained_operations(&published_id),
                    Some(payload.as_slice())
                );
                crate::err::Refusal::new(
                    "test_merge_refusal",
                    6,
                    "refuse the merge after its clean sync",
                )
            })))
            .is_none()
        );
    });
    let r = s.run(forced, fresh_on("main"));
    assert_eq!(
        r.error.as_ref().map(|e| e.code.as_str()),
        Some("test_merge_refusal"),
        "{r:?}"
    );
    assert_eq!(s.st.commit_seq, old_seq);
    assert!(!s.st.dag.commits.contains_key(&(old_seq + 1)));
    assert!(s.st.dag.seq_of(&published_id).is_none());
    assert!(s.st.dag.retained_at(old_seq + 1).is_none());
    assert_eq!(s.st.dag.refs, old_refs);
    assert_eq!((s.st.hlc.seq, s.st.hlc.commit), old_hlc);
    assert_eq!(retained_payload_bytes(&s.st.dag), old_retained_bytes);

    s.ok(
        tx(vec![set(2, &[("priority", P::Int(1))])]),
        fresh_on("main"),
    );
    let main = tip(&s, "main");
    s.refused(merge("lane/x", "main"), fresh_on("main"), "conflicted_src");
    let seq = tip(&s, "lane/x").unwrap();
    let sync = retained_history_commit(&mut s, seq);
    assert_eq!(tip(&s, "main"), main);
    assert_eq!(sync.kind, "sync");
    let key = Key::Node(Nid(2), Aspect::Field("priority".into()));
    assert!(matches!(sync.changeset[&key].1, KState::Conflict(_)));
    assert!(matches!(
        s.st.retained_operations(&sync.id),
        Some([RetainedOp::Delete { owner: Nid(1), .. }])
    ));
}

#[test]
fn retained_operations_follow_commit_history_lifecycle() {
    use crate::dag::{MoveReason, Ref, RefKind, RefMove, RetainedOp};

    let (mut s, _, deleted) = retained_value_fixture();
    let origin = retained_history_commit(&mut s, deleted);
    let held =
        s.st.retained_operations(&origin.id)
            .expect("RETAINED_LIFECYCLE_MISSING")
            .to_vec();
    assert!(matches!(
        held.as_slice(),
        [RetainedOp::Delete { owner: Nid(1), .. }]
    ));
    let cold = s.st.dag.state_from_scratch(Some(deleted), &s.st.alloc);
    assert_eq!(cold.nodes[&Nid(1)].uid, s.st.alloc.uid(Nid(1)));
    assert!(cold.live(Nid(1)).is_none());
    let mut cloned = S { st: s.st.clone() };
    assert!(std::ptr::eq(
        s.st.retained_operations(&origin.id).unwrap(),
        cloned.st.retained_operations(&origin.id).unwrap(),
    ));

    let revert = retained_revert(&origin.id, "main");
    let dry = Ctx {
        dry: true,
        ..fresh_on("main")
    };
    assert_eq!(s.ok(revert.clone(), dry).outcome, Outcome::Dry);
    assert_eq!(s.st.commit_seq, deleted);
    assert!(s.st.dag.retained_at(deleted + 1).is_none());
    assert_eq!(s.st.retained_operations(&origin.id), Some(held.as_slice()));

    cloned.ok(Cmd::EnvCrash { in_next: true }, Ctx::default());
    cloned.refused(revert.clone(), fresh_on("main"), "outcome_unknown");
    let crash_seq = tip(&cloned, "main").unwrap();
    let crash_write = retained_history_commit(&mut cloned, crash_seq);
    assert!(matches!(
        cloned.st.retained_operations(&crash_write.id),
        Some([RetainedOp::Undelete { owner: Nid(1), .. }])
    ));
    assert!(s.st.retained_operations(&crash_write.id).is_none());
    cloned.st.adopt_without();
    assert_eq!(tip(&cloned, "main"), Some(deleted));
    assert!(cloned.st.retained_operations(&crash_write.id).is_none());
    assert!(cloned.st.dag.retained_at(crash_seq).is_none());
    assert_eq!(
        cloned.st.retained_operations(&origin.id),
        Some(held.as_slice())
    );

    let ctx = Ctx {
        key: Some("retained-revert".into()),
        ..orch()
    };
    let inverse = s.ok(revert.clone(), ctx.clone()).commit.unwrap();
    let inverse = retained_history_commit(&mut s, inverse);
    let replay = s.ok(revert, ctx);
    assert_eq!(replay.outcome, Outcome::Replayed);
    assert_eq!(replay.rev_new, Some(inverse.seq));
    assert_eq!(s.st.commit_seq, inverse.seq);
    assert!(matches!(
        s.st.retained_operations(&inverse.id),
        Some([RetainedOp::Undelete { owner: Nid(1), .. }])
    ));
    s.ok(
        Cmd::Undo {
            ref_: None,
            n: None,
            expect: None,
        },
        orch(),
    );
    assert_eq!(tip(&s, "main"), Some(deleted));
    assert!(s.st.retained_operations(&inverse.id).is_some());
    s.ok(Cmd::OpRestore { seq: inverse.seq }, orch());
    assert_eq!(tip(&s, "main"), Some(inverse.seq));
    assert_eq!(s.st.commit_seq, inverse.seq);

    s.ok(branch("drop", "main"), orch());
    let drop = s
        .ok(retained_delete(1, None), fresh_on("lane/drop"))
        .commit
        .unwrap();
    let drop = retained_history_commit(&mut s, drop);
    assert!(s.st.retained_operations(&drop.id).is_some());
    s.ok(branch("held", "main"), orch());
    let kept = s
        .ok(retained_delete(1, None), fresh_on("lane/held"))
        .commit
        .unwrap();
    let kept = retained_history_commit(&mut s, kept);
    // Use the fixture tag row also used by the merge-tag witness.
    let tag = s.st.next_ref_id;
    s.st.next_ref_id += 1;
    s.st.dag.refs.insert(
        tag,
        Ref {
            id: tag,
            name: "tags/retained".into(),
            kind: RefKind::Tag,
            tip: Some(kept.seq),
            ref_seq_next: 1,
            fork: Some(kept.seq),
            deleted: false,
            message: None,
            pinned: false,
            moves: vec![RefMove {
                old: None,
                new: Some(kept.seq),
                reason: MoveReason::Create,
                actor: "orchestrator".into(),
                hlc: 0,
            }],
        },
    );
    for name in ["lane/drop", "lane/held"] {
        s.ok(
            Cmd::BranchDelete {
                name: name.into(),
                force: true,
            },
            orch(),
        );
    }
    assert_eq!(tip(&s, "tags/retained"), Some(kept.seq));
    assert_eq!(tip(&s, "main"), Some(inverse.seq));

    let allocated = retained_payload_bytes(&s.st.dag);
    let cloned = s.st.clone();
    let history_copy = drop.clone();
    assert!(matches!(retained_expire(&mut s).data, Data::Gc(_, pruned) if pruned > 0));
    assert!(s.st.pruned.contains(&drop.seq));
    assert!(s.st.retained_operations(&history_copy.id).is_none());
    assert!(s.st.dag.retained_at(drop.seq).is_none());
    assert!(retained_payload_bytes(&s.st.dag) < allocated);
    assert!(cloned.retained_operations(&drop.id).is_some());
    assert!(s.st.retained_operations(&kept.id).is_some());
    assert_eq!(s.st.retained_operations(&origin.id), Some(held.as_slice()));
    assert!(s.st.retained_operations(&inverse.id).is_some());

    retained_compound_sync();
}

fn retained_budget_entry_bytes(ops: &[crate::dag::RetainedOp], n: Nid, inverse: bool) -> usize {
    use crate::dag::RetainedOp;
    use crate::heap::{BTREE_ENTRY_EXTRA, BTREE_SLOT_DEN, BTREE_SLOT_NUM};
    use std::{alloc::Layout, mem::size_of, rc::Rc};

    let (owner, reason, replacement, image) = match ops {
        [
            RetainedOp::Delete {
                owner,
                reason,
                replaced_by,
                before,
            },
        ] if !inverse => (owner, reason, replaced_by, before),
        [
            RetainedOp::Undelete {
                owner,
                reason,
                replaced_by,
                image,
            },
        ] if inverse => (owner, reason, replaced_by, image),
        _ => panic!(
            "one {} for {n:?}",
            if inverse { "Undelete" } else { "Delete" }
        ),
    };
    assert_eq!(*owner, n);
    assert_eq!(*replacement, None);
    let reason = reason.as_ref().unwrap();
    assert_eq!(reason, "superseded");
    assert!(image.body.is_some());
    assert_eq!(image.values.len(), 3);

    let expected_title = format!("retained task {}", n.0);
    let mut field_buffers = 0;
    let mut value_buffers = 0;
    for (aspect, value) in &image.values {
        let Aspect::Field(name) = aspect else {
            panic!("the budget fixture stores only ordinary fields");
        };
        field_buffers += name.capacity();
        match (name.as_str(), value) {
            ("title", KVal::Value(Value::Text(text))) => {
                assert_eq!(*text, expected_title);
                value_buffers += text.capacity();
            }
            ("priority", KVal::Value(Value::Enum(priority))) => {
                assert_eq!(priority, "P1");
                value_buffers += priority.capacity();
            }
            ("estimate", KVal::Value(Value::Int(estimate))) => {
                assert_eq!(*estimate, i64::from(n.0));
            }
            _ => panic!("unexpected field in the budget fixture: {name} = {value:?}"),
        }
    }
    assert!(reason.capacity() > 0 && field_buffers > 0 && value_buffers > 0);

    let btree_slot = |key_and_value_size| {
        key_and_value_size * BTREE_SLOT_NUM / BTREE_SLOT_DEN + BTREE_ENTRY_EXTRA
    };
    let index_slot = btree_slot(size_of::<u64>() + size_of::<Rc<[RetainedOp]>>());
    let (slice_allocation, _) = Layout::new::<[usize; 2]>()
        .extend(Layout::new::<RetainedOp>())
        .unwrap();
    let image_slots = image.values.len() * btree_slot(size_of::<Aspect>() + size_of::<KVal>());
    // The body digest is inline in the operation. Only the image map and its owned buffers add heap bytes.
    index_slot
        + slice_allocation.pad_to_align().size()
        + reason.capacity()
        + image_slots
        + field_buffers
        + value_buffers
}

#[test]
fn retained_value_images_count_toward_the_model_budget() {
    use crate::dag::RetainedOp;
    use std::{mem::size_of, rc::Rc};

    const NODES: u32 = 32;
    let mut s = S::base();
    let text = "A page of ordinary synthetic body text.\n".repeat(100);
    let mut deletes = Vec::new();
    for n in 1..=NODES {
        s.ok(
            tx(vec![task("new_task", &format!("retained task {n}"))]),
            fresh_on("main"),
        );
        s.ok(
            tx(vec![
                retained_body(n, &format!("{n}\n{text}")),
                set(
                    n,
                    &[("estimate", P::Int(i64::from(n))), ("priority", P::Int(1))],
                ),
            ]),
            fresh_on("main"),
        );
    }
    for n in 1..=NODES {
        deletes.push(
            s.ok(retained_delete(n, None), fresh_on("main"))
                .commit
                .unwrap(),
        );
    }
    let origin = *deletes.last().unwrap();
    let first_parent = s.st.dag.commits[&origin].parents[0];
    let warm_source = s.st.dag.state_at(Some(first_parent), &s.st.alloc);
    let cold_source = s.st.dag.state_from_scratch(Some(first_parent), &s.st.alloc);
    assert_eq!(warm_source.live(Nid(NODES)), cold_source.live(Nid(NODES)));
    let mut live_clone = S { st: s.st.clone() };
    let id = s.st.dag.commits[&origin].id;
    let reply = s.ok(retained_revert(&id, "main"), fresh_on("main"));
    let inverse = reply.commit.unwrap();
    let warm_landing = s.st.dag.state_at(Some(inverse), &s.st.alloc);
    let cold_landing = s.st.dag.state_from_scratch(Some(inverse), &s.st.alloc);
    assert_eq!(warm_landing.live(Nid(NODES)), cold_landing.live(Nid(NODES)));
    assert_eq!(warm_landing.live(Nid(NODES)), warm_source.live(Nid(NODES)));
    assert!(state(&live_clone, "main").live(Nid(NODES)).is_none());
    assert!(s.st.dag.cache_bytes() + s.st.dag.commit_bytes() <= 512 * 1024 * 1024);

    let count = deletes
        .iter()
        .filter(|&&seq| s.st.dag.retained_at(seq).is_some())
        .count();
    let shared = live_clone
        .st
        .dag
        .retained_at(origin)
        .zip(s.st.dag.retained_at(origin));
    let shares_allocation = shared.is_some_and(|(a, b)| std::ptr::eq(a, b));
    let without_before = live_clone.st.dag.commit_bytes();
    live_clone.st.dag.clear_retained_ops();
    let without_after = live_clone.st.dag.commit_bytes();
    let mut no_payload = s.st.dag.clone();
    let with_payload = no_payload.commit_bytes();
    no_payload.clear_retained_ops();
    let delta = with_payload - no_payload.commit_bytes();
    println!(
        "WP91_MEMORY count={count} retained_bytes={delta} clone_index_and_payload_bytes={} seq_inline={} handle_inline={} operation_inline={} image_inline={} counter_inline={}",
        without_before - without_after,
        size_of::<u64>(),
        size_of::<Rc<[RetainedOp]>>(),
        size_of::<RetainedOp>(),
        size_of::<crate::dag::RetainedImage>(),
        size_of::<usize>(),
    );
    // Baseline must finish the same transient workload before asserting the absent payload.
    assert_eq!(count, NODES as usize, "RETAINED_MEMORY_MISSING");
    assert!(shares_allocation);
    let delete_bytes = (1..=NODES)
        .zip(deletes)
        .map(|(n, seq)| {
            retained_budget_entry_bytes(s.st.dag.retained_at(seq).unwrap(), Nid(n), false)
        })
        .sum::<usize>();
    let inverse_bytes =
        retained_budget_entry_bytes(s.st.dag.retained_at(inverse).unwrap(), Nid(NODES), true);
    assert_eq!(delta, delete_bytes + inverse_bytes, "RETAINED_NESTED_BYTES");
    assert_eq!(
        without_before - without_after,
        delete_bytes,
        "RETAINED_CLONE_NESTED_BYTES"
    );
}
