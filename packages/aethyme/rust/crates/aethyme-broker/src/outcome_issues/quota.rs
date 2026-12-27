//! Counting writes and recording refusals.

use super::*;

impl Journal {
    pub(super) fn writes_today(&self, now_ms: i64) -> u32 {
        self.state.daily.get(&utc_day(now_ms)).copied().unwrap_or(0)
    }

    pub(super) fn count_write(&mut self, now_ms: i64) {
        let today = utc_day(now_ms);
        self.state.daily.retain(|day, _| *day == today);
        *self.state.daily.entry(today).or_insert(0) += 1;
    }

    pub(super) fn refuse(&mut self, request: &OutcomeIssueRequest, code: &str, now_ms: i64) {
        self.state.refusals.push(Refusal {
            at_ms: now_ms,
            repository: request.repository.clone(),
            fingerprint: request.fingerprint.clone(),
            code: code.into(),
        });
        let excess = self.state.refusals.len().saturating_sub(REFUSALS_KEPT);
        self.state.refusals.drain(..excess);
    }
}

pub(super) fn result(
    request: &OutcomeIssueRequest,
    action: OutcomeIssueAction,
    issue: Option<(u64, String)>,
    code: Option<&'static str>,
    message: String,
    operation_ids: Vec<i64>,
) -> OutcomeIssueResult {
    let (issue_number, issue_url) = match issue {
        Some((number, url)) => (Some(number), Some(url)),
        None => (None, None),
    };
    OutcomeIssueResult {
        schema: OUTCOME_ISSUE_SCHEMA,
        repository: request.repository.clone(),
        fingerprint: request.fingerprint.clone(),
        action,
        issue_number,
        issue_url,
        code,
        message,
        operation_ids,
    }
}
