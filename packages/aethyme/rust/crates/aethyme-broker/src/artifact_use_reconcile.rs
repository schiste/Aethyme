//! The broker side of the whole-inventory artifact-use reconciler
//! ([`crate::file_lock::artifact_use::inventory`]): the session records and
//! the host process-use snapshot it judges with, the unattended lane the GC
//! worker runs, the `gc artifact-use reconcile-all` command's pass, and the
//! hook that removes a retired checkout's layout in the step that removed the
//! checkout.
//!
//! The lane runs at most once an hour (a pass that stopped at its cap or
//! deadline does not count, so the next worker run continues), removes at most
//! [`REMOVAL_CAP`] files per run and goes through the unattended deletion
//! pacer. A plan never changes anything.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::SessionCleanupState;
use crate::SessionStatus;
use crate::file_lock::artifact_use::inventory::{
    CheckoutUse, InventoryLimits, InventoryPacing, InventoryReport, InventoryWorld, RecordedVolume,
    checkout_path_variants, key_for_checkout_path, reconcile_inventory,
    remove_layout_of_gone_checkout,
};
use crate::store::SessionCheckoutRow;

/// Broker meta key: when the last complete pass finished (epoch ms).
pub(crate) const LAST_PASS_KEY: &str = "artifact_use.reconcile.last_pass_ms";
/// Broker meta key: the key the next pass starts at (empty: the front).
pub(crate) const CURSOR_KEY: &str = "artifact_use.reconcile.cursor";
/// A complete pass is not repeated sooner than this.
pub(crate) const PASS_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Files one unattended run removes at most; the next run continues.
pub(crate) const REMOVAL_CAP: usize = 2_000;
/// One unattended run stops starting removals after this long.
pub(crate) const PASS_BUDGET: Duration = Duration::from_secs(45);
/// The open-file snapshot's own budget.
const PROCESS_SNAPSHOT_BUDGET: Duration = Duration::from_secs(30);

/// Whether a complete pass at `last_pass_ms` leaves the next one not due.
pub(crate) fn not_due(last_pass_ms: Option<i64>, now_ms: i64) -> bool {
    last_pass_ms.is_some_and(|last| {
        now_ms.saturating_sub(last) >= 0 && (now_ms - last) < PASS_INTERVAL.as_millis() as i64
    })
}

/// The broker's records and the host's process use, as the reconciler reads
/// them. The open-file snapshot is taken once per run, on first use.
struct BrokerInventoryWorld {
    rows: Vec<SessionCheckoutRow>,
    /// Session rows by the key their checkout path has (one entry per
    /// spelling of the path), with that spelling.
    by_key: HashMap<String, Vec<(usize, PathBuf)>>,
    now_ms: i64,
    quiet_ms: i64,
    snapshot: OnceCell<crate::reclaim::OpenFileSnapshot>,
}

impl BrokerInventoryWorld {
    fn new(rows: Vec<SessionCheckoutRow>, now_ms: i64, quiet: Duration) -> Self {
        let _span = crate::phase_telemetry::span("artifact_use_reconcile_world");
        let mut by_key: HashMap<String, Vec<(usize, PathBuf)>> = HashMap::new();
        for (index, row) in rows.iter().enumerate() {
            for variant in checkout_path_variants(Path::new(&row.worktree_path)) {
                by_key
                    .entry(key_for_checkout_path(&variant))
                    .or_default()
                    .push((index, variant));
            }
        }
        Self {
            rows,
            by_key,
            now_ms,
            quiet_ms: i64::try_from(quiet.as_millis()).unwrap_or(i64::MAX),
            snapshot: OnceCell::new(),
        }
    }

    fn rows_for_checkout(&self, checkout: &Path) -> Vec<&SessionCheckoutRow> {
        let mut seen = Vec::new();
        for variant in checkout_path_variants(checkout) {
            if let Some(entries) = self.by_key.get(&key_for_checkout_path(&variant)) {
                for (index, _) in entries {
                    if !seen.contains(index) {
                        seen.push(*index);
                    }
                }
            }
        }
        seen.into_iter().map(|index| &self.rows[index]).collect()
    }

    fn row_quiet(&self, row: &SessionCheckoutRow) -> bool {
        if row.cleanup_state != SessionCleanupState::Open {
            return true;
        }
        matches!(
            row.status,
            SessionStatus::Idle | SessionStatus::Stale | SessionStatus::Exited
        ) && self.now_ms.saturating_sub(row.last_activity_at) >= self.quiet_ms
    }
}

impl InventoryWorld for BrokerInventoryWorld {
    fn prepare_process_use(&self) {
        self.snapshot.get_or_init(|| {
            let _span = crate::phase_telemetry::span("artifact_use_reconcile_process_snapshot");
            crate::session_holder::retirement_run_process_use_snapshot(PROCESS_SNAPSHOT_BUDGET)
        });
    }

    fn recorded_volumes(&self, key: &str) -> Vec<RecordedVolume> {
        self.by_key
            .get(key)
            .into_iter()
            .flatten()
            .filter_map(|(index, _)| {
                let row = &self.rows[*index];
                row.recorded_device.map(|device| RecordedVolume {
                    device,
                    uuid: row.recorded_volume_uuid,
                })
            })
            .collect()
    }

    fn checkout_use(&self, checkout: &Path) -> CheckoutUse {
        // Never takes the snapshot: it is slow and a key's locks are held.
        let Some(snapshot) = self.snapshot.get() else {
            return CheckoutUse::Unknown;
        };
        match snapshot {
            crate::reclaim::OpenFileSnapshot::Complete(_) => {
                if crate::reclaim::open_file_snapshot_blocker_for_worktree(snapshot, checkout)
                    .is_some()
                {
                    CheckoutUse::InUse
                } else {
                    CheckoutUse::Clear
                }
            }
            crate::reclaim::OpenFileSnapshot::Incomplete { .. } => CheckoutUse::Unknown,
        }
    }

