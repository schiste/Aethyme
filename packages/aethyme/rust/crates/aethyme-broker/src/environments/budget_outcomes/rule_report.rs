//! Reporting a breach through an outcome rule.

use super::{BUDGET_OUTCOME_SOURCE, RuleSink, outcome_key};

impl RuleSink<'_> {
    pub(super) fn report(
        &mut self,
        metric: &str,
        failed: bool,
        title: &str,
        body: &str,
    ) -> Result<String, String> {
        use crate::outcome_issues::OutcomeIssueAction as Action;
        if self.broker.is_none() {
            self.broker = Some((self.open_broker)()?);
        }
        let broker = self.broker.as_mut().expect("broker opened above");
        let request = crate::OutcomeReportRequest {
            source: BUDGET_OUTCOME_SOURCE.to_string(),
            failed,
            key: Some(outcome_key(metric)),
            commits: None,
            title: failed.then(|| title.to_string()),
            body: Some(body.to_string()),
        };
        let report = crate::report_outcome(
            broker,
            self.rules,
            self.repository.as_deref(),
            &request,
            self.issues,
            self.now_ms,
        )
        .map_err(|error| format!("{}: {error}", error.code()))?;
        let rule_keeps_issue = self
            .rules
            .iter()
            .any(|rule| rule.source == BUDGET_OUTCOME_SOURCE && rule.issue);
        // The window counts as written only when the issue reached the state
        // the action asks for (or the rule keeps no issue at all); anything
        // else leaves it to the next window.
        let reached = match report.issue.as_ref().map(|issue| issue.action) {
            None => !rule_keeps_issue,
            Some(Action::Created | Action::Commented | Action::RateLimited) => failed,
            Some(Action::Resolved | Action::NothingToResolve) => !failed,
            Some(Action::Refused) => false,
        };
        let summary = report
            .actions
            .iter()
            .map(|action| {
                format!(
                    "{} {}{}",
                    action.kind,
                    action.status,
                    action
                        .code
                        .as_deref()
                        .map(|code| format!(" ({code})"))
                        .unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let detail = match report
            .issue
            .as_ref()
            .and_then(|issue| issue.issue_url.clone())
        {
            Some(url) => format!("{summary} {url}"),
            None => summary,
        };
        if reached { Ok(detail) } else { Err(detail) }
    }
}
