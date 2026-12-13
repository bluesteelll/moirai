//! `fixtures/carrier` (WP-21): per case (`fixtures/carrier/INDEX.md` §2–§4) the commit object parses and re-encodes;
//! the tree rebuilt from the first parent's tree, `old/` and `new/` lists exactly the blobs of `tree.lst` and passes the
//! image check ([F14 §3]–§9); the classification is the case's `class` ([F14 §10.9]); and items 1–9, re-derived from
//! the carriers alone ([F14 §12.1]) with item 10 as the case states it, give the case's `c` and `commit-id`
//! ([F07 §3.1]); a native case verifies against `Klotho-Commit` with the exporter's bytes (§10.1–§10.5); a demoted case
//! states the id of its failed native reconstruction, which differs from `Klotho-Commit` unless a `Klotho-Ops` that is
//! not the entry count demoted it ([F14 §12.1]).

use std::collections::BTreeMap;
use std::path::PathBuf;

use moirai_format_oracle::canon::{self, Cv, Items};
use moirai_format_oracle::commit::{self, Commit, ImageEntry, Op};
use moirai_format_oracle::fixture::{self, Framed, hex_block, parse_framed};
use moirai_format_oracle::image::Parsed;
use moirai_format_oracle::image::commit::{
    self as icommit, CarrierCtx, CommitObj, ParentInfo, Verdict,
};
use moirai_format_oracle::image::git;
use moirai_format_oracle::image::node::{NodeFile, Prov};
use moirai_format_oracle::image::text::hlc_time;
use moirai_format_oracle::image::tree::{Tree, check_tree};
use moirai_format_oracle::log::{self, MarkerEntry, Payload, Record, Stop, sym};
use moirai_format_oracle::prim::{Algo, Oid, blake3_128, blake3_256, hex, lp, unhex};
use moirai_format_oracle::value::Value;

use super::canonical::case_named;
use super::common::{blobs, check_digest_parts, family, read, run_all, text};
use super::hex::{NC9_HEAD, NC9_LOG, scan_of, seq_ring_names_commits};

/// One carrier case with the values the checks and the other cases use.
pub struct Case {
    /// The directory name.
    pub name: String,
    /// The case directory.
    pub dir: PathBuf,
    /// `case.txt`.
    pub framed: Framed,
    /// The destination's object format.
    pub algo: Algo,
    /// `git-commit`.
    pub git_commit: Oid,
    /// `git-tree`.
    pub git_tree: Oid,
    /// `git-parent`: (object id, case name), in order.
    pub parents: Vec<(Oid, String)>,
    /// `commit-id`: the id the store holds for this git commit.
    pub commit_id: [u8; 32],
    /// `trailer-commit`: its `Klotho-Commit`, for a native candidate.
    pub trailer: Option<[u8; 32]>,
    /// The `hlc` of its `commit` block.
    pub hlc: u64,
    /// `changeset-digest`.
    pub changeset_digest: [u8; 32],
    /// `entry-count`: the item-10 entries of its tree diff ([F07 §10.4]), which `Klotho-Ops` states.
    pub entry_count: u64,
    /// The schema version of its tree's marker (1 when the tree rebuild fails; the case's own check reports that).
    pub schema_version: u32,
}

fn oid(algo: Algo, s: &str) -> Result<Oid, String> {
    let b = unhex(s).ok_or_else(|| format!("{s:?} is not hex"))?;
    match (algo, b.len()) {
        (Algo::Sha1, 20) => Ok(Oid::Sha1(b.try_into().expect("20"))),
        (Algo::Sha256, 32) => Ok(Oid::Sha256(b.try_into().expect("32"))),
        _ => Err(format!("{s} is not an object id of {}", algo.name())),
    }
}

fn id32(s: &str) -> Result<[u8; 32], String> {
    unhex(s)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| format!("{s:?} is not 64 hex digits"))
}

fn line<'a>(f: &'a Framed, k: &str) -> Result<&'a str, String> {
    f.line(k).ok_or_else(|| format!("no `{k}` line"))
}

impl Case {
    fn load(dir: PathBuf) -> Result<Case, String> {
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        let recs = parse_framed(&text(&dir.join("case.txt"))).map_err(|e| e.to_string())?;
        let [framed]: [Framed; 1] = recs
            .try_into()
            .map_err(|v: Vec<Framed>| format!("{} records, not one", v.len()))?;
        if framed.line("case") != Some(name.as_str()) {
            return Err("the `case` line is not the directory name".into());
        }
        let dest: Vec<&str> = line(&framed, "destination")?.split(' ').collect();
        let algo = match dest.get(1) {
            Some(&"sha1") => Algo::Sha1,
            Some(&"sha256") => Algo::Sha256,
            _ => return Err("the destination names no object format".into()),
        };
        let mut parents = Vec::new();
        for p in framed.all("git-parent") {
            let (o, c) = p
                .split_once(' ')
                .ok_or_else(|| format!("git-parent {p:?} lacks its case"))?;
            parents.push((oid(algo, o)?, c.to_owned()));
        }
        let commit = framed.block("commit").ok_or("no `commit` block")?;
        let hlc = commit
            .iter()
            .find_map(|l| l.strip_prefix("hlc "))
            .and_then(|h| u64::from_str_radix(h, 16).ok())
            .ok_or("the `commit` block has no hex hlc")?;
        Ok(Case {
            git_commit: oid(algo, line(&framed, "git-commit")?)?,
            git_tree: oid(algo, line(&framed, "git-tree")?)?,
            commit_id: id32(line(&framed, "commit-id")?)?,
            trailer: framed.line("trailer-commit").map(id32).transpose()?,
            changeset_digest: id32(line(&framed, "changeset-digest")?)?,
            entry_count: line(&framed, "entry-count")?
                .parse()
                .map_err(|_| "entry-count is not a count")?,
            schema_version: 1,
            hlc,
            parents,
            algo,
            name,
            dir,
            framed,
        })
    }
}

