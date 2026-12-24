//! Embedded, versioned migrations for repository deployment artifacts.
//!
//! The binary update and repository update are deliberately separate. A
//! package manager has no trustworthy repository scope; the first broker use
//! in an enrolled repository refuses an old schema and points here instead.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use crate::terminal_preview::{DIFF_PREVIEW_LIMIT_BYTES, bounded_terminal_text_preview};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod apply;
mod apply_execution;
mod change_types;
mod command;
mod compatibility;
mod compatibility_types;
mod customizations;
mod deployment_verification;
mod detection;
mod durable_files;
mod file_identity;
mod file_modes;
mod gates_policy;
mod git_commands;
mod journal_types;
mod journal_validation;
mod journal_writing;
mod marker_reading;
mod markers;
mod migration_outputs;
#[cfg(all(test, unix))]
mod migration_safety_tests;
mod plan_building;
mod plan_entry;
mod plan_types;
mod policy_classification;
mod policy_migration;
mod preconditions;
mod proposed_repository;
mod recovery;
mod recovery_entries;
mod refusal_messages;
mod remediation;
mod remediation_types;
mod replacement_files;
mod state_paths;
mod transaction;
mod transaction_entries;
#[cfg(all(test, unix))]
mod transaction_safety_tests;
mod tree_changes;
mod tree_paths;
mod upgrade_lock;
mod usage;
mod worktree_safety;
pub use apply::apply_initial_enrollment;
use apply::refuse_unjournaled_in_progress_marker;
use apply_execution::{
    apply_with_resolution_file, apply_with_resolution_file_excluding_session, migrate_canonical,
    migrate_local,
};
use change_types::RepositoryResolutionFile;
pub use change_types::{
    RepositoryCustomization, RepositoryCustomizationClassification, RepositoryPathOwnership,
    RepositoryResolution, RepositoryResolutionChoice, RepositoryTreeAction, RepositoryTreeChange,
};
#[cfg(test)]
use command::render_migration_diff_preview;
pub use command::run;
pub use compatibility::compatibility_decision;
#[cfg(test)]
use compatibility::decide_compatibility;
pub use compatibility_types::{
    CommandCapability, CompatibilityContext, CompatibilityDecision, CompatibilityExecution,
    CompatibilitySeverity, InvocationSurface, RepositoryCompatibility,
};
#[cfg(test)]
use customizations::classify_gates;
use customizations::{assess_customizations, resolved_choice};
pub use deployment_verification::verify_current_marker;
use deployment_verification::verify_deployment;
use detection::{
    detect_local_only_enrollment, detect_mode, managed_paths, render_experience_status,
};
use durable_files::{
    atomic_write_durable, remove_file_durable, sync_parent, write_new_file_durable,
};
use file_identity::{path_bytes, regular_file_mode};
use file_modes::set_file_mode;
use gates_policy::{migrate_gates_text, yaml_config_blockers, yaml_gates_path};
use git_commands::{git, git_bytes, git_root, sha256};
pub(crate) use journal_types::{ProposedOutput, RepositoryTransactionPlan};
use journal_types::{UpgradeBackup, UpgradeRollbackEntry, UpgradeRollbackJournal};
use journal_validation::{
    LEGACY_READINESS_RECOVERY_COMMAND, READINESS_RECOVERY_COMMAND, read_rollback_journal,
};
use journal_writing::{
    backup_path, build_rollback_journal, sibling_transaction_path, write_rollback_journal,
};
use marker_reading::{
    classify_marker, marker_is_current, marker_upgrade_is_in_progress, read_marker,
};
use markers::write_pending_marker;
pub use markers::{RepositoryMarker, RepositoryMode, write_current_marker};
use migration_outputs::{collect_proposed_outputs, render_migration_diff};
use plan_building::build_plan;
pub use plan_entry::*;
pub(crate) use plan_types::BuiltUpgradePlan;
use plan_types::{PlanDigest, RepositoryPlanIntent};
pub use plan_types::{
    RepositoryUpgradePlan, RepositoryUpgradeRecovery, UpgradeActiveSessionPrecondition,
    UpgradeRelevantLease,
};
use policy_classification::{classify_policy, load_resolution_file, marked_policy};
use policy_migration::apply_customization_migrations;
#[cfg(test)]
use policy_migration::migrate_gates_file;
use preconditions::{active_session_preconditions, dirty_paths, paths_overlap, relevant_leases};
use proposed_repository::{ProposedRepository, TreeEntry};
pub(crate) use recovery::{recover, recover_readiness_remediation};
use recovery_entries::{
    restore_transaction_entry, verify_before_entry, verify_recovery_state_is_known,
};
pub(crate) use remediation::{apply_readiness_remediation, build_readiness_remediation_plan};
pub(crate) use remediation_types::BuiltReadinessRemediationPlan;
pub use remediation_types::{
    ReadinessRemediationAction, ReadinessRemediationActionKind, ReadinessRemediationPlan,
    ReadinessRemediationTreeChange,
};
use replacement_files::{atomic_write, validate_relative_journal_path};
use state_paths::{
    ensure_private_directory, journal_path, set_private_file_mode, validate_plan_digest,
};
use transaction::crash_if_requested;
pub(crate) use transaction::execute_repository_transaction;
use transaction_entries::{
    apply_transaction_entry, cleanup_transaction_artifacts, prepare_replacement_files,
    verify_after_entry,
};
use tree_changes::{classify_tree_changes, snapshot_entry};
use tree_paths::{committed_paths, proposed_changed_paths, snapshot_paths};
use upgrade_lock::{acquire_upgrade_lock, upgrade_state_dir};
use usage::print_usage;
use worktree_safety::{ensure_apply_worktree_safe, managed_path_blocker, repository_state_digest};

