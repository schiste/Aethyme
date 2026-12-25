//! Removing and pruning aged targets.

use super::*;

impl Step<'_> {
    pub(super) fn delete(&mut self, path: &Path) -> (bool, u64) {
        let deadline = self.deadline;
        let lock = &mut self.lock;
        let mut beat = || {
            if let Some(lock) = lock.as_deref_mut() {
                lock.beat();
            }
        };
        evict::delete_tree_measured(path, &mut beat, Some(deadline)).unwrap_or((false, 0))
    }

    /// Judge and act on one Cargo target of `class`. `untracked` is the
    /// tracked-state proof (`Some(true)` for scratch, outside any checkout).
    pub(super) fn handle_target(
        &mut self,
        class: &'static str,
        target: &Path,
        untracked: Option<bool>,
    ) {
        let _span = crate::phase_telemetry::span("storage_artifact_age_target");
        self.outcome(class).found += 1;
        let (locks, last_use) = lock_then_read(target);
        let facts = BuildDirFacts {
            tagged: crate::auto_cleanup::has_cache_directory_tag(target),
            untracked,
            build_running: locks.is_none(),
            last_use_ms: last_use,
        };
        let age = self.now_ms.saturating_sub(last_use);
        match judge_build_dir(facts, self.now_ms, self.max_age) {
            BuildDirVerdict::Unproven(_) => {
                crate::phase_telemetry::add(kept_unproven_counter(class), Duration::ZERO);
                let outcome = self.outcome(class);
                outcome.kept_unproven += 1;
                if last_use > 0 {
                    outcome.kept_aged(age);
                }
            }
            BuildDirVerdict::BuildRunning => {
                crate::phase_telemetry::add(kept_in_use_counter(class), Duration::ZERO);
                let outcome = self.outcome(class);
                outcome.kept_in_use += 1;
                outcome.kept_aged(age);
            }
            BuildDirVerdict::Active => {
                let outcome = self.outcome(class);
                outcome.kept_in_use += 1;
                outcome.kept_aged(age);
                crate::phase_telemetry::add(kept_in_use_counter(class), Duration::ZERO);
                // Only with every profile's build lock held.
                if locks.is_some() {
                    self.prune(class, target);
                }
            }
            BuildDirVerdict::Remove => {
                let _span = crate::phase_telemetry::span("storage_artifact_age_remove");
                let Some(parent) = target.parent() else {
                    return;
                };
                let aside = parent.join(format!(
                    "{}{}-{}",
                    super::super::check::STAGED_DELETION_PREFIX,
                    std::process::id(),
                    super::super::now_ms()
                ));
                // Renamed while every profile's lock is held: a build that
                // starts now waits, then builds afresh.
                let renamed = fs::rename(target, &aside).is_ok();
                drop(locks);
                if !renamed {
                    self.outcome(class).kept_unproven += 1;
                    return;
                }
                let (_, bytes) = self.delete(&aside);
                crate::phase_telemetry::add(removed_counter(class), Duration::ZERO);
                let outcome = self.outcome(class);
                outcome.removed_for_age += 1;
                outcome.removed_for_age_bytes = outcome.removed_for_age_bytes.saturating_add(bytes);
                self.pause();
            }
        }
    }

    /// Prune superseded local generations unused for the max age out of
    /// the target (the caller holds every profile's build lock).
    fn prune(&mut self, class: &'static str, target: &Path) {
        let _span = crate::phase_telemetry::span("storage_artifact_age_prune");
        let Some(parent) = target.parent() else {
            return;
        };
        let staging = parent.join(format!(
            "{}{}-{}-pruned",
            super::super::check::STAGED_DELETION_PREFIX,
            std::process::id(),
            super::super::now_ms()
        ));
        let outcome = crate::cargo_target_prune::prune_superseded_units_in(
            target,
            &staging,
            u64::MAX,
            self.deadline,
            crate::cargo_target_prune::UnitScope::Worker(crate::cargo_target_prune::WorkerRule {
                now: SystemTime::now(),
                unused_for: self.max_age,
            }),
        );
        if is_real_directory(&staging) {
            self.delete(&staging);
        }
        for _ in 0..outcome.units {
            crate::phase_telemetry::add(pruned_counter(class), Duration::ZERO);
        }
        let report = self.outcome(class);
        report.pruned_for_pile_up += outcome.units;
        report.pruned_for_pile_up_bytes = report
            .pruned_for_pile_up_bytes
            .saturating_add(outcome.bytes);
        if outcome.units > 0 {
            self.pause();
        }
    }
}
