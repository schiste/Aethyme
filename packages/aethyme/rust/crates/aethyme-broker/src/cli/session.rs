//! `broker advanced worktree-root`, `start`, `start-agent`, `adopt`, `prepare`, `agents`, `handoff`, `finish`, `close`, `cleanup` and `worktrees`: a session's life cycle.

use super::*;

mod action_output;
mod adopt_command;
mod agent_commands;
mod agent_identity;
mod auto_reuse;
mod cleanup_audit;
mod cleanup_command;
mod cleanup_resolve;
mod closing_reports;
mod declared_scopes;
mod finish_command;
mod guidance;
mod main_checkout_guard;
mod session_commands;
mod start_command;
mod start_report;
mod task_commands;
mod worktree_report;
mod worktree_root;

use action_output::SessionScopeOutput;
use action_output::render_duplicate_work;
use action_output::render_tab_rename;
use action_output::session_action_json;
pub(super) use adopt_command::run_adopt_with;
pub(super) use agent_commands::run_agents;
pub(super) use agent_commands::run_owners;
pub(super) use agent_commands::run_start_agent;
pub(super) use agent_identity::session_agent_identity;
pub(super) use agent_identity::session_context;
pub(super) use agent_identity::session_context_value;
pub(super) use auto_reuse::AutoReuse;
use auto_reuse::plan_start_reuse;
use auto_reuse::reuse_suggestion_json;
use cleanup_audit::run_cleanup_audit;
use cleanup_audit::run_cleanup_jj_workspaces;
pub(super) use cleanup_command::run_cleanup;
use cleanup_resolve::run_cleanup_resolve;
pub(super) use closing_reports::render_cleanup_sweep_report;
pub(super) use closing_reports::render_finish_report;
pub(super) use closing_reports::render_handoff_report;
pub(super) use closing_reports::resolve_handoff_worktree;
use declared_scopes::capture_declared_scopes;
#[cfg(test)]
use finish_command::finish_error_context;
pub(super) use finish_command::run_close;
pub(super) use finish_command::run_finish;
#[cfg(test)]
use guidance::SCRATCH_NOT_TMP;
use guidance::render_guidance;
use guidance::render_planned_path_pr_overlaps;
use guidance::render_scratch;
use guidance::scratch_note;
use main_checkout_guard::refuse_new_session_on_main_checkout;
use main_checkout_guard::same_file;
pub(super) use session_commands::DEFAULT_PREPARE_SHARED_CACHE_WAIT;
pub(super) use session_commands::run_adopt;
pub(super) use session_commands::run_handoff;
pub(super) use session_commands::run_prepare;
use start_command::record_start_render_timings;
use start_command::record_start_response_timings;
pub(super) use start_command::run_start;
pub(super) use start_report::render_preparation_status;
pub(super) use start_report::render_start_base;
pub(super) use start_report::render_worktree_placement;
pub(super) use task_commands::run_heartbeat;
pub(super) use task_commands::run_task;
pub(super) use task_commands::run_worktrees;
pub(super) use worktree_report::render_worktree_report;
use worktree_report::scanner_boundary_summary;
pub(super) use worktree_root::run_worktree_root;

#[cfg(test)]
mod worktree_root_display_tests {
    #[test]
    fn an_unverified_preferred_root_is_not_reported_as_inside() {
        assert_eq!(
            super::scanner_boundary_summary(false),
            "not verified outside the repository"
        );
    }
}

#[cfg(test)]
mod finish_error_context_tests {
    use super::{UsageError, finish_error_context};

