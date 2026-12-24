//! Payloads for submission and integration refresh.

use super::*;

pub fn merge_submitted_payload(head: &str) -> String {
    json!({ "head": head }).to_string()
}

pub fn merge_submission_planning_failed_payload(head: &str, failure_class: &str) -> String {
    json!({ "head": head, "failure_class": failure_class }).to_string()
}

pub fn integration_branch_created_payload(branch: &str, at_commit: &str) -> String {
    json!({ "branch": branch, "at": at_commit }).to_string()
}

pub fn integration_refreshed_payload(branch: &str, from: &str, to: &str) -> String {
    json!({ "branch": branch, "from": from, "to": to }).to_string()
}
