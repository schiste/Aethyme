//! Whether a policy is acceptable.

use super::*;

impl RetentionPolicy {
    pub fn validate(&self) -> Result<(), RetentionConfigError> {
        if self.schema_version != RETENTION_POLICY_SCHEMA_VERSION {
            return Err(RetentionConfigError::UnsupportedSchema {
                found: self.schema_version,
                supported: RETENTION_POLICY_SCHEMA_VERSION,
            });
        }
        for (field, value) in [
            ("terminal_events_days", self.terminal_events_days),
            ("gate_results_days", self.gate_results_days),
            ("terminal_merge_queue_days", self.terminal_merge_queue_days),
            ("command_metrics_days", self.command_metrics_days),
            ("closed_worktrees_days", self.closed_worktrees_days),
            ("publication_exposure_days", self.publication_exposure_days),
        ] {
            if value == 0 || value > 36_500 {
                return Err(RetentionConfigError::InvalidValue {
                    field,
                    value: value.to_string(),
                    constraint: "must be between 1 and 36500 days",
                });
            }
        }
        if self.retained_bytes_budget > 1_125_899_906_842_624 {
            return Err(RetentionConfigError::InvalidValue {
                field: "retained_bytes_budget",
                value: self.retained_bytes_budget.to_string(),
                constraint: "must be between 0 (warnings disabled) and 1 PiB",
            });
        }
        // These two accept 0, meaning no grace period. Neither removes
        // committed work, so waiting is a convenience rather than a safeguard.
        for (field, value) in [
            ("artifact_reclaim_days", self.artifact_reclaim_days),
            (
                "orphan_worktree_roots_days",
                self.orphan_worktree_roots_days,
            ),
        ] {
            if value > 36_500 {
                return Err(RetentionConfigError::InvalidValue {
                    field,
                    value: value.to_string(),
                    constraint: "must be between 0 (no grace period) and 36500 days",
                });
            }
        }
        if self.recovery_archive_days > 36_500 {
            return Err(RetentionConfigError::InvalidValue {
                field: "recovery_archive_days",
                value: self.recovery_archive_days.to_string(),
                constraint: "must be between 0 (keep every archive) and 36500 days",
            });
        }
        // 0 disables the lane. The ceiling is a year: a longer window is
        // indistinguishable from the unbounded hold this field exists to
        // end, and is almost certainly a units mistake.
        if self.session_abandoned_after_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "session_abandoned_after_hours",
                value: self.session_abandoned_after_hours.to_string(),
                constraint: "must be between 0 (disabled) and 8760 hours",
            });
        }
        if self.session_landed_after_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "session_landed_after_hours",
                value: self.session_landed_after_hours.to_string(),
                constraint: "must be between 0 (disabled) and 8760 hours",
            });
        }
        if self.session_no_work_abandoned_after_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "session_no_work_abandoned_after_hours",
                value: self.session_no_work_abandoned_after_hours.to_string(),
                constraint: "must be between 0 (disabled) and 8760 hours",
            });
        }
        if self.session_merged_after_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "session_merged_after_hours",
                value: self.session_merged_after_hours.to_string(),
                constraint: "must be between 0 (disabled) and 8760 hours",
            });
        }
        if self.idle_session_artifact_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "idle_session_artifact_hours",
                value: self.idle_session_artifact_hours.to_string(),
                constraint: "must be between 0 (disabled) and 8760 hours",
            });
        }
        if self.closed_worktree_grace_hours > 8_760 {
            return Err(RetentionConfigError::InvalidValue {
                field: "closed_worktree_grace_hours",
                value: self.closed_worktree_grace_hours.to_string(),
                constraint: "must be between 0 (no grace period) and 8760 hours",
            });
        }
        if self.artifact_sweep_budget_ms > 60_000 {
            return Err(RetentionConfigError::InvalidValue {
                field: "artifact_sweep_budget_ms",
                value: self.artifact_sweep_budget_ms.to_string(),
                constraint: "must be between 0 (disabled) and 60000 milliseconds",
            });
        }
        if !(1..=8_760).contains(&self.artifact_sweep_interval_hours) {
            return Err(RetentionConfigError::InvalidValue {
                field: "artifact_sweep_interval_hours",
                value: self.artifact_sweep_interval_hours.to_string(),
                constraint: "must be between 1 and 8760 hours",
            });
        }
        for directory in &self.artefact_directories {
            let mut components = Path::new(directory).components();
            let valid = !directory.is_empty()
                && !directory.contains('/')
                && !directory.contains('\\')
                && !directory.contains('\0')
                && matches!(components.next(), Some(std::path::Component::Normal(_)))
                && components.next().is_none();
            if !valid || !is_safe_artefact_directory_name(directory) {
                return Err(RetentionConfigError::InvalidValue {
                    field: "artefact_directories",
                    value: directory.clone(),
                    constraint: "each entry must be one non-empty safe directory name without path separators or reserved source/control names",
                });
            }
        }
        // A routine check may spend at most a quarter second measuring. Any
        // larger and the split this bounds -- routine check against expensive
        // walk -- stops being a split.
        if self.routine_size_budget_ms > 250 {
            return Err(RetentionConfigError::InvalidValue {
                field: "routine_size_budget_ms",
                value: self.routine_size_budget_ms.to_string(),
                constraint: "must be between 0 (no warming) and 250 milliseconds",
            });
        }
        if !(1..=8_760).contains(&self.size_record_ttl_hours) {
            return Err(RetentionConfigError::InvalidValue {
                field: "size_record_ttl_hours",
                value: self.size_record_ttl_hours.to_string(),
                constraint: "must be between 1 and 8760 hours",
            });
        }
        if self.gate_cache_bytes_budget > 1_125_899_906_842_624 {
            return Err(RetentionConfigError::InvalidValue {
                field: "gate_cache_bytes_budget",
                value: self.gate_cache_bytes_budget.to_string(),
                constraint: "must be between 0 (keep nothing idle) and 1 PiB",
            });
        }
        if !(1..=5_000).contains(&self.startup_budget_ms) {
            return Err(RetentionConfigError::InvalidValue {
                field: "startup_budget_ms",
                value: self.startup_budget_ms.to_string(),
                constraint: "must be between 1 and 5000 milliseconds",
            });
        }
        Ok(())
    }
}
