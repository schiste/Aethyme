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

use crate::SessionCleanupState;
use crate::SessionStatus;
use crate::file_lock::artifact_use::inventory::{
    CheckoutUse, InventoryLimits, InventoryPacing, InventoryReport, InventoryWorld, RecordedVolume,
    checkout_path_variants, key_for_checkout_path, reconcile_inventory,
    remove_layout_of_gone_checkout,
};
use crate::store::SessionCheckoutRow;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod lane;
mod layout_removal;
mod world;

pub(crate) use lane::not_due;
pub(crate) use layout_removal::release_layout_of_removed_checkout;
use world::quiet_window;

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
