use super::*;
use crate::dag::{MoveReason, RefKind};
use crate::r4::cascade::TreeRow;
use crate::r4::strings::evidence_token;
use crate::r4::tree::Stat;
use crate::state::{Changeset, KState};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

const INPUT: &str = "fixtures/r4/cases/if6-settle-revision.cases";
const INPUT_CAP: usize = 8 * 1024;
type Rows<'a, T> = BTreeMap<&'a str, T>;

struct Seed<'a> {
    file: &'a str,
    path: &'a str,
    rev: &'a str,
}

struct Proposal<'a> {
    rev: &'a str,
    from: &'a str,
    to: &'a str,
    evidence: &'a str,
}

struct Intervention<'a> {
    file: &'a str,
    value: &'a str,
    rev: &'a str,
}

struct FileImage<'a> {
    path: &'a str,
    abstract_: Option<&'a str>,
    rev: &'a str,
}

struct Case<'a> {
    name: &'a str,
    branch: &'a str,
    root: &'a str,
    tree: &'a str,
    seeds: [Seed<'a>; 2],
    proposals: Rows<'a, Proposal<'a>>,
    intervention: Option<Intervention<'a>>,
    before: Rows<'a, FileImage<'a>>,
    child_rev: &'a str,
    parent_rev: &'a str,
    rebinds: Rows<'a, [&'a str; 2]>,
    after: Rows<'a, (FileImage<'a>, bool)>,
}

struct Records<'a> {
    lines: std::iter::Peekable<std::iter::Enumerate<std::str::Lines<'a>>>,
}

impl<'a> Records<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            lines: input.lines().enumerate().peekable(),
        }
    }

    fn peek(&mut self) -> Option<&'a str> {
        while self.lines.peek().is_some_and(|(_, line)| line.is_empty()) {
            self.lines.next();
        }
        self.lines.peek().map(|(_, line)| *line)
    }

    fn take(&mut self, directive: &str) -> Result<Vec<&'a str>, String> {
        self.peek();
        let (num, line) = self
            .lines
            .next()
            .ok_or_else(|| format!("end of input while expecting {directive}"))?;
        let mut words = line.split_ascii_whitespace();
        if words.next() != Some("%%") || words.next() != Some(directive) {
            return Err(format!(
                "line {}: expected %% {directive}, saw {line:?}",
                num + 1
            ));
        }
        Ok(words.collect())
    }

    fn fields<const N: usize>(&mut self, directive: &str) -> Result<[&'a str; N], String> {
        self.take(directive)?
            .try_into()
            .map_err(|_| format!("{directive} needs exactly {N} fields"))
    }

    fn file_rows<T>(
        &mut self,
        directive: &str,
        files: &[&'a str; 2],
        parse: impl Fn(&[&'a str]) -> Result<T, String>,
    ) -> Result<Rows<'a, T>, String> {
        let mut rows = BTreeMap::new();
        for _ in files {
            let words = self.take(directive)?;
            let Some((&file, values)) = words.split_first() else {
                return Err(format!("missing file label in {directive}"));
            };
            if !files.contains(&file) || rows.insert(file, parse(values)?).is_some() {
                return Err(format!("unknown or duplicate file {file} in {directive}"));
            }
        }
        Ok(rows)
    }
}

fn label(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn relative_path(s: &str) -> bool {
    s.split('/').all(|piece| {
        !matches!(piece, "" | "." | "..")
            && piece
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    })
}

fn image<'a>(path: &'a str, abstract_: &'a str, rev: &'a str) -> Result<FileImage<'a>, String> {
    if !relative_path(path) {
        return Err(format!("invalid file image path {path}"));
    }
    Ok(FileImage {
        path,
        abstract_: (abstract_ != "-").then_some(abstract_),
        rev,
    })
}

