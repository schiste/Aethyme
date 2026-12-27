//! Reporting one outcome to notes and issues.

use super::*;

/// Carry out what `rules` declare for one report. `repository` is the
/// origin's GitHub `owner/name`; without one the issue steps are skipped.
pub fn report_outcome(
    broker: &mut Broker,
    rules: &[OutcomeRule],
    repository: Option<&str>,
    request: &OutcomeReportRequest,
    issues: &mut dyn OutcomeIssueSink,
    now_ms: i64,
) -> Result<OutcomeReport, OutcomeReportError> {
    let rule = rules
        .iter()
        .find(|rule| rule.source == request.source)
        .ok_or_else(|| OutcomeReportError::NoRule(request.source.clone()))?;
    if let Some(key) = request.key.as_deref()
        && (key.is_empty()
            || key.len() > 64
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
    {
        return Err(OutcomeReportError::InvalidRequest(format!(
            "--key {key:?} must be 1-64 of A-Z a-z 0-9 . _ -"
        )));
    }
    let fingerprint = outcome_fingerprint(&rule.source, request.key.as_deref());
    let mut actions = Vec::new();
    let mut owners = Vec::new();
    let mut issue = None;

    if !request.failed {
        if rule.issue {
            match repository {
                Some(repository) => {
                    let result = issues.upsert(
                        broker,
                        &OutcomeIssueRequest {
                            repository: repository.to_string(),
                            fingerprint: fingerprint.clone(),
                            title: String::new(),
                            body: request.body.clone(),
                            labels: Vec::new(),
                            resolve: true,
                        },
                    );
                    actions.push(issue_record("resolve", &result));
                    issue = result.ok();
                }
                None => actions.push(record(
                    "resolve",
                    "skipped",
                    None,
                    Some("no_github_origin".into()),
                    None,
                )),
            }
        }
    } else {
        let title = request
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .ok_or_else(|| {
                OutcomeReportError::InvalidRequest("a failure requires --title".into())
            })?;
        let mut unowned = 0;
        if rule.notify_owners {
            match request.commits.as_deref() {
                Some(range) => match broker.owners(range, &rule.paths, now_ms) {
                    Ok(report) => {
                        unowned = report.unowned.len();
                        actions.push(record(
                            "owners",
                            "done",
                            Some(range.to_string()),
                            None,
                            Some(format!(
                                "{} owner(s), {} live",
                                report.owners.len(),
                                report.owners.iter().filter(|owner| owner.live).count()
                            )),
                        ));
                        owners = report.owners;
                    }
                    Err(error) => actions.push(record(
                        "owners",
                        "failed",
                        Some(range.to_string()),
                        None,
                        Some(error.to_string()),
                    )),
                },
                None => actions.push(record(
                    "owners",
                    "skipped",
                    None,
                    Some("no_commits".into()),
                    Some("the rule notifies owners but no --commits range was reported".into()),
                )),
            }
        }
        if rule.issue {
            match repository {
                Some(repository) => {
                    let body = format!(
                        "{}{}",
                        request.body.as_deref().unwrap_or(title),
                        owners_section(&owners, unowned)
                    );
                    let result = issues.upsert(
                        broker,
                        &OutcomeIssueRequest {
                            repository: repository.to_string(),
                            fingerprint: fingerprint.clone(),
                            title: title.to_string(),
                            body: Some(body),
                            labels: rule.labels.clone(),
                            resolve: false,
                        },
                    );
                    actions.push(issue_record("issue", &result));
                    issue = result.ok();
                }
                None => actions.push(record(
                    "issue",
                    "skipped",
                    None,
                    Some("no_github_origin".into()),
                    None,
                )),
            }
        }
        let tracked = match issue.as_ref() {
            Some(result) if result.issue_url.is_some() => {
                format!(
                    "tracked in {}",
                    result.issue_url.as_deref().unwrap_or_default()
                )
            }
            Some(result) => format!("no issue filed ({})", result.code.unwrap_or("not written")),
            None if rule.issue => "no issue filed".to_string(),
            None => "no issue kept for this outcome".to_string(),
        };
        let sender = outcome_note_sender(&rule.source);
        let suffix = format!(" — {tracked}");
        let budget = crate::SESSION_NOTE_MAX_BYTES.saturating_sub(suffix.len());
        let message = format!("{}{suffix}", cut(title, budget));
        for owner in owners.iter().filter(|owner| owner.live) {
            let target = Some(format!("session {}", owner.session_id));
            match broker.send_automation_note(
                &sender,
                owner.session_id,
                &message,
                Some(&fingerprint),
            ) {
                Ok(sent) => actions.push(record(
                    "note",
                    if sent.deduplicated {
                        "deduplicated"
                    } else {
                        "done"
                    },
                    target,
                    None,
                    None,
                )),
                Err(error) => actions.push(record(
                    "note",
                    "failed",
                    target,
                    None,
                    Some(error.to_string()),
                )),
            }
        }
    }

    let report = OutcomeReport {
        schema: OUTCOME_REPORT_SCHEMA,
        source: rule.source.clone(),
        state: if request.failed {
            "failed"
        } else {
            "recovered"
        },
        fingerprint,
        issue,
        owners,
        actions,
    };
    let payload = serde_json::json!({
        "source": report.source,
        "state": report.state,
        "fingerprint": report.fingerprint,
        "actions": report
            .actions
            .iter()
            .map(|action| serde_json::json!({
                "kind": action.kind,
                "status": action.status,
                "code": action.code,
            }))
            .collect::<Vec<_>>(),
    })
    .to_string();
    crate::warn_unrecorded(
        "record an automation outcome report",
        broker
            .store()
            .append_event("automation.outcome.reported", None, Some(&payload)),
    );
    Ok(report)
}