    #[test]
    fn unrelated_errors_retain_their_exit_code_and_actual_session_state() {
        for state in [
            Some(crate::SessionStatus::Active),
            Some(crate::SessionStatus::Closed),
            None,
        ] {
            let result = finish_error_context(
                UsageError::Exit {
                    message: "repository metadata is unreadable".into(),
                    code: 7,
                },
                1,
                42,
                state,
            );
            let UsageError::Exit { message, code } = result else {
                panic!("error class must be preserved");
            };
            assert_eq!(code, 7);
            assert!(message.starts_with("repository metadata is unreadable;"));
            assert!(message.contains("aethyme broker status"));
            assert!(!message.contains("--timeout 2"));
            match state {
                Some(crate::SessionStatus::Active) => {
                    assert!(message.contains("session 42 is still active and nothing was closed"));
                }
                Some(crate::SessionStatus::Closed) => {
                    assert!(message.contains("session 42 is already closed; do not retry finish"));
                }
                None => assert!(message.contains("record could not be read back")),
                _ => unreachable!(),
            }
        }
    }
    #[test]
    fn message_errors_remain_message_errors_with_state_guidance() {
        let result = finish_error_context(
            UsageError::Message("repository metadata is unreadable".into()),
            1,
            42,
            Some(crate::SessionStatus::Active),
        );
        let UsageError::Message(message) = result else {
            panic!("message errors must retain their class");
        };
        assert!(message.starts_with("repository metadata is unreadable;"));
        assert!(message.contains("session 42 is still active and nothing was closed"));
    }

    #[test]
    fn timeout_errors_keep_their_exit_code_and_bounded_retry_guidance() {
        let result = finish_error_context(
            UsageError::Exit {
                message: "git rev-parse --show-toplevel did not finish within 1s".into(),
                code: 7,
            },
            1,
            42,
            Some(crate::SessionStatus::Active),
        );
        let UsageError::Exit { message, code } = result else {
            panic!("timeout errors must retain their class");
        };
        assert_eq!(code, 7);
        assert!(message.contains("finish timed out after 1s"));
        assert!(message.contains("finish --session 42 --timeout 2"));
    }

    #[test]
    fn the_enriched_git_timeout_wording_still_gets_bounded_retry_guidance() {
        for text in [
            "git rev-parse timed out after 1.0 s (limit 1.0 s, outer command deadline) in a/b",
            "git status was not started: the command's deadline had no time left",
        ] {
            let result = finish_error_context(
                UsageError::Message(text.into()),
                1,
                42,
                Some(crate::SessionStatus::Active),
            );
            let UsageError::Message(message) = result else {
                panic!("timeout errors must retain their class");
            };
            assert!(message.contains("finish timed out after 1s"), "{message}");
        }
    }
}

#[cfg(test)]
mod scratch_output_tests {
    /// `start --json` carries the scratch directory and what to put there;
    /// a session without one says `null` and why; `start-agent` omits both.
    #[test]
    fn start_json_carries_the_scratch_directory() {
        let tab = crate::chau7_mcp::SessionTabRename::NotApplicable {
            reason: "test".into(),
        };
        let report = serde_json::json!({"id": 1});
        let scratch = crate::broker::SessionScratch {
            path: Some(std::path::PathBuf::from(
                "/pool/.aethyme-session-scratch/s1-1",
            )),
            note: crate::broker::scratch_instruction().into(),
        };
        let text =
            super::session_action_json(&report, &tab, None, &[], None, None, None, Some(&scratch))
                .unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["scratch_dir"], "/pool/.aethyme-session-scratch/s1-1");
        assert!(
            value["scratch_dir_note"]
                .as_str()
                .unwrap()
                .contains("AETHYME_SESSION_SCRATCH_DIR")
        );
        assert!(
            value["scratch_dir_note"]
                .as_str()
                .unwrap()
                .ends_with(super::SCRATCH_NOT_TMP),
            "the note steers away from /tmp by name"
        );

        let none = crate::broker::SessionScratch {
            path: None,
            note: "the session is closed".into(),
        };
        let text =
            super::session_action_json(&report, &tab, None, &[], None, None, None, Some(&none))
                .unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(value["scratch_dir"].is_null());
        assert!(value.as_object().unwrap().contains_key("scratch_dir"));
        assert_eq!(value["scratch_dir_note"], "the session is closed");

        let text =
            super::session_action_json(&report, &tab, None, &[], None, None, None, None).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(!value.as_object().unwrap().contains_key("scratch_dir"));
    }
}