impl<'a> Case<'a> {
    fn parse(rows: &mut Records<'a>) -> Result<Self, String> {
        let [name] = rows.fields("case")?;
        if rows.take("source")?
            != [
                "F18",
                "2.6;",
                "F13",
                "3.9/EP-ST;",
                "Store",
                "API",
                "12.6;",
                "[40]",
                "4.2",
            ]
        {
            return Err(format!("{name}: invalid source references"));
        }
        let [branch] = rows.fields("branch")?;
        let [root] = rows.fields("root")?;
        let [tree] = rows.fields("tree")?;
        if !relative_path(branch) || !label(root) || !label(tree) {
            return Err(format!("{name}: invalid branch, root or tree"));
        }
        let [file_a, path_a, rev_a] = rows.fields("seed")?;
        let [file_b, path_b, rev_b] = rows.fields("seed")?;
        let files = [file_a, file_b];
        if file_a == file_b
            || path_a == path_b
            || !files.iter().all(|file| label(file))
            || ![path_a, path_b].iter().all(|path| relative_path(path))
        {
            return Err(format!("{name}: invalid or duplicate seed"));
        }
        let mut revisions = BTreeSet::new();
        for rev in [rev_a, rev_b] {
            declare_revision(&mut revisions, rev)?;
        }
        let [prepare] = rows.fields("prepare")?;
        if !label(prepare) {
            return Err(format!("{name}: invalid prepare label {prepare}"));
        }
        let proposals = rows.file_rows("proposal", &files, |words| match *words {
            [
                rev,
                from,
                to,
                "exact",
                evidence @ "file-id",
                "fresh",
                "quiescent",
            ] if revisions.contains(rev) && relative_path(from) && relative_path(to) => {
                Ok(Proposal {
                    rev,
                    from,
                    to,
                    evidence,
                })
            }
            _ => Err(format!("{name}: invalid proposal {words:?}")),
        })?;
        let intervention = match rows.take("intervene")?.as_slice() {
            ["none"] => None,
            [file, "set-abstract", value, rev] if files.contains(file) && *value != "-" => {
                declare_revision(&mut revisions, rev)?;
                Some(Intervention { file, value, rev })
            }
            words => return Err(format!("{name}: invalid intervention {words:?}")),
        };
        let before = rows.file_rows("before-resume", &files, |words| match *words {
            [path, abstract_, rev, "eligible"] if revisions.contains(rev) => {
                image(path, abstract_, rev)
            }
            _ => Err(format!("{name}: invalid before-resume image {words:?}")),
        })?;
        if rows.fields::<1>("resume")? != [prepare] {
            return Err(format!("{name}: resume must name prepare {prepare}"));
        }
        let [child_rev, "after", parent_rev] = rows.fields("expect-land")? else {
            return Err(format!("{name}: expected child and parent in expect-land"));
        };
        if !revisions.contains(parent_rev) {
            return Err(format!("{name}: dangling parent revision {parent_rev}"));
        }
        declare_revision(&mut revisions, child_rev)?;
        let mut rebinds = BTreeMap::new();
        while rows
            .peek()
            .is_some_and(|line| line.split_ascii_whitespace().nth(1) == Some("expect-rebind"))
        {
            let [file, from, to] = rows.fields("expect-rebind")?;
            if !files.contains(&file)
                || !relative_path(from)
                || !relative_path(to)
                || rebinds.insert(file, [from, to]).is_some()
            {
                return Err(format!(
                    "{name}: invalid or duplicate expect-rebind for {file}"
                ));
            }
        }
        if rebinds.is_empty() {
            return Err(format!("{name}: missing expect-rebind"));
        }
        let after = rows.file_rows("expect-file", &files, |words| {
            let (path, abstract_, rev, preserve) = match *words {
                [path, abstract_, rev] => (path, abstract_, rev, false),
                [path, abstract_, rev, "preserve"] => (path, abstract_, rev, true),
                _ => return Err(format!("{name}: invalid expect-file image {words:?}")),
            };
            if !revisions.contains(rev) {
                return Err(format!("{name}: dangling file revision {rev}"));
            }
            Ok((image(path, abstract_, rev)?, preserve))
        })?;
        rows.fields::<0>("end")?;
        Ok(Self {
            name,
            branch,
            root,
            tree,
            seeds: [
                Seed {
                    file: file_a,
                    path: path_a,
                    rev: rev_a,
                },
                Seed {
                    file: file_b,
                    path: path_b,
                    rev: rev_b,
                },
            ],
            proposals,
            intervention,
            before,
            child_rev,
            parent_rev,
            rebinds,
            after,
        })
    }

    fn path(&self, text: &str) -> PathVal {
        PathVal {
            root: self.root.into(),
            text: text.into(),
        }
    }
}

fn declare_revision<'a>(revisions: &mut BTreeSet<&'a str>, rev: &'a str) -> Result<(), String> {
    if label(rev) && revisions.insert(rev) {
        Ok(())
    } else {
        Err(format!("invalid or duplicate revision {rev}"))
    }
}

fn read_input() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(INPUT);
    let mut bytes = Vec::new();
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            panic!(
                "IF6_SETTLE_REVISION_INPUT_ABSENT: File::open {INPUT} at {}: {err}",
                path.display()
            )
        }
        Err(err) => panic!(
            "IF6_SETTLE_REVISION_IO: File::open {}: {err}",
            path.display()
        ),
    };
    file.take((INPUT_CAP + 1) as u64)
        .read_to_end(&mut bytes)
        .unwrap_or_else(|err| panic!("IF6_SETTLE_REVISION_IO: read {}: {err}", path.display()));
    assert!(
        bytes.len() <= INPUT_CAP,
        "IF6_SETTLE_REVISION_PARSE: {INPUT} exceeds {INPUT_CAP} bytes"
    );
    String::from_utf8(bytes).unwrap_or_else(|err| {
        panic!("IF6_SETTLE_REVISION_PARSE: {INPUT} is not valid UTF-8: {err}")
    })
}

fn parse_input(input: &str) -> Result<Rows<'_, Case<'_>>, String> {
    let mut rows = Records::new(input);
    if rows.lines.next().map(|(_, line)| line) != Some("if6-settle-revision-v1") {
        return Err("wrong version marker".into());
    }
    let mut cases = BTreeMap::new();
    while rows.peek().is_some() {
        let case = Case::parse(&mut rows)?;
        let name = case.name;
        if cases.insert(name, case).is_some() {
            return Err(format!("duplicate case {name}"));
        }
    }
    if cases
        .keys()
        .copied()
        .ne(["if6-both-revisions-unchanged", "if6-stale-a-keeps-b"])
    {
        return Err("expected exactly the two ordinary settle revision cases".into());
    }
    Ok(cases)
}

struct SeededFile {
    nid: Nid,
    stat: Stat,
    oid: Oid,
}

struct PreparedFile {
    destination: Stat,
    before: FileObs,
    proposed: FileObs,
}