/// Every carrier case, indexed by name and by git id.
pub struct Cases {
    /// The cases in name order.
    pub list: Vec<Case>,
}

/// A tree as (path, bytes) by path.
type Files = BTreeMap<String, Vec<u8>>;

impl Cases {
    /// Loads every case directory of `fixtures/carrier`, then the schema version of each tree's marker.
    pub fn load() -> Cases {
        let base = family("carrier");
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&base)
            .expect("list fixtures/carrier")
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        let list = dirs
            .into_iter()
            .map(|d| {
                let n = d.display().to_string();
                Case::load(d).unwrap_or_else(|e| panic!("{n}: {e}"))
            })
            .collect();
        let mut cases = Cases { list };
        let versions: Vec<u32> = cases
            .list
            .iter()
            .map(|c| {
                cases
                    .files(&c.name)
                    .ok()
                    .and_then(|f| f.get(".klotho-image").cloned())
                    .and_then(|m| moirai_format_oracle::image::files::parse_marker(&m).ok())
                    .map_or(1, |m| m.schema_version as u32)
            })
            .collect();
        for (c, v) in cases.list.iter_mut().zip(versions) {
            c.schema_version = v;
        }
        cases
    }

    /// The case named `name`.
    pub fn get(&self, name: &str) -> Option<&Case> {
        self.list.iter().find(|c| c.name == name)
    }

    /// The case whose git commit is `o`.
    pub fn by_git(&self, o: &Oid) -> Option<&Case> {
        self.list.iter().find(|c| c.git_commit == *o)
    }

    /// A case whose root tree is `o`.
    pub fn by_tree(&self, o: &Oid) -> Option<&Case> {
        self.list.iter().find(|c| c.git_tree == *o)
    }

    /// The case's whole tree: its first parent's tree less `old/`, plus `new/` (`fixtures/carrier/INDEX.md` §2).
    pub fn files(&self, name: &str) -> Result<Files, String> {
        let c = self.get(name).ok_or_else(|| format!("no case {name}"))?;
        let mut files = match c.parents.first() {
            Some((_, p)) => self.files(p)?,
            None => Files::new(),
        };
        let old = c.dir.join("old");
        if old.exists() {
            for (p, b) in blobs(&old) {
                match files.remove(&p) {
                    Some(x) if x == b => {}
                    Some(_) => return Err(format!("old/{p} differs from the first parent's blob")),
                    None => return Err(format!("old/{p} is not in the first parent's tree")),
                }
            }
        }
        let new = c.dir.join("new");
        if new.exists() {
            for (p, b) in blobs(&new) {
                files.insert(p, b);
            }
        }
        Ok(files)
    }
}

/// One line of a `tree.lst` (`<mode> <type> <oid>` HT `<path>`, `fixtures/carrier/INDEX.md` §2).
struct Listed {
    /// `100644` (a blob) or `40000` (a tree), [F14 §3.2].
    mode: &'static str,
    /// The object id.
    oid: Oid,
    /// The path from the root.
    path: String,
}

fn listing(t: &str, algo: Algo) -> Result<Vec<Listed>, String> {
    let mut out = Vec::new();
    for l in t.lines() {
        let (meta, path) = l
            .split_once('\t')
            .ok_or_else(|| format!("tree.lst line {l:?} has no HT"))?;
        let (mode, o) = match meta.split(' ').collect::<Vec<_>>().as_slice() {
            ["100644", "blob", o] => ("100644", *o),
            ["40000", "tree", o] => ("40000", *o),
            _ => {
                return Err(format!(
                    "tree.lst line {l:?} is not a blob or a tree of [F14 §3.2]"
                ));
            }
        };
        out.push(Listed {
            mode,
            oid: oid(algo, o)?,
            path: path.to_owned(),
        });
    }
    Ok(out)
}

/// [F14 §3.2]: every blob id of the listing is the id of the rebuilt file, every tree's entries are in git's order,
/// every tree id is the id of the tree object built from its entries, and the root tree's id is `root`.
fn check_objects(listed: &[Listed], files: &Files, root: &Oid, algo: Algo) -> Result<(), String> {
    let blob_paths: Vec<&str> = listed
        .iter()
        .filter(|x| x.mode == "100644")
        .map(|x| x.path.as_str())
        .collect();
    let have: Vec<&str> = files.keys().map(String::as_str).collect();
    let mut sorted = blob_paths.clone();
    sorted.sort_unstable();
    if have != sorted {
        return Err(format!(
            "the rebuilt tree {have:?} is not tree.lst's blobs {sorted:?}"
        ));
    }
    for x in listed.iter().filter(|x| x.mode == "100644") {
        if git::object_id("blob", &files[&x.path], algo) != x.oid {
            return Err(format!(
                "{}: its bytes do not hash to its tree.lst blob id",
                x.path
            ));
        }
    }
    let parent_of = |p: &str| {
        p.rsplit_once('/')
            .map_or(String::new(), |(d, _)| d.to_owned())
    };
    let mut dirs: Vec<String> = listed
        .iter()
        .filter(|x| x.mode == "40000")
        .map(|x| x.path.clone())
        .collect();
    dirs.push(String::new());
    for d in &dirs {
        let entries: Vec<git::TreeEntry> = listed
            .iter()
            .filter(|x| parent_of(&x.path) == *d)
            .map(|x| git::TreeEntry {
                mode: x.mode,
                name: x.path.rsplit('/').next().unwrap_or(&x.path).to_owned(),
                oid: x.oid,
            })
            .collect();
        if entries.is_empty() || !git::in_git_order(&entries) {
            return Err(format!(
                "tree {d:?} is empty or not in git's entry order [F14 §3.2]"
            ));
        }
        let got = git::object_id("tree", &git::tree_object(&entries), algo);
        let want = if d.is_empty() {
            *root
        } else {
            listed
                .iter()
                .find(|x| x.path == *d)
                .expect("a listed tree")
                .oid
        };
        if got != want {
            return Err(format!("tree {d:?}: its entries do not hash to its id"));
        }
    }
    Ok(())
}

