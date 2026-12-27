//! `broker push`: publish a session's own branch while the work is under way.
//!
//! Work that exists only in a worktree is lost with it. Measured 2026-09-30:
//! 94 broker worktrees held commits or edits found on no remote, most of them
//! in closed sessions, and one repository's local integration branch was 74
//! unpublished commits ahead of its remote. Submission promotes locally and
//! publication was a separate act nobody was authorized to take, so work piled
//! up where only one disk held it.
//!
//! This lane makes the cheap, safe publication routine. It pushes exactly one
//! ref -- the session's own `agent/*` branch -- and nothing that another
//! session or the default branch depends on. Authorization is durable and
//! repository-level (`[delivery] push_session_branches = true` on the default
//! branch), so an agent can push after every commit without asking each time.
//! A new PR's mode comes from the trusted broker.pr open_as policy on that same branch;
//! an existing PR is never changed.

use crate::{
    Broker, BrokerOpError, CoordinatedCommand, CoordinatedOperationReport, GitRepo,
    OperationEffect, OperationProvider, QueueWait, RepositoryDeliveryConfig, Session,
    UnknownOutcomeRecovery,
};
use std::path::Path;

mod authorization_checks;
mod boundary;
mod branch_checks;
mod default_fetch;
mod default_measure;
mod failure_output;
mod fetch_args;
mod fetch_reuse;
mod labels;
mod operation_waits;
mod pr_listing;
mod pr_policy;
mod pull_request;
mod push_attempt;
mod push_entry;
mod push_path;
mod push_plan;
mod push_state;
mod record_keys;
mod refusals;
mod remote_tip_checks;
mod report;
mod unmoved_proof;

pub(crate) use authorization_checks::policy_text;
pub(crate) use authorization_checks::push_authorized;
pub(crate) use authorization_checks::push_authorized_by;
use boundary::boundary_evidence;
pub(crate) use boundary::measure_boundary;
pub(crate) use boundary::measure_import_boundary;
use boundary::measure_pr_size;
pub(crate) use branch_checks::branch_refusal;
pub(crate) use branch_checks::session_push_enabled;
#[cfg(test)]
use failure_output::PRE_PUSH_PATH_HINT;
pub(crate) use failure_output::missing_executable_path_hint;
use failure_output::push_failure_output;
pub(crate) use failure_output::with_pre_push_path_hint;
pub(crate) use fetch_args::DefaultBranchRefreshEvidence;
pub(crate) use fetch_args::TrackedDefault;
pub(crate) use fetch_args::default_branch_fetch_args;
use fetch_args::refused;
pub(crate) use fetch_args::tracked_default;
pub(crate) use fetch_reuse::PUSH_FETCH_REUSE_ENV;
use fetch_reuse::PUSH_FETCH_REUSE_WINDOW_MS;
use fetch_reuse::listing_age_seconds;
use fetch_reuse::push_fetch_reuse_enabled;
pub(crate) use fetch_reuse::push_fetch_skip_unmoved_enabled;
use fetch_reuse::reusable_fetch_age_ms;
#[cfg(test)]
use labels::labels_of_same_repository_pull_request;
use labels::read_branch_pull_request_labels;
use operation_waits::fetch_operation_wait;
use operation_waits::push_operation_wait;
use pr_listing::BaseBranchFiles;
use pr_listing::PULL_REQUEST_LOOKUP_LIMIT;
use pr_listing::parse_complete_pull_request_list;
#[cfg(test)]
use pr_listing::parse_pull_request_list;
use pr_policy::SessionPullRequestOpenAs;
use pr_policy::SessionPullRequestPolicy;
use push_path::PushAttempt;
use push_path::PushPath;
pub(crate) use record_keys::default_branch_fetch_key;
pub(crate) use record_keys::pushed_oid_key;
use refusals::foreign_remote_tip_refusal;
use refusals::operation_failure;
use refusals::remote_tip_next_steps;
use refusals::remote_tip_rejection;
use remote_tip_checks::believed_remote_tip;
use remote_tip_checks::freshen_not_run_reason;
use remote_tip_checks::journal_records_push;
pub use report::SessionPullRequest;
pub use report::SessionPushPlan;
pub use report::SessionPushReport;
pub use report::SessionPushState;
pub use report::UncommittedCounts;
use unmoved_proof::DefaultBranchProof;
use unmoved_proof::default_branch_proof;
pub(crate) use unmoved_proof::fetch_and_push_share_endpoint;
use unmoved_proof::record_after_unmoved_proof;