pub const REPOSITORY_SCHEMA_VERSION: u32 = aethyme_broker::REPOSITORY_SCHEMA_VERSION;
pub const CANONICAL_MARKER_PATH: &str = aethyme_broker::CANONICAL_REPOSITORY_MARKER_PATH;
pub const LOCAL_MARKER_PATH: &str = aethyme_broker::LOCAL_REPOSITORY_MARKER_PATH;
const PLAN_SCHEMA_VERSION: u32 = 5;
const RESOLUTION_SCHEMA_VERSION: u32 = 1;
const GATES_SCHEMA_VERSION: i64 = 1;
const MIGRATION_ID: &str = "repository-deployment-v1";
const MIGRATION_IN_PROGRESS: &str = "repository-deployment-v1:in-progress";
const TRANSACTION_SCHEMA_VERSION: u32 = 1;
const JOURNAL_MAX_BYTES: usize = 64 * 1024 * 1024;
#[cfg(debug_assertions)]
const CRASH_EXIT_CODE: i32 = 86;
const READINESS_REMEDIATION_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy)]
struct EmbeddedMigration {
    id: &'static str,
    from_schema: u32,
    to_schema: u32,
    /// Commands owned by a session pinned to `from_schema` may keep running
    /// while this migration is pending. This is an explicit executable-code
    /// promise, not an inference from the migration being additive.
    backward_executable: bool,
}

const EMBEDDED_MIGRATIONS: &[EmbeddedMigration] = &[EmbeddedMigration {
    id: MIGRATION_ID,
    from_schema: 0,
    to_schema: 1,
    backward_executable: true,
}];

#[cfg(test)]
mod migration_diff_preview_tests {
    use super::render_migration_diff_preview;
    use sha2::{Digest, Sha256};

    #[test]
    fn migration_preview_escapes_terminal_controls_and_keeps_raw_digest() {
        let diff = "diff --git a/Procfile b/Procfile\n+printf '\u{1b}[31mowned\u{1b}[0m'\n";
        let raw_digest = format!("{:x}", Sha256::digest(diff.as_bytes()));

        let rendered = render_migration_diff_preview(diff, &raw_digest, 1024);

        assert!(!rendered.contains('\u{1b}'));
        assert!(rendered.contains(r"\u{1b}[31mowned\u{1b}[0m"));
        assert!(rendered.contains(&format!("SHA-256 (raw) {raw_digest}")));
        let escaped_diff = diff.replace('\u{1b}', r"\u{1b}");
        assert!(rendered.contains(&format!(
            "{} escaped bytes shown from {} raw bytes",
            escaped_diff.len(),
            diff.len()
        )));
    }

