//! Reviewed first-enrollment publication.
//!
//! Planning is observational: remote Git inspection and proposal generation
//! happen in a disposable clone, never in the operator's checkout.

use std::fmt::Write as FmtWrite;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::repository_upgrade::{
    RepositoryPathOwnership, RepositoryTreeChange, RepositoryUpgradePlan,
};
use crate::terminal_preview::{
    DIFF_PREVIEW_LIMIT_BYTES, bounded_terminal_text_preview, escape_terminal_field,
};

mod command;
#[cfg(all(test, unix))]
mod commit_safety_tests;
mod disposable_tree;
mod enrollment_commit;
mod execution;
mod git_commands;
mod journal_store;
mod journal_types;
mod local_exclude;
mod plan_types;
mod planning;
mod preconditions;
mod publication;
mod render;
pub use command::run;
use disposable_tree::DisposableRemoteTree;
use enrollment_commit::{commit_enrollment, outputs_match};
pub use execution::execute;
use git_commands::{git_output, run_git, run_git_external, sha256};
use journal_store::{acquire_enrollment_lock, maybe_stop_after, read_journal, write_journal};
pub use journal_types::FirstEnrollmentExecution;
use journal_types::{EnrollmentJournal, EnrollmentLock, EnrollmentPhase};
use local_exclude::{ensure_local_runtime_exclude, local_exclude_state};
use plan_types::FirstEnrollmentDigest;
pub use plan_types::{
    EnrollmentLocalRef, EnrollmentPreservationRef, EnrollmentRemoteBase, FirstEnrollmentPlan,
    HookManagerKind, HookManagerState,
};
pub use planning::build_plan;
use planning::build_plan_with_diff;
use preconditions::{activation_state, broker_preconditions, hook_manager_state, paths_overlap};
use publication::{
    create_preservation_refs, ensure_remote_head, legacy_promotion_on_remote,
    verify_enrollment_commit,
};
#[cfg(test)]
use render::bound_change_inventory_output;
use render::{render_change_inventory, render_plan};

const PLAN_SCHEMA_VERSION: u32 = 1;
const CHANGE_INVENTORY_OUTPUT_LIMIT_BYTES: usize = 512 * 1024;
const CHANGE_INVENTORY_TRUNCATION_NOTICE: &str =
    "[rendered preview truncated at a complete line boundary; output byte limit reached]\n";
const RUNTIME_EXCLUDE_BLOCK: &str = "# BEGIN Aethyme first-enrollment runtime\n/.aethyme/\n# END Aethyme first-enrollment runtime\n";

#[cfg(test)]
mod diff_preview_tests {
    use super::{
        CHANGE_INVENTORY_OUTPUT_LIMIT_BYTES, CHANGE_INVENTORY_TRUNCATION_NOTICE,
        EnrollmentLocalRef, EnrollmentRemoteBase, FirstEnrollmentPlan, HookManagerKind,
        HookManagerState, bound_change_inventory_output, bounded_terminal_text_preview,
        escape_terminal_field, render_change_inventory,
    };
    use crate::repository_upgrade::{
        CommandCapability, CompatibilityDecision, CompatibilityExecution, CompatibilitySeverity,
        InvocationSurface, RepositoryCompatibility, RepositoryMode, RepositoryPathOwnership,
        RepositoryTreeAction, RepositoryTreeChange, RepositoryUpgradePlan,
    };

    fn renderer_test_plan(path: &str) -> FirstEnrollmentPlan {
        let change = RepositoryTreeChange {
            path: path.into(),
            action: RepositoryTreeAction::Update,
            before_sha256: Some("a".repeat(64)),
            after_sha256: Some("b".repeat(64)),
            file_mode: Some("100644".into()),
            ownership: RepositoryPathOwnership::AethymeOwned,
            requires_resolution: false,
        };
        let generated_tree = RepositoryUpgradePlan {
            schema_version: 1,
            mode: RepositoryMode::Canonical,
            from_schema: 0,
            to_schema: 1,
            repository_head: "c".repeat(40),
            existing_managed_state_digest: "d".repeat(64),
            compatibility: CompatibilityDecision {
                repository: RepositoryCompatibility::Current,
                repository_schema: Some(1),
                capability: CommandCapability::Upgrade,
                surface: InvocationSurface::UpgradeCommand,
                allowed: true,
                severity: CompatibilitySeverity::Info,
                execution: CompatibilityExecution::Normal,
                reason: "test".into(),
                remediation: None,
            },
            active_sessions: vec![],
            dirty_paths: vec![],
            overlapping_dirty_paths: vec![],
            disjoint_dirty_paths: vec![],
            relevant_leases: vec![],
            shared_policy_or_gate_migration: false,
            warnings: vec![],
            migrations: vec![],
            changes: vec![change.clone()],
            customizations: vec![],
            resolution_choices: vec![],
            planned_paths: vec![path.into()],
            examined_paths: vec![path.into()],
            diff_sha256: "e".repeat(64),
            applied: false,
            safe: true,
            blockers: vec![],
            plan_digest: "f".repeat(64),
            next_action: "test".into(),
        };

        FirstEnrollmentPlan {
            schema_version: 1,
            remote_base: EnrollmentRemoteBase {
                remote: "origin".into(),
                default_branch_ref: "refs/heads/main".into(),
                exact_sha: "c".repeat(40),
            },
            local_default: EnrollmentLocalRef {
                ref_name: "refs/heads/main".into(),
                exact_sha: Some("c".repeat(40)),
            },
            integration: EnrollmentLocalRef {
                ref_name: "refs/heads/aethyme/integration".into(),
                exact_sha: None,
            },
            local_ahead_upstream_commits: 0,
            local_behind_upstream_commits: 0,
            integration_can_rebase_to_upstream: true,
            generated_tree,
            generated_changes: vec![change],
            planned_paths: vec![path.into()],
            dirty_paths: vec![],
            overlapping_dirty_paths: vec![],
            disjoint_dirty_paths: vec![],
            live_session_ids: vec![],
            nonterminal_queue_entry_ids: vec![],
            hook_manager: HookManagerState {
                kind: HookManagerKind::Absent,
                configured_value_sha256: None,
            },
            shared_activation_present: false,
            shared_activation_sha256: None,
            local_exclude_before_sha256: "0".repeat(64),
            local_exclude_after_sha256: "0".repeat(64),
            local_exclude_update_required: false,
            preservation_refs: vec![],
            safe: true,
            blockers: vec![],
            warnings: vec![],
            plan_digest: "f".repeat(64),
            next_action: "test".into(),
        }
    }

