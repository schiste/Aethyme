//! `broker report`, `quality-report` and `external-events`: filing and ingesting findings.

use super::*;

mod external_events;
mod issues;
mod outcomes;
mod quality;
mod report_command;

pub(super) use external_events::run_external_events;
pub(super) use issues::run_issues;
#[cfg(test)]
use issues::run_sub_issue;
#[cfg(test)]
use issues::sub_issue_database_id;
pub(super) use outcomes::run_outcomes;
pub(super) use quality::run_quality_report;
pub(super) use report_command::run_report;

#[cfg(test)]
mod sub_issue_tests {
    use super::sub_issue_database_id;

    #[test]
    fn rejects_invalid_child_lists_before_github_access() {
        let args = [
            "sub-issue",
            "add",
            "42",
            "42",
            "--repo",
            "owner/repo",
            "--session",
            "7",
            "--reason",
            "user requested issue links",
        ]
        .map(str::to_owned);
        let parsed = super::super::parse(&args).expect("arguments parse");
        assert!(super::super::validate_flags("issues", &parsed).is_ok());
        assert!(super::run_sub_issue(parsed).is_err());
    }

    #[test]
    fn accepts_only_matching_issue_database_ids() {
        let issue = serde_json::json!({"number": 42, "id": 9001});
        assert_eq!(sub_issue_database_id(&issue, 42), Some(9001));
        assert_eq!(sub_issue_database_id(&issue, 43), None);
        assert_eq!(
            sub_issue_database_id(&serde_json::json!({"number": 42, "id": 0}), 42),
            None
        );
        assert_eq!(
            sub_issue_database_id(
                &serde_json::json!({"number": 42, "id": 9001, "pull_request": {}}),
                42
            ),
            None
        );
    }
}
