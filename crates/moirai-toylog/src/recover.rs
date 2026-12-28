//! Recovery ([F16 §10]): boot-change recovery (P-66) with its scan start (P-64), the adoption of groups beyond the
//! published `committed_lsn` by a flush holder's pass (P-65), and the recovering writer's steps that a test runs after a
//! crash or after process deaths.

use moirai_vfs::{BootIdentity, Vfs};

use crate::bugs::Bug;
use crate::ops::Op;
use crate::store::{ScanCtx, Stop, Toy, ToyError};
use crate::tap::Tap;
use crate::write::{Change, Held, activity};

impl<V: Vfs, T: Tap> Toy<V, T> {
    /// Boot-change recovery ([F16] P-66): flush byte, writer byte; if another process has not recovered already, scan
    /// from P-64's start to the end of the valid log, re-write every byte of `(durable_lsn, E_v]`, release the writer
    /// byte and flush it, then make a durable publish whose first write sets `boot_id`. A process in Unknown-boot mode
    /// never runs it (P-67, U2).
    ///
    /// Seeded bugs: P-64 scans from `committed_lsn`; P-66 skips the re-write; P-15 publishes before the flush.
    pub(crate) fn boot_recover(&mut self) -> Result<(), ToyError> {
        let BootIdentity::Known(b) = self.boot else {
            return Ok(());
        };
        let bugs = self.bugs();
        let mut held = Held::default();
        if !self.take_flush()? {
            return Err(ToyError::StoreLocked);
        }
        held.flush = true;
        let r = (|| {
            held.writer = self.take_writer(activity::BOOT_RECOVERY)?;
            let (s, _) = self.read_head()?;
            if s.boot_id == b.0 {
                return Ok(());
            }
            let ctx = ScanCtx::of(&s);
            let start = if bugs.on(Bug::P64T7ScanFromCommitted) {
                s.committed_lsn
            } else {
                s.checkpoint_lsn.min(s.durable_lsn)
            };
            let chain = self.chain_at(&ctx, start, s.durable_lsn)?;
            let sc = self.scan_opt(&ctx, start, chain, None, true)?;
            match sc.stop {
                Stop::ReadError(p) => {
                    return Err(if p < s.durable_lsn {
                        ToyError::Corrupt(format!("unreadable log at {p} below durable_lsn"))
                    } else {
                        ToyError::IoFault(p)
                    });
                }
                Stop::Invalid(_, p) | Stop::NoExtent(p) if p < s.durable_lsn => {
                    return Err(ToyError::Corrupt(format!(
                        "an invalid group at {p} below durable_lsn; run moirai repair"
                    )));
                }
                _ => {}
            }
            let e_v = sc.end;
            if !bugs.on(Bug::P66BootRecoveryWithoutRewrite) {
                for g in sc.groups.iter().filter(|g| g.end > s.durable_lsn) {
                    self.write_log(&ctx, g.start, &g.raw)?;
                }
            }
            if held.writer {
                self.drop_writer();
                held.writer = false;
            }
            let change = Change {
                boot: Some(b.0),
                flushed: true,
                ..Change::default()
            };
            let d = s.durable_lsn.max(e_v);
            if bugs.on(Bug::P15BootRecoveryPublishBeforeFlush) {
                self.durable_publish(activity::BOOT_RECOVERY, Some(d), change)?;
                self.flush_range(&ctx, s.durable_lsn, e_v)?;
            } else {
                self.flush_range(&ctx, s.durable_lsn, e_v)?;
                self.durable_publish(activity::BOOT_RECOVERY, Some(d), change)?;
            }
            Ok(())
        })();
        self.let_go(&mut held);
        r
    }

    /// A flush holder's pass with no group of its own ([F16] P-42–P-45, P-65): every group beyond `durable_lsn` is
    /// re-written, flushed and published — the adoption of a dead writer's pending groups.
    pub fn adopt(&mut self) -> Result<(), ToyError> {
        let bugs = self.bugs();
        let mut held = Held::default();
        if !self.take_flush()? {
            return Err(ToyError::StoreLocked);
        }
        held.flush = true;
        let r = (|| {
            held.writer = self.take_writer(activity::FLUSH_SCAN)?;
            let (s, _) = self.read_head()?;
            let ctx = ScanCtx::of(&s);
            let chain = self.chain_at(&ctx, s.durable_lsn, s.durable_lsn)?;
            let sc = self.scan_opt(&ctx, s.durable_lsn, chain, None, true)?;
            match sc.stop {
                Stop::ReadError(p) => return Err(ToyError::IoFault(p)),
                Stop::Invalid(_, p) | Stop::NoExtent(p) if p < s.durable_lsn => {
                    return Err(ToyError::Corrupt(format!(
                        "an invalid group at {p} below durable_lsn; run moirai repair"
                    )));
                }
                _ => {}
            }
            let e_end = sc.end;
            if e_end <= s.durable_lsn && s.committed_lsn == e_end {
                return Ok(());
            }
            if !bugs.on(Bug::P42G3T5FlushWithoutRewrite) {
                for g in &sc.groups {
                    self.write_log(&ctx, g.start, &g.raw)?;
                }
            }
            if held.writer && !bugs.on(Bug::P02FlushUnderWriter) {
                self.drop_writer();
                held.writer = false;
            }
            self.flush_range(&ctx, s.durable_lsn, e_end)?;
            if !held.writer {
                held.writer = self.take_writer(activity::FLUSH_PUBLISH)?;
            }
            // P-45: durable_lsn never decreases.
            let (s2, w2) = self.read_head()?;
            let d = s2.durable_lsn.max(e_end);
            self.publish(
                &s2,
                w2,
                d,
                Change {
                    flushed: true,
                    ..Change::default()
                },
            )?;
            Ok(())
        })();
        self.let_go(&mut held);
        r
    }

