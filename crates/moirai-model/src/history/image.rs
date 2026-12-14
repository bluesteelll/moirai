//! Initial admission of a single decoded foreign node removal ([F14 §11.2], [F12 §9.6]).

use super::staging_ref;
use crate::api::Store;
use crate::canon::{GitCommit, foreign_header};
use crate::dag::{Commit, Provenance, Ref, RefKind};
use crate::derived::{self, Index, Row};
use crate::merge::Violation;
use crate::state::{Alloc, State, Tomb, diff};
use crate::value::{Nid, Oid, Uid};
use std::collections::BTreeMap;
use std::rc::Rc;

/// A decoded removal with its one Git parent resolved to a held model commit by the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignNodeRemoval {
    /// The live work-ref name and ID selected for admission.
    pub destination: String,
    /// The selected work ref's durable ID.
    pub destination_id: u32,
    /// The canonical ID of the resolved first parent.
    pub parent: [u8; 32],
    /// The UID of the removed core task.
    pub removed: Uid,
    /// The foreign child object's own Git OID.
    pub oid: Oid,
    /// Raw committer timestamp in whole seconds.
    pub committer_secs: i64,
    /// Raw bytes between the angle brackets of the Git author line.
    pub author_email: Vec<u8>,
    /// Raw Git commit message.
    pub message: Vec<u8>,
    /// The decoded marker's schema version.
    pub schema_version: u32,
    /// The resolved actor admitting the object, distinct from the Git author.
    pub actor: String,
}

/// Where the initial admission published the commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignOutcome {
    /// A clean fast-forward of the chosen work ref.
    Applied,
    /// Structural violations put the commit on an import ref.
    Staged,
}

/// Observed publication of a decoded foreign removal.
#[derive(Clone, Debug, PartialEq)]
pub struct ForeignAdmission {
    /// Whether the commit landed on the destination or was staged.
    pub outcome: ForeignOutcome,
    /// Original work-ref name.
    pub destination: String,
    /// Original work-ref ID.
    pub destination_id: u32,
    /// Actual landing ref, an import ref for a staged admission.
    pub landing: String,
    /// Actual landing ref ID.
    pub landing_id: u32,
    /// Published commit sequence.
    pub seq: u64,
    /// Published full canonical commit ID.
    pub id: [u8; 32],
    /// Actual ordered structural violations.
    pub violations: Vec<Violation>,
}

/// The input is outside this bounded model operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForeignAdmissionError;

/// The immutable raw input plus the ref binding. The enclosing commit carries the produced seq/ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ForeignBinding {
    input: ForeignNodeRemoval,
    parent_seq: u64,
    landing: String,
    landing_id: u32,
    landing_kind: RefKind,
    outcome: ForeignOutcome,
}

impl ForeignBinding {
    fn receipt(&self, commit: &Commit) -> ForeignAdmission {
        ForeignAdmission {
            outcome: self.outcome,
            destination: self.input.destination.clone(),
            destination_id: self.input.destination_id,
            landing: self.landing.clone(),
            landing_id: self.landing_id,
            seq: commit.seq,
            id: commit.id,
            violations: commit.violations.clone(),
        }
    }

    fn still_published(&self, store: &Store, dst: &Ref, commit: &Commit) -> bool {
        let Some(landing) = store.dag.live(&self.landing) else {
            return false;
        };
        if landing.id != self.landing_id
            || landing.kind != self.landing_kind
            || landing.id != commit.ref_id
            || landing.tip != Some(commit.seq)
        {
            return false;
        }
        match self.outcome {
            ForeignOutcome::Applied => landing.id == dst.id && commit.violations.is_empty(),
            ForeignOutcome::Staged => {
                dst.tip == Some(self.parent_seq)
                    && landing.fork == Some(self.parent_seq)
                    && !commit.violations.is_empty()
            }
        }
    }
}

struct Append {
    commit: Commit,
    state: Rc<State>,
    rows: Rc<BTreeMap<Nid, Row>>,
    stage: Option<(Ref, u32)>,
    next_ref_seq: u64,
    marker_hlc: Option<u64>,
}

enum Prepared {
    Held(ForeignAdmission),
    Append(Box<Append>),
}

impl Store {
    /// Admits one decoded, conflict-free core task removal on the named work ref.
    ///
    /// The image decoder and parent-resolution steps supply the typed binding. This method computes
    /// the graph delta, validates it and publishes it on the store's actual DAG. It returns an
    /// existing receipt only while the identical input and the original publication still agree.
    pub fn admit_foreign_node_removal(
        &mut self,
        input: ForeignNodeRemoval,
    ) -> Result<ForeignAdmission, ForeignAdmissionError> {
        match self.prepare_foreign_removal(input)? {
            Prepared::Held(receipt) => Ok(receipt),
            Prepared::Append(plan) => Ok(self.publish_foreign_removal(*plan)),
        }
    }