fn check(c: &Case, cases: &Cases) -> Result<(), String> {
    let f = &c.framed;
    // The commit object ([F14 §10.1]).
    let bytes = read(&c.dir.join("commit"));
    let obj: CommitObj = icommit::parse_commit_object(&bytes, c.algo).map_err(|e| e.to_string())?;
    if icommit::encode_commit_object(&obj) != bytes {
        return Err("the commit object does not re-encode byte for byte".into());
    }
    if obj.tree != c.git_tree {
        return Err("the commit's tree line is not git-tree".into());
    }
    let git_parents: Vec<Oid> = c.parents.iter().map(|p| p.0).collect();
    if obj.parents != git_parents {
        return Err("the commit's parent lines are not the git-parent lines".into());
    }
    // The objects ([F14 §3.2], §10.1): the commit's own id, and the tree rebuilt from the parent chain, whose blobs and
    // trees hash to tree.lst's ids; parent-tree.lst is the first parent's tree.lst; new/ and old/ are exactly the blobs
    // that differ between the two listings.
    let own = git::object_id("commit", &bytes, c.algo);
    if own != c.git_commit {
        return Err("the commit object does not hash to git-commit".into());
    }
    let files = cases.files(&c.name)?;
    let listed = listing(&text(&c.dir.join("tree.lst")), c.algo)?;
    check_objects(&listed, &files, &c.git_tree, c.algo)?;
    let parent_lst = c.dir.join("parent-tree.lst");
    let parent_listed = match c.parents.first() {
        Some((_, p)) => {
            let pc = cases
                .get(p)
                .ok_or_else(|| format!("git-parent names no case {p}"))?;
            let t = text(&parent_lst);
            if t != text(&pc.dir.join("tree.lst")) {
                return Err(format!("parent-tree.lst is not the tree.lst of {p}"));
            }
            listing(&t, c.algo)?
        }
        None if parent_lst.exists() => {
            return Err("parent-tree.lst of a commit without a parent".into());
        }
        None => Vec::new(),
    };
    let blobs_of = |l: &[Listed]| -> Vec<(String, Oid)> {
        l.iter()
            .filter(|x| x.mode == "100644")
            .map(|x| (x.path.clone(), x.oid))
            .collect()
    };
    let (now, before) = (blobs_of(&listed), blobs_of(&parent_listed));
    let mut want_new: Vec<String> = now
        .iter()
        .filter(|x| !before.contains(x))
        .map(|x| x.0.clone())
        .collect();
    let mut want_old: Vec<String> = before
        .iter()
        .filter(|x| !now.contains(x))
        .map(|x| x.0.clone())
        .collect();
    want_new.sort();
    want_old.sort();
    for (k, d, want) in [
        ("touched-new", "new", &want_new),
        ("touched-old", "old", &want_old),
    ] {
        let dir = c.dir.join(d);
        let got: Vec<String> = if dir.exists() {
            blobs(&dir).into_iter().map(|x| x.0).collect()
        } else {
            Vec::new()
        };
        if got != *want {
            return Err(format!(
                "{d}/ holds {got:?}, not the differing blobs {want:?}"
            ));
        }
        let n: usize = line(f, k)?
            .parse()
            .map_err(|_| format!("{k} is not a count"))?;
        if n != want.len() {
            return Err(format!("{k} is not the number of files under {d}/"));
        }
    }
    let blob_list: Vec<(String, Vec<u8>)> = files.into_iter().collect();
    let tree = check_tree(&blob_list, c.algo).map_err(|e| format!("tree: {e}"))?;
    let exported = !HAND_WRITTEN.contains(&c.name.as_str())
        && matches!(line(f, "class")?, "native" | "checkpoint");
    if exported && let Some((p, _)) = tree.files.iter().find(|(_, x)| !x.canonical) {
        return Err(format!(
            "an exported tree holds {p}, which is not the exporter's encoding of its parse [F14 §15]"
        ));
    }
    // Item 10 as stated: the digest input hashes to changeset-digest, and its entries recompute it with the entry count
    // ([F07 §10.4]).
    let block = f.block("digest-input").ok_or("no digest-input")?;
    let di = hex_block(block).map_err(|e| e.to_string())?;
    if blake3_256(&di) != c.changeset_digest {
        return Err("BLAKE3-256 of digest-input is not changeset-digest".into());
    }
    let n: u64 = line(f, "entry-count")?
        .parse()
        .map_err(|_| "entry-count is not a count")?;
    check_digest_parts(block, n, &c.changeset_digest)?;
    // Items 1–9 from the carriers ([F14 §12.1]).
    let mut parents = Vec::new();
    for (index, (oid, p)) in c.parents.iter().enumerate() {
        let pc = cases
            .get(p)
            .ok_or_else(|| format!("git-parent names no case {p}"))?;
        if pc.git_commit != *oid {
            return Err(format!(
                "git-parent row {} OID does not match the git-commit of {p}",
                index + 1
            ));
        }
        parents.push(ParentInfo {
            id: pc.commit_id,
            commit: pc.trailer,
            hlc: pc.hlc,
        });
    }
    let cx = CarrierCtx {
        parents,
        marker_schema_version: c.schema_version,
        algo: c.algo,
        own_oid: own,
        changeset_digest: c.changeset_digest,
        entry_count: n,
    };
    let (verdict, items) = icommit::import_items(&obj, &cx).map_err(|e| e.to_string())?;
    let class = line(f, "class")?;
    let verdict_ok = matches!(
        (&verdict, class),
        (Verdict::Native, "native")
            | (Verdict::Demoted(_), "demoted")
            | (Verdict::Checkpoint, "checkpoint")
            | (Verdict::Foreign, "foreign")
    );
    if !verdict_ok {
        return Err(format!("classified {verdict:?}, the case says {class}"));
    }
    let want_c = hex_block(f.block("c").ok_or("no `c` block")?).map_err(|e| e.to_string())?;
    let got_c = items.input();
    if got_c != want_c {
        let at = got_c
            .iter()
            .zip(&want_c)
            .position(|(a, b)| a != b)
            .unwrap_or(got_c.len().min(want_c.len()));
        return Err(format!(
            "the rebuilt C differs from `c` at byte {at} (lengths {} and {})",
            got_c.len(),
            want_c.len()
        ));
    }
    if blake3_256(&want_c) != c.commit_id || items.commit_id() != c.commit_id {
        return Err("commit-id is not BLAKE3-256 of `c`".into());
    }
    match &verdict {
        Verdict::Native => {
            if c.trailer != Some(c.commit_id) {
                return Err("a native case's commit-id is not its trailer-commit".into());
            }
            if exported {
                icommit::verify_native(&obj, &cx).map_err(|e| e.to_string())?;
            }
        }
        Verdict::Demoted(None) => {
            // [F14 §10.9]: the message part fails N step 1, so no native reconstruction exists to state.
            if f.line("native-commit-id").is_some() {
                return Err(
                    "native-commit-id for a commit demoted before any native reconstruction [F14 §10.9]"
                        .into(),
                );
            }
        }
        Verdict::Demoted(Some(native)) => {
            let want = id32(line(f, "native-commit-id")?)?;
            let got = native.commit_id();
            if got != want {
                return Err(format!(
                    "the failed native reconstruction {} is not native-commit-id",
                    hex(&got)
                ));
            }
            // [F14 §12.1]: a `Klotho-Ops` that is not the entry count demotes before any id is compared, so the
            // reconstruction may then equal `Klotho-Commit`; any other demotion is the id check failing (§12.6).
            let ops_demoted = matches!(
                icommit::classify(&obj.message),
                Ok(icommit::Class::Native(t)) if t.ops != Some(n)
            );
            if !ops_demoted && Some(want) == c.trailer {
                return Err(
                    "native-commit-id equals trailer-commit, yet Klotho-Ops is the entry count [F14 §12.1]"
                        .into(),
                );
            }
        }
        Verdict::Checkpoint | Verdict::Foreign => {}
    }
    for other in f.all("same-id") {
        let o = other.split(' ').next().unwrap_or(other);
        let oc = cases
            .get(o)
            .ok_or_else(|| format!("same-id names no case {o}"))?;
        if oc.commit_id != c.commit_id {
            return Err(format!("same-id {o} has another commit-id"));
        }
    }
    Ok(())
}

