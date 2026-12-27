//! How the inventory reads checkout rows from the broker.

use super::*;

impl BrokerInventoryWorld {
    pub(super) fn new(rows: Vec<SessionCheckoutRow>, now_ms: i64, quiet: Duration) -> Self {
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

    pub(super) fn rows_for_checkout(&self, checkout: &Path) -> Vec<&SessionCheckoutRow> {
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

    pub(super) fn row_quiet(&self, row: &SessionCheckoutRow) -> bool {
        if row.cleanup_state != SessionCleanupState::Open {
            return true;
        }
        matches!(
            row.status,
            SessionStatus::Idle | SessionStatus::Stale | SessionStatus::Exited
        ) && self.now_ms.saturating_sub(row.last_activity_at) >= self.quiet_ms
    }
}

/// The quiet window for a leaked `pre_dispatch` marker and an orphaned
/// layout: the park's idle window.
pub(super) fn quiet_window() -> Duration {
    Duration::from_millis(u64::try_from(crate::broker::PARK_IDLE_AFTER_MS).unwrap_or(0))
}
