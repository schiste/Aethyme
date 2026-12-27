//! `broker submit`, `repair`, `queue`, `checkpoint` and `representation`: integrating a session's work.

use super::*;

mod plan_text;
mod preflight;
mod push_command;
mod recovery_commands;
mod representation;
mod review_on_push;
mod submit_command;
mod submit_text;
mod sync_command;
mod train;

pub(super) use plan_text::render_submission_plan;
use preflight::contract_preflight;
use preflight::file_rules_preflight;
pub(super) use preflight::run_submit_batch;
pub(super) use push_command::run_push;
pub(super) use recovery_commands::run_checkpoint;
pub(super) use recovery_commands::run_queue;
pub(super) use recovery_commands::run_repair;
pub(super) use representation::render_repair_report;
pub(super) use representation::run_representation;
pub(super) use review_on_push::review_on_push;
#[cfg(test)]
use review_on_push::review_on_push_with;
#[cfg(test)]
use review_on_push::review_run_args;
pub(super) use submit_command::run_submit;
use submit_text::render_submit_text;
use submit_text::stripped_next_action;
use sync_command::WithFreshened;
use sync_command::prepare_next_line;
pub(super) use sync_command::run_sync;
use sync_command::with_prepare_next;
pub(super) use train::queue_status_is_current;
pub(super) use train::render_queue_history;
pub(super) use train::run_train;
use train::submission_exit_code;

#[cfg(test)]
mod review_on_push_tests {
    use super::{review_on_push_with, review_run_args};
    use std::os::unix::fs::PermissionsExt;

    fn report(draft: bool) -> crate::SessionPushReport {
        crate::SessionPushReport {
            session_id: 12,
            branch: "agent/x".into(),
            remote: "origin".into(),
            pushed_oid: "a".repeat(40),
            previous_remote_oid: None,
            pre_push_remote_oid: None,
            pre_push_remote_observed: false,
            pushed_refs: Vec::new(),
            commits_pushed: 1,
            uncommitted_files: 0,
            uncommitted: crate::UncommittedCounts::default(),
            pr: Some(crate::SessionPullRequest {
                url: "https://github.com/acme/product/pull/7".into(),
                number: 7,
                state: "OPEN".into(),
                created: false,
                ci_skips_drafts: false,
                draft,
            }),
            pr_overlaps: Vec::new(),
            pr_overlaps_unknown: Vec::new(),
            pr_overlap_listing_unavailable: false,
            duplicate_work: Vec::new(),
            default_branch: None,
            default_branch_note: None,
            default_branch_fetch_age_seconds: None,
            pr_lookup_listing_age_seconds: None,
            default_branch_fetch_skipped_unmoved: false,
            pr_watch_id: None,
            pr_watch_note: None,
            pr_size: None,
            file_rules: None,
            boundary: None,
            boundary_imports: None,
            review_run: None,
            proof_run: None,
            freshened: None,
            phase_timings_ms: Default::default(),
            repository: "acme/product".into(),
        }
    }

    #[test]
    fn push_report_exposes_an_unavailable_overlap_listing() {
        let mut report = report(false);
        report.pr_overlap_listing_unavailable = true;
        let json = serde_json::to_value(report).unwrap();
        assert_eq!(json["pr_overlap_listing_unavailable"], true);
    }