    fn prepare_foreign_removal(
        &self,
        input: ForeignNodeRemoval,
    ) -> Result<Prepared, ForeignAdmissionError> {
        let outside = ForeignAdmissionError;
        if self.inited.is_none()
            || input.schema_version != 1
            || input.oid.digest.len() != input.oid.algo.digest_len()
        {
            return Err(outside);
        }
        let dst = self
            .dag
            .live(&input.destination)
            .filter(|r| r.kind == RefKind::Work && r.id == input.destination_id)
            .ok_or(outside)?;
        let parent_seq = self.dag.seq_of(&input.parent).ok_or(outside)?;
        let parent_commit = &self.dag.commits[&parent_seq];
        let header = foreign_header(&GitCommit {
            parents: vec![(parent_commit.id, parent_commit.hlc)],
            committer_secs: input.committer_secs,
            author_email: input.author_email.clone(),
            message: input.message.clone(),
            schema_version: input.schema_version,
            oid: input.oid.clone(),
        })
        .ok_or(outside)?;

        // Refusals and exact replays leave both the DAG and derived-row caches alone.
        let mut parent = self.dag.state_from_scratch(Some(parent_seq), &self.alloc);
        let removed = self.alloc.nid(input.removed).ok_or(outside)?;
        let mut candidate = foreign_removal(&parent, removed)?;
        let uid = |n: Nid| self.alloc.uid(n);
        let found = crate::mvalid::validate_foreign_removal(&mut candidate, &parent, &uid);
        if !found.conflicts.is_empty() {
            return Err(outside);
        }

        let mut commit = Commit::new(
            0,
            0,
            0,
            "ordinary",
            vec![parent_seq],
            header.hlc,
            diff(&parent, &candidate),
        );
        commit.actor = header.actor;
        commit.actor_src = "none".into();
        commit.message = header.message;
        commit.schema_version = header.schema_version;
        commit.stmt_origin = "import";
        commit.provenance = Provenance::Foreign;
        commit.foreign_oid = header.foreign;
        commit.violations = found.violations;
        self.dag.identify(&mut commit, &parent, &candidate, &uid);

        // A held ID is store-wide, regardless of which ref is selected for this call. The same
        // raw OID can also normalize to a different canonical ID under a different, invalid binding.
        let mut with_oid = self
            .dag
            .commits
            .values()
            .filter(|c| c.foreign_oid.as_ref() == Some(&input.oid));
        let held_id = self.dag.seq_of(&commit.id);
        let held_oid = with_oid.next();
        if held_id.is_some() || held_oid.is_some() {
            let held = held_oid
                .filter(|c| Some(c.seq) == held_id && with_oid.next().is_none())
                .ok_or(outside)?;
            let bound = held.foreign_binding.as_ref().ok_or(outside)?;
            if bound.input != input
                || bound.parent_seq != parent_seq
                || held.parents != [parent_seq]
                || held.provenance != Provenance::Foreign
                || held.violations != commit.violations
                || !bound.still_published(self, dst, held)
            {
                return Err(outside);
            }
            return Ok(Prepared::Held(bound.receipt(held)));
        }
        if dst.tip != Some(parent_seq) || !self.dag.fits_one_parent(parent_seq) {
            return Err(outside);
        }

        let parent_rows = derived::recompute_all(&parent);
        let rows = Rc::new(derived::recompute_all(&candidate));
        (commit.affected, commit.affected_complete) =
            derived::affected_rows(&parent_rows, &rows, self.cfg.suspect_budget);
        parent.apply(&commit.changeset, &self.alloc);
        if parent != candidate {
            return Err(outside);
        }

        let mut clock = self.hlc.seq;
        let wall = u64::try_from(self.env.wall_ms.max(0)).map_err(|_| outside)?;
        if wall >= 1 << 48 {
            return Err(outside);
        }
        let wall = wall << 16;
        let stage = if commit.violations.is_empty() {
            // A clean fast-forward cannot write a divergence entry for this admitted context.
            let ancestors = self.dag.ancestors(Some(parent_seq));
            if self
                .markers
                .rows()
                .any(|m| m.key.1 == dst.id && !m.nonlinear && !ancestors.contains(&m.key.2))
            {
                return Err(outside);
            }
            None
        } else {
            let name = format!("import/{}", dst.name);
            let id = self.next_ref_id;
            let next_ref_id = id.checked_add(1).ok_or(outside)?;
            if self.dag.live(&name).is_some()
                || self.dag.refs.contains_key(&id)
                || self.markers.rows().any(|m| m.key.1 == id)
            {
                return Err(outside);
            }
            clock = next_hlc(wall, clock)?;
            let fork = staging_ref(
                id,
                name,
                RefKind::Import,
                Some(parent_seq),
                &input.actor,
                clock,
            );
            Some((fork, next_ref_id))
        };

        let landing = stage.as_ref().map_or(dst, |(r, _)| r);
        commit.seq = self
            .commit_seq
            .checked_add(1)
            .filter(|seq| *seq <= u64::from(u32::MAX) && !self.dag.commits.contains_key(seq))
            .ok_or(outside)?;
        commit.ref_id = landing.id;
        commit.ref_seq = landing.ref_seq_next;
        let next_ref_seq = commit
            .ref_seq
            .checked_add(1)
            .filter(|seq| commit.ref_seq != 0 && *seq <= u64::from(u32::MAX))
            .ok_or(outside)?;
        commit.append_hlc = next_hlc(wall, clock)?;
        i64::try_from(i128::from(commit.append_hlc) - i128::from(commit.hlc))
            .map_err(|_| outside)?;
        // Staging has no marker record. On work, the new deleted origin always writes one.
        let marker_hlc = if stage.is_none() {
            Some(next_hlc(wall, commit.append_hlc)?)
        } else {
            None
        };
        let final_seq = marker_hlc.unwrap_or(commit.append_hlc);
        next_hlc(wall, final_seq.max(self.hlc.commit).max(commit.hlc))?;

        let binding = ForeignBinding {
            input,
            parent_seq,
            landing: landing.name.clone(),
            landing_id: landing.id,
            landing_kind: landing.kind,
            outcome: if stage.is_some() {
                ForeignOutcome::Staged
            } else {
                ForeignOutcome::Applied
            },
        };
        commit.foreign_binding = Some(Box::new(binding));
        Ok(Prepared::Append(Box::new(Append {
            commit,
            state: Rc::new(candidate),
            rows,
            stage,
            next_ref_seq,
            marker_hlc,
        })))
    }