/// The configuration key that authorizes `broker push`, as printed in refusals.
pub const SESSION_PUSH_POLICY_KEY: &str = "delivery.push_session_branches";

/// Prefix every broker session branch carries. `broker push` publishes only
/// refs under it, so the default branch, `aethyme/integration` and tags are
/// out of reach by construction rather than by a list of exceptions.
const SESSION_BRANCH_PREFIX: &str = "agent/";

/// The record a failed default-branch fetch leaves: it never parses as a time,
/// so nothing reuses a fetch the last attempt could not repeat.
const DEFAULT_BRANCH_FETCH_FAILED: &str = "failed";

#[cfg(test)]
mod tests {
    #[test]
    fn a_read_only_or_unadmitted_push_is_never_freshened() {
        assert_eq!(freshen_not_run_reason(true, true, true), None);
        assert_eq!(
            freshen_not_run_reason(true, false, true),
            Some("push_not_admitted")
        );
        assert_eq!(
            freshen_not_run_reason(false, true, false),
            Some("read_only")
        );
        assert_eq!(
            freshen_not_run_reason(false, false, false),
            Some("read_only")
        );
    }

    use super::*;

    #[test]
    fn a_fork_pull_request_with_our_branch_name_lends_no_labels() {
        let list = serde_json::json!([
            {"headRefName": "agent/x", "isCrossRepository": true, "state": "OPEN",
             "labels": [{"name": "aethyme/boundary-exempt"}]},
            {"headRefName": "agent/x", "isCrossRepository": false, "state": "OPEN",
             "labels": [{"name": "bug"}]}
        ]);
        assert_eq!(
            labels_of_same_repository_pull_request(&list, "agent/x"),
            Some(vec!["bug".to_string()])
        );
        let only_fork = serde_json::json!([
            {"headRefName": "agent/x", "isCrossRepository": true, "state": "OPEN",
             "labels": [{"name": "aethyme/boundary-exempt"}]}
        ]);
        assert_eq!(
            labels_of_same_repository_pull_request(&only_fork, "agent/x"),
            None
        );
        let view = serde_json::json!(
            {"headRefName": "agent/x", "isCrossRepository": false, "state": "OPEN",
             "labels": [{"name": "a"}]}
        );
        assert_eq!(
            labels_of_same_repository_pull_request(&view, "agent/x"),
            Some(vec!["a".to_string()])
        );
        assert_eq!(
            labels_of_same_repository_pull_request(&view, "agent/other"),
            None
        );
    }

    #[test]
    fn push_reuses_only_a_successful_default_branch_fetch_inside_the_window() {
        let now = 1_000_000;
        let window = PUSH_FETCH_REUSE_WINDOW_MS;
        let at = |started: i64| started.to_string();
        assert_eq!(
            reusable_fetch_age_ms(Some(&at(now - 12_000)), now, window),
            Some(12_000)
        );
        assert_eq!(reusable_fetch_age_ms(Some(&at(now)), now, window), Some(0));
        assert_eq!(
            reusable_fetch_age_ms(Some(&at(now - window)), now, window),
            Some(window)
        );
        assert_eq!(
            reusable_fetch_age_ms(Some(&at(now - window - 1)), now, window),
            None,
            "an old fetch is not reused"
        );
        assert_eq!(reusable_fetch_age_ms(None, now, window), None, "no record");
        assert_eq!(
            reusable_fetch_age_ms(Some(DEFAULT_BRANCH_FETCH_FAILED), now, window),
            None,
            "the last fetch failed"
        );
        assert_eq!(
            reusable_fetch_age_ms(Some(&at(now + 1)), now, window),
            None,
            "a record in the future proves nothing"
        );
        assert_eq!(reusable_fetch_age_ms(Some("garbage"), now, window), None);
    }