    /// The recovering writer after a crash or after process deaths: the boot check (P-60, P-66), the adoption of pending
    /// groups, intent recovery (P-71), and one durable probe write on the toy's hidden probe ref (which parks a failing
    /// commit first, P-70), showing that the store accepts writes. `probe` is the probe's operation id.
    pub fn recover_writer(&mut self, probe: u64) -> Result<(), ToyError> {
        self.head_for_read()?;
        self.adopt()?;
        self.recover_intents()?;
        self.run(&Op::Probe(probe))?;
        Ok(())
    }
}

/// Recovery on the in-memory `Vfs`.
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::bugs::Bugs;
    use crate::config::Config;
    use crate::format::{
        COMMIT_DETACHED, COMMIT_IMPORTED, CommitRec, IdemRec, REASON_PARK, RefTableRec,
        RefUpdateRec, encode_group, kind,
    };
    use crate::ops::{Alloc, ClaimOp, CommitOp, Decision, Hlc, ORPHANS_BASE, RuntimeOp, build};
    use crate::state::Group;
    use crate::state::MAIN;
    use crate::testing::{open, sim_store};
    use moirai_vfs_sim::{CrashPlan, SimVfs};

    fn commit(op: u64) -> Op {
        Op::Commit(CommitOp {
            op,
            digest: op,
            ref_name: MAIN,
            creates: vec![op << 8],
            key: Some(op),
            filler: 200,
            ..CommitOp::default()
        })
    }

    fn keyed(op: u64, key: u64, import_old: Option<u64>) -> Op {
        Op::Commit(CommitOp {
            op,
            digest: op + 100,
            ref_name: MAIN,
            key: Some(key),
            import_old,
            ..CommitOp::default()
        })
    }

    /// Write a real builder group above HEAD without letting the writer intercept its key or change its CAS.
    pub(crate) fn flush_commit_above_head(
        writer: &mut Toy<SimVfs>,
        op: &Op,
        ref_old: u64,
    ) -> Group {
        let state = writer.read().unwrap().clone();
        let ref_id = state.ref_id(MAIN).unwrap();
        let (slot, _) = writer.read_head().unwrap();
        let start = slot.committed_lsn;
        assert_eq!(start, slot.durable_lsn);
        let ctx = ScanCtx::of(&slot);
        let chain = writer.chain_at(&ctx, start, slot.durable_lsn).unwrap();
        let mut alloc = Alloc::new(&slot.counters, &slot.counters, Bugs::NONE);
        let mut hlc = Hlc::new(
            writer.stamp().wall as i64,
            slot.counters.hlc_seq,
            slot.counters.hlc_commit,
            Bugs::NONE,
        );
        let built = build(
            op,
            &Decision::Commit { ref_id, ref_old },
            &state,
            &mut alloc,
            &mut hlc,
            Bugs::NONE,
        )
        .unwrap();
        let [recs] = built.groups.as_slice() else {
            panic!("expected one keyed COMMIT group");
        };
        let mut raw = Vec::new();
        let chain_out = encode_group(recs, start, ctx.epoch, chain, &mut raw);
        let end = start + raw.len() as u64;
        assert_eq!(ctx.extent(start), ctx.extent(end - 1));
        writer.write_log(&ctx, start, &raw).unwrap();
        writer.flush_range(&ctx, start, end).unwrap();

        let scan = writer.scan_opt(&ctx, start, chain, None, true).unwrap();
        let [group] = scan.groups.as_slice() else {
            panic!("expected one surviving tail group");
        };
        assert_eq!((group.start, group.end), (start, end));
        assert_eq!((group.chain_in, group.chain_out), (chain, chain_out));
        assert_eq!(group.raw, raw);
        assert!(group.durable());
        assert_eq!(writer.read_head().unwrap().0.committed_lsn, start);
        group.clone()
    }

    fn keyed_group(group: &Group) -> (CommitRec, IdemRec) {
        let [c, i] = group.recs.as_slice() else {
            panic!("expected COMMIT and IDEM only");
        };
        assert_eq!((c.kind, i.kind), (kind::COMMIT, kind::IDEM));
        let commit = CommitRec::decode(c.payload().unwrap()).unwrap();
        let idem = IdemRec::decode(i.payload().unwrap()).unwrap();
        assert_eq!(idem.op, commit.op);
        assert_eq!(idem.iflags, 0, "commit-backed IDEM");
        (commit, idem)
    }

    #[test]
    fn boot_recovery_keeps_a_parked_import_out_of_idempotency() {
        let c = Config::test_profile();
        let (world, process, _) = sim_store(&c, 48);
        let mut writer = open(&process, &c);
        let anchor = writer.run(&commit(1)).unwrap();
        let main = writer.read().unwrap().ref_id(MAIN).unwrap();
        writer.set_quiet(false).unwrap();
        let (published, index) = writer.read_head().unwrap();
        assert_eq!(published.committed_lsn, anchor.end);
        assert_eq!(published.durable_lsn, anchor.end);
        let candidate = writer.run(&keyed(2, 20, Some(99))).unwrap();
        assert_eq!(candidate.start, anchor.end);
        drop(writer);
        world.crash(&CrashPlan::baseline()).unwrap();

        let process = world.process_with("park observer", None, Some(false));
        let mut observer = open(&process, &c);
        assert!(matches!(observer.boot(), BootIdentity::Unknown(_)));
        let (old, old_index) = observer.read_head().unwrap();
        assert_eq!(old_index, index);
        assert_eq!(old.slot_seq, published.slot_seq);
        assert_eq!(
            (old.committed_lsn, old.durable_lsn),
            (anchor.end, anchor.end)
        );
        assert_eq!(observer.read().unwrap().refs[&main].tip, 1);
        let ctx = ScanCtx::of(&old);
        let chain = observer
            .chain_at(&ctx, anchor.end, old.durable_lsn)
            .unwrap();
        let scan = observer.scan(&ctx, anchor.end, chain, None).unwrap();
        let [group] = scan.groups.as_slice() else {
            panic!("expected exactly the flushed imported group");
        };
        assert!(group.durable());
        assert_eq!(
            (group.start, group.end, scan.end),
            (candidate.start, candidate.end, candidate.end)
        );
        assert_eq!(
            (group.chain_in, group.chain_out),
            (candidate.chain_in, candidate.chain_out)
        );
        let (import, receipt) = keyed_group(group);
        assert_eq!((import.op, import.ref_id, import.ref_old), (2, main, 99));
        assert_eq!(
            import.flags & (COMMIT_IMPORTED | COMMIT_DETACHED),
            COMMIT_IMPORTED
        );
        assert_eq!((receipt.key, receipt.result), (20, 2));
        drop(observer);

        let process = world.process_with("first park boot", None, Some(true));
        let mut recovered = open(&process, &c);
        let slot = recovered.head_for_read().unwrap();
        assert_ne!(slot.boot_id, old.boot_id);
        assert_eq!(slot.boot_id, world.boot().1.0);
        assert_eq!(
            (slot.committed_lsn, slot.durable_lsn),
            (group.end, group.end)
        );
        let probe = keyed(3, 20, None);
        let state = recovered.read().unwrap();
        assert_eq!(state.refs[&main].tip, 1);
        assert_eq!(state.commits[&2].lsn, group.recs[0].lsn);
        assert!(state.commits[&2].parked);
        assert_eq!(state.unparked.get(&2), Some(&main));
        assert_eq!(
            probe.lookup(state),
            None,
            "parked import must miss before parking"
        );
        recovered.recover_writer(99).unwrap();

        let after = recovered.head_for_read().unwrap();
        let ctx = ScanCtx::of(&after);
        let scan = recovered
            .scan(&ctx, group.end, group.chain_out, Some(after.durable_lsn))
            .unwrap();
        let [park, writer_probe] = scan.groups.as_slice() else {
            panic!("expected a durable park before the no-key recovery probe");
        };
        assert!(park.durable());
        assert_eq!(park.start, group.end);
        assert_eq!(park.end, writer_probe.start);
        let [update, table] = park.recs.as_slice() else {
            panic!("expected paired park update and ref table");
        };
        assert_eq!(
            (update.kind, table.kind),
            (kind::REF_UPDATE, kind::REF_TABLE)
        );
        let update = RefUpdateRec::decode(update.payload().unwrap()).unwrap();
        let table = RefTableRec::decode(table.payload().unwrap()).unwrap();
        assert_eq!((update.reason, update.old, update.new), (REASON_PARK, 0, 2));
        let orphan = update.ref_id;
        assert_ne!(orphan, main);
        let [entry] = table.entries.as_slice() else {
            panic!("one new orphans ref");
        };
        let name = ORPHANS_BASE + u64::from(main);
        assert_eq!((entry.ref_id, entry.name, entry.rkind), (orphan, name, 6));
        let state = recovered.read().unwrap();
        assert_eq!(state.refs[&orphan].tip, 2);
        assert!(!state.unparked.contains_key(&2));
        let ck = recovered.checkpoint().unwrap().unwrap();
        assert!(ck.upto > park.end);
        drop(recovered);
        world.crash(&CrashPlan::baseline()).unwrap();

        let process = world.process_with("second park boot", None, Some(true));
        let mut writer = open(&process, &c);
        let before = writer.head_for_read().unwrap();
        assert_ne!(before.boot_id, slot.boot_id);
        assert_eq!(before.boot_id, world.boot().1.0);
        assert_eq!(before.checkpoint_lsn, ck.upto);
        let state = writer.read().unwrap();
        assert_eq!(state.ref_id(name), Some(orphan));
        assert_eq!(state.refs[&orphan].tip, 2);
        assert_eq!(state.refs[&main].tip, 1);
        assert!(state.commits[&2].parked);
        assert!(state.unparked.is_empty());
        assert_eq!(state.refs.values().filter(|r| r.rkind == 6).count(), 1);
        assert_eq!(writer.view().unwrap().base, ck.upto);
        let fresh = writer.run(&probe).unwrap();
        assert_eq!((fresh.replayed, fresh.result), (false, 3));
        assert_eq!(fresh.start, before.committed_lsn);
        assert!(fresh.end > fresh.start);
        let ctx = ScanCtx::of(&before);
        let scan = writer
            .scan(&ctx, fresh.start, fresh.chain_in, Some(fresh.end))
            .unwrap();
        let [group] = scan.groups.as_slice() else {
            panic!("the fresh commit must not append a second park");
        };
        assert_eq!((group.end, group.chain_out), (fresh.end, fresh.chain_out));
        let (local, receipt) = keyed_group(group);
        assert_eq!((local.op, local.ref_old, receipt.key), (3, 1, 20));
        assert!(!writer.read().unwrap().unparked.contains_key(&2));
        assert_eq!(writer.read_head().unwrap().0.committed_lsn, fresh.end);
        let retry = writer.run(&commit(1)).unwrap();
        assert_eq!((retry.replayed, retry.result), (true, 1));
        assert_eq!(writer.read_head().unwrap().0.committed_lsn, fresh.end);
    }

    #[test]
    fn boot_recovery_keeps_a_parked_local_receipt_out_of_idempotency() {
        let c = Config::test_profile();
        let (world, process, _) = sim_store(&c, 48);
        let mut writer = open(&process, &c);
        assert!(writer.bugs() == Bugs::NONE);
        let anchor = writer.run(&commit(1)).unwrap();
        let main = writer.read().unwrap().ref_id(MAIN).unwrap();
        writer.set_quiet(false).unwrap();
        let (published, index) = writer.read_head().unwrap();
        assert_eq!(
            (published.committed_lsn, published.durable_lsn),
            (anchor.end, anchor.end)
        );
        let flushed = flush_commit_above_head(&mut writer, &keyed(2, 20, None), 99);
        drop(writer);
        world.crash(&CrashPlan::baseline()).unwrap();

        // Inspect both the published anchor and the surviving tail before boot recovery changes HEAD.
        let process = world.process_with("local receipt observer", None, Some(false));
        let mut observer = open(&process, &c);
        assert!(matches!(observer.boot(), BootIdentity::Unknown(_)));
        let (old, old_index) = observer.read_head().unwrap();
        assert_eq!(old_index, index);
        assert_eq!(old.slot_seq, published.slot_seq);
        assert_eq!(old.boot_id, published.boot_id);
        assert_ne!(old.boot_id, world.boot().1.0);
        assert_eq!(
            (old.committed_lsn, old.durable_lsn),
            (anchor.end, anchor.end)
        );
        let state = observer.read().unwrap();
        assert_eq!(state.ref_id(MAIN), Some(main));
        let old_tip = state.refs[&main].tip;
        assert_eq!(old_tip, 1);
        assert!(!state.commits.contains_key(&2));
        assert_eq!(observer.view().unwrap().l0, old.committed_lsn);

        let ctx = ScanCtx::of(&old);
        let scan = observer
            .scan(&ctx, anchor.start, anchor.chain_in, Some(old.committed_lsn))
            .unwrap();
        let [anchor_group] = scan.groups.as_slice() else {
            panic!("expected one published anchor group");
        };
        assert!(anchor_group.durable());
        assert_eq!((anchor_group.start, scan.end), (anchor.start, anchor.end));
        let (anchor_commit, anchor_receipt) = keyed_group(anchor_group);
        assert_eq!((anchor_commit.op, anchor_commit.ref_id), (1, main));
        assert_eq!((anchor_receipt.key, anchor_receipt.result), (1, 1));
        let anchor_receipt_lsn = anchor_group.recs[1].lsn;

        let chain = observer
            .chain_at(&ctx, old.committed_lsn, old.durable_lsn)
            .unwrap();
        let tail = observer.scan(&ctx, old.committed_lsn, chain, None).unwrap();
        let [candidate] = tail.groups.as_slice() else {
            panic!("expected exactly one surviving local group above HEAD");
        };
        assert!(candidate.durable());
        assert_eq!(candidate.start, old.committed_lsn);
        assert_eq!(
            (candidate.start, candidate.end),
            (flushed.start, flushed.end)
        );
        assert_eq!(
            (candidate.chain_in, candidate.chain_out),
            (flushed.chain_in, flushed.chain_out)
        );
        assert_eq!(tail.end, candidate.end);
        let (local, receipt) = keyed_group(candidate);
        assert_eq!(
            (local.op, local.ref_id, local.ref_old, local.flags),
            (2, main, 99, 0)
        );
        assert_ne!(local.ref_old, old_tip);
        assert_eq!(
            (receipt.op, receipt.key, receipt.result, receipt.iflags),
            (2, 20, 2, 0)
        );
        let parked_commit_lsn = candidate.recs[0].lsn;
        let parked_receipt_lsn = candidate.recs[1].lsn;
        assert_eq!(parked_receipt_lsn, flushed.recs[1].lsn);
        let (unchanged, unchanged_index) = observer.read_head().unwrap();
        assert_eq!(unchanged_index, old_index);
        assert_eq!(unchanged.slot_seq, old.slot_seq);
        assert_eq!(unchanged.boot_id, old.boot_id);
        assert_eq!(
            (unchanged.committed_lsn, unchanged.durable_lsn),
            (old.committed_lsn, old.durable_lsn)
        );
        drop(observer);

        // The first ordinary read on a known boot adopts the tail before any park group exists.
        let process = world.process_with("recover local receipt", None, Some(true));
        let mut recovered = open(&process, &c);
        assert!(recovered.view().is_none());
        let same_key = keyed(3, 20, None);
        recovered.read().unwrap();
        let (boot, _) = recovered.read_head().unwrap();
        assert_eq!(boot.boot_id, world.boot().1.0);
        assert_ne!(boot.boot_id, old.boot_id);
        assert_eq!(
            (boot.committed_lsn, boot.durable_lsn),
            (candidate.end, candidate.end)
        );
        let view = recovered.view().unwrap();
        assert_eq!((view.l0, view.chain), (candidate.end, candidate.chain_out));
        let state = &view.state;
        assert_eq!(state.refs[&main].tip, 1);
        assert!(!state.commits[&1].parked);
        assert_eq!(state.commits[&2].lsn, parked_commit_lsn);
        assert!(state.commits[&2].parked);
        assert_eq!(state.unparked.get(&2), Some(&main));
        assert_eq!(commit(1).lookup(state), Some((1, anchor_receipt_lsn)));
        assert_eq!(
            same_key.lookup(state),
            None,
            "boot-recovered parked local receipt must miss"
        );
        // A no-key recovery probe writes the park before a keyed operation can move MAIN.
        recovered.recover_writer(99).unwrap();
        let (after_probe, _) = recovered.read_head().unwrap();
        let ctx = ScanCtx::of(&after_probe);
        let scan = recovered
            .scan(
                &ctx,
                candidate.end,
                candidate.chain_out,
                Some(after_probe.durable_lsn),
            )
            .unwrap();
        let [park, probe] = scan.groups.as_slice() else {
            panic!("expected a durable park before the no-key recovery probe");
        };
        assert!(park.durable());
        assert!(probe.durable());
        assert_eq!(park.start, candidate.end);
        assert_eq!(park.end, probe.start);
        assert_eq!(
            (probe.end, scan.end),
            (after_probe.durable_lsn, after_probe.durable_lsn)
        );
        let first = park.recs.first().expect("park update");
        assert_eq!(first.kind, kind::REF_UPDATE);
        let update = RefUpdateRec::decode(first.payload().unwrap()).unwrap();
        assert_eq!(
            update.reason, REASON_PARK,
            "recovery must write a reason-5 park"
        );
        assert_eq!((update.old, update.new), (0, 2));
        let orphan = update.ref_id;
        assert_ne!(orphan, main);
        let [_, table] = park.recs.as_slice() else {
            panic!("expected paired park update and ref table");
        };
        assert_eq!(table.kind, kind::REF_TABLE);
        let table = RefTableRec::decode(table.payload().unwrap()).unwrap();
        let [entry] = table.entries.as_slice() else {
            panic!("expected one new orphans ref");
        };
        let name = ORPHANS_BASE + u64::from(main);
        assert_eq!(
            (entry.ref_id, entry.name, entry.rkind, entry.tip),
            (orphan, name, 6, 2)
        );
        assert!(!probe.recs.iter().any(|rec| rec.kind == kind::IDEM));

        let state = recovered.read().unwrap();
        assert_eq!(state.refs[&main].tip, 1);
        assert_eq!(state.ref_id(name), Some(orphan));
        assert_eq!(state.refs[&orphan].tip, 2);
        assert_eq!(state.commits[&2].lsn, parked_commit_lsn);
        assert!(state.commits[&2].parked);
        assert!(state.unparked.is_empty());
        let checkpoint = recovered.checkpoint().unwrap().unwrap();
        assert!(checkpoint.upto > park.end);
        drop(recovered);
        world.crash(&CrashPlan::baseline()).unwrap();

        // Reopen from the checkpoint and require a new commit for the parked commit's key.
        let process = world.process_with("reopen local park", None, Some(true));
        let mut writer = open(&process, &c);
        assert!(writer.view().is_none());
        let state = writer.read().unwrap();
        assert_eq!(state.refs[&main].tip, 1);
        assert_eq!(state.ref_id(name), Some(orphan));
        assert_eq!(state.refs[&orphan].tip, 2);
        assert_eq!(state.refs.values().filter(|r| r.rkind == 6).count(), 1);
        assert_eq!(state.commits[&2].lsn, parked_commit_lsn);
        assert!(state.commits[&2].parked);
        assert!(state.unparked.is_empty());
        assert_eq!(commit(1).lookup(state), Some((1, anchor_receipt_lsn)));
        assert_eq!(same_key.lookup(state), None);
        let (before, _) = writer.read_head().unwrap();
        assert_eq!(before.boot_id, world.boot().1.0);
        assert_ne!(before.boot_id, boot.boot_id);
        assert_eq!(before.checkpoint_lsn, checkpoint.upto);
        let view = writer.view().unwrap();
        assert_eq!(
            (view.base, view.l0),
            (checkpoint.upto, before.committed_lsn)
        );

        let ctx = ScanCtx::of(&before);
        let chain = writer
            .chain_at(&ctx, before.committed_lsn, before.durable_lsn)
            .unwrap();
        let fresh = writer.run(&same_key).unwrap();
        assert_eq!((fresh.replayed, fresh.result), (false, 3));
        assert_eq!(fresh.start, before.committed_lsn);
        assert!(fresh.end > fresh.start);
        let (after, _) = writer.read_head().unwrap();
        assert_eq!(
            (after.committed_lsn, after.durable_lsn),
            (fresh.end, fresh.end)
        );
        let scan = writer
            .scan(&ctx, before.committed_lsn, chain, Some(after.durable_lsn))
            .unwrap();
        let [group] = scan.groups.as_slice() else {
            panic!("expected only the fresh keyed commit after the reopened HEAD");
        };
        assert!(group.durable());
        assert_eq!(
            (group.start, scan.end),
            (before.committed_lsn, after.durable_lsn)
        );
        assert_eq!((group.end, group.chain_out), (fresh.end, fresh.chain_out));
        let (local, receipt) = keyed_group(group);
        assert_eq!(
            (local.op, local.ref_id, local.ref_old, local.flags),
            (3, main, 1, 0)
        );
        assert_eq!((receipt.op, receipt.key, receipt.result), (3, 20, 3));

        let state = writer.read().unwrap();
        assert_eq!(state.refs[&main].tip, 3);
        assert_eq!(state.ref_id(name), Some(orphan));
        assert_eq!(state.refs[&orphan].tip, 2);
        assert_eq!(state.refs.values().filter(|r| r.rkind == 6).count(), 1);
        assert!(state.unparked.is_empty());
        let retry = writer.run(&commit(1)).unwrap();
        assert_eq!((retry.replayed, retry.result), (true, 1));
        let (slot, _) = writer.read_head().unwrap();
        assert_eq!(
            (slot.committed_lsn, slot.durable_lsn),
            (after.committed_lsn, after.durable_lsn)
        );
    }

    #[test]
    fn matching_import_leaves_its_key_for_a_local_commit() {
        let c = Config::test_profile();
        let mut observed = Vec::new();
        for imported in [2, 0] {
            let (_world, process, _) = sim_store(&c, 49 + imported);
            let mut writer = open(&process, &c);
            writer.run(&commit(1)).unwrap();
            let slot = writer.head_for_read().unwrap();
            let done = writer.run(&keyed(imported, 20, Some(1))).unwrap();
            assert!(!done.replayed);
            let state = writer.read().unwrap();
            let main = state.ref_id(MAIN).unwrap();
            assert_eq!(state.refs[&main].tip, imported);
            assert!(!state.commits[&imported].parked);
            let ctx = ScanCtx::of(&slot);
            let scan = writer
                .scan(&ctx, done.start, done.chain_in, Some(done.end))
                .unwrap();
            let [group] = scan.groups.as_slice() else {
                panic!("expected one imported group");
            };
            let (raw, receipt) = keyed_group(group);
            assert_eq!((raw.op, raw.ref_old), (imported, 1));
            assert_ne!(raw.flags & COMMIT_IMPORTED, 0);
            assert_eq!((receipt.key, receipt.result), (20, imported));
            let fresh = writer.run(&keyed(3, 20, None)).unwrap();
            let after = writer.head_for_read().unwrap().committed_lsn;
            observed.push((imported, fresh.replayed, fresh.result, after > done.end));
            if imported == 0 {
                let claim = Op::Claim(ClaimOp {
                    op: 4,
                    uid: 40,
                    holder: 9,
                    ttl_ms: 60_000,
                    key: Some(40),
                });
                let first = writer.run(&claim).unwrap();
                assert!(!first.replayed);
                assert_ne!(first.result, 0);
                assert_eq!(writer.read().unwrap().commits[&0].lsn, group.recs[0].lsn);
                let retry = writer.run(&claim).unwrap();
                assert_eq!((retry.replayed, retry.result), (true, first.result));
                assert_eq!(writer.head_for_read().unwrap().committed_lsn, first.end);
            }
        }
        let (_world, process, _) = sim_store(&c, 59);
        let mut writer = open(&process, &c);
        let local = keyed(0, 30, None);
        let first = writer.run(&local).unwrap();
        assert_eq!((first.replayed, first.result), (false, 0));
        let retry = writer.run(&local).unwrap();
        assert_eq!((retry.replayed, retry.result), (true, 0));
        assert_eq!(writer.head_for_read().unwrap().committed_lsn, first.end);
        assert_eq!(
            observed,
            [(2, false, 3, true), (0, false, 3, true)],
            "matching imported receipts must miss ordinary lookups"
        );
    }

    #[test]
    fn parked_local_receipt_misses_in_the_pending_scan() {
        let c = Config::test_profile();
        let mut observed = Vec::new();
        for parked in [2, 0] {
            let (world, process, _) = sim_store(&c, 61 + parked);
            let mut writer = open(&process, &c);
            let anchor = writer.run(&commit(1)).unwrap();
            let main = writer.read().unwrap().ref_id(MAIN).unwrap();
            let group = flush_commit_above_head(&mut writer, &keyed(parked, 20, None), 99);
            let (raw, receipt) = keyed_group(&group);
            assert_eq!(
                (raw.op, raw.ref_id, raw.ref_old, raw.flags),
                (parked, main, 99, 0)
            );
            assert_eq!((receipt.key, receipt.result), (20, parked));
            assert_eq!(group.start, anchor.end);

            let process = world.process_with("pending local writer", None, Some(true));
            let mut writer = open(&process, &c);
            let slot = writer.head_for_read().unwrap();
            assert_eq!(
                (slot.committed_lsn, slot.durable_lsn),
                (anchor.end, anchor.end)
            );
            let local = keyed(3, 20, None);
            assert_eq!(local.lookup(writer.read().unwrap()), None, "phase 1 misses");
            let fresh = writer.run(&local).unwrap();
            let after = writer.head_for_read().unwrap();
            observed.push((
                parked,
                fresh.replayed,
                fresh.result,
                after.committed_lsn > group.end,
            ));
            if !fresh.replayed {
                let ctx = ScanCtx::of(&after);
                let scan = writer
                    .scan(&ctx, group.end, group.chain_out, Some(fresh.end))
                    .unwrap();
                let [park, applied] = scan.groups.as_slice() else {
                    panic!("expected a park followed by the local write");
                };
                assert!(park.durable());
                assert_eq!(park.end, applied.start);
                let raw = &park.recs[0];
                assert_eq!(raw.kind, kind::REF_UPDATE);
                let update = RefUpdateRec::decode(raw.payload().unwrap()).unwrap();
                assert_eq!((update.reason, update.new), (REASON_PARK, parked));
                let state = writer.read().unwrap();
                assert!(state.commits[&parked].parked);
                assert!(!state.unparked.contains_key(&parked));
                assert_eq!(state.refs[&main].tip, 3);
            }
        }
        assert_eq!(
            observed,
            [(2, false, 3, true), (0, false, 3, true)],
            "parked local receipts must miss phase 2a lookups"
        );
    }

    #[test]
    fn a_new_boot_runs_boot_change_recovery_before_the_first_read() {
        let c = Config::test_profile();
        let (w, v, _) = sim_store(&c, 41);
        let mut t = open(&v, &c);
        let d = t.run(&commit(1)).unwrap_or_else(|e| panic!("{e}"));
        drop(t);
        // A system crash: the unflushed publish of the commit is lost, the flushed log is not.
        w.crash(&CrashPlan::baseline())
            .unwrap_or_else(|e| panic!("{e:?}"));
        let v2 = w.process_with("after", None, Some(true));
        let mut t2 = open(&v2, &c);
        let s = t2.head_for_read().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(s.boot_id, w.boot().1.0, "the slot carries the new boot");
        assert!(s.durable_lsn >= d.end && s.committed_lsn >= d.end);
        let st = t2.read().unwrap_or_else(|e| panic!("{e}"));
        assert!(st.commits.contains_key(&1));
        // Both slots carry it (a durable publish, [F16] P-13).
        let other = t2.other_slot().unwrap_or_else(|| panic!("two valid slots"));
        assert_eq!(other.boot_id, s.boot_id);
    }

    #[test]
    fn boot_recovery_moves_main_to_the_surviving_commit() {
        let c = Config::test_profile();
        let (world, process, _) = sim_store(&c, 44);
        let mut writer = open(&process, &c);
        assert!(writer.bugs() == Bugs::NONE);
        let anchor = writer.run(&commit(1)).unwrap();
        let state = writer.read().unwrap();
        let main_id = state.ref_id(MAIN).expect("ordinary MAIN ref");
        assert_eq!(state.refs[&main_id].tip, 1, "ordinary commit moves MAIN");
        assert_eq!(state.commits[&1].ref_id, main_id);
        assert!(!state.commits[&1].parked);

        // Flush the anchor's HEAD. The following commit flushes its log group before publishing HEAD.
        writer.set_quiet(false).unwrap();
        let (anchor_slot, anchor_index) = writer.read_head().unwrap();
        assert_eq!(anchor_slot.durable_lsn, anchor.end);
        assert_eq!(anchor_slot.committed_lsn, anchor.end);
        let candidate = writer.run(&commit(2)).unwrap();
        assert_eq!(candidate.start, anchor.end);
        assert!(candidate.end > candidate.start);
        drop(writer);
        world.crash(&CrashPlan::baseline()).unwrap();

        // Observe the published view and the durable tail of the same crash image before boot recovery.
        let process = world.process_with("observe", None, Some(false));
        let mut observer = open(&process, &c);
        assert!(observer.bugs() == Bugs::NONE);
        assert!(matches!(observer.boot(), BootIdentity::Unknown(_)));
        let (old_slot, old_index) = observer.read_head().unwrap();
        assert_eq!(old_index, anchor_index);
        assert_eq!(old_slot.slot_seq, anchor_slot.slot_seq);
        assert_eq!(old_slot.boot_id, anchor_slot.boot_id);
        assert_ne!(old_slot.boot_id, world.boot().1.0);
        assert_eq!(old_slot.epoch, anchor_slot.epoch);
        assert_eq!(old_slot.durable_lsn, anchor_slot.durable_lsn);
        assert_eq!(old_slot.committed_lsn, anchor_slot.committed_lsn);

        let state = observer.read().unwrap();
        let observed_main_id = state.ref_id(MAIN).expect("published MAIN ref");
        assert_eq!(observed_main_id, main_id);
        let observed_tip = state.refs[&observed_main_id].tip;
        assert_eq!(observed_tip, 1, "published MAIN still points to the anchor");
        assert_eq!(state.commits[&observed_tip].ref_id, observed_main_id);
        assert!(!state.commits[&observed_tip].parked);
        assert!(!state.commits.contains_key(&2));
        let view = observer.view().expect("published replay view");
        assert_eq!(view.slot_seq, old_slot.slot_seq);
        assert_eq!(view.l0, old_slot.committed_lsn);

        let ctx = ScanCtx::of(&old_slot);
        let chain = observer
            .chain_at(&ctx, old_slot.committed_lsn, old_slot.durable_lsn)
            .unwrap();
        let scan = observer
            .scan(&ctx, old_slot.committed_lsn, chain, None)
            .unwrap();
        let [group] = scan.groups.as_slice() else {
            panic!(
                "expected one surviving tail group, found {}",
                scan.groups.len()
            );
        };
        assert!(group.durable());
        assert_eq!(group.start, old_slot.committed_lsn);
        assert_eq!(group.start, candidate.start);
        assert_eq!(group.end, candidate.end);
        assert!(group.end > old_slot.committed_lsn);
        assert_eq!(group.chain_in, candidate.chain_in);
        assert_eq!(group.chain_out, candidate.chain_out);
        assert_eq!(scan.end, group.end);
        assert!(
            matches!(scan.stop, Stop::Invalid(_, end) | Stop::NoExtent(end) if end == group.end),
            "expected a normal stop after the surviving group, got {:?}",
            scan.stop
        );
        assert!(!group.recs.iter().any(|r| r.kind == kind::REF_UPDATE));
        let mut commits = group.recs.iter().filter(|r| r.kind == kind::COMMIT);
        let record = commits.next().expect("surviving COMMIT");
        assert!(
            commits.next().is_none(),
            "expected only one surviving COMMIT"
        );
        let decoded = CommitRec::decode(record.payload().unwrap()).unwrap();
        assert_eq!(decoded.op, 2);
        assert_eq!(decoded.ref_id, observed_main_id);
        assert_eq!(decoded.flags & COMMIT_DETACHED, 0);
        assert_eq!(
            decoded.ref_old, observed_tip,
            "surviving COMMIT matches the published MAIN tip"
        );

        let (same_slot, same_index) = observer.read_head().unwrap();
        assert_eq!(same_index, old_index);
        assert_eq!(same_slot.slot_seq, old_slot.slot_seq);
        assert_eq!(same_slot.boot_id, old_slot.boot_id);
        assert_eq!(same_slot.epoch, old_slot.epoch);
        assert_eq!(same_slot.durable_lsn, old_slot.durable_lsn);
        assert_eq!(same_slot.committed_lsn, old_slot.committed_lsn);
        drop(observer);

        let process = world.process_with("after", None, Some(true));
        let mut recovered = open(&process, &c);
        assert!(recovered.bugs() == Bugs::NONE);
        let BootIdentity::Known(boot) = recovered.boot() else {
            panic!("expected a known boot for recovery");
        };
        assert_eq!(boot, world.boot().1);
        assert_ne!(boot.0, old_slot.boot_id);
        let slot = recovered.head_for_read().unwrap();
        assert_eq!(
            slot.boot_id, boot.0,
            "boot recovery must publish the new boot"
        );
        assert_eq!(
            slot.durable_lsn, group.end,
            "recovery must publish the durable tail"
        );
        assert_eq!(
            slot.committed_lsn, group.end,
            "recovery must publish the committed tail"
        );

        let state = recovered.read().unwrap();
        let row = state
            .commits
            .get(&decoded.op)
            .expect("replayed surviving COMMIT");
        assert_eq!(row.lsn, record.lsn);
        assert_eq!(row.ref_id, decoded.ref_id);
        assert!(
            !row.parked,
            "matching CAS keeps the surviving commit unparked"
        );
        assert_eq!(state.ref_id(MAIN), Some(observed_main_id));
        assert_eq!(
            state.refs[&observed_main_id].tip, decoded.op,
            "boot recovery must make the surviving commit reachable from MAIN"
        );
    }

    /// [F16] P-60: a boot-change recovery that refuses leaves the handle unbooted. Here another process holds the flush
    /// byte (as a dead process's byte does until its release, [F15] FM-8.1), so the recovery ends `store_locked`; the
    /// next read on the same handle runs the boot check again and refuses again instead of replaying the slot of the
    /// earlier boot, and once the byte is free the recovery runs and the read follows it.
    #[test]
    fn a_refused_boot_change_recovery_leaves_the_handle_unbooted() {
        let c = Config::test_profile();
        let (w, v, _) = sim_store(&c, 43);
        let mut t = open(&v, &c);
        t.run(&commit(1)).unwrap_or_else(|e| panic!("{e}"));
        drop(t);
        w.crash(&CrashPlan::baseline())
            .unwrap_or_else(|e| panic!("{e:?}"));
        let holder = w.process_with("holder", None, Some(true));
        let mut u = open(&holder, &c);
        assert_eq!(u.take_flush(), Ok(true));
        let v2 = w.process_with("after", None, Some(true));
        let mut t2 = open(&v2, &c);
        assert_eq!(t2.refresh().map(|s| s.slot_seq), Err(ToyError::StoreLocked));
        assert_eq!(
            t2.refresh().map(|s| s.slot_seq),
            Err(ToyError::StoreLocked),
            "the second read skipped the boot check"
        );
        assert!(t2.view().is_none());
        u.drop_flush();
        let s = t2.refresh().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(s.boot_id, w.boot().1.0, "the slot carries the new boot");
        let st = t2.read().unwrap_or_else(|e| panic!("{e}"));
        assert!(st.commits.contains_key(&1));
    }

    #[test]
    fn adoption_flushes_and_publishes_every_group_beyond_durable_lsn() {
        let c = Config::test_profile();
        let (_w, v, _) = sim_store(&c, 42);
        let mut t = open(&v, &c);
        // A lazy batch is published at once, not flushed.
        t.run(&Op::Runtime(RuntimeOp {
            op: 3,
            rows: vec![(3, 3)],
            pad: 100,
            symbols: Vec::new(),
            target_len: 0,
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        let (s, _) = t.read_head().unwrap_or_else(|e| panic!("{e}"));
        assert!(s.durable_lsn < s.committed_lsn);
        t.adopt().unwrap_or_else(|e| panic!("{e}"));
        let (s2, _) = t.read_head().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(s2.durable_lsn, s.committed_lsn);
        assert_eq!(s2.committed_lsn, s.committed_lsn);
        // Nothing beyond durable_lsn: adoption publishes nothing.
        t.adopt().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            t.read_head().unwrap_or_else(|e| panic!("{e}")).0.slot_seq,
            s2.slot_seq
        );
    }
}