    fn publish_foreign_removal(&mut self, plan: Append) -> ForeignAdmission {
        let Append {
            commit,
            state,
            rows,
            stage,
            next_ref_seq,
            marker_hlc,
        } = plan;
        let binding = commit
            .foreign_binding
            .as_ref()
            .expect("prepared foreign binding");
        let parent_seq = binding.parent_seq;
        let receipt = binding.receipt(&commit);
        if let Some((r, next_ref_id)) = stage {
            let create = &r.moves[0];
            self.hlc.seq = create.hlc;
            self.next_ref_id = next_ref_id;
            let (name, actor) = (r.name.clone(), create.actor.clone());
            self.publish_staging(r);
            // [LQ/std §2.15] The ungrouped create belongs after the previous commit.
            self.feed.event(
                self.commit_seq,
                &name,
                Some(parent_seq),
                None,
                "create",
                "ref",
                name.clone(),
                &actor,
                None,
            );
        }

        self.hlc.seq = commit.append_hlc;
        self.hlc.commit = self.hlc.commit.max(commit.hlc);
        self.publish_commit(commit, state, next_ref_seq);
        if receipt.outcome == ForeignOutcome::Applied {
            self.rows.insert(receipt.seq, rows);
        }
        self.prune_rows();
        let append_hlc = self.hlc.seq;
        let entries = self.markers.commit_lands(
            &self.dag,
            receipt.seq,
            Some(parent_seq),
            &[],
            &mut self.hlc,
            self.env.wall_ms,
        );
        debug_assert_eq!(self.hlc.seq, marker_hlc.unwrap_or(append_hlc));
        self.feed_markers(&entries, Some(receipt.seq));
        receipt
    }
}

fn next_hlc(wall: u64, previous: u64) -> Result<u64, ForeignAdmissionError> {
    Ok(wall.max(previous.checked_add(1).ok_or(ForeignAdmissionError)?))
}

/// The single decoded transition carries only plain core blocks keys from an unfinished task.
fn foreign_removal(parent: &State, target: Nid) -> Result<State, ForeignAdmissionError> {
    let source = parent
        .live(target)
        .filter(|n| n.kind == "task")
        .ok_or(ForeignAdmissionError)?;
    if !parent.schema_conflicts.is_empty()
        || parent.nodes.values().any(|node| !node.conflicts.is_empty())
        || source
            .out
            .keys()
            .any(|edge| edge.kind != "blocks" || edge.disc.is_some())
        || source
            .out
            .values()
            .any(|props| props.pinned.is_some() || props.anchor.is_some())
    {
        return Err(ForeignAdmissionError);
    }
    let keep_blocks = if source.out.is_empty() {
        false
    } else {
        parent
            .schema
            .edge("blocks")
            .filter(|edge| edge.on_src == "repoint-or-flag")
            .ok_or(ForeignAdmissionError)?;
        derived::unfinished(&Index::new(parent), target).ok_or(ForeignAdmissionError)?
    };
    let mut candidate = parent.clone();
    let node = candidate
        .nodes
        .get_mut(&target)
        .expect("live in the parent");
    crate::delete::tombstone_keys(node, &candidate.schema);
    node.tomb = Some(Tomb {
        reason: Some("image:file-removed".into()),
        replaced_by: None,
    });
    if keep_blocks {
        for props in node.out.values_mut() {
            props.flagged = true;
        }
    } else {
        node.out.clear();
    }
    Ok(candidate)
}