/// Native cases a person wrote (`fixtures/carrier/INDEX.md` §1 "Written by"): they verify by id alone; the exporter's
/// bytes (§10.1–§10.5) and canonical trees ([F14 §15]) are checked for every other native and checkpoint case.
const HAND_WRITTEN: &[&str] = &["defaults-explicit", "demoted-child"];

/// Fixtures whose conclusion differs from the oracle's reading of the specification, reported as spec findings until the
/// ruling lands. The walk runs them as expected failures: one that passes, or names no fixture, fails the walk.
const KNOWN: &[&str] = &[];

/// Every carrier case.
#[test]
fn carrier_cases() {
    let mut cases = Cases::load();
    let sync = cases.get("sync").expect("sync carrier case");
    let [(first_oid, first_name), (second_oid, second_name)] = sync.parents.as_slice() else {
        panic!("sync must have two Git parents");
    };
    assert_ne!(first_oid, second_oid, "sync must have distinct Git parents");
    let controls = [
        (first_name.clone(), *first_oid, *second_oid),
        (second_name.clone(), *second_oid, *first_oid),
    ];
    for (index, (name, oid, other_oid)) in controls.into_iter().enumerate() {
        let row = index + 1;
        let parent = cases
            .list
            .iter()
            .position(|c| c.name == name)
            .expect("sync parent case");
        assert_eq!(cases.list[parent].git_commit, oid);

        // Preserve the case and its reconstruction inputs, but give it the other row's OID.
        cases.list[parent].git_commit = other_oid;
        let result = check(cases.get("sync").expect("sync carrier case"), &cases);
        cases.list[parent].git_commit = oid;
        let Err(error) = result else {
            panic!("sync accepted the wrong Git OID for parent row {row} ({name})");
        };
        assert_eq!(
            error,
            format!("git-parent row {row} OID does not match the git-commit of {name}")
        );
    }

    let child = cases
        .get("b-demoted-child")
        .expect("b-demoted-child carrier case");
    let [(parent_oid, parent_name)] = child.parents.as_slice() else {
        panic!("b-demoted-child must have one Git parent");
    };
    assert_eq!(parent_name, "b-demoted");
    let parent_oid = *parent_oid;
    let wrong_oid = child.git_commit;
    assert!(matches!(parent_oid, Oid::Sha256(_)));
    assert!(matches!(wrong_oid, Oid::Sha256(_)));
    assert_ne!(parent_oid, wrong_oid);
    let parent = cases
        .list
        .iter()
        .position(|c| c.name == "b-demoted")
        .expect("b-demoted carrier case");
    assert_eq!(cases.list[parent].git_commit, parent_oid);

    // Keep the child headers and named parent context intact while changing the parent's OID.
    cases.list[parent].git_commit = wrong_oid;
    let result = check(
        cases
            .get("b-demoted-child")
            .expect("b-demoted-child carrier case"),
        &cases,
    );
    cases.list[parent].git_commit = parent_oid;
    let Err(error) = result else {
        panic!("b-demoted-child accepted the wrong Git OID for parent row 1 (b-demoted)");
    };
    assert_eq!(
        error,
        "git-parent row 1 OID does not match the git-commit of b-demoted"
    );

    assert_eq!(
        cases.list.len(),
        51,
        "fixtures/carrier/INDEX.md §5 lists 51 cases"
    );
    run_all(
        "fixtures/carrier",
        &cases.list,
        |c| c.name.clone(),
        KNOWN,
        |c| check(c, &cases),
    );
}

