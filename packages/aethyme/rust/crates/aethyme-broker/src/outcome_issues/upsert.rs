//! Creating, commenting on or resolving an outcome issue.

use super::*;

/// Open, update or resolve the issue for one outcome fingerprint.
///
/// `run_dir` holds the journal and its lock (normally the primary
/// repository's `.aethyme/run`). The caller supplies the trusted policy and
/// the GitHub runner; [`upsert_outcome_issue_for_repository`] wires both for
/// a repository checkout.
pub fn upsert_outcome_issue(
    run_dir: &Path,
    policy: &AutomationIssuesPolicy,
    gh: &mut dyn OutcomeIssueGh,
    request: &OutcomeIssueRequest,
    now_ms: i64,
) -> Result<OutcomeIssueResult, OutcomeIssueError> {
    if !valid_fingerprint(&request.fingerprint) {
        return Err(OutcomeIssueError::InvalidFingerprint(
            request.fingerprint.clone(),
        ));
    }
    if !valid_repository(&request.repository) {
        return Err(OutcomeIssueError::InvalidRepository(
            request.repository.clone(),
        ));
    }
    if !request.resolve && request.body.as_deref().is_none_or(|b| b.trim().is_empty()) {
        return Err(OutcomeIssueError::InvalidRequest(
            "an upsert needs a non-empty body (--body-file); only --resolve may omit it".into(),
        ));
    }
    if !request.resolve && issue_title(&request.title).is_empty() {
        return Err(OutcomeIssueError::InvalidRequest(
            "an upsert needs a non-empty --title".into(),
        ));
    }
    std::fs::create_dir_all(run_dir).map_err(|source| OutcomeIssueError::Io {
        action: "create",
        path: run_dir.to_path_buf(),
        source,
    })?;
    let lock_path = run_dir.join(LOCK_FILE);
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(|source| OutcomeIssueError::Io {
            action: "open",
            path: lock_path.clone(),
            source,
        })?;
    let _lock = crate::file_lock::ExclusiveFileLock::acquire(lock_file).map_err(|source| {
        OutcomeIssueError::Io {
            action: "lock",
            path: lock_path,
            source,
        }
    })?;
    let mut journal = Journal::load(run_dir)?;

    let refuse = |journal: &mut Journal, code: &'static str, message: String| {
        journal.refuse(request, code, now_ms);
        journal.save()?;
        Ok::<_, OutcomeIssueError>(result(
            request,
            OutcomeIssueAction::Refused,
            None,
            Some(code),
            message,
            Vec::new(),
        ))
    };

    if !policy.allow {
        return refuse(
            &mut journal,
            "automation_issues_denied",
            format!(
                "repository policy {AUTOMATION_ISSUES_POLICY_KEY} is not \"allow\" on the default \
                 branch; nothing was written to GitHub. Set `issues = \"allow\"` under \
                 `[automation]` in .aethyme/config.toml to opt in"
            ),
        );
    }
    if let Some(label) = request
        .labels
        .iter()
        .find(|label| !policy.labels.contains(label))
    {
        return refuse(
            &mut journal,
            "label_not_allowed",
            format!(
                "label {label:?} is not in [automation] issue_labels; nothing was written to GitHub"
            ),
        );
    }

    let known = journal.entry(request).issue_number;
    // An interrupted create: adopt the issue it made, or wait out the search
    // index before allowing another. Never assume it failed.
    if let Some(pending) = journal.entry(request).pending.clone()
        && pending.action == "create"
    {
        match find_open(gh, request, known)? {
            Some(issue) => {
                let entry = journal.entry(request);
                entry.issue_number = Some(issue.number);
                entry.issue_url = Some(issue.url);
                entry.pending = None;
                journal.save()?;
            }
            None if now_ms - pending.at_ms < PENDING_CREATE_GRACE_MS => {
                return refuse(
                    &mut journal,
                    "reconciliation_pending",
                    "an earlier create for this fingerprint has an unknown outcome and its issue \
                     is not visible yet; retry after the search index catches up"
                        .into(),
                );
            }
            None => {
                journal.entry(request).pending = None;
                journal.save()?;
            }
        }
    }

    let known = journal.entry(request).issue_number;
    let open = find_open(gh, request, known)?;

    if request.resolve {
        let Some(issue) = open else {
            let entry = journal.entry(request);
            entry.issue_number = None;
            entry.issue_url = None;
            journal.save()?;
            return Ok(result(
                request,
                OutcomeIssueAction::NothingToResolve,
                None,
                None,
                "no open issue for this fingerprint; nothing to resolve".into(),
                Vec::new(),
            ));
        };
        journal.entry(request).pending = Some(Pending {
            action: "resolve".into(),
            at_ms: now_ms,
        });
        journal.save()?;
        let mut operations = Vec::new();
        operations.extend(
            gh.comment(
                &request.repository,
                issue.number,
                &resolve_comment(request.body.as_deref()),
            )
            .map_err(OutcomeIssueError::Gh)?,
        );
        operations.extend(
            gh.close(&request.repository, issue.number)
                .map_err(OutcomeIssueError::Gh)?,
        );
        let entry = journal.entry(request);
        entry.pending = None;
        entry.issue_number = None;
        entry.issue_url = None;
        entry.last_comment_ms = None;
        journal.save()?;
        return Ok(result(
            request,
            OutcomeIssueAction::Resolved,
            Some((issue.number, issue.url)),
            None,
            format!("closed #{}", issue.number),
            operations,
        ));
    }

    let body = request.body.as_deref().unwrap_or_default();
    if let Some(issue) = open {
        let interval_ms = policy.comment_interval_minutes as i64 * 60_000;
        let entry = journal.entry(request);
        entry.issue_number = Some(issue.number);
        entry.issue_url = Some(issue.url.clone());
        if entry
            .last_comment_ms
            .is_some_and(|last| now_ms - last < interval_ms)
        {
            journal.save()?;
            return Ok(result(
                request,
                OutcomeIssueAction::RateLimited,
                Some((issue.number, issue.url)),
                None,
                format!(
                    "#{} is open and was updated within {} minutes; not commenting again",
                    issue.number, policy.comment_interval_minutes
                ),
                Vec::new(),
            ));
        }
        if journal.writes_today(now_ms) >= policy.per_day {
            return refuse(
                &mut journal,
                "daily_budget_exhausted",
                format!(
                    "[automation] issues_per_day ({}) is spent for today; nothing was written",
                    policy.per_day
                ),
            );
        }
        // A comment that may or may not have landed is harmless to skip: the
        // next one after the interval carries the same news.
        let entry = journal.entry(request);
        entry.last_comment_ms = Some(now_ms);
        journal.count_write(now_ms);
        journal.save()?;
        let operation = gh
            .comment(&request.repository, issue.number, &repeat_comment(body))
            .map_err(OutcomeIssueError::Gh)?;
        return Ok(result(
            request,
            OutcomeIssueAction::Commented,
            Some((issue.number, issue.url)),
            None,
            format!("commented on #{}", issue.number),
            operation.into_iter().collect(),
        ));
    }

    if journal.writes_today(now_ms) >= policy.per_day {
        return refuse(
            &mut journal,
            "daily_budget_exhausted",
            format!(
                "[automation] issues_per_day ({}) is spent for today; nothing was written",
                policy.per_day
            ),
        );
    }
    journal.entry(request).pending = Some(Pending {
        action: "create".into(),
        at_ms: now_ms,
    });
    journal.count_write(now_ms);
    journal.save()?;
    let (issue, operation) = gh
        .create(
            &request.repository,
            &issue_title(&request.title),
            &issue_body(&request.fingerprint, body),
            &request.labels,
        )
        .map_err(OutcomeIssueError::Gh)?;
    let entry = journal.entry(request);
    entry.pending = None;
    entry.issue_number = Some(issue.number);
    entry.issue_url = Some(issue.url.clone());
    entry.last_comment_ms = Some(now_ms);
    journal.save()?;
    Ok(result(
        request,
        OutcomeIssueAction::Created,
        Some((issue.number, issue.url)),
        None,
        format!("opened #{}", issue.number),
        operation.into_iter().collect(),
    ))
}