    #[test]
    fn listing_age_is_whole_seconds_and_never_negative() {
        assert_eq!(listing_age_seconds(10_000, 12_999), 2);
        assert_eq!(listing_age_seconds(10_000, 10_000), 0);
        assert_eq!(listing_age_seconds(10_000, 9_000), 0);
    }

    #[test]
    fn only_a_remote_default_at_the_tracking_commit_proves_the_fetch_unneeded() {
        let seen = |oid: Option<&str>| crate::operations::RemoteDefaultObservation {
            remote_ref: "refs/heads/main".into(),
            oid: oid.map(str::to_string),
            read_started_at_ms: 1_000,
        };
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        assert_eq!(
            default_branch_proof(Some(&seen(Some(&a))), "refs/heads/main", Some(&a)),
            DefaultBranchProof::Unmoved {
                read_started_at_ms: 1_000
            }
        );
        assert_eq!(
            default_branch_proof(
                Some(&seen(Some(&a.to_ascii_uppercase()))),
                "refs/heads/main",
                Some(&a)
            ),
            DefaultBranchProof::Unmoved {
                read_started_at_ms: 1_000
            }
        );
        assert_eq!(
            default_branch_proof(Some(&seen(Some(&b))), "refs/heads/main", Some(&a)),
            DefaultBranchProof::Moved
        );
        // The remote lost its default branch, or nothing was fetched yet.
        assert_eq!(
            default_branch_proof(Some(&seen(None)), "refs/heads/main", Some(&a)),
            DefaultBranchProof::Moved
        );
        assert_eq!(
            default_branch_proof(Some(&seen(Some(&a))), "refs/heads/main", None),
            DefaultBranchProof::Moved
        );
        // A read of another ref, or no read, proves nothing.
        assert_eq!(
            default_branch_proof(Some(&seen(Some(&a))), "refs/heads/trunk", Some(&a)),
            DefaultBranchProof::Unavailable
        );
        assert_eq!(
            default_branch_proof(None, "refs/heads/main", Some(&a)),
            DefaultBranchProof::Unavailable
        );
    }

    #[test]
    fn an_unmoved_proof_records_its_read_time_unless_a_newer_fetch_is_recorded() {
        assert_eq!(record_after_unmoved_proof(None, 5_000), Some("5000".into()));
        assert_eq!(
            record_after_unmoved_proof(Some(DEFAULT_BRANCH_FETCH_FAILED), 5_000),
            Some("5000".into())
        );
        assert_eq!(
            record_after_unmoved_proof(Some("4000"), 5_000),
            Some("5000".into())
        );
        assert_eq!(record_after_unmoved_proof(Some("5000"), 5_000), None);
        assert_eq!(record_after_unmoved_proof(Some("6000"), 5_000), None);
    }

    #[test]
    fn default_branch_fetch_record_is_keyed_by_the_tracking_ref() {
        assert_eq!(
            default_branch_fetch_key("refs/remotes/origin/main"),
            "default_branch_fetch.refs/remotes/origin/main.started_at_ms"
        );
    }

    #[test]
    fn default_branch_refresh_has_a_bounded_total_admission_deadline() {
        assert!(matches!(fetch_operation_wait(), QueueWait::Seconds(30)));
    }

    #[test]
    fn new_pull_request_mode_defaults_to_draft_and_accepts_ready() {
        assert_eq!(
            SessionPullRequestPolicy::from_config_text(
                "[delivery]\npush_session_branches = true\n"
            )
            .unwrap()
            .open_as,
            SessionPullRequestOpenAs::Draft
        );
        assert_eq!(
            SessionPullRequestPolicy::from_config_text("[broker.pr]\n")
                .unwrap()
                .open_as,
            SessionPullRequestOpenAs::Draft
        );
        assert_eq!(
            SessionPullRequestPolicy::from_config_text("[broker.pr]\nopen_as = \"draft\"\n")
                .unwrap()
                .open_as,
            SessionPullRequestOpenAs::Draft
        );
        assert_eq!(
            SessionPullRequestPolicy::from_config_text("[broker.pr]\nopen_as = \"ready\"\n")
                .unwrap()
                .open_as,
            SessionPullRequestOpenAs::Ready
        );
    }