const NC9_TITLE: &str = "NC-9 synthetic task";
const NC9_HLCS: [u64; 2] = [1_790_000_001_000 << 16, 1_790_000_002_000 << 16];

type Nc9Symbols<'a> = BTreeMap<(u8, u32), &'a str>;

fn nc9_symbols<'a>(scan: &'a log::Scan, through: &Record) -> Nc9Symbols<'a> {
    scan.groups
        .iter()
        .flat_map(|group| &group.records)
        .take_while(|record| record.hdr.lsn <= through.hdr.lsn)
        .flat_map(|record| record.symdefs.iter().flatten())
        .map(|def| ((def.class, def.id), def.text.as_str()))
        .collect()
}

fn nc9_symbol<'a>(symbols: &Nc9Symbols<'a>, class: u8, id: u32) -> &'a str {
    symbols
        .get(&(class, id))
        .copied()
        .unwrap_or_else(|| panic!("undefined NC-9 symbol {id} of class {class}"))
}

fn nc9_raw_items(
    raw: &Commit,
    symbols: &Nc9Symbols<'_>,
    parents: Vec<[u8; 32]>,
    digest: [u8; 32],
) -> Items {
    assert_eq!(raw.import, commit::import::LOCAL);
    assert!(
        raw.stated.iter().all(Option::is_none),
        "stated-parent override"
    );
    assert_eq!(raw.parents.len(), parents.len());
    assert_eq!(raw.ref_id, 0);
    assert_eq!(nc9_symbol(symbols, sym::REF, raw.ref_sym), "main");
    assert_eq!(raw.actor_src, 1, "actor supplied by the lease");
    let actor = nc9_symbol(symbols, sym::ACTOR, raw.actor);
    let role = nc9_symbol(symbols, sym::ROLE, u32::from(raw.role));
    assert_eq!((actor, role), ("orch", "orchestrator"));
    assert_eq!(raw.session, 0, "empty commit session tag");
    assert!(raw.git.is_none(), "Git provenance group present");
    assert!(raw.foreign_git.is_none(), "foreign Git group present");
    assert!(raw.idem.is_none() && raw.cs_ref.is_none() && raw.bodies.is_empty());
    assert_eq!(raw.schema_version, 1);
    let message = raw.msg.as_ref().expect("raw message present");
    assert_eq!(
        &canon::normalise(message.as_bytes()).expect("normalizable raw message"),
        message,
        "raw message must already be normalized",
    );
    assert_eq!(raw.changeset_digest, digest, "raw item 10 digest");
    Items {
        kind: commit::kind_name(raw.kind).expect("raw kind name").into(),
        parents,
        hlc: raw.hlc,
        actor: actor.into(),
        role: role.into(),
        session: String::new(),
        git_algo: String::new(),
        git_head: Vec::new(),
        git_branch: String::new(),
        git_worktree: String::new(),
        git_base: Vec::new(),
        message: message.clone(),
        schema_version: raw.schema_version,
        origin: raw.origin,
        foreign: Oid::None,
        changeset_digest: digest,
    }
}

// F07 Â§Â§7.2â€“7.3, 10.2â€“10.3. The native and raw projections share framing, and each supplies its own values.
fn nc9_existence_entry(uid: &[u8; 16], existence: &[u8]) -> Vec<u8> {
    let mut entry = vec![1]; // node section
    entry.extend_from_slice(uid);
    entry.extend_from_slice(&[1, 0]); // existence class, plain cstate
    entry.extend_from_slice(existence);
    entry
}

fn nc9_create_entries(uid: &[u8; 16], kind: &str, title: &str) -> Vec<Vec<u8>> {
    let mut live = vec![1];
    lp(&mut live, kind.as_bytes());
    live.push(0); // no existence-conflict snapshot
    let mut field = vec![1];
    field.extend_from_slice(uid);
    field.push(4); // field class
    lp(&mut field, b"title");
    field.push(0); // plain cstate
    field.extend_from_slice(&Cv::Text(title.into()).encode());
    vec![nc9_existence_entry(uid, &live), field]
}

fn nc9_deleted_existence(kind: &str, reason: &str, replacement: Option<&[u8; 16]>) -> Vec<u8> {
    let mut deleted = vec![2];
    lp(&mut deleted, kind.as_bytes());
    lp(&mut deleted, reason.as_bytes());
    lp(&mut deleted, replacement.map_or(&[][..], |uid| &uid[..]));
    deleted
}