struct CapturedRebind {
    proposal: Rebind,
    revision: u64,
    state: LState,
    evidence: &'static str,
    fileobs: FileObs,
}

fn capture_rebinds(prepared: &PreparedSettle, scope: &[Nid]) -> BTreeMap<Nid, CapturedRebind> {
    let out = &prepared.out;
    assert_eq!(scope.len(), 2);
    assert_eq!(prepared.revisions.len(), scope.len());
    assert!(
        out.conditional_fileobs
            .iter()
            .copied()
            .eq(scope.iter().map(|n| n.0))
    );
    let mut captured = BTreeMap::new();
    for proposal in &out.rebinds {
        let n = Nid(proposal.n);
        let result = &out.results[&n.0];
        let (evidence, how) = result.evidence.expect("prepared exact evidence");
        let evidence = evidence_token(evidence);
        assert_eq!((how, evidence), ("lazy", "file-id"));
        assert_eq!(proposal.relink, "lazy/file-id");
        assert!(proposal.observed_git.is_none() && proposal.observed_blob.is_none());
        let mut rows = out
            .fileobs
            .iter()
            .filter(|((id, tree), _)| *id == n.0 && *tree == prepared.tree.root);
        let (_, row) = rows.next().expect("prepared conditional FILEOBS row");
        assert!(
            rows.next().is_none(),
            "duplicate prepared FILEOBS row for {n}"
        );
        let input = CapturedRebind {
            proposal: proposal.clone(),
            revision: prepared.revisions[&n],
            state: result.state,
            evidence,
            fileobs: row.clone(),
        };
        assert!(
            captured.insert(n, input).is_none(),
            "duplicate prepared rebind for {n}"
        );
    }
    assert!(captured.keys().copied().eq(scope.iter().copied()));
    captured
}

struct ExpectedSettle {
    seq: u64,
    commit_hlc: u64,
    diff: Changeset,
    state: State,
    fileobs: BTreeMap<(u32, String), FileObs>,
    revisions: BTreeMap<Nid, u64>,
    yield_: Yield,
    tree_row: TreeRow,
}

// Freeze the reference before resume using only the captured inputs and cold parent history.
fn expected_settle(
    s: &S,
    parent: &State,
    parent_seq: u64,
    tree: &str,
    captured: BTreeMap<Nid, CapturedRebind>,
    case: &str,
) -> ExpectedSettle {
    let seq = s.st.commit_seq + 1;
    let mut state = parent.clone();
    let mut diff = Changeset::new();
    let mut revisions = BTreeMap::new();
    let mut fileobs_updates = BTreeMap::new();
    let mut rebound = Vec::new();
    let mut states = BTreeMap::new();
    for (n, input) in captured {
        let current = revision(s, parent_seq, n);
        let admit = input.revision == current;
        let status = if admit { LState::Ok } else { input.state };
        *states.entry(status.name().to_owned()).or_insert(0) += 1;
        revisions.insert(n, if admit { seq } else { current });

        let before = parent.live(n).expect("prepared file is live at resume");
        assert_eq!(before.kind, "artifact", "{case}: prepared file {n}");
        let row_key = (n.0, tree.to_owned());
        assert!(
            s.st.files.rt.fileobs.contains_key(&row_key),
            "{case}: parent FILEOBS row for {n}"
        );
        if !admit {
            continue;
        }

        let root = before.text("root").expect("prepared file has a root");
        let proposal = input.proposal;
        let old_path = Value::Path(PathVal {
            root: root.into(),
            text: proposal.from.clone(),
        });
        let new_path = Value::Path(PathVal {
            root: root.into(),
            text: proposal.to.clone(),
        });
        assert_eq!(
            before.fields.get("path"),
            Some(&old_path),
            "{case}: parent path for {n}"
        );
        let observation = KVal::Observation(vec![
            Some(new_path),
            Some(Value::Oid(proposal.oid.expect("prepared file has content"))),
            Some(Value::Int(i64::try_from(proposal.bytes).unwrap())),
            None,
            None,
            Some(Value::Text(proposal.relink)),
        ]);
        let mut aliases = match before.fields.get("aliases") {
            None => Vec::new(),
            Some(Value::Set(paths)) => paths.clone(),
            Some(other) => panic!("{case}: {n} has non-set aliases {other:?}"),
        };
        aliases.push(old_path);
        let aliases = KVal::Value(Value::set(aliases).unwrap());
        let node = state.nodes.get_mut(&n).unwrap();
        for (aspect, value) in [
            (Aspect::Observation, observation),
            (Aspect::Field("aliases".into()), aliases),
        ] {
            let old = before.kstate(&parent.schema, &aspect);
            assert!(
                matches!(old, KState::Plain(_)),
                "{case}: conflict on {n} {aspect:?}"
            );
            node.put_value(&parent.schema, &aspect, Some(value.clone()));
            diff.insert(Key::Node(n, aspect), (old, KState::Plain(Some(value))));
        }
        fileobs_updates.insert(row_key, input.fileobs);
        rebound.push(Cj::Obj(vec![
            ("file".into(), Cj::Str(n.to_string())),
            ("from".into(), Cj::Str(format!("{root}:{}", proposal.from))),
            ("to".into(), Cj::Str(format!("{root}:{}", proposal.to))),
            ("evidence".into(), Cj::Str(input.evidence.into())),
        ]));
    }

    let mut fileobs = s.st.files.rt.fileobs.clone();
    fileobs.extend(fileobs_updates);
    let mut tree_row = s.st.files.rt.trees.get(tree).cloned().unwrap_or_default();
    let mut clock = s.st.hlc;
    let wall_ms = s.st.env.wall_ms;
    let commit_hlc = clock.commit(wall_ms);
    let epoch_hlc = clock.peek(wall_ms);
    tree_row.first_settle_done = true;
    tree_row.last_settle_hlc = epoch_hlc;
    tree_row
        .epochs
        .retain(|(kind, _)| *kind != EpochKind::Partial);
    tree_row.epochs.push((EpochKind::Partial, epoch_hlc));
    let yield_ = Yield {
        index: 0,
        proc: "tx.links_sync".into(),
        rows: vec![vec![
            ("rebound".into(), Cj::Arr(rebound).text()),
            ("pending".into(), "0".into()),
            (
                "states".into(),
                Cj::Map(
                    states
                        .into_iter()
                        .map(|(name, count)| (name, Cj::Int(count)))
                        .collect(),
                )
                .text(),
            ),
            ("commit".into(), format!("s{seq}")),
        ]],
    };
    ExpectedSettle {
        seq,
        commit_hlc,
        diff,
        state,
        fileobs,
        revisions,
        yield_,
        tree_row,
    }
}