    fn owner_quiet(&self, checkout: &Path) -> bool {
        let rows = self.rows_for_checkout(checkout);
        !rows.is_empty() && rows.iter().all(|row| self.row_quiet(row))
    }

    fn session_path_for_key(&self, key: &str) -> Option<PathBuf> {
        self.by_key
            .get(key)
            .and_then(|entries| entries.first())
            .map(|(_, path)| path.clone())
    }

    fn open_session_holds_key(&self, key: &str) -> bool {
        self.by_key.get(key).is_some_and(|entries| {
            entries
                .iter()
                .any(|(index, _)| self.rows[*index].cleanup_state == SessionCleanupState::Open)
        })
    }
}

/// Remove the layout of a checkout whose removal just succeeded, when its
/// marker directory is empty. Takes no lock it would wait for: a held lock
/// leaves the layout to the next sweep. The caller has released its own
/// artifact-use reclaimer first (a held lock is this function's refusal).
pub(crate) fn release_layout_of_removed_checkout(main_root: &Path, worktree: &Path) {
    let _span = crate::phase_telemetry::span("artifact_use_layout_release");
    match remove_layout_of_gone_checkout(main_root, worktree) {
        Ok(true) => {
            crate::phase_telemetry::add("artifact_use_layout_removed_at_retirement", Duration::ZERO)
        }
        Ok(false) => {}
        Err(_) => crate::phase_telemetry::add("artifact_use_layout_release_failed", Duration::ZERO),
    }
}

impl crate::Broker {
    /// One reconcile of the whole inventory: a plan, or an applied pass with
    /// the cap and pacing the caller gives it.
    pub(crate) fn artifact_use_reconcile_inventory(
        &self,
        limits: &InventoryLimits,
        pacing: &mut InventoryPacing<'_>,
    ) -> std::io::Result<InventoryReport> {
        let rows = self
            .store_ref()
            .session_checkout_rows()
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let world = BrokerInventoryWorld::new(rows, crate::clock::epoch_ms(), limits.quiet);
        reconcile_inventory(self.main_root(), &world, limits, pacing)
    }

    /// The `gc artifact-use reconcile-all` pass: a plan unless `apply`.
    pub(crate) fn artifact_use_reconcile_all(
        &self,
        apply: bool,
    ) -> std::io::Result<InventoryReport> {
        let limits = InventoryLimits {
            start_at: None,
            quiet: quiet_window(),
            removal_cap: usize::MAX,
            deadline: None,
            apply,
        };
        let mut allow = |_: Option<Instant>| true;
        let mut note = |_: u64| {};
        let mut pacing = InventoryPacing {
            before: &mut allow,
            after: &mut note,
        };
        self.artifact_use_reconcile_inventory(&limits, &mut pacing)
    }

    /// The detached worker's lane: one bounded, paced pass at most once an
    /// hour. Cheap when not due: one meta read.
    pub(crate) fn run_artifact_use_reconcile_lane(&self) -> Option<InventoryReport> {
        let now_ms = crate::clock::epoch_ms();
        let last = self
            .store_ref()
            .meta_get(LAST_PASS_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok());
        if not_due(last, now_ms) {
            crate::phase_telemetry::add("artifact_use_reconcile_skipped_not_due", Duration::ZERO);
            return None;
        }
        // The host deleter slot never outlives the pass, whatever exit it takes.
        let _slot_release = crate::gc::unattended_pacing::HostDeleterSlotRelease;
        let cursor = self
            .store_ref()
            .meta_get(CURSOR_KEY)
            .ok()
            .flatten()
            .filter(|key| !key.is_empty());
        let limits = InventoryLimits {
            start_at: cursor,
            quiet: quiet_window(),
            removal_cap: REMOVAL_CAP,
            deadline: Some(Instant::now() + PASS_BUDGET),
            apply: true,
        };
        let mut pacing = InventoryPacing {
            before: &mut crate::gc::unattended_pacing::before_unattended_unlink,
            after: &mut crate::gc::unattended_pacing::after_unattended_unlink,
        };
        let report = match self.artifact_use_reconcile_inventory(&limits, &mut pacing) {
            Ok(report) => report,
            Err(error) => {
                crate::phase_telemetry::add("artifact_use_reconcile_pass_failed", Duration::ZERO);
                crate::warn_unrecorded("reconcile artifact-use leftovers", Err::<(), _>(error));
                return None;
            }
        };
        let mut summary = serde_json::to_value(&report).unwrap_or_default();
        if let Some(object) = summary.as_object_mut() {
            object.remove("markers");
        }
        crate::phase_telemetry::attach("artifact_use_reconcile", summary);
        // A pass that stopped early resumes at the key it stopped on; one
        // that listed everything starts over from the front.
        crate::warn_unrecorded(
            "record the artifact-use reconcile cursor",
            self.store_ref()
                .meta_set(CURSOR_KEY, report.next_start.as_deref().unwrap_or(""))
                .map_err(|error| error.to_string()),
        );
        if !report.capped {
            crate::warn_unrecorded(
                "record the artifact-use reconcile pass",
                self.store_ref()
                    .meta_set(LAST_PASS_KEY, &now_ms.to_string())
                    .map_err(|error| error.to_string()),
            );
        }
        Some(report)
    }
}

/// The quiet window for a leaked `pre_dispatch` marker and an orphaned
/// layout: the park's idle window.
fn quiet_window() -> Duration {
    Duration::from_millis(u64::try_from(crate::broker::PARK_IDLE_AFTER_MS).unwrap_or(0))
}