fn nc9_hex(framed: &Framed, name: &str) -> Vec<u8> {
    let block = framed
        .block(name)
        .unwrap_or_else(|| panic!("missing {name} block"));
    hex_block(block).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn nc9_digest(entries: &[Vec<u8>], declaration: &Framed, carrier: &Case) -> [u8; 32] {
    let count = entries.len() as u64;
    let mut input = Vec::new();
    lp(&mut input, b"klotho-changeset-v1");
    for entry in entries {
        input.extend_from_slice(entry);
    }
    input.extend_from_slice(&count.to_le_bytes());
    assert_eq!(
        input,
        nc9_hex(declaration, "digest-input"),
        "canonical item 10"
    );
    assert_eq!(
        input,
        nc9_hex(&carrier.framed, "digest-input"),
        "carrier item 10"
    );
    assert_eq!(
        count.to_string(),
        declaration
            .line("entry-count")
            .expect("canonical entry count")
    );
    assert_eq!(count, carrier.entry_count, "carrier entry count");
    let digest = canon::changeset_digest(entries);
    assert_eq!(
        hex(&digest),
        declaration
            .line("changeset-digest")
            .expect("canonical digest")
    );
    assert_eq!(digest, carrier.changeset_digest, "carrier changeset digest");
    digest
}

fn nc9_native_object(case: &Case) -> (Oid, CommitObj) {
    assert_eq!(case.framed.line("destination"), Some("N sha1 full"));
    let bytes = read(&case.dir.join("commit"));
    let object = icommit::parse_commit_object(&bytes, case.algo).expect("native commit object");
    assert_eq!(icommit::encode_commit_object(&object), bytes);
    let oid = git::object_id("commit", &bytes, case.algo);
    assert_eq!(oid, case.git_commit);
    (oid, object)
}

fn nc9_native_tree(cases: &Cases, case: &Case, object: &CommitObj) -> Tree {
    let files = cases.files(&case.name).expect("rebuild native tree");
    let listed =
        listing(&text(&case.dir.join("tree.lst")), case.algo).expect("native tree listing");
    assert_eq!(object.tree, case.git_tree);
    check_objects(&listed, &files, &object.tree, case.algo)
        .expect("bind files to the native tree object");
    let files: Vec<_> = files.into_iter().collect();
    assert_eq!(files.len(), 2, "marker and one node in {}", case.name);
    let tree = check_tree(&files, case.algo).expect("parse native tree");
    assert!(tree.canonical(), "native tree uses exporter bytes");
    assert_eq!(tree.marker.schema_version, 1);
    tree
}

fn nc9_node(tree: &Tree) -> (&str, &NodeFile) {
    let [(marker_path, marker), (path, file)] = tree.files.as_slice() else {
        panic!("expected a marker and one native node");
    };
    assert_eq!(marker_path, ".klotho-image");
    assert!(matches!(marker.parsed, Parsed::Marker(_)));
    let Parsed::Node(node) = &file.parsed else {
        panic!("expected native node at {path}");
    };
    assert_eq!(node.kind, "task");
    assert_eq!(node.title.as_deref(), Some(NC9_TITLE));
    // The parser elides schema-1 defaults. Equality with this complete shape rules out all other state keys.
    assert_eq!(
        **node,
        NodeFile {
            uid: node.uid,
            kind: node.kind.clone(),
            title: node.title.clone(),
            tomb: node.tomb,
            created: node.created.clone(),
            updated: node.updated.clone(),
            deleted: node.deleted.clone(),
            ..NodeFile::default()
        },
        "native node has state beyond the NC-9 recipe",
    );
    if !node.tomb {
        let bytes = file.encoded.as_slice();
        assert!(
            bytes
                .split(|&b| b == b'\n')
                .any(|line| line == b"status: open")
        );
    }
    (path, node)
}

fn nc9_identity(
    raw: &Commit,
    raw_items: &Items,
    declaration: &Framed,
    case: &Case,
    object: &CommitObj,
    context: &CarrierCtx,
) -> [u8; 32] {
    let c = nc9_hex(declaration, "c");
    let (class, native_items) = icommit::derive_items(object, context).expect("rebuild native C");
    let icommit::Class::Native(trailers) = class else {
        panic!("{} did not classify as native", case.name);
    };
    fixture::same("raw C", &raw_items.input(), &c).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; raw message {:?}, native message {:?}",
            case.name, raw_items.message, native_items.message
        )
    });
    assert_eq!(native_items.input(), c, "{} native C", case.name);
    assert_eq!(
        nc9_hex(&case.framed, "c"),
        c,
        "{} carrier declaration C",
        case.name
    );
    let id = raw_items.commit_id();
    assert_eq!(
        hex(&id),
        declaration.line("commit-id").expect("canonical commit-id")
    );
    assert_eq!(native_items.commit_id(), id);
    assert_eq!(raw.commit_id, id, "raw stored commit ID");
    assert_eq!(case.commit_id, id, "carrier declared commit ID");
    assert_eq!(trailers.commit, Some(id), "Klotho-Commit");
    assert_eq!(trailers.origin, raw_items.origin, "Klotho-Origin");
    assert_eq!(trailers.ref_name.as_deref(), Some("main"), "Klotho-Ref");
    assert_eq!(trailers.ops, Some(context.entry_count), "Klotho-Ops");
    icommit::check_exporter_bytes(object, &trailers, &native_items).expect("native exporter bytes");
    id
}