struct Scenario<'a> {
    case: Case<'a>,
    s: S,
    tree: String,
    ctx: Ctx,
    source: Nid,
    files: Rows<'a, SeededFile>,
    revisions: Rows<'a, u64>,
}

impl<'a> Scenario<'a> {
    fn new(case: Case<'a>) -> Self {
        let mut s = S::base();
        clock(&mut s, 0);
        let source = s
            .ok(tx(vec![task("source", "Settle fixture source")]), orch())
            .statements[0]
            .targets[0];
        let main = tip(&s);
        s.ok(
            Cmd::BranchCreate {
                name: case.branch.into(),
                from: Some("main".into()),
                kind: Some(RefKind::Work),
            },
            orch(),
        );
        let lane = s.st.dag.live(case.branch).unwrap();
        assert_eq!(
            (lane.kind, lane.fork, lane.tip),
            (RefKind::Work, Some(main), Some(main))
        );
        let tree = format!("C:/{}", case.tree);
        let bodies = [
            "The first synthetic settle file carries these words.\n",
            "A distinct second synthetic file has different content and length.\n",
        ];
        env_tree(
            &mut s,
            &tree,
            case.seeds
                .iter()
                .zip(bodies)
                .map(|(seed, body)| write(seed.path, body))
                .collect(),
        );
        s.ok(
            Cmd::WorktreeBind {
                dir: tree.clone(),
                ref_: case.branch.into(),
                replace: false,
            },
            orch(),
        );
        let ctx = Ctx {
            branch: Some(case.branch.into()),
            tree: Some(tree.clone()),
            no_dedupe: true,
            ..orch()
        };
        let mut scenario = Self {
            case,
            s,
            tree,
            ctx,
            source,
            files: BTreeMap::new(),
            revisions: BTreeMap::new(),
        };
        for (seed, body) in scenario.case.seeds.iter().zip(bodies) {
            let parent = scenario.tip();
            let reply = scenario.s.ok(
                Cmd::LinkFile {
                    node: Target::Id(source),
                    specs: vec![seed.path.into()],
                    watch: None,
                    planned: false,
                    quote: None,
                    end: None,
                },
                scenario.ctx.clone(),
            );
            let seq = scenario.tip();
            let child = &scenario.s.st.dag.commits[&seq];
            assert_eq!(child.parents, [parent]);
            assert_eq!(reply.commit, Some(seq));
            let state = cold(&scenario.s, seq);
            let attached: Vec<_> = child
                .changeset
                .keys()
                .filter_map(|key| match key {
                    Key::Node(n, Aspect::Edge(edge)) if *n == source && edge.kind == "at" => {
                        assert!(state.nodes[&source].out.contains_key(edge));
                        Some(edge.dst)
                    }
                    _ => None,
                })
                .collect();
            let [nid] = attached.as_slice() else {
                panic!("each fixture seed must add one source-owned at edge: {attached:?}");
            };
            let file = state.live(*nid).unwrap();
            assert_eq!(file.status, "present");
            assert_eq!(
                file.fields["path"],
                Value::Path(scenario.case.path(seed.path))
            );
            assert_eq!(revision(&scenario.s, seq, *nid), seq);
            let stat = scenario.stat(seed.path);
            let bytes = scenario.disk().read(seed.path).unwrap();
            assert_eq!(bytes, body.as_bytes());
            let oid = crate::r4::text::oid(
                scenario.s.st.root_algo(scenario.case.root, &scenario.tree),
                bytes,
            );
            assert_eq!(file.fields["oid"], Value::Oid(oid.clone()));
            scenario.check_content_row(scenario.fileobs(*nid), &stat, &oid);
            scenario.revisions.insert(seed.rev, seq);
            scenario.files.insert(
                seed.file,
                SeededFile {
                    nid: *nid,
                    stat,
                    oid,
                },
            );
        }
        let [a, b] = scenario
            .case
            .seeds
            .each_ref()
            .map(|seed| &scenario.files[seed.file]);
        assert_ne!(a.nid, b.nid);
        assert_ne!(a.stat.id, b.stat.id);
        assert_ne!(a.oid, b.oid);
        assert_eq!(tip(&scenario.s), main);
        scenario
    }

