//! `broker review`: routing, running and recording reviews.

use super::*;

mod change_facts;
mod classification;
mod ledger;
mod local_change;
mod plan_command;
mod prefetch;
mod provider_files;
mod provider_reads;
mod review_command;
mod rule_comments;
mod run_command;
mod state_commands;
mod threads;
mod tick;
mod undecided;
mod waiver_labels;

pub(super) use change_facts::gather_change_facts;
use change_facts::read_pull_request_diff;
pub(super) use change_facts::read_pull_request_facts;
use change_facts::read_pull_request_head;
pub(super) use classification::classify_local_change;
pub(super) use classification::classify_provider_change;
use ledger::refuse_malformed_review_head;
pub(super) use ledger::run_review_ledger;
use local_change::LocalChange;
use local_change::read_local_change;
pub(super) use plan_command::run_review_plan;
use prefetch::ProviderPrefetch;
use prefetch::joined;
use prefetch::spawn;
use provider_files::read_pull_request_files;
use provider_files::touched_paths;
use provider_reads::ProviderChange;
pub(super) use provider_reads::head_descends_from;
pub(super) use provider_reads::read_change_from_provider;
pub(super) use provider_reads::read_pull_request_snapshot;
pub(super) use review_command::run_review;
#[cfg(test)]
use rule_comments::carried_reserved_label;
pub(super) use rule_comments::owned_comment_from_view;
use rule_comments::plan_rule_comments_for;
use rule_comments::rule_comments_from_view;
pub(super) use run_command::run_review_run;
pub(super) use state_commands::run_review_state;
pub(super) use state_commands::run_review_waive;
#[cfg(test)]
use threads::review_thread_gh_args;
#[cfg(test)]
use threads::review_thread_matches_target;
pub(super) use threads::run_review_thread;
pub(super) use tick::build_review_run_report;
pub(super) use tick::read_tab_snapshot;
pub(super) use tick::run_review_tick;
use undecided::waits_for_provenance;
use waiver_labels::auto_waived_reviews;
use waiver_labels::auto_waiver_author;
use waiver_labels::refuse_waivers;
use waiver_labels::rule_labels;

// ---------------------------------------------------------------------------
// Change classification (#584)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod boundary_label_tests {
    use super::*;

    #[test]
    fn an_exempt_label_does_not_suppress_rule_comments_but_skip_review_does() {
        let boundaries: toml::Value = toml::from_str(
            "groups = { a = [\"a/**\"] }\nexempt_labels = [\"aethyme/boundary-exempt\"]",
        )
        .unwrap();
        let boundaries = crate::BoundaryPolicy::from_value(&boundaries).unwrap();
        let mut projection = crate::PrProjectionPolicy::default();
        projection.reserved.insert("skip-review".to_string());
        projection.reserve_boundary_exemptions(Some(&boundaries));
        let labels = vec!["aethyme/boundary-exempt".to_string()];
        assert_eq!(carried_reserved_label(&projection, &labels), None);
        let labels = vec![
            "aethyme/boundary-exempt".to_string(),
            "aethyme/skip-review".to_string(),
        ];
        assert_eq!(
            carried_reserved_label(&projection, &labels).as_deref(),
            Some("aethyme/skip-review")
        );
    }
}

#[cfg(test)]
mod review_thread_command_tests {
    use super::*;

    #[test]
    fn generated_thread_commands_use_only_the_allowlisted_graphql_mutations() {
        let lookup = review_thread_gh_args(
            crate::gh_ref_guard::REVIEW_THREAD_LOOKUP_QUERY,
            "PRRT_kwDOabc",
            None,
        );
        let reply = review_thread_gh_args(
            crate::gh_ref_guard::REVIEW_THREAD_REPLY_QUERY,
            "PRRT_kwDOabc",
            Some("reply text"),
        );
        let resolve = review_thread_gh_args(
            crate::gh_ref_guard::REVIEW_THREAD_RESOLVE_QUERY,
            "PRRT_kwDOabc",
            None,
        );
        assert_eq!(
            crate::classify_gh(&lookup),
            Some(crate::OperationEffect::Read)
        );
        assert_eq!(
            crate::gh_ref_guard::assess(&lookup, "o/r"),
            crate::gh_ref_guard::Verdict::NoRefWrite
        );
        for args in [&reply, &resolve] {
            assert_eq!(
                crate::classify_gh(args),
                Some(crate::OperationEffect::Write)
            );
            assert_eq!(
                crate::gh_ref_guard::assess(args, "o/r"),
                crate::gh_ref_guard::Verdict::SafeWrite
            );
        }
    }

    #[test]
    fn thread_preflight_requires_the_exact_repository_and_pull_request() {
        let response = serde_json::json!({
            "data": {
                "node": {
                    "id": "PRRT_kwDOabc",
                    "pullRequest": {
                        "number": 42,
                        "repository": { "nameWithOwner": "Owner/Repo" }
                    }
                }
            }
        });
        assert!(review_thread_matches_target(
            &response,
            "PRRT_kwDOabc",
            "owner/repo",
            42
        ));
        assert!(!review_thread_matches_target(
            &response,
            "PRRT_other",
            "owner/repo",
            42
        ));
        assert!(!review_thread_matches_target(
            &response,
            "PRRT_kwDOabc",
            "owner/other",
            42
        ));
        assert!(!review_thread_matches_target(
            &response,
            "PRRT_kwDOabc",
            "owner/repo",
            7
        ));
    }
}