/// Link the NC-9 operation log, canonical declarations and native Git image by independently rebuilt C and item 10.
#[test]
fn nc9_create_revert_bytes() {
    let cases = Cases::load();
    let create_case = cases.get("nc9-create").expect("missing nc9-create carrier");
    let revert_case = cases.get("nc9-revert").expect("missing nc9-revert carrier");
    let [create_decl, revert_decl] = [create_case, revert_case].map(|case| {
        let selector = format!("tombstones.cases {} commit-id", case.name);
        assert_eq!(case.framed.all("canonical"), [selector.as_str()]);
        case_named(&format!("cases/tombstones.cases#{}", case.name))
    });

    let (slot, log, extents) = scan_of(NC9_HEAD, NC9_LOG, &[]).expect("decode NC-9 log");
    let scan = &log.scan;
    assert!(
        matches!(scan.stop, Stop::End(_)) && log.zero_tail,
        "{:?}",
        scan.stop
    );
    assert_eq!(scan.end, slot.committed_lsn);
    assert_eq!(scan.end, slot.durable_lsn);
    assert_eq!(
        (slot.epoch, slot.epoch_lsn, slot.project_oid_algo),
        (1, 0, 1)
    );
    assert_eq!((extents[0].0, extents[0].1.len()), (1, 65_536));
    seq_ring_names_commits(&slot, scan).expect("NC-9 sequence ring");
    fixture::check_head_fold(&slot, scan).expect("selected NC-9 HEAD fold");
    let [start, init, claim, create_group, revert_group] = scan.groups.as_slice() else {
        panic!("expected five NC-9 groups");
    };
    assert!(matches!(
        start.records.as_slice(),
        [Record {
            payload: Payload::ExtentHead(_),
            ..
        }]
    ));
    assert!(matches!(
        init.records.as_slice(),
        [
            Record {
                payload: Payload::RefUpdate(_),
                ..
            },
            Record {
                payload: Payload::RefTable(_),
                ..
            }
        ]
    ));
    assert!(matches!(
        claim.records.as_slice(),
        [Record {
            payload: Payload::Lease(_),
            ..
        }]
    ));
    let [
        create_record @ Record {
            payload: Payload::Commit(create),
            ..
        },
    ] = create_group.records.as_slice()
    else {
        panic!("expected only C1 Commit in its group");
    };
    let [
        revert_record @ Record {
            payload: Payload::Commit(revert),
            ..
        },
        Record {
            payload: Payload::Marker(markers),
            ..
        },
    ] = revert_group.records.as_slice()
    else {
        panic!("expected C2 Commit followed by the deleted Marker in its group");
    };
    assert_eq!(
        (create.kind, revert.kind),
        (commit::kind::ORDINARY, commit::kind::REVERT)
    );
    assert_eq!((create.seq, create.ref_seq, create.gen_), (1, 1, 1));
    assert_eq!((revert.seq, revert.ref_seq, revert.gen_), (2, 2, 2));
    assert_eq!([create.hlc, revert.hlc], NC9_HLCS);
    assert!(create.parents.is_empty() && create.ref_old.is_none() && create.prev_on_ref.is_none());
    assert!(create.origin.is_none(), "C1 origin");

    let [create_frame] = create.ops.as_slice() else {
        panic!("C1 must have one op");
    };
    let [delete_frame] = revert.ops.as_slice() else {
        panic!("C2 must have one op");
    };
    for frame in [create_frame, delete_frame] {
        assert!(!frame.more && !frame.cont, "singleton owner run flags");
    }
    let Op::Create {
        id,
        prev,
        uid,
        kind,
        c_actor,
        c_role,
        image,
    } = &create_frame.op
    else {
        panic!("C1 must Create the task");
    };
    assert_eq!((*id, *prev, create_frame.locator), (1, 0, None));
    let Op::Delete {
        id: deleted,
        prev,
        reason,
        replaced_by,
        before,
    } = &delete_frame.op
    else {
        panic!("C2 must Delete the task");
    };
    assert_eq!(deleted, id, "C2 Delete owner");
    let create_lsn = create_record.hdr.lsn;
    let gap = revert_record.hdr.lsn - create_lsn;
    assert!(gap > 0);
    assert_eq!(*prev, gap, "C2 prev targets C1");
    let start = usize::try_from(create_lsn).expect("C1 is within the first extent");
    let end = start + create_record.hdr.len as usize;
    let spans = fixture::commit_frame_ranges(create_record, &extents[0].1[start..end])
        .expect("C1 operation span in the original log record");
    let [span] = spans.as_slice() else {
        panic!("expected one whole C1 frame");
    };
    let (at, len) = delete_frame.locator.expect("C2 known prev locator field");
    assert_eq!(
        (at as usize, len as usize),
        (span.start, span.len()),
        "C2 locator must cover the complete C1 owner run"
    );
    assert!(at >= log::HDR as u32 && (1..=4_096).contains(&len));
    assert!(u64::from(at) + u64::from(len) <= gap);
    assert_eq!(before, image, "C2 full ordered before-image");
    let reason = match reason {
        0 => "",
        _ => panic!("C2 Delete reason must be zero"),
    };
    let replacement = match replaced_by {
        0 => None,
        _ => panic!("C2 Delete replacement must be zero"),
    };

    let create_symbols = nc9_symbols(scan, create_record);
    let revert_symbols = nc9_symbols(scan, revert_record);
    assert_eq!(
        nc9_symbol(&create_symbols, sym::ACTOR, *c_actor),
        nc9_symbol(&create_symbols, sym::ACTOR, create.actor),
        "creator actor",
    );
    assert_eq!(
        nc9_symbol(&create_symbols, sym::ROLE, u32::from(*c_role)),
        nc9_symbol(&create_symbols, sym::ROLE, u32::from(create.role)),
        "creator role",
    );
    let [
        ImageEntry::Status(status, resolution),
        ImageEntry::Field(name, value),
    ] = image.as_slice()
    else {
        panic!("C1 image must contain exactly the stored status and title");
    };
    assert_eq!(
        (*status, *resolution),
        (0, 0),
        "C1 default status open/none"
    );
    assert_eq!(nc9_symbol(&create_symbols, sym::NAME, *name), "title");
    assert_eq!(nc9_symbol(&revert_symbols, sym::NAME, *name), "title");
    let Value::Text(title) = value else {
        panic!("C1 title must be inline text");
    };
    assert_eq!(title, NC9_TITLE);
    let raw_kind = match kind {
        1 => "task", // F08 core node-kind code
        _ => panic!("C1 raw node kind must be task"),
    };
    // Store API Â§17.4, first UID draw of recipe command 5, with ordinal and retry both zero.
    let mut uid_input = Vec::new();
    lp(&mut uid_input, b"klotho-api-uid-v1");
    lp(&mut uid_input, &42_u64.to_le_bytes());
    lp(&mut uid_input, &5_u64.to_le_bytes());
    lp(&mut uid_input, &0_u32.to_le_bytes());
    lp(&mut uid_input, &0_u32.to_le_bytes());
    assert_eq!(*uid, blake3_128(&uid_input), "NC-9 recipe node UID");
    let raw_create = nc9_create_entries(uid, raw_kind, title);
    let raw_deleted = nc9_deleted_existence(raw_kind, reason, replacement);
    assert_eq!(
        raw_deleted,
        nc9_hex(
            &case_named("cases/values.cases#existence-deleted-reverted-creation"),
            "hex"
        )
    );
    let raw_revert = [nc9_existence_entry(uid, &raw_deleted)];

    let (create_oid, create_obj) = nc9_native_object(create_case);
    let (revert_oid, revert_obj) = nc9_native_object(revert_case);
    assert!(create_obj.parents.is_empty() && create_case.parents.is_empty());
    assert_eq!(revert_obj.parents, [create_oid]);
    assert_eq!(
        revert_case.parents,
        [(create_oid, create_case.name.clone())]
    );
    let create_tree = nc9_native_tree(&cases, create_case, &create_obj);
    let revert_tree = nc9_native_tree(&cases, revert_case, &revert_obj);
    let (live_path, live) = nc9_node(&create_tree);
    let (tomb_path, tomb) = nc9_node(&revert_tree);
    assert!(!live.tomb && tomb.tomb);
    assert_eq!(live_path, tomb_path);
    assert_eq!(
        (live.uid, live.kind.as_str(), live.title.as_deref()),
        (tomb.uid, tomb.kind.as_str(), tomb.title.as_deref())
    );
    let native_create = nc9_create_entries(
        &live.uid,
        &live.kind,
        live.title.as_deref().expect("live node title"),
    );
    let native_deleted = nc9_deleted_existence(
        &tomb.kind,
        tomb.t_reason.as_deref().unwrap_or_default(),
        tomb.t_replaced.as_ref(),
    );
    let native_revert = [nc9_existence_entry(&tomb.uid, &native_deleted)];
    assert_eq!(
        raw_create, native_create,
        "creation entries from raw and native state"
    );
    assert_eq!(
        raw_revert, native_revert,
        "revert entries from raw and native state"
    );

    let c1_digest = nc9_digest(&raw_create, &create_decl, create_case);
    let c1_items = nc9_raw_items(create, &create_symbols, Vec::new(), c1_digest);
    let c1 = nc9_identity(
        create,
        &c1_items,
        &create_decl,
        create_case,
        &create_obj,
        &CarrierCtx {
            parents: Vec::new(),
            marker_schema_version: create_tree.marker.schema_version as u32,
            algo: create_case.algo,
            own_oid: create_oid,
            changeset_digest: canon::changeset_digest(&native_create),
            entry_count: native_create.len() as u64,
        },
    );
    assert_eq!(c1_items.message, "Create NC-9 synthetic task");
    let c1_short: [u8; 16] = c1[..16].try_into().expect("C1 id16");
    assert_eq!(
        revert.parents,
        [(c1_short, create_lsn)],
        "C2 actual parent pair"
    );
    assert_eq!(revert.ref_old, Some(c1_short), "C2 ref_old");
    assert_eq!(revert.prev_on_ref, Some(create_lsn), "C2 prev_on_ref");
    assert_eq!(revert.origin, Some(c1), "C2 actual full origin");

    let c2_digest = nc9_digest(&raw_revert, &revert_decl, revert_case);
    let c2_items = nc9_raw_items(revert, &revert_symbols, vec![c1], c2_digest);
    let c2 = nc9_identity(
        revert,
        &c2_items,
        &revert_decl,
        revert_case,
        &revert_obj,
        &CarrierCtx {
            parents: vec![ParentInfo {
                id: c1,
                commit: Some(c1),
                hlc: c1_items.hlc,
            }],
            marker_schema_version: revert_tree.marker.schema_version as u32,
            algo: revert_case.algo,
            own_oid: revert_oid,
            changeset_digest: canon::changeset_digest(&native_revert),
            entry_count: native_revert.len() as u64,
        },
    );
    assert_eq!(c2_items.message, "Revert NC-9 synthetic task");
    let live_prov = Some(Prov {
        commit: c1,
        time: hlc_time(c1_items.hlc),
    });
    assert_eq!(live.created, live_prov);
    assert_eq!(live.updated, live_prov);
    assert!(live.deleted.is_none() && tomb.created.is_none() && tomb.updated.is_none());
    assert_eq!(
        tomb.deleted,
        Some(Prov {
            commit: c2,
            time: hlc_time(c2_items.hlc)
        })
    );
    assert_eq!(
        markers,
        &[MarkerEntry {
            mkind: 2,
            node: *deleted,
            ref_id: revert.ref_id,
            ref_seq: revert.ref_seq,
            commit: c2[..16].try_into().expect("C2 id16"),
            seq: revert.seq,
            hlc: revert.hlc + 1,
            cause: 1,
            settled: None,
            holders: Some(vec![revert.ref_id]),
        }],
        "C2 deleted Marker"
    );
}
