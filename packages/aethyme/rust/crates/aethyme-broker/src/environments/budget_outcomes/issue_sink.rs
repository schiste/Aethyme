//! The sink that files outcomes against a repository.

use super::{OutcomeSink, RepositorySink, fingerprint};

impl RepositorySink<'_> {
    fn send(
        &mut self,
        fingerprint: &str,
        title: &str,
        body: &str,
        labels: &[String],
        resolve: bool,
    ) -> Result<String, String> {
        use crate::outcome_issues::{
            OutcomeIssueAction, OutcomeIssueRequest, upsert_outcome_issue_for_repository,
        };
        let request = OutcomeIssueRequest {
            repository: self.slug.clone(),
            fingerprint: fingerprint.to_string(),
            title: title.to_string(),
            body: Some(body.to_string()),
            labels: labels.to_vec(),
            resolve,
        };
        let result = upsert_outcome_issue_for_repository(self.repo, &request, None)
            .map_err(|error| format!("{}: {error}", error.code()))?;
        let action = serde_json::to_value(result.action)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        match result.action {
            OutcomeIssueAction::Refused => Err(format!(
                "{}: {}",
                result.code.unwrap_or("refused"),
                result.message
            )),
            _ => Ok(match result.issue_url {
                Some(url) => format!("{action} {url}"),
                None => action,
            }),
        }
    }
}

impl OutcomeSink for RepositorySink<'_> {
    fn upsert(
        &mut self,
        _metric: &str,
        fingerprint: &str,
        title: &str,
        body: &str,
        labels: &[String],
    ) -> Result<String, String> {
        self.send(fingerprint, title, body, labels, false)
    }
    fn resolve(&mut self, _metric: &str, fingerprint: &str, body: &str) -> Result<String, String> {
        self.send(fingerprint, "", body, &[], true)
    }
}
