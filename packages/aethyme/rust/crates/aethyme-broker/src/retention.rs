//! Repository-declared broker retention policy.
//!
//! Missing configuration is intentional: conservative shipped defaults keep
//! normal repositories bounded without making enrollment depend on another
//! generated file. Maintainers may override the policy in
//! `.aethyme/broker.toml`.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

mod archive_candidates;
mod blocker_summaries;
mod blockers;
mod closed_worktrees;
mod environment_caches;
mod gate_cache_inventory;
mod limits;
mod load;
mod load_types;
mod plan;
mod plan_digest;
mod policy;
mod policy_default;
mod results;
mod row_candidates;
mod tree_candidates;
mod validation_checks;
mod windows;

pub use archive_candidates::{
    GcOrphanCandidate, GcRecoveryArchiveCandidate, RecoveryArchiveInventory,
};
pub use blocker_summaries::{GcBlockerSummary, GcWorktreeBlockerSummary};
use blocker_summaries::{is_false, is_zero};
pub use blockers::{GcBlocker, GcCheckpointPinRelease, GcPublicationExposureExpiry};
pub use closed_worktrees::{ClosedWorktreeSummary, GcRetirementKeep, GcRetirementWouldForce};
pub(crate) use environment_caches::GC_ENVIRONMENT_CACHE_IDENTITY_MISSING;
pub use environment_caches::{GcEnvironmentCacheCandidate, GcEnvironmentCacheInventory};
pub use gate_cache_inventory::{
    GcDeclinedArtifact, GcGateCacheDisposition, GcGateCacheEntry, GcGateCacheInventory,
};
use limits::RETENTION_POLICY_FIELDS;
pub use limits::{BROKER_CONFIG_RELPATH, RETENTION_POLICY_SCHEMA_VERSION};
pub(crate) use limits::{MIN_RECOVERY_ARCHIVE_RETENTION_MS, is_safe_artefact_directory_name};
pub use load::{load_retention_policy, load_retention_policy_report};
pub use load_types::{RetentionConfigError, RetentionConfigWarning, RetentionPolicyLoadReport};
pub use plan::GcPlan;
use plan_digest::is_zero_count;
pub use policy::RetentionPolicy;
pub use results::{GcApplyReport, GcHealth, GcSkippedFile};
pub(crate) use row_candidates::COMMAND_METRICS_LOG;
pub use row_candidates::{GcFileAction, GcFileCandidate, GcRowCandidate, GcRowKind};
pub use tree_candidates::{GcArtifactCandidate, GcGateCacheCandidate, GcWorktreeCandidate};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn empty_plan(policy: RetentionPolicy) -> GcPlan {
        serde_json::from_value(serde_json::json!({
            "schema_version": 2, "digest": "", "evaluated_at": 0,
            "policy": policy, "rows": [], "files": [], "worktrees": [],
            "artifacts": [], "orphans": [], "blockers": [],
            "estimated_reclaimable_bytes": 0, "estimated_retained_bytes": 0,
            "estimated_blocked_bytes": 0,
        }))
        .unwrap()
    }

    /// Without gate cache candidates the budget authorizes nothing, so it
    /// must not move the digest -- and the digest is exactly the one a policy
    /// without the field produces, which is what an older binary computed.
    #[test]
    fn the_gate_cache_budget_leaves_a_plan_without_gate_caches_digest_alone() {
        let mut small = empty_plan(RetentionPolicy {
            gate_cache_bytes_budget: 1,
            ..RetentionPolicy::default()
        });
        let mut large = empty_plan(RetentionPolicy {
            gate_cache_bytes_budget: 1 << 40,
            ..RetentionPolicy::default()
        });
        small.finish_digest().unwrap();
        large.finish_digest().unwrap();
        assert_eq!(small.digest, large.digest);

        // Only the key order of the struct matters here; the reference is
        // rebuilt from the struct's own serialization with the field removed.
        let policy_text = serde_json::to_string(&RetentionPolicy::default()).unwrap();
        let stripped = policy_text.replacen(
            &format!(
                r#","gate_cache_bytes_budget":{}"#,
                RetentionPolicy::default().gate_cache_bytes_budget
            ),
            "",
            1,
        );
        assert_ne!(policy_text, stripped, "the field must be last and present");
        let legacy = format!(
            r#"{{"schema_version":2,"policy":{stripped},"rows":[],"files":[],"worktrees":[],"artifacts":[],"orphans":[],"blockers":[],"checkpoint_pin_releases":[],"publication_exposure_expiries":[]}}"#
        );
        let mut default = empty_plan(RetentionPolicy::default());
        default.finish_digest().unwrap();
        assert_eq!(default.digest, format!("{:x}", Sha256::digest(legacy)));

        // With a candidate the budget is part of what was authorized.
        let candidate = GcGateCacheCandidate {
            entry: "rust-v2".into(),
            cache_key: "rust-v2".into(),
            path: "/c/rust-v2".into(),
            estimated_bytes: 1,
            estimated_inodes: Some(2),
            last_used_at_ms: 1,
            age_days: 0,
            reason: String::new(),
        };
        small.gate_caches = vec![candidate.clone()];
        large.gate_caches = vec![candidate];
        small.finish_digest().unwrap();
        large.finish_digest().unwrap();
        assert_ne!(small.digest, large.digest);
    }

    #[test]
    fn gc_age_anchor_is_authorized_but_exact_evaluation_time_is_not() {
        let mut legacy = empty_plan(RetentionPolicy::default());
        legacy.schema_version = 3;
        legacy.age_anchor_ms = None;
        legacy.finish_digest().unwrap();
        let mut legacy_later = legacy.clone();
        legacy_later.evaluated_at = 123_456;
        legacy_later.finish_digest().unwrap();
        assert_eq!(legacy.digest, legacy_later.digest);

        let mut anchored = empty_plan(RetentionPolicy::default());
        anchored.schema_version = 4;
        anchored.age_anchor_ms = Some(86_400_000);
        anchored.finish_digest().unwrap();
        let mut different_anchor = anchored.clone();
        different_anchor.age_anchor_ms = Some(172_800_000);
        different_anchor.finish_digest().unwrap();
        assert_ne!(anchored.digest, different_anchor.digest);
    }

    #[test]
    fn missing_config_uses_conservative_bounded_defaults() {
        let repo = tempfile::tempdir().unwrap();
        let policy = load_retention_policy(repo.path()).unwrap();
        assert_eq!(policy, RetentionPolicy::default());
        assert!(policy.terminal_events_days >= policy.gate_results_days);
        assert!(policy.terminal_merge_queue_days >= policy.gate_results_days);
        assert!(policy.startup_budget_ms <= 25);
        assert_eq!(policy.closed_worktree_grace_hours, 24);
        assert!(!policy.compact_closed_worktrees);
        assert!(!policy.expire_abandoned_task_leases);
        assert_eq!(
            policy.compact_archive_minimum_retention_ms(),
            15 * 24 * 60 * 60 * 1_000
        );
        assert_eq!(policy.artifact_reclaim_days, 0);
        assert_eq!(policy.artifact_sweep_budget_ms, 5_000);
        assert_eq!(
            policy.artifact_sweep_headroom_bytes,
            16 * 1024 * 1024 * 1024
        );
        assert_eq!(policy.routine_size_budget_ms, 200);
        assert_eq!(policy.size_record_ttl_hours, 24);
        assert_eq!(policy.retained_bytes_budget, 1_073_741_824);
        assert!(policy.artefact_directories.is_empty());
    }

    #[test]
    fn task_lease_expiry_requires_explicit_boolean_opt_in() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".aethyme")).unwrap();
        let config = repo.path().join(BROKER_CONFIG_RELPATH);
        std::fs::write(
            &config,
            "[retention]\nexpire_abandoned_task_leases = true\n",
        )
        .unwrap();
        assert!(
            load_retention_policy(repo.path())
                .unwrap()
                .expire_abandoned_task_leases
        );
        std::fs::write(
            &config,
            "[retention]\nexpire_abandoned_task_leases = \"yes\"\n",
        )
        .unwrap();
        assert!(load_retention_policy(repo.path()).is_err());
    }

    #[test]
    fn partial_policy_preserves_new_field_defaults_across_upgrades() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
        std::fs::write(
            repo.path().join(BROKER_CONFIG_RELPATH),
            "[retention]\ngate_results_days = 14\n",
        )
        .unwrap();

        let policy = load_retention_policy(repo.path()).unwrap();
        assert_eq!(policy.gate_results_days, 14);
        assert_eq!(
            policy.terminal_events_days,
            RetentionPolicy::default().terminal_events_days
        );
        assert_eq!(
            policy.startup_budget_ms,
            RetentionPolicy::default().startup_budget_ms
        );
    }

    #[test]
    fn configured_artifact_directories_are_additive_and_path_scoped() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
        std::fs::write(
            repo.path().join(BROKER_CONFIG_RELPATH),
            "[retention]\nartefact_directories = [\".pnpm-store\", \"cache\"]\n",
        )
        .unwrap();

        let policy = load_retention_policy(repo.path()).unwrap();
        assert_eq!(
            policy.artefact_directories,
            vec![".pnpm-store".to_string(), "cache".to_string()]
        );

        for directory in ["", ".", "..", "nested/cache", "/tmp", "foo\\bar"] {
            let policy = RetentionPolicy {
                artefact_directories: vec![directory.into()],
                ..RetentionPolicy::default()
            };
            assert!(
                matches!(
                    policy.validate(),
                    Err(RetentionConfigError::InvalidValue {
                        field: "artefact_directories",
                        ..
                    })
                ),
                "{directory:?} should not escape one directory component"
            );
        }

        for directory in [
            ".aethyme", ".git", "SRC", "lib", "tests", "docs", "examples",
        ] {
            let policy = RetentionPolicy {
                artefact_directories: vec![directory.into()],
                ..RetentionPolicy::default()
            };
            assert!(
                matches!(
                    policy.validate(),
                    Err(RetentionConfigError::InvalidValue {
                        field: "artefact_directories",
                        ..
                    })
                ),
                "{directory:?} should remain outside the configurable artifact catalog"
            );
        }
    }

    /// The built-in catalog and the protected list describe the same
    /// directories from opposite sides, and nothing else keeps them agreeing.
    /// A built-in artefact that is also protected would make the two contradict
    /// each other; an unrecoverable data root that is not protected is exactly
    /// the loss the fixed catalog was written to prevent.
    #[test]
    fn protected_names_cover_unrecoverable_roots_without_contradicting_the_catalog() {
        for name in ["target", "node_modules", ".venv", "build", "dist"] {
            assert!(
                crate::is_artefact_directory(name),
                "{name} must stay in the built-in artefact catalog"
            );
            assert!(
                is_safe_artefact_directory_name(name),
                "{name} is a built-in artefact and must not also be protected"
            );
        }

        // Ignored, large, and not rebuildable from the repository -- the
        // combination that makes an operator want to list them and makes the
        // removal permanent.
        for name in ["data", "fixtures", "logs", "coverage"] {
            assert!(
                !crate::is_artefact_directory(name),
                "{name} must not be a built-in artefact"
            );
            assert!(
                !is_safe_artefact_directory_name(name),
                "{name} must stay outside the configurable artefact catalog"
            );
        }
    }

    #[test]
    fn retention_field_allowlist_matches_serialized_policy_keys() {
        let serialized = toml::Value::try_from(RetentionPolicy::default()).unwrap();
        let serialized_fields = serialized
            .as_table()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let allowlisted_fields = RETENTION_POLICY_FIELDS
            .iter()
            .copied()
            .collect::<BTreeSet<_>>();

        assert_eq!(
            serialized_fields, allowlisted_fields,
            "retention parsing allowlist must stay in lockstep with RetentionPolicy"
        );
    }

    #[test]
    fn unknown_fields_warn_and_known_values_still_apply() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
        std::fs::write(
            repo.path().join(BROKER_CONFIG_RELPATH),
            "[retention]\nartifact_sweep_budget_ms = 0\nroutine_size_budget_ms = 0\nfuture_sweep_days = 14\n",
        )
        .unwrap();

        let report = load_retention_policy_report(repo.path()).unwrap();
        assert_eq!(report.policy.artifact_sweep_budget_ms, 0);
        assert_eq!(report.policy.routine_size_budget_ms, 0);
        assert_eq!(report.warnings.len(), 1);
        assert_eq!(report.warnings[0].field, "retention.future_sweep_days");
        assert!(
            report.warnings[0]
                .message
                .contains("known retention settings remain active")
        );
        assert_eq!(load_retention_policy(repo.path()).unwrap(), report.policy);
    }

    #[test]
    fn unknown_top_level_fields_use_broker_configuration_warning() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
        std::fs::write(
            repo.path().join(BROKER_CONFIG_RELPATH),
            "future_broker_setting = true\n[retention]\n",
        )
        .unwrap();

        let report = load_retention_policy_report(repo.path()).unwrap();
        assert_eq!(report.warnings.len(), 1);
        assert_eq!(report.warnings[0].field, "broker.future_broker_setting");
        assert!(
            report.warnings[0]
                .message
                .contains("unknown broker configuration field")
        );
        assert!(!report.warnings[0].message.contains("retention schema 0"));
    }

    #[test]
    fn unsupported_schema_is_checked_before_unknown_fields() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
        std::fs::write(
            repo.path().join(BROKER_CONFIG_RELPATH),
            "[retention]\nschema_version = 2\nfuture_sweep_days = 14\n",
        )
        .unwrap();

        assert!(matches!(
            load_retention_policy_report(repo.path()),
            Err(RetentionConfigError::UnsupportedSchema {
                found: 2,
                supported: RETENTION_POLICY_SCHEMA_VERSION,
            })
        ));
    }

    #[test]
    fn invalid_known_values_still_fail_closed() {
        let cases = [
            "[retention]\nterminal_events_days = 0\n",
            "[retention]\nstartup_budget_ms = 5001\n",
            "[retention]\nretained_bytes_budget = 1125899906842625\n",
        ];
        for text in cases {
            let repo = tempfile::tempdir().unwrap();
            std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
            std::fs::write(repo.path().join(BROKER_CONFIG_RELPATH), text).unwrap();
            assert!(load_retention_policy(repo.path()).is_err(), "{text}");
        }
    }

    /// The no-work window validates like the other session windows, is
    /// disabled by zero (its own or the main window's) and never exceeds the
    /// main window.
    #[test]
    fn the_no_work_window_is_validated_disabled_and_clamped() {
        let policy = |no_work: u32, abandoned: u32| RetentionPolicy {
            session_no_work_abandoned_after_hours: no_work,
            session_abandoned_after_hours: abandoned,
            ..RetentionPolicy::default()
        };
        assert_eq!(
            RetentionPolicy::default().session_no_work_abandoned_after_hours,
            4
        );
        assert!(policy(8_760, 72).validate().is_ok());
        assert!(matches!(
            policy(8_761, 72).validate(),
            Err(RetentionConfigError::InvalidValue {
                field: "session_no_work_abandoned_after_hours",
                ..
            })
        ));
        assert_eq!(policy(4, 72).no_work_abandonment_window_ms(), 4 * 3_600_000);
        assert_eq!(policy(0, 72).no_work_abandonment_window_ms(), 0);
        assert_eq!(policy(4, 0).no_work_abandonment_window_ms(), 0);
        assert_eq!(
            policy(100, 72).no_work_abandonment_window_ms(),
            72 * 3_600_000
        );
    }
}
