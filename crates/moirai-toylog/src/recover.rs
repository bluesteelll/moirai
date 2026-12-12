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
mod tests {
    use super::*;
    use crate::bugs::Bugs;
    use crate::config::Config;
    use crate::format::{COMMIT_DETACHED, CommitRec, kind};
    use crate::ops::{CommitOp, RuntimeOp};
    use crate::state::MAIN;
    use crate::testing::{open, sim_store};
    use moirai_vfs_sim::CrashPlan;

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