    #[test]
    fn migration_preview_caps_after_control_escaping() {
        let diff = format!("header\n+{}\nlast\n", "\u{1b}".repeat(32));
        let raw_digest = format!("{:x}", Sha256::digest(diff.as_bytes()));

        let rendered = render_migration_diff_preview(&diff, &raw_digest, 32);
        let preview = rendered
            .split_once("Migration diff:\n")
            .expect("renderer emits a diff section")
            .1
            .split("[terminal-safe diff preview truncated")
            .next()
            .expect("preview precedes truncation notice");

        assert!(preview.len() <= 32);
        assert!(rendered.contains("[terminal-safe diff preview truncated"));
        assert!(rendered.contains(&format!(
            "{} escaped bytes shown from {} raw bytes",
            preview.len(),
            diff.len()
        )));
        assert!(!rendered.contains('\u{1b}'));
    }
}

#[cfg(test)]
mod compatibility_tests {
    use std::process::Command;

    use super::{
        CommandCapability, CompatibilityContext, CompatibilityExecution, CompatibilitySeverity,
        InvocationSurface, MIGRATION_ID, MIGRATION_IN_PROGRESS, REPOSITORY_SCHEMA_VERSION,
        RepositoryCompatibility, RepositoryMarker, acquire_upgrade_lock, classify_marker,
        decide_compatibility, initial_enrollment_plan,
    };

