//! Reporting a prebuild outcome.

use super::{OutcomeReporter, RepositoryReporter};

impl OutcomeReporter for RepositoryReporter<'_> {
    fn report(&mut self, request: &crate::OutcomeReportRequest) -> serde_json::Value {
        let attempt = || -> Result<serde_json::Value, String> {
            let repo = crate::GitRepo::discover(self.main_root).map_err(|e| e.to_string())?;
            let policy = crate::AutomationIssuesPolicy::load_trusted(&repo)?;
            if !policy
                .outcomes
                .iter()
                .any(|rule| rule.source == request.source)
            {
                return Ok(serde_json::json!({
                    "status": "no_outcome_rule",
                    "message": format!("declare [[automation.outcomes]] source = {:?} to report it", request.source),
                }));
            }
            let slug = repo
                .remote_url("origin")
                .ok()
                .and_then(|url| super::super::budget_outcomes::github_slug(url.trim()));
            let mut broker = crate::Broker::open(self.main_root).map_err(|e| e.to_string())?;
            let mut issues = crate::RepositoryIssueSink {
                repo: &repo,
                session: None,
            };
            let report = crate::report_outcome(
                &mut broker,
                &policy.outcomes,
                slug.as_deref(),
                request,
                &mut issues,
                super::super::activity::now_ms(),
            )
            .map_err(|error| format!("{}: {error}", error.code()))?;
            let mut value = serde_json::to_value(&report).map_err(|e| e.to_string())?;
            value["status"] = if report.incomplete() {
                "incomplete".into()
            } else {
                "reported".into()
            };
            Ok(value)
        };
        attempt()
            .unwrap_or_else(|error| serde_json::json!({ "status": "failed", "message": error }))
    }
}
