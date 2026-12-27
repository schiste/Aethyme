//! The lane that snapshots checkouts which have none.

use super::*;

/// The budget of a snapshot taken inside a lap that ends at `lap_end`:
/// half of what is left, at most [`SNAPSHOT_BUDGET`].
pub(crate) fn lap_budget(lap_end: Instant) -> Duration {
    (lap_end.saturating_duration_since(Instant::now()) / 2).min(SNAPSHOT_BUDGET)
}

/// Closed sessions examined by one backfill pass, at most.
const BACKFILL_PAGE: usize = 64;

/// Snapshots one backfill pass takes, at most.
const BACKFILL_SNAPSHOTS_PER_PASS: usize = 3;

/// Wall-clock budget of one backfill pass.
const BACKFILL_BUDGET: Duration = Duration::from_secs(90);

const BACKFILL_CURSOR_KEY: &str = "checkout_snapshot.backfill.cursor";

const BACKFILL_DUE_KEY: &str = "checkout_snapshot.backfill.next_due_ms";

/// Gap after a pass that took snapshots (more may remain).
const BACKFILL_BUSY_GAP_MS: i64 = 60_000;

/// Gap after a pass that found nothing to take.
const BACKFILL_IDLE_GAP_MS: i64 = 3_600_000;

impl super::super::Broker {
    /// Paced backfill: snapshot closed sessions whose checkout still exists
    /// and has no snapshot ref, a few per pass. Yields to memory pressure
    /// like the other unattended lanes.
    pub(crate) fn run_snapshot_backfill_lane(&self) {
        // A sandboxed worker cannot write snapshots: leave the pass due for
        // a context that can.
        if crate::sandbox_context::current_process_sandboxed() {
            crate::phase_telemetry::add("checkout_snapshot_skipped_sandboxed", Duration::ZERO);
            return;
        }
        let now = crate::clock::epoch_ms();
        let due = self
            .store_ref()
            .meta_get(BACKFILL_DUE_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok())
            .is_none_or(|next| next <= now);
        if !due {
            return;
        }
        let _span = crate::phase_telemetry::span("checkout_snapshot_backfill");
        let deadline = Instant::now() + BACKFILL_BUDGET;
        let mut taken = 0_usize;
        let gap = (|| {
            if matches!(
                crate::gc::unattended_pacing::unattended_pressure_check(Some(deadline)),
                crate::gc::unattended_pacing::PressureVerdict::MemoryBackoff
            ) {
                crate::phase_telemetry::add(
                    "checkout_snapshot_backfill_pressure_yield",
                    Duration::ZERO,
                );
                return BACKFILL_BUSY_GAP_MS * 10;
            }
            let existing = self.existing_snapshot_sessions();
            let cursor = self
                .store_ref()
                .meta_get(BACKFILL_CURSOR_KEY)
                .ok()
                .flatten()
                .and_then(|text| text.parse::<i64>().ok())
                .unwrap_or(0);
            let Ok(page) = self
                .store_ref()
                .closed_spawned_sessions_after(cursor, BACKFILL_PAGE)
            else {
                return BACKFILL_BUSY_GAP_MS * 10;
            };
            let mut next_cursor = cursor;
            let wrapped = page.is_empty();
            for session in page {
                if Instant::now() >= deadline || taken >= BACKFILL_SNAPSHOTS_PER_PASS {
                    break;
                }
                next_cursor = session.id;
                crate::phase_telemetry::add("checkout_snapshot_backfill_examined", Duration::ZERO);
                if existing.contains(&session.id) {
                    continue;
                }
                let worktree = PathBuf::from(&session.worktree_path);
                if !matches!(std::fs::symlink_metadata(&worktree), Ok(m) if m.is_dir() && !m.file_type().is_symlink())
                {
                    continue;
                }
                // A later session owns the path: the folder is not this one's.
                if self
                    .store_ref()
                    .sessions_at_worktree_path(&session.worktree_path)
                    .map(|rows| rows.iter().any(|row| row.id > session.id))
                    .unwrap_or(true)
                {
                    crate::phase_telemetry::add(
                        "checkout_snapshot_backfill_superseded",
                        Duration::ZERO,
                    );
                    continue;
                }
                if !matches!(
                    self.is_broker_owned_worktree_checked(&session, &worktree),
                    Ok(true)
                ) {
                    crate::phase_telemetry::add(
                        "checkout_snapshot_backfill_not_owned",
                        Duration::ZERO,
                    );
                    continue;
                }
                match self.snapshot_checkout(
                    &session,
                    &worktree,
                    deadline.min(Instant::now() + SNAPSHOT_BUDGET),
                ) {
                    Ok(_) => {
                        taken += 1;
                        crate::phase_telemetry::add(
                            "checkout_snapshot_backfill_taken",
                            Duration::ZERO,
                        );
                    }
                    Err(error) => {
                        crate::phase_telemetry::add(
                            "checkout_snapshot_backfill_failed",
                            Duration::ZERO,
                        );
                        crate::phase_telemetry::attach(
                            "checkout_snapshot_backfill_last_failure",
                            serde_json::json!(error.cause()),
                        );
                    }
                }
            }
            crate::warn_unrecorded(
                "record the snapshot backfill cursor",
                self.store_ref().meta_set(
                    BACKFILL_CURSOR_KEY,
                    &if wrapped { 0 } else { next_cursor }.to_string(),
                ),
            );
            if taken > 0 || !wrapped {
                BACKFILL_BUSY_GAP_MS
            } else {
                BACKFILL_IDLE_GAP_MS
            }
        })();
        crate::warn_unrecorded(
            "schedule the snapshot backfill",
            self.store_ref()
                .meta_set(BACKFILL_DUE_KEY, &now.saturating_add(gap).to_string()),
        );
    }

    /// Session ids that already have a snapshot ref, from one listing.
    fn existing_snapshot_sessions(&self) -> std::collections::BTreeSet<i64> {
        crate::git::run_snapshot_git(
            &SnapshotGitCall {
                cwd: self.main_root(),
                env: &[],
                index: None,
                stdin: None,
                owned_group: false,
            },
            &["for-each-ref", "--format=%(refname)", SNAPSHOT_REF_PREFIX],
        )
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.strip_prefix(SNAPSHOT_REF_PREFIX))
                .filter_map(|id| id.parse::<i64>().ok())
                .collect()
        })
        .unwrap_or_default()
    }
}