    #[test]
    fn bounded_preview_keeps_utf8_complete_lines_and_reports_truncation() {
        let diff = "header\nλ content beyond the limit\nnext\n";
        let (preview, truncated) = bounded_terminal_text_preview(diff, 10);

        assert!(truncated);
        assert_eq!(preview, "header\n");
        assert!(preview.len() <= 10);
        assert!(std::str::from_utf8(preview.as_bytes()).is_ok());
    }

    #[test]
    fn bounded_preview_does_not_split_a_very_long_first_line() {
        let diff = "λ".repeat(32);
        let (preview, truncated) = bounded_terminal_text_preview(&diff, 7);

        assert!(truncated);
        assert!(preview.is_empty());
    }

    #[test]
    fn bounded_preview_keeps_complete_diff_when_within_limit() {
        let diff = "diff --git a/file b/file\n";
        let (preview, truncated) = bounded_terminal_text_preview(diff, diff.len());

        assert!(!truncated);
        assert_eq!(preview, diff);
    }

    #[test]
    fn procfile_preview_escapes_terminal_controls_before_bounding() {
        let diff = "diff --git a/Procfile b/Procfile\n@@ -1 +1 @@\n-echo old\n+printf '\u{1b}[31mowned\u{1b}[0m'\n";
        let (preview, truncated) = bounded_terminal_text_preview(diff, 256);

        assert!(!truncated);
        assert!(preview.contains(r"\u{1b}[31mowned\u{1b}[0m"));
        assert!(preview.contains('\n'));
        assert!(
            !preview
                .chars()
                .any(|character| { character.is_control() && !matches!(character, '\n' | '\t') })
        );
    }

    #[test]
    fn enrollment_renderer_escapes_procfile_and_path_controls() {
        let path = "Procfile\u{1b}\nname";
        let plan = renderer_test_plan(path);
        let diff = "diff --git a/Procfile b/Procfile\n@@ -1 +1 @@\n-echo old\n+printf '\u{1b}[31mowned\u{1b}[0m'\n";
        let rendered = render_change_inventory(&plan, diff);

        assert!(rendered.contains("Configured origin/default ref: origin/refs/heads/main"));
        assert!(rendered.contains(r"Procfile\u{1b}\nname"));
        assert!(rendered.contains(r"\u{1b}[31mowned\u{1b}[0m"));
        assert!(rendered.contains("SHA-256 (raw)"));
        assert!(!rendered.contains("Canonical source:"));
        assert!(!rendered.contains('\u{1b}'));
        assert!(rendered.len() <= CHANGE_INVENTORY_OUTPUT_LIMIT_BYTES);
    }

    #[test]
    fn preview_limit_applies_after_control_escape_expansion() {
        let diff = format!("header\n+{}\nnext\n", "\u{1b}".repeat(24));
        let (preview, truncated) = bounded_terminal_text_preview(&diff, 20);

        assert!(truncated);
        assert_eq!(preview, "header\n");
        assert!(preview.len() <= 20);
    }

    #[test]
    fn single_line_inventory_fields_escape_all_terminal_controls() {
        assert_eq!(
            escape_terminal_field("Procfile\u{1b}\n\tname"),
            r"Procfile\u{1b}\n\tname"
        );
    }

    #[test]
    fn complete_inventory_output_stays_bounded_after_escaping() {
        let rendered = format!(
            "header\n{}\n",
            "\u{1b}".repeat(CHANGE_INVENTORY_OUTPUT_LIMIT_BYTES)
        );
        let output = bound_change_inventory_output(rendered);

        assert!(output.len() <= CHANGE_INVENTORY_OUTPUT_LIMIT_BYTES);
        assert!(output.ends_with(CHANGE_INVENTORY_TRUNCATION_NOTICE));
        assert!(
            !output
                .chars()
                .any(|character| character.is_control() && character != '\n')
        );
    }
}