    fn tip(&self) -> u64 {
        self.s.st.dag.live(self.case.branch).unwrap().tip.unwrap()
    }

    fn disk(&self) -> &crate::r4::tree::Tree {
        &self.s.st.files.fs.trees[&self.tree]
    }

    fn stat(&self, path: &str) -> Stat {
        match self.disk().stat(path) {
            StatOut::Present(stat) => *stat,
            other => panic!("{}: expected {path} present, got {other:?}", self.case.name),
        }
    }

    fn fileobs(&self, n: Nid) -> &FileObs {
        &self.s.st.files.rt.fileobs[&(n.0, self.tree.clone())]
    }

    fn check_content_row(&self, row: &FileObs, stat: &Stat, oid: &Oid) {
        assert_eq!(row.file_id.as_ref(), Some(&stat.id));
        assert_eq!(row.parent_dir, Some(stat.parent));
        assert_eq!(row.size, stat.size);
        assert_eq!(row.mtime_ns, stat.mtime_ns);
        assert_eq!(
            row.creation_ns,
            self.disk().recorded_creation(stat.btime_ns)
        );
        assert_eq!(row.last_oid.as_ref(), Some(oid));
        assert_eq!(row.readback.as_ref().unwrap().disk_path, stat.disk_path);
    }

    fn move_files(&mut self) {
        clock(&mut self.s, 1000);
        let moves = self
            .case
            .seeds
            .iter()
            .map(|seed| {
                let proposal = &self.case.proposals[seed.file];
                mv(proposal.from, proposal.to)
            })
            .collect();
        env_tree(&mut self.s, &self.tree, moves);
    }

    fn writer(&self, caller: &Caller) -> TreeCtx {
        let st = &self.s.st;
        let tc = st.tree_ctx(caller, &self.ctx).unwrap();
        assert!(tc.eligible && tc.writer);
        assert_eq!(tc.root, self.tree);
        assert_eq!(tc.writer_tree.as_deref(), Some(self.tree.as_str()));
        let designation = st.designation();
        let pairing = designation
            .iter()
            .find(|pair| pair.branch == self.case.branch)
            .unwrap();
        assert_eq!(pairing.tree, self.tree);
        assert_eq!(
            (pairing.expected_ref.as_ref(), pairing.base.as_ref()),
            (None, None)
        );
        assert!(st.files.git.of_tree(&self.tree).is_none());
        tc
    }

