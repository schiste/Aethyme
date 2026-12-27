//! Reaping idle per-repository lane lock files.

use super::*;

impl Broker {
    /// Remove idle, old per-repository lane lock files from `host_dir`, at
    /// most hourly (see [`crate::checkout_trash::reap_idle_lane_locks`]).
    /// Span `checkout_lane_lock_reap`; attachment `checkout_lane_lock_reap`
    /// (`removed`, `held`, `young`, `deferred`); counters
    /// `checkout_lane_lock_reap_removed`, `_held`, `_young`, `_deferred` (one
    /// occurrence per pass that saw any) and `_not_due`.
    pub(super) fn reap_idle_lane_locks_if_due(&self, host_dir: Option<&Path>) {
        let Some(host_dir) = host_dir else {
            return;
        };
        let now_ms = crate::clock::epoch_ms();
        let last_ms: Option<i64> = self
            .store_ref()
            .meta_get(CHECKOUT_LANE_LOCK_REAPED_AT_KEY)
            .ok()
            .flatten()
            .and_then(|value| value.parse().ok());
        if !lane_lock_reap_due(last_ms, now_ms) {
            crate::phase_telemetry::add(
                "checkout_lane_lock_reap_not_due",
                std::time::Duration::ZERO,
            );
            return;
        }
        let _span = crate::phase_telemetry::span("checkout_lane_lock_reap");
        crate::warn_unrecorded(
            "record when idle lane lock files were reaped",
            self.store_ref()
                .meta_set(CHECKOUT_LANE_LOCK_REAPED_AT_KEY, &now_ms.to_string()),
        );
        let reap = crate::checkout_trash::reap_idle_lane_locks(
            host_dir,
            std::time::SystemTime::now(),
            LANE_LOCK_REAP_MIN_AGE,
            LANE_LOCK_REAP_MAX_ATTEMPTS,
        );
        for (name, count) in [
            ("checkout_lane_lock_reap_removed", reap.removed),
            ("checkout_lane_lock_reap_held", reap.held),
            ("checkout_lane_lock_reap_young", reap.young),
            ("checkout_lane_lock_reap_deferred", reap.deferred),
        ] {
            if count > 0 {
                crate::phase_telemetry::add(name, std::time::Duration::ZERO);
            }
        }
        crate::phase_telemetry::attach(
            "checkout_lane_lock_reap",
            serde_json::to_value(reap).unwrap_or_default(),
        );
    }

    /// This repository's lane-process lock in `host_dir`: held for the whole
    /// life of its catch-up lane process, holding the host lane or waiting
    /// for it, so a worker never starts a second one.
    pub(super) fn checkout_trash_repository_lane_lock_path(&self, host_dir: &Path) -> PathBuf {
        use sha2::{Digest, Sha256};
        let root = std::fs::canonicalize(self.main_root())
            .unwrap_or_else(|_| self.main_root().to_path_buf());
        let digest = Sha256::digest(root.as_os_str().as_encoded_bytes());
        let key = digest[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        host_dir.join(format!("checkout-trash-catchup-{key}.lock"))
    }
}