    #[test]
    fn first_enrollment_is_planned_from_schema_zero_without_writing() {
        let temporary = tempfile::tempdir().unwrap();
        let repo = temporary.path().join("repo");
        let init = Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .arg(&repo)
            .status()
            .unwrap();
        assert!(init.success());
        std::fs::write(repo.join("README.md"), "fixture\n").unwrap();
        for args in [
            vec!["add", "README.md"],
            vec![
                "-c",
                "user.name=Aethyme Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "initial",
            ],
        ] {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&repo)
                    .status()
                    .unwrap()
                    .success()
            );
        }

        let before = Command::new("git")
            .args(["status", "--short"])
            .current_dir(&repo)
            .output()
            .unwrap();
        let plan = initial_enrollment_plan(&repo, None).unwrap();
        assert_eq!(plan.from_schema, 0);
        assert!(plan.safe, "{:?}", plan.blockers);
        assert!(plan.planned_paths.iter().any(|path| path == "AGENTS.md"));
        assert!(
            plan.planned_paths
                .iter()
                .any(|path| path == ".aethyme/repository.json")
        );
        let after = Command::new("git")
            .args(["status", "--short"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert_eq!(before.stdout, after.stdout);
    }

    #[cfg(unix)]
    #[test]
    fn repository_upgrade_lock_is_exclusive_and_reusable() {
        let temp = tempfile::tempdir().unwrap();
        let initialized = std::process::Command::new("git")
            .args(["init", "-b", "main"])
            .arg(temp.path())
            .output()
            .unwrap();
        assert!(initialized.status.success());

        let first = acquire_upgrade_lock(temp.path()).unwrap();
        let second = acquire_upgrade_lock(temp.path());
        assert!(
            matches!(second, Err(error) if error.contains("exclusive upgrade lock")),
            "a second upgrade unexpectedly acquired the repository lock"
        );
        drop(first);
        assert!(acquire_upgrade_lock(temp.path()).is_ok());
    }

    fn schema(repository: RepositoryCompatibility) -> Option<u32> {
        match repository {
            RepositoryCompatibility::Current => Some(REPOSITORY_SCHEMA_VERSION),
            RepositoryCompatibility::UpgradeRequired
            | RepositoryCompatibility::UpgradeInProgress => Some(0),
            RepositoryCompatibility::NewerThanBinary => Some(REPOSITORY_SCHEMA_VERSION + 1),
            RepositoryCompatibility::Invalid => None,
        }
    }

    #[test]
    fn marker_classification_covers_every_non_invalid_repository_state() {
        let current = RepositoryMarker {
            schema_version: REPOSITORY_SCHEMA_VERSION,
            applied_migrations: vec![MIGRATION_ID.into()],
        };
        let newer = RepositoryMarker {
            schema_version: REPOSITORY_SCHEMA_VERSION + 1,
            applied_migrations: vec![MIGRATION_ID.into()],
        };
        let in_progress = RepositoryMarker {
            schema_version: 0,
            applied_migrations: vec![MIGRATION_IN_PROGRESS.into()],
        };
        let incomplete = RepositoryMarker {
            schema_version: REPOSITORY_SCHEMA_VERSION,
            applied_migrations: Vec::new(),
        };

        assert_eq!(
            classify_marker(Some(&current)),
            RepositoryCompatibility::Current
        );
        assert_eq!(
            classify_marker(Some(&newer)),
            RepositoryCompatibility::NewerThanBinary
        );
        assert_eq!(
            classify_marker(Some(&in_progress)),
            RepositoryCompatibility::UpgradeInProgress
        );
        assert_eq!(
            classify_marker(Some(&incomplete)),
            RepositoryCompatibility::UpgradeRequired
        );
        assert_eq!(
            classify_marker(None),
            RepositoryCompatibility::UpgradeRequired
        );
    }

    #[test]
    fn command_lanes_preserve_diagnostics_and_recovery_without_new_mutations() {
        let repository_states = [
            RepositoryCompatibility::Current,
            RepositoryCompatibility::UpgradeRequired,
            RepositoryCompatibility::NewerThanBinary,
            RepositoryCompatibility::Invalid,
            RepositoryCompatibility::UpgradeInProgress,
        ];
        let capabilities = [
            CommandCapability::DiagnosticRead,
            CommandCapability::RecoveryWrite,
            CommandCapability::SessionContinuation,
            CommandCapability::ManagedPreCommit,
            CommandCapability::NewSession,
            CommandCapability::SharedMutation,
            CommandCapability::Upgrade,
        ];

        for repository in repository_states {
            for capability in capabilities {
                let decision = decide_compatibility(
                    repository,
                    schema(repository),
                    capability,
                    CompatibilityContext::default(),
                    "reason".into(),
                    Some("remediation".into()),
                );
                let expected = match repository {
                    RepositoryCompatibility::Current => true,
                    RepositoryCompatibility::UpgradeRequired
                    | RepositoryCompatibility::UpgradeInProgress => matches!(
                        capability,
                        CommandCapability::DiagnosticRead
                            | CommandCapability::RecoveryWrite
                            | CommandCapability::Upgrade
                    ),
                    RepositoryCompatibility::NewerThanBinary | RepositoryCompatibility::Invalid => {
                        matches!(
                            capability,
                            CommandCapability::DiagnosticRead | CommandCapability::Upgrade
                        )
                    }
                };
                assert_eq!(
                    decision.allowed, expected,
                    "unexpected decision for {repository:?} and {capability:?}"
                );
                assert_eq!(decision.repository, repository);
                assert_eq!(decision.capability, capability);
                assert_eq!(decision.refusal_message().is_none(), decision.allowed);
                assert_eq!(
                    decision.execution,
                    if expected
                        && repository != RepositoryCompatibility::Current
                        && capability == CommandCapability::DiagnosticRead
                    {
                        CompatibilityExecution::ReadOnlySnapshot
                    } else {
                        CompatibilityExecution::Normal
                    }
                );
            }
        }
    }

    #[test]
    fn only_a_matching_pinned_contract_can_continue_a_backward_executable_migration() {
        let legacy = aethyme_broker::RepositoryContract {
            repository_schema: None,
            deployment_state_digest: "a".repeat(64),
            aethyme_version: "0.1.0".into(),
            gate_definition_digest: None,
            backfilled: true,
        };
        let current = aethyme_broker::RepositoryContract {
            repository_schema: Some(REPOSITORY_SCHEMA_VERSION),
            ..legacy.clone()
        };
        for capability in [
            CommandCapability::SessionContinuation,
            CommandCapability::ManagedPreCommit,
        ] {
            for (contract, expected) in [
                (Some(&legacy), true),
                (Some(&current), false),
                (None, false),
            ] {
                let decision = decide_compatibility(
                    RepositoryCompatibility::UpgradeRequired,
                    Some(0),
                    capability,
                    CompatibilityContext {
                        session_contract: contract,
                        ..CompatibilityContext::default()
                    },
                    "reason".into(),
                    Some("remediation".into()),
                );
                assert_eq!(decision.allowed, expected);
            }
        }
    }

    #[test]
    fn managed_pre_commit_refusal_preserves_dirty_work_context() {
        let decision = decide_compatibility(
            RepositoryCompatibility::UpgradeRequired,
            Some(0),
            CommandCapability::ManagedPreCommit,
            CompatibilityContext::default(),
            "reason".into(),
            Some("remediation".into()),
        );
        assert_eq!(
            decision.managed_pre_commit_refusal_message().as_deref(),
            Some(
                "git commit refused by Aethyme pre-commit:\n\
                 repository deployment schema 0 must be upgraded to schema 1.\n\
                 Your changes remain in the worktree."
            )
        );
    }

    #[test]
    fn refusal_text_names_the_invoking_surface_and_legal_recovery_lane() {
        for (surface, prefix) in [
            (InvocationSurface::BrokerCommand, "broker command refused"),
            (
                InvocationSurface::CoordinatedOperation,
                "coordinated operation refused",
            ),
        ] {
            let decision = decide_compatibility(
                RepositoryCompatibility::UpgradeRequired,
                Some(0),
                CommandCapability::SharedMutation,
                CompatibilityContext {
                    surface,
                    ..CompatibilityContext::default()
                },
                "repository deployment requires an embedded upgrade".into(),
                None,
            );
            let refusal = decision.refusal_message().unwrap();
            assert!(refusal.starts_with(prefix), "{refusal}");
            assert!(refusal.contains("managed pre-commit lane"), "{refusal}");
            assert!(
                refusal.contains("broker finish --session <id>"),
                "{refusal}"
            );
            assert!(!refusal.contains("stash"), "{refusal}");
        }
    }

    #[test]
    fn severity_describes_repository_state_independently_of_allowance() {
        let cases = [
            (
                RepositoryCompatibility::Current,
                CompatibilitySeverity::Info,
            ),
            (
                RepositoryCompatibility::UpgradeRequired,
                CompatibilitySeverity::Warning,
            ),
            (
                RepositoryCompatibility::UpgradeInProgress,
                CompatibilitySeverity::Warning,
            ),
            (
                RepositoryCompatibility::NewerThanBinary,
                CompatibilitySeverity::Error,
            ),
            (
                RepositoryCompatibility::Invalid,
                CompatibilitySeverity::Error,
            ),
        ];
        for (repository, severity) in cases {
            let decision = decide_compatibility(
                repository,
                schema(repository),
                CommandCapability::Upgrade,
                CompatibilityContext::default(),
                "reason".into(),
                None,
            );
            assert!(decision.allowed);
            assert_eq!(decision.severity, severity);
        }
    }
}