    #[test]
    fn automatic_watch_is_opt_in_and_boolean() {
        assert!(
            !SessionPullRequestPolicy::from_config_text("")
                .unwrap()
                .watch_on_start
        );
        assert!(
            SessionPullRequestPolicy::from_config_text("[broker.pr]\nwatch_on_start = true\n")
                .unwrap()
                .watch_on_start
        );
        assert!(
            SessionPullRequestPolicy::from_config_text("[broker.pr]\nwatch_on_start = \"true\"\n")
                .is_err()
        );
    }

    #[test]
    fn invalid_new_pull_request_mode_fails_closed() {
        for config in [
            "[broker.pr]\nopen_as = \"later\"\n",
            "[broker.pr]\nopen_as = true\n",
            "[broker.pr]\nother = \"value\"\n",
            "[broker.pr]\nopen_as = \"ready\"\nother = 1\n",
            "broker = false\n",
            "[broker.pr]\nopen_as = [\"ready\"]\n",
        ] {
            assert!(
                SessionPullRequestPolicy::from_config_text(config).is_err(),
                "accepted invalid config: {config}"
            );
        }
    }

    #[test]
    fn path_hint_needs_a_refused_push_not_any_not_found() {
        let hook = "env: node: No such file or directory\n\
                    error: failed to push some refs to 'https://example.invalid/r.git'";
        assert_eq!(
            missing_executable_path_hint("", hook),
            Some(PRE_PUSH_PATH_HINT)
        );
        for unrelated in [
            "HTTP 404: Not Found (https://api.github.com/repos/o/r/pulls/9)",
            "gh: Not Found (HTTP 404)",
            "fatal: could not read 'x': No such file or directory",
        ] {
            assert_eq!(
                missing_executable_path_hint("", unrelated),
                None,
                "{unrelated}"
            );
        }
        assert_eq!(
            missing_executable_path_hint("", "error: failed to push some refs to 'origin'"),
            None,
            "a refused push with no missing executable gets no hint"
        );
    }

    #[test]
    fn only_session_branches_are_publishable() {
        assert_eq!(branch_refusal("agent/fix-thing", "main"), None);
        for branch in [
            "main",
            "aethyme/integration",
            "v1.0.0",
            "feature/x",
            "refs/heads/agent/x",
        ] {
            assert!(
                branch_refusal(branch, "main").is_some(),
                "{branch} was allowed"
            );
        }
        assert!(branch_refusal("agent/", "main").is_some());
        assert!(branch_refusal("agent/../main", "main").is_some());
        assert!(branch_refusal("agent/x", "agent/x").is_some());
    }

    #[test]
    fn a_pull_request_listing_matches_the_exact_head_branch() {
        let listing = r#"[
            {"number":3,"url":"https://github.com/a/b/pull/3","state":"OPEN","headRefName":"agent/other","isCrossRepository":false},
            {"number":7,"url":"https://github.com/a/b/pull/7","state":"OPEN","headRefName":"agent/mine","isCrossRepository":false}
        ]"#;
        let found = parse_pull_request_list(listing, "agent/mine")
            .unwrap()
            .unwrap();
        assert_eq!(found.number, 7);
        assert!(!found.created);
        assert!(parse_complete_pull_request_list(listing, "agent/mine", false).is_ok());
        assert!(
            parse_complete_pull_request_list(listing, "agent/mine", true).is_err(),
            "a valid JSON prefix must not be treated as a complete absence/presence check"
        );
        assert_eq!(parse_pull_request_list(listing, "agent/none"), Ok(None));
        assert!(parse_pull_request_list("not json", "agent/mine").is_err());
    }

    #[test]
    fn a_lookup_full_of_forks_does_not_prove_ours_is_absent() {
        let forks = |count: usize| {
            serde_json::Value::from(
                (0..count)
                    .map(|number| {
                        serde_json::json!({"number": number, "state": "OPEN",
                            "headRefName": "agent/mine", "isCrossRepository": true})
                    })
                    .collect::<Vec<_>>(),
            )
            .to_string()
        };
        assert_eq!(parse_pull_request_list(&forks(3), "agent/mine"), Ok(None));
        let unproven = parse_pull_request_list(&forks(PULL_REQUEST_LOOKUP_LIMIT), "agent/mine");
        assert!(unproven.unwrap_err().contains("cut short"));
    }
}
