//! The retention lane of the broker.

use super::*;

impl crate::Broker {
    /// One bounded pass of the gate log lane. Cheap when not due: one meta
    /// read and no directory listing.
    pub(crate) fn run_gate_log_retention_lane(&self) -> Option<GateLogPass> {
        self.run_gate_log_retention_lane_with(Limits::DEFAULT)
    }

    pub(crate) fn run_gate_log_retention_lane_with(&self, limits: Limits) -> Option<GateLogPass> {
        let now_ms = crate::clock::epoch_ms();
        let last = self
            .store_ref()
            .meta_get(LAST_PASS_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok());
        if not_due(last, now_ms) {
            crate::phase_telemetry::add("gate_log_retention_skipped_not_due", Duration::ZERO);
            return None;
        }
        let _span = crate::phase_telemetry::span("gate_log_retention");
        let referenced = {
            let _span = crate::phase_telemetry::span("gate_log_retention_referenced");
            match self.referenced_gate_logs() {
                Ok(referenced) => referenced,
                Err(error) => {
                    // Unknown references keep every log.
                    crate::phase_telemetry::add(
                        "gate_log_retention_references_unreadable",
                        Duration::ZERO,
                    );
                    crate::warn_unrecorded("read gate log references", Err::<(), _>(error));
                    return None;
                }
            }
        };
        let pass = {
            let _span = crate::phase_telemetry::span("gate_log_retention_prune");
            prune(
                self.main_root(),
                &referenced,
                SystemTime::now(),
                MAX_AGE,
                limits,
                Pacing {
                    before: &mut crate::gc::unattended_pacing::before_unattended_unlink,
                    after: &mut crate::gc::unattended_pacing::after_unattended_unlink,
                },
            )
        };
        for (name, count) in [
            ("gate_log_retention_dir_unresolved", pass.dir_unresolved),
            ("gate_log_retention_read_dir_failed", pass.read_dir_failed),
            ("gate_log_retention_remove_failed", pass.remove_failed),
            ("gate_log_retention_dir_changed", pass.dir_changed),
            ("gate_log_retention_paced_stop", pass.paced_stop),
        ] {
            for _ in 0..count.min(1_000) {
                crate::phase_telemetry::add(name, Duration::ZERO);
            }
        }
        crate::phase_telemetry::attach(
            "gate_log_retention",
            serde_json::to_value(&pass).unwrap_or_default(),
        );
        if !pass.capped {
            crate::warn_unrecorded(
                "record the gate log pass",
                self.store_ref()
                    .meta_set(LAST_PASS_KEY, &now_ms.to_string())
                    .map_err(|error| error.to_string()),
            );
        }
        Some(pass)
    }

    /// The file names every `gate_results` row names, whatever its age or
    /// session: those logs are `gc plan`'s to remove with their rows.
    fn referenced_gate_logs(&self) -> Result<ReferencedLogs, String> {
        let conn = self.store_ref().connection();
        let mut statement = conn
            .prepare("SELECT log_path FROM gate_results WHERE log_path IS NOT NULL")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        let mut names = ReferencedLogs::new();
        for path in rows {
            let path = path.map_err(|error| error.to_string())?;
            if let Some(name) = Path::new(&path).file_name() {
                names.insert(name.to_os_string());
            }
        }
        Ok(names)
    }
}