#[cfg(test)]
mod proposed_tree_tests {
    use super::*;

    fn entry(digest: &str, mode: &str) -> Option<TreeEntry> {
        Some(TreeEntry {
            sha256: digest.into(),
            file_mode: mode.into(),
        })
    }

    #[test]
    fn change_classification_covers_every_action_and_resolution_boundary() {
        let paths = vec![
            ".aethyme/config.toml".to_string(),
            "create".to_string(),
            "delete".to_string(),
            "unchanged".to_string(),
        ];
        let before = BTreeMap::from([
            (".aethyme/config.toml".into(), entry("old", "100644")),
            ("create".into(), None),
            ("delete".into(), entry("old", "100755")),
            ("unchanged".into(), entry("same", "100644")),
        ]);
        let after = BTreeMap::from([
            (".aethyme/config.toml".into(), entry("new", "100644")),
            ("create".into(), entry("new", "100644")),
            ("delete".into(), None),
            ("unchanged".into(), entry("same", "100644")),
        ]);

        let changes = classify_tree_changes(
            RepositoryMode::Canonical,
            &paths,
            &before,
            &after,
            &BTreeSet::new(),
        );
        assert_eq!(
            changes
                .iter()
                .map(|change| change.action)
                .collect::<Vec<_>>(),
            vec![
                RepositoryTreeAction::Update,
                RepositoryTreeAction::Create,
                RepositoryTreeAction::Delete,
                RepositoryTreeAction::Unchanged,
            ]
        );
        assert!(changes[0].requires_resolution);
        assert_eq!(
            changes[0].ownership,
            RepositoryPathOwnership::RepositoryOwned
        );
        assert_eq!(changes[2].file_mode.as_deref(), Some("100755"));
        assert!(!changes[3].requires_resolution);
    }
}