    fn check_prepared(&self, prepared: &PreparedSettle) -> Rows<'a, PreparedFile> {
        let lane_tip = self.tip();
        assert_eq!(prepared.tip, Some(lane_tip));
        assert_eq!(prepared.epoch, EpochKind::Partial);
        assert!(!prepared.explicit_all);
        let out = &prepared.out;
        assert_eq!(out.rebinds.len(), self.files.len());
        assert_eq!(out.results.len(), self.files.len());
        assert_eq!(out.fileobs.len(), self.files.len());
        assert!(out.binds.is_empty() && out.resolved.is_empty() && out.unified.is_empty());
        assert!(out.pending.is_empty() && out.anchors.is_empty());
        assert!(out.moves.is_empty() && out.prefixev.is_empty());
        let st = &self.s.st;
        let view = st.view_of(&prepared.snapshot, prepared.tip);
        let params = st.params(&prepared.tree, self.case.branch, true, &view);
        assert!(!params.main);
        self.case
            .proposals
            .iter()
            .map(|(&label, proposal)| {
                let seeded = &self.files[label];
                let n = seeded.nid;
                assert_eq!(prepared.revisions[&n], self.revisions[proposal.rev]);
                assert_eq!(prepared.revisions[&n], revision(&self.s, lane_tip, n));
                let file = &prepared.snapshot.nodes[&n];
                assert_eq!(
                    file.fields["path"],
                    Value::Path(self.case.path(proposal.from))
                );
                assert!(
                    view.files
                        .iter()
                        .all(|file| file.root != self.case.root || file.path != proposal.to)
                );
                let result = &out.results[&n.0];
                assert_eq!(
                    result.state,
                    LState::MovedAuto,
                    "{} {label}",
                    self.case.name
                );
                assert_eq!(result.at.as_deref(), Some(proposal.to));
                assert!(result.fresh && !result.committed && result.guess.is_none());
                assert!(result.proposals.is_empty() && result.committed_moves.is_empty());
                assert!(crate::r4::settle::if6_rebind_rule(result, &params, true));
                let (kind, how) = result.evidence.unwrap();
                assert_eq!((evidence_token(kind), how), (proposal.evidence, "lazy"));
                let rb = out.rebinds.iter().find(|r| r.n == n.0).unwrap();
                assert_eq!(
                    (rb.from.as_str(), rb.to.as_str()),
                    (proposal.from, proposal.to)
                );
                assert_eq!(rb.relink, format!("{how}/{}", proposal.evidence));
                assert!(rb.observed_git.is_none() && rb.observed_blob.is_none());
                assert_eq!(rb.oid.as_ref(), Some(&seeded.oid));
                assert_eq!(self.disk().stat(proposal.from), StatOut::Absent);
                let destination = self.stat(proposal.to);
                assert!(seeded.stat.id.same(&destination.id));
                assert_eq!(destination.nlink, 1);
                assert_eq!(destination.size, seeded.stat.size);
                assert_eq!(rb.bytes, destination.size);
                assert_eq!(
                    crate::r4::text::oid(params.algo, self.disk().read(proposal.to).unwrap()),
                    seeded.oid
                );
                let (_, proposed) = out
                    .fileobs
                    .iter()
                    .find(|((m, tree), _)| *m == n.0 && *tree == self.tree)
                    .unwrap();
                assert!(
                    out.conditional_fileobs.contains(&n.0) && out.observed_fileobs.contains(&n.0)
                );
                let before = self.fileobs(n);
                self.check_content_row(before, &seeded.stat, &seeded.oid);
                self.check_content_row(proposed, &destination, &seeded.oid);
                assert_eq!(
                    proposed.readback.as_ref().unwrap().hlc,
                    st.hlc.peek_commit(st.env.wall_ms)
                );
                (
                    label,
                    PreparedFile {
                        destination,
                        before: before.clone(),
                        proposed: proposed.clone(),
                    },
                )
            })
            .collect()
    }

    fn intervene(&mut self, prepared: &PreparedSettle) {
        let initial = self.tip();
        let Some(edit) = &self.case.intervention else {
            assert_eq!(prepared.tip, Some(initial));
            return;
        };
        let n = self.files[edit.file].nid;
        let initial_seq = self.s.st.commit_seq;
        self.s.ok(
            tx(vec![set(n.0, &[("abstract", t(edit.value))])]),
            self.ctx.clone(),
        );
        let seq = self.tip();
        let child = &self.s.st.dag.commits[&seq];
        assert_eq!(self.s.st.commit_seq, initial_seq + 1);
        assert_eq!(seq, self.s.st.commit_seq);
        assert_eq!(
            child.ref_id,
            self.s.st.dag.live(self.case.branch).unwrap().id
        );
        assert_eq!(child.parents, [initial]);
        assert_eq!(child.kind, "ordinary");
        assert_eq!(
            child.changeset,
            BTreeMap::from([(
                Key::Node(n, Aspect::Field("abstract".into())),
                (
                    KState::ABSENT,
                    KState::Plain(Some(KVal::Value(Value::Text(edit.value.into()))))
                ),
            )])
        );
        self.revisions.insert(edit.rev, seq);
        assert_eq!(revision(&self.s, seq, n), seq);
        assert!(seq > prepared.revisions[&n]);
        for other in self.files.values().filter(|file| file.nid != n) {
            assert_eq!(
                revision(&self.s, seq, other.nid),
                prepared.revisions[&other.nid]
            );
        }
    }

    fn check_file(&self, state: &State, seq: u64, n: Nid, expected: &FileImage<'_>) {
        let node = state.live(n).unwrap();
        assert_eq!(
            node.text("root"),
            Some(self.case.root),
            "{} {n}",
            self.case.name
        );
        assert_eq!(
            node.fields["path"],
            Value::Path(self.case.path(expected.path)),
            "{} {n}",
            self.case.name
        );
        assert_eq!(
            node.text("abstract"),
            expected.abstract_,
            "{} {n}",
            self.case.name
        );
        assert_eq!(
            revision(&self.s, seq, n),
            self.revisions[expected.rev],
            "{} {n}",
            self.case.name
        );
    }
}

fn env_tree(s: &mut S, tree: &str, ops: Vec<TreeOp>) {
    s.ok(
        Cmd::EnvTree {
            tree: tree.into(),
            volume: Some("C".into()),
            caps: None,
            ops,
        },
        Ctx::default(),
    );
}

