//! `broker exec`, `git`, `gh`, `operations`, `blockers` and `unblock`: coordinated operations and their recovery.

use super::*;

mod blockers;
mod coordinated;
mod exec_commands;
mod exec_outcome;
mod exec_receipts;
mod exec_status_request;
mod operation_queries;
mod operation_stats;
mod operation_views;
mod operations_command;

pub(super) use blockers::coordination_wait_summary;
pub(super) use blockers::render_blockers;
pub(super) use blockers::run_blockers;
pub(super) use blockers::run_unblock;
pub(super) use coordinated::run_git_gh;
#[cfg(test)]
use exec_commands::exec_timeout_from_seconds;
pub(super) use exec_commands::run_commit;
pub(super) use exec_commands::run_exec;
#[cfg(test)]
use exec_outcome::ExecOutcome;
use exec_outcome::changed_paths_remaining;
use exec_outcome::exec_outcome;
use exec_outcome::exec_ownership_next_actions;
use exec_outcome::wrapped_command_exit_code;
pub(super) use exec_receipts::run_exec_status;
pub(super) use exec_status_request::ExecStatusRequest;
pub(super) use exec_status_request::validated_exec_status_request;
use operation_queries::OperationIdentifier;
pub(super) use operation_queries::operation_history_query;
pub(super) use operation_queries::operations_reconcile_error;
pub(super) use operation_queries::parse_operation_effect;
use operation_queries::parse_operation_identifier;
pub(super) use operation_stats::render_operation_stats;
pub(super) use operation_views::render_coordinated_operation;
use operation_views::render_host_operation_show;
pub(super) use operation_views::render_operation_show;
pub(super) use operations_command::run_operations;

#[cfg(test)]
mod exec_report_tests {
    use super::*;

    fn completed_report() -> crate::GuardedExecReport {
        crate::GuardedExecReport {
            session_id: 1,
            command: vec!["test".into()],
            exit_code: Some(0),
            command_success: true,
            phase_timings_ms: std::collections::BTreeMap::from([
                ("precheck".into(), 2),
                ("command_and_supervision".into(), 3),
                ("postcheck".into(), 4),
            ]),
            command_timed_out: false,
            ownership_ok: true,
            conflicting_leases: Vec::new(),
            warned_leases: Vec::new(),
            before_dirty_paths: Vec::new(),
            after_dirty_paths: Vec::new(),
            newly_dirty_paths: vec!["src/changed.rs".into()],
            new_untracked_paths: vec!["notes.txt".into(), "src/changed.rs".into()],
            modified_preexisting_dirty_paths: Vec::new(),
            touched_paths: vec!["src/changed.rs".into()],
            outside_lease_paths: Vec::new(),
            foreign_paths: Vec::new(),
            ok: true,
        }
    }

    #[test]
    fn exec_report_serializes_phase_timings_without_command_details_in_them() {
        let report = completed_report();
        let value = serde_json::to_value(&report).unwrap();
        assert_eq!(value["phase_timings_ms"]["precheck"], 2);
        assert_eq!(value["phase_timings_ms"]["command_and_supervision"], 3);
        assert_eq!(value["phase_timings_ms"]["postcheck"], 4);
        assert_eq!(value["phase_timings_ms"].as_object().unwrap().len(), 3);
    }

    #[test]
    fn remaining_changed_paths_include_untracked_and_tracked_edits_once() {
        let report = completed_report();
        assert_eq!(
            changed_paths_remaining(&report),
            vec!["notes.txt".to_string(), "src/changed.rs".to_string()]
        );
    }

    #[test]
    fn outcomes_use_the_actual_audit_independently_of_dirty_paths_and_child_status() {
        let mut report = completed_report();
        assert_eq!(exec_outcome(&report), ExecOutcome::Passed);
        let ordinary_serialized_report = serde_json::to_value(&report).unwrap();
        assert_eq!(
            ordinary_serialized_report.get("command_timed_out"),
            Some(&serde_json::Value::Bool(false))
        );
        report.command_success = false;
        report.exit_code = Some(7);
        report
            .modified_preexisting_dirty_paths
            .push("claimed.txt".into());
        assert_eq!(exec_outcome(&report), ExecOutcome::CommandFailed);
        report.ownership_ok = false;
        assert_eq!(
            exec_outcome(&report),
            ExecOutcome::CommandAndOwnershipFailed
        );
        report.command_success = true;
        assert_eq!(exec_outcome(&report), ExecOutcome::OwnershipFailed);
        report.command_success = false;
        report.exit_code = None;
        report.command_timed_out = true;
        assert_eq!(
            exec_outcome(&report),
            ExecOutcome::TimedOutAndOwnershipFailed
        );
        report.ownership_ok = true;
        assert_eq!(exec_outcome(&report), ExecOutcome::TimedOut);
        assert_eq!(
            serde_json::to_value(exec_outcome(&report)).unwrap(),
            serde_json::json!("timed_out")
        );
        let serialized_report = serde_json::to_value(&report).unwrap();
        assert_eq!(
            serialized_report.get("command_timed_out"),
            Some(&serde_json::Value::Bool(true))
        );
    }

    #[test]
    fn exec_timeout_override_has_a_closed_seconds_range() {
        assert_eq!(exec_timeout_from_seconds(None).unwrap(), None);
        assert_eq!(
            exec_timeout_from_seconds(Some(1)).unwrap(),
            Some(std::time::Duration::from_secs(1))
        );
        assert_eq!(
            exec_timeout_from_seconds(Some(86_400)).unwrap(),
            Some(std::time::Duration::from_secs(86_400))
        );
        assert!(matches!(
            exec_timeout_from_seconds(Some(0)),
            Err(UsageError::Message(message)) if message.contains("1 and 86400")
        ));
        assert!(matches!(
            exec_timeout_from_seconds(Some(86_401)),
            Err(UsageError::Message(message)) if message.contains("1 and 86400")
        ));
    }

    #[test]
    fn recovery_guidance_quotes_paths_and_preserves_foreign_changes() {
        let mut report = completed_report();
        report.outside_lease_paths =
            vec!["a'b.txt".into(), "--generated".into(), "foreign.txt".into()];
        report.foreign_paths = vec!["foreign.txt".into()];
        let actions = exec_ownership_next_actions(&report);
        assert_eq!(actions.len(), 3);
        assert_eq!(
            actions[0],
            format!(
                "aethyme broker advanced leases claim {} --session 1",
                crate::broker::shell_quote("a'b.txt"),
            )
        );
        assert!(!actions[1].contains("leases claim"));
        assert!(actions[1].contains("--generated"));
        assert!(!actions[2].contains("leases claim"));
        assert!(actions[2].contains("foreign.txt"));
        assert!(actions[2].contains("Preserve"));
    }

    #[test]
    fn foreign_directory_owners_receive_coordination_instead_of_claims() {
        let mut report = completed_report();
        report.outside_lease_paths = vec![
            "generated/new.txt".into(),
            "generated-sibling.txt".into(),
            "foreign/edited.txt".into(),
        ];
        report.foreign_paths = vec!["foreign/".into()];
        let actions = exec_ownership_next_actions(&report);
        assert_eq!(actions.len(), 3);
        assert_eq!(
            actions
                .iter()
                .filter(|action| action.contains("leases claim"))
                .count(),
            2
        );
        assert!(actions[0].contains("generated/new.txt"));
        assert!(actions[1].contains("generated-sibling.txt"));
        assert!(!actions[2].contains("leases claim"));
        assert!(actions[2].contains("foreign/"));
    }
}