#[cfg(test)]
mod yaml_config_tests {
    use super::{
        RepositoryCustomization, RepositoryCustomizationClassification, RepositoryMode,
        assess_customizations, classify_gates, migrate_gates_file, yaml_config_blockers,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    fn repo_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".aethyme")).unwrap();
        for (name, text) in files {
            std::fs::write(repo.path().join(".aethyme").join(name), text).unwrap();
        }
        repo
    }

    #[test]
    fn a_yaml_gates_migration_prints_the_patch_and_never_rewrites_the_file() {
        let original = "# operator comment\ngate:\n  - name: test\n    command: cargo test\n";
        let repo = repo_with(&[("gates.yaml", original)]);
        let blockers = yaml_config_blockers(repo.path());
        assert_eq!(blockers.len(), 1, "{blockers:?}");
        assert!(
            blockers[0].starts_with("manual_yaml_edit_required: .aethyme/gates.yaml"),
            "{}",
            blockers[0]
        );
        assert!(blockers[0].contains("+schema: 1"), "{}", blockers[0]);

        // Whatever apply would do, the YAML file is untouched and no TOML
        // twin is drafted beside it.
        let classification = classify_gates(repo.path()).unwrap();
        migrate_gates_file(repo.path(), classification, None).unwrap();
        migrate_gates_file(
            repo.path(),
            RepositoryCustomizationClassification::Missing,
            None,
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path().join(".aethyme/gates.yaml")).unwrap(),
            original
        );
        assert!(!repo.path().join(".aethyme/gates.toml").exists());
    }

    #[test]
    fn current_yaml_gates_need_no_edit_and_twins_block() {
        let repo = repo_with(&[(
            "gates.yml",
            "schema: 1\ngate:\n  - name: test\n    command: cargo test\n",
        )]);
        assert!(yaml_config_blockers(repo.path()).is_empty());
        std::fs::write(repo.path().join(".aethyme/gates.toml"), "schema = 1\n").unwrap();
        let blockers = yaml_config_blockers(repo.path());
        assert!(
            blockers[0].contains("gates.toml") && blockers[0].contains("gates.yml"),
            "{blockers:?}"
        );
    }

    fn write_policy_files(repo: &Path, agents: &str) {
        std::fs::write(repo.join("AGENTS.md"), agents).unwrap();
        std::fs::write(repo.join("CLAUDE.md"), agents).unwrap();
    }

    fn assess(repo: &Path, migration_pending: bool) -> (Vec<RepositoryCustomization>, Vec<String>) {
        let (customizations, _, blockers) = assess_customizations(
            repo,
            RepositoryMode::Canonical,
            &BTreeMap::new(),
            &BTreeSet::new(),
            migration_pending,
        )
        .unwrap();
        (customizations, blockers)
    }

    fn policy_blockers(blockers: &[String]) -> Vec<&String> {
        blockers
            .iter()
            .filter(|blocker| blocker.contains("AGENTS.md") || blocker.contains("CLAUDE.md"))
            .collect()
    }

    fn classification_of(
        customizations: &[RepositoryCustomization],
        path: &str,
    ) -> RepositoryCustomizationClassification {
        customizations
            .iter()
            .find(|item| item.path == path)
            .unwrap()
            .classification
    }

    #[test]
    fn a_deployed_repository_with_overrides_has_no_blocker_even_when_stale() {
        let repo = repo_with(&[("gates.toml", "schema = 1\n")]);
        std::fs::create_dir_all(repo.path().join(".aethyme/overrides")).unwrap();
        std::fs::write(
            repo.path().join(".aethyme/overrides/agents.json"),
            "{\"repo_summary\": \"first\"}",
        )
        .unwrap();
        let rendered = aethyme_enhance::agents::render_agents_document(Some(repo.path())).unwrap();
        write_policy_files(repo.path(), &rendered);
        let (_, blockers) = assess(repo.path(), true);
        assert!(policy_blockers(&blockers).is_empty(), "{blockers:?}");

        // The overrides move on and the stamp predates this release: the file
        // is stale, but its body still hashes to its receipt, so Aethyme
        // wrote it and it is not customized.
        std::fs::write(
            repo.path().join(".aethyme/overrides/agents.json"),
            "{\"repo_summary\": \"second\"}",
        )
        .unwrap();
        let stale = rendered.replacen("version=", "version=0.0.1-", 1);
        write_policy_files(repo.path(), &stale);
        let (customizations, blockers) = assess(repo.path(), true);
        assert!(policy_blockers(&blockers).is_empty(), "{blockers:?}");
        assert_eq!(
            classification_of(&customizations, "AGENTS.md"),
            RepositoryCustomizationClassification::KnownGenerated
        );
    }

    #[test]
    fn repository_owned_gates_at_the_current_schema_have_no_blocker() {
        let repo = repo_with(&[(
            "gates.toml",
            "schema = 1\n# repository-owned\n[[gate]]\nname = \"test\"\ncommand = \"cargo test\"\n",
        )]);
        let rendered = aethyme_enhance::agents::render_agents_document(Some(repo.path())).unwrap();
        write_policy_files(repo.path(), &rendered);
        let (customizations, blockers) = assess(repo.path(), true);
        assert!(blockers.is_empty(), "{blockers:?}");
        assert_eq!(
            classification_of(&customizations, ".aethyme/gates.toml"),
            RepositoryCustomizationClassification::KnownGenerated
        );
        // A legacy (unversioned) hand-written file is a real schema change
        // and stays customized.
        std::fs::write(
            repo.path().join(".aethyme/gates.toml"),
            "[[gate]]\nname = \"test\"\ncommand = \"cargo test\"\n",
        )
        .unwrap();
        let (customizations, _) = assess(repo.path(), true);
        assert_eq!(
            classification_of(&customizations, ".aethyme/gates.toml"),
            RepositoryCustomizationClassification::Customized
        );
    }

    #[test]
    fn a_hand_edited_agents_body_still_blocks_a_pending_migration() {
        let repo = repo_with(&[("gates.toml", "schema = 1\n")]);
        let rendered = aethyme_enhance::agents::render_agents_document(Some(repo.path())).unwrap();
        let edited = rendered.replacen("Agent Instructions", "Agent Instructions (mine)", 1);
        assert_ne!(edited, rendered);
        write_policy_files(repo.path(), &edited);
        let (customizations, blockers) = assess(repo.path(), true);
        assert_eq!(
            classification_of(&customizations, "AGENTS.md"),
            RepositoryCustomizationClassification::Customized
        );
        assert!(
            blockers
                .iter()
                .any(|blocker| blocker.contains("AGENTS.md requires an explicit")),
            "{blockers:?}"
        );
    }

    #[test]
    fn a_hand_edited_agents_body_does_not_block_when_no_migration_is_pending() {
        let repo = repo_with(&[("gates.toml", "schema = 1\n")]);
        let rendered = aethyme_enhance::agents::render_agents_document(Some(repo.path())).unwrap();
        write_policy_files(
            repo.path(),
            &rendered.replacen("Agent Instructions", "Agent Instructions (mine)", 1),
        );
        let (customizations, blockers) = assess(repo.path(), false);
        assert_eq!(
            classification_of(&customizations, "AGENTS.md"),
            RepositoryCustomizationClassification::Customized
        );
        assert!(blockers.is_empty(), "{blockers:?}");
    }
}