impl Scenario<'_> {
    fn run(mut self) {
        self.move_files();
        let st = &self.s.st;
        let caller = st.resolve_keyed(&self.ctx, false, None).unwrap();
        assert_eq!(caller.branch, self.case.branch);
        assert!(self.ctx.key.is_none() && !self.ctx.dry);
        st.rights(&caller, &self.ctx).verb("links-sync").unwrap();
        assert_eq!(st.writable(&caller.branch, false).unwrap(), RefKind::Work);
        st.tree_mismatch(&caller, &self.ctx).unwrap();
        let tc = self.writer(&caller);
        let prepared_tip = self.tip();
        let initial_seq = st.commit_seq;
        let initial = cold(&self.s, prepared_tip);
        let source = live_target(st, &initial, &Target::Id(self.source)).unwrap();
        let scope = st.settle_scope(&initial, Some(source), false);
        let mut ids: Vec<_> = self.files.values().map(|seed| seed.nid).collect();
        ids.sort_unstable();
        assert_eq!(scope, ids);
        let prepared = st.prepare_settle(&caller, &tc, &scope, EpochKind::Partial, false);
        assert_eq!(prepared.snapshot.nodes, initial.nodes);
        assert_eq!(prepared.tree, tc);
        assert_eq!(self.tip(), prepared_tip);
        assert_eq!(self.s.st.commit_seq, initial_seq);
        let prepared_files = self.check_prepared(&prepared);
        let captured = capture_rebinds(&prepared, &ids);
        let designation = self.s.st.designation();
        self.intervene(&prepared);
        let parent_seq = self.tip();
        assert_eq!(
            parent_seq != prepared_tip,
            self.case.intervention.is_some(),
            "the fixture controls whether the lane tip advances before resume"
        );
        let parent = cold(&self.s, parent_seq);
        let st = &self.s.st;
        let original_view = st.view_of(&prepared.snapshot, prepared.tip);
        let live_view = st.view_of(&parent, Some(parent_seq));
        assert_eq!(
            live_view, original_view,
            "intervention changed resolver inputs"
        );
        assert_eq!(st.designation(), designation);
        assert_eq!(self.writer(&caller), tc);
        let params = st.params(&tc, self.case.branch, true, &live_view);
        for (&file, expected) in &self.case.before {
            let n = self.files[file].nid;
            self.check_file(&parent, parent_seq, n, expected);
            let witnessed = &prepared_files[file];
            assert_eq!(self.fileobs(n), &witnessed.before);
            let action = &self.case.proposals[file];
            assert_eq!(self.disk().stat(action.from), StatOut::Absent);
            assert_eq!(self.stat(action.to), witnessed.destination);
            assert!(crate::r4::settle::if6_rebind_rule(
                &prepared.out.results[&n.0],
                &params,
                true
            ));
        }

        // Derive the new child from the lane ref and DAG before checking any returned identities.
        let prior_ref = st.dag.live(self.case.branch).unwrap().clone();
        let prior_keys: BTreeSet<_> = st.dag.commits.keys().copied().collect();
        let prior_seq = st.commit_seq;
        let case = self.case.name;
        let expected = expected_settle(&self.s, &parent, parent_seq, &self.tree, captured, case);
        let (reply, landed) = self
            .s
            .st
            .apply_settle(&caller, &self.ctx, prepared, None, [0; 16], "LinksSync")
            .unwrap();
        assert_eq!(
            reply.diff, expected.diff,
            "{case}: R4C-11 comparator Reply.diff"
        );
        let st = &self.s.st;
        let lane = st.dag.live(self.case.branch).unwrap();
        let child_seq = lane.tip.expect("the fixture lane has a head after resume");
        let keys: BTreeSet<_> = st.dag.commits.keys().copied().collect();
        assert_eq!(
            st.commit_seq,
            prior_seq + 1,
            "{}: resume must land one commit",
            self.case.name
        );
        assert_eq!(
            keys.difference(&prior_keys).copied().collect::<Vec<_>>(),
            [child_seq]
        );
        assert!(prior_keys.is_subset(&keys));
        assert_eq!(child_seq, st.commit_seq);
        assert_eq!(child_seq, expected.seq);
        assert_eq!(lane.id, prior_ref.id);
        assert_eq!((&lane.name, lane.kind), (&prior_ref.name, RefKind::Work));
        assert_eq!(lane.ref_seq_next, prior_ref.ref_seq_next + 1);
        assert_eq!(lane.moves.len(), prior_ref.moves.len() + 1);
        assert_eq!(
            &lane.moves[..prior_ref.moves.len()],
            prior_ref.moves.as_slice()
        );
        let movement = lane.moves.last().unwrap();
        assert_eq!(
            (movement.old, movement.new),
            (Some(parent_seq), Some(child_seq))
        );
        assert_eq!(movement.reason, MoveReason::Commit);
        let commit = &st.dag.commits[&child_seq];
        assert_eq!(commit.seq, child_seq);
        assert_eq!(commit.parents, [self.revisions[self.case.parent_rev]]);
        assert_eq!(commit.parents, [parent_seq]);
        assert_eq!(commit.kind, "ordinary");
        assert_eq!(commit.ref_id, prior_ref.id);
        assert_eq!(commit.ref_seq, prior_ref.ref_seq_next);
        assert_eq!(commit.hlc, expected.commit_hlc);
        assert!(commit.git.is_none());
        assert_eq!(reply.outcome, Outcome::Ok);
        assert_eq!(reply.branch.as_deref(), Some(self.case.branch));
        assert_eq!(reply.rev, Some(parent_seq));
        assert_eq!(
            reply.commit,
            Some(child_seq),
            "Reply.commit must identify the landed child"
        );
        assert_eq!(reply.rev_new, Some(child_seq));
        assert_eq!(landed, Some(child_seq));
        assert_eq!(reply.diff, commit.changeset);
        assert_eq!(
            commit.changeset, expected.diff,
            "{case}: R4C-11 landed changeset"
        );
        assert_eq!(
            reply.yields.as_slice(),
            [expected.yield_],
            "{case}: R4C-11 settle yield"
        );
        self.revisions.insert(self.case.child_rev, child_seq);
        self.check_yield(&reply, child_seq);

        let child = cold(&self.s, child_seq);
        let live = st.dag.state_at(lane.tip, &st.alloc);
        assert_eq!(child, expected.state, "{case}: R4C-11 cold child state");
        assert_eq!(
            live.as_ref(),
            &expected.state,
            "{case}: R4C-11 live child state"
        );
        let live_revisions = st.dag.local_seqs_all(Some(child_seq));
        for (&n, &rev) in &expected.revisions {
            assert_eq!(
                live_revisions.get(&n).map(|local| local.0),
                Some(rev),
                "{case}: R4C-11 live revision for {n}"
            );
            assert_eq!(
                revision(&self.s, child_seq, n),
                rev,
                "{case}: R4C-11 cold revision for {n}"
            );
        }
        assert_eq!(
            st.files.rt.fileobs, expected.fileobs,
            "{case}: R4C-11 FILEOBS rows"
        );
        assert_eq!(
            st.files.rt.trees.get(&self.tree),
            Some(&expected.tree_row),
            "{case}: R4C-11 settle epoch"
        );
        assert_eq!(live.nodes, child.nodes);
        self.check_delta(&reply, &parent, &child);
        for (&file, (expected, preserve)) in &self.case.after {
            let seeded = &self.files[file];
            let n = seeded.nid;
            self.check_file(&child, child_seq, n, expected);
            if *preserve {
                assert!(!self.case.rebinds.contains_key(file));
                assert_eq!(
                    child.nodes[&n], parent.nodes[&n],
                    "preserve {file}'s complete node"
                );
                assert_eq!(
                    self.fileobs(n),
                    &prepared_files[file].before,
                    "preserve {file}'s FILEOBS"
                );
            } else {
                let [_, to] = self.case.rebinds[file];
                assert_eq!(expected.path, to);
                assert_eq!(self.revisions[expected.rev], child_seq);
                assert_eq!(self.stat(to), prepared_files[file].destination);
                let actual = self.fileobs(n);
                assert_eq!(actual, &prepared_files[file].proposed);
                self.check_content_row(actual, &self.stat(to), &seeded.oid);
            }
        }
    }

    fn check_yield(&self, reply: &Reply, child_seq: u64) {
        assert_eq!(reply.yields.len(), 1);
        let result = &reply.yields[0];
        assert_eq!(result.index, 0);
        assert_eq!(result.proc, "tx.links_sync");
        assert_eq!(result.rows.len(), 1);
        let fields = &result.rows[0];
        assert_eq!(
            fields
                .iter()
                .map(|(key, _)| key.as_str())
                .collect::<Vec<_>>(),
            ["rebound", "pending", "states", "commit"]
        );
        let mut expected: Vec<_> = self
            .case
            .rebinds
            .iter()
            .map(|(file, paths)| (self.files[file].nid, file, paths))
            .collect();
        expected.sort_by_key(|(n, _, _)| *n);
        let expected = Cj::Arr(
            expected
                .into_iter()
                .map(|(n, file, [from, to])| {
                    Cj::Obj(vec![
                        ("file".into(), Cj::Str(n.to_string())),
                        ("from".into(), Cj::Str(format!("{}:{from}", self.case.root))),
                        ("to".into(), Cj::Str(format!("{}:{to}", self.case.root))),
                        (
                            "evidence".into(),
                            Cj::Str(self.case.proposals[file].evidence.into()),
                        ),
                    ])
                })
                .collect(),
        );
        assert_eq!(
            row(reply, "rebound"),
            expected.text(),
            "{}: fixture rebind projection",
            self.case.name
        );
        assert_eq!(row(reply, "pending"), "0");
        assert_eq!(row(reply, "commit"), format!("s{child_seq}"));
    }

    fn check_delta(&self, reply: &Reply, parent: &State, child: &State) {
        let keys: BTreeSet<_> = self
            .case
            .rebinds
            .keys()
            .flat_map(|file| {
                let n = self.files[file].nid;
                [
                    Key::Node(n, Aspect::Observation),
                    Key::Node(n, Aspect::Field("aliases".into())),
                ]
            })
            .collect();
        assert_eq!(reply.diff.keys().cloned().collect::<BTreeSet<_>>(), keys);
        for (&file, &[from, to]) in &self.case.rebinds {
            let seeded = &self.files[file];
            let n = seeded.nid;
            let before = parent.live(n).unwrap();
            let after = child.live(n).unwrap();
            let stat = self.stat(to);
            let old = Value::Path(self.case.path(from));
            assert_eq!(before.fields["path"], old);
            let after_path = Value::Path(self.case.path(to));
            let relink = format!("lazy/{}", self.case.proposals[file].evidence);
            let observation = KState::Plain(Some(KVal::Observation(vec![
                Some(after_path),
                Some(Value::Oid(seeded.oid.clone())),
                Some(Value::Int(i64::try_from(stat.size).unwrap())),
                None,
                None,
                Some(Value::Text(relink)),
            ])));
            let aliases = Aspect::Field("aliases".into());
            let mut alias_values = before
                .fields
                .get("aliases")
                .map_or_else(Vec::new, |v| v.elems().to_vec());
            assert!(!alias_values.contains(&old));
            alias_values.push(old);
            let aliases_image = KState::Plain(Some(KVal::Value(Value::set(alias_values).unwrap())));
            for (aspect, expected) in [(Aspect::Observation, observation), (aliases, aliases_image)]
            {
                let values = &reply.diff[&Key::Node(n, aspect.clone())];
                assert_eq!(values.0, before.kstate(&parent.schema, &aspect));
                assert_eq!(values.1, after.kstate(&child.schema, &aspect));
                assert_eq!(
                    values.1, expected,
                    "{} {file}: {aspect:?} after-image",
                    self.case.name
                );
            }
        }
    }
}

fn run(name: &str) {
    let input = read_input();
    let mut cases = parse_input(&input)
        .unwrap_or_else(|err| panic!("IF6_SETTLE_REVISION_PARSE: {INPUT}: {err}"));
    Scenario::new(cases.remove(name).expect("named fixture case")).run();
}

#[test]
fn if6_settle_revision_both_revisions_unchanged() {
    run("if6-both-revisions-unchanged");
}

#[test]
fn if6_settle_revision_stale_a_keeps_b() {
    run("if6-stale-a-keeps-b");
}