    /// A repository with `[review]` set as given, and a stand-in for
    /// `aethyme` that records its arguments and plays `script`.
    fn fixture(review: &str, script: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join(".aethyme")).unwrap();
        std::fs::write(
            root.path().join(".aethyme/config.toml"),
            format!("[review]\n{review}\n"),
        )
        .unwrap();
        let program = root.path().join("aethyme-stub");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\n{script}\n",
                root.path().join("args").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        (root, program)
    }

    #[test]
    fn nothing_runs_unless_run_on_push_is_set() {
        let (root, program) = fixture("schema_version = 1", "exit 0");
        assert_eq!(
            review_on_push_with(Some(program), root.path(), &report(false)),
            None
        );
        assert!(!root.path().join("args").exists());
    }

    #[test]
    fn an_open_pull_request_gets_one_review_run_from_the_provider() {
        let (root, program) = fixture(
            "run_on_push = true",
            r#"printf '{"performed":[{"purpose":"post rule comment"}],"rule_comments":[{"decision":"create"}]}'"#,
        );
        let run = review_on_push_with(Some(program), root.path(), &report(false)).unwrap();
        assert_eq!(run["performed"], true, "{run:#}");
        assert_eq!(run["pull_request"], 7);
        assert_eq!(run["rule_comments"][0]["decision"], "create");
        let args = std::fs::read_to_string(root.path().join("args")).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            review_run_args(&report(false), 7),
            "the idempotent `review run --from-provider` path, for exactly this PR"
        );
    }

    #[test]
    fn a_draft_or_a_missing_pull_request_is_skipped() {
        let (root, program) = fixture("run_on_push = true", "exit 0");
        let run = review_on_push_with(Some(program.clone()), root.path(), &report(true)).unwrap();
        assert_eq!(run["skipped"], "the pull request is a draft");
        let mut none = report(false);
        none.pr = None;
        let run = review_on_push_with(Some(program), root.path(), &none).unwrap();
        assert_eq!(run["performed"], false);
        assert!(!root.path().join("args").exists());
    }

    #[test]
    fn a_failed_review_run_is_reported_with_the_command_to_rerun_it() {
        let (root, program) = fixture("run_on_push = true", "echo 'provider down' >&2\nexit 3");
        let run = review_on_push_with(Some(program), root.path(), &report(false)).unwrap();
        assert_eq!(run["performed"], false, "{run:#}");
        assert!(
            run["error"].as_str().unwrap().contains("provider down"),
            "{run:#}"
        );
        assert_eq!(
            run["rerun"],
            format!(
                "aethyme broker advanced review run --session 12 --repo acme/product --pr 7 --from-provider --head {}",
                "a".repeat(40)
            )
        );
    }

    #[test]
    fn a_slow_review_run_returns_at_the_budget_and_keeps_running() {
        let (root, program) = fixture(
            "run_on_push = true\nrun_on_push_budget_secs = 1",
            "sleep 3\nprintf '{}'",
        );
        let started = std::time::Instant::now();
        let run = review_on_push_with(Some(program), root.path(), &report(false)).unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        assert!(
            run["error"]
                .as_str()
                .unwrap()
                .contains("continues in the background"),
            "{run:#}"
        );
    }

    #[test]
    fn an_out_of_range_budget_is_rejected() {
        let (root, program) = fixture("run_on_push = true\nrun_on_push_budget_secs = 0", "exit 0");
        let run = review_on_push_with(Some(program), root.path(), &report(false)).unwrap();
        assert!(
            run["error"]
                .as_str()
                .unwrap()
                .contains("run_on_push_budget_secs"),
            "{run:#}"
        );
    }

    #[test]
    fn an_unknown_review_key_is_rejected() {
        let (root, program) = fixture("run_on_pus = true", "exit 0");
        let run = review_on_push_with(Some(program), root.path(), &report(false)).unwrap();
        assert!(
            run["error"].as_str().unwrap().contains("run_on_pus"),
            "{run:#}"
        );
    }
}

#[cfg(test)]
mod prepare_next_tests {
    use super::*;

    /// `push` and `sync` add the prepare command to their JSON and print it
    /// as one line when the session's dependencies were removed.
    #[test]
    fn the_prepare_next_action_is_added_once_and_named_in_one_line() {
        let command = crate::preparation::prepare_command(7);
        let value = with_prepare_next(serde_json::json!({"session_id": 7}), Some(&command));
        assert_eq!(value["preparation_next_action"], command.as_str());
        let untouched = with_prepare_next(serde_json::json!({"session_id": 7}), None);
        assert!(untouched.get("preparation_next_action").is_none());
        let line = prepare_next_line(&command);
        assert!(line.starts_with("Next: "), "{line}");
        assert!(line.contains(&command), "{line}");
        assert_eq!(line.lines().count(), 1);
    }
}
