//! The background reconcile lane and when it is due.

use super::*;

/// Whether a complete pass at `last_pass_ms` leaves the next one not due.
pub(crate) fn not_due(last_pass_ms: Option<i64>, now_ms: i64) -> bool {
    last_pass_ms.is_some_and(|last| {
        now_ms.saturating_sub(last) >= 0 && (now_ms - last) < PASS_INTERVAL.as_millis() as i64
    })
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
