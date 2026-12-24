//! GitHub adapter for issue-set application. All mutations are coordinated;
//! reads use the broker's hardened GitHub subprocess environment.

use crate::issue_set::Entry;
use crate::issue_set_apply::IssueSetBackend;
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::Write;

mod backend;
mod lookups;
mod matching;
mod requests;

use matching::contains_database_id;
use matching::marker_matches;
use matching::policy_allows_issue_sets;

const ISSUE_SETS_POLICY_KEY: &str = "issue_workflows.issue_sets";

pub(crate) struct GithubIssueSet<'a> {
    pub broker: &'a mut crate::Broker,
    pub session_id: i64,
    pub repository: String,
    pub reason: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn issue_set_policy_defaults_to_deny_and_requires_an_explicit_allow() {
        assert!(!policy_allows_issue_sets("").unwrap());
        assert!(!policy_allows_issue_sets("[issue_workflows]\nissue_sets = \"deny\"").unwrap());
        assert!(policy_allows_issue_sets("[issue_workflows]\nissue_sets = \"allow\"").unwrap());
        assert!(policy_allows_issue_sets("[issue_workflows]\nissue_sets = true").is_err());
    }

    #[test]
    fn marker_search_fails_closed_on_incomplete_issue_data() {
        let marker = "<!-- aethyme-issue-set:x/y -->";
        assert_eq!(
            marker_matches(
                &[
                    json!({"number": 7, "body": marker}),
                    json!({"number": 8, "body": null}),
                    json!({"pull_request": {}})
                ],
                marker
            )
            .unwrap(),
            vec![7]
        );
        assert!(marker_matches(&[json!({"body": marker})], marker).is_err());
        assert!(marker_matches(&[json!({"number": 7})], marker).is_err());
    }

    #[test]
    fn relationships_use_database_ids_and_reject_incomplete_pages() {
        assert!(!contains_database_id(&[json!({"id": 10, "number": 7})], 11).unwrap());
        assert!(contains_database_id(&[json!({"id": 11, "number": 7})], 11).unwrap());
        assert!(contains_database_id(&[json!({"number": 7})], 11).is_err());
    }
}
