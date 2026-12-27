//! The entry point for a repository, and recent refusals.

use super::*;

/// The refusals the journal under `main_root/.aethyme/run` still keeps (the
/// most recent [`REFUSALS_KEPT`]), for `doctor`. A missing journal is none.
pub fn recent_outcome_issue_refusals(
    main_root: &Path,
) -> Result<Vec<OutcomeIssueRefusal>, OutcomeIssueError> {
    let run_dir = main_root.join(".aethyme").join("run");
    if !run_dir.join(STATE_FILE).exists() {
        return Ok(Vec::new());
    }
    let journal = Journal::load(&run_dir)?;
    Ok(journal
        .state
        .refusals
        .into_iter()
        .map(|refusal| OutcomeIssueRefusal {
            at_ms: refusal.at_ms,
            repository: refusal.repository,
            fingerprint: refusal.fingerprint,
            code: refusal.code,
        })
        .collect())
}

/// [`upsert_outcome_issue`] for a repository checkout: the trusted policy
/// from its default branch, the journal under its primary root's
/// `.aethyme/run`, and real `gh`. With `coordinated`, writes go through the
/// coordinated operation layer under that session.
pub fn upsert_outcome_issue_for_repository(
    repo: &crate::GitRepo,
    request: &OutcomeIssueRequest,
    coordinated: Option<(&mut crate::Broker, i64)>,
) -> Result<OutcomeIssueResult, OutcomeIssueError> {
    let policy = AutomationIssuesPolicy::load_trusted(repo).map_err(OutcomeIssueError::Policy)?;
    let main_root = repo.main_root().map_err(|error| OutcomeIssueError::Io {
        action: "resolve",
        path: repo.root().to_path_buf(),
        source: std::io::Error::other(error.to_string()),
    })?;
    let run_dir = crate::file_lock::repository_run_directory(&main_root).map_err(|source| {
        OutcomeIssueError::Io {
            action: "prepare",
            path: main_root.join(".aethyme/run"),
            source,
        }
    })?;
    let mut gh = SystemGh { coordinated };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    upsert_outcome_issue(&run_dir, &policy, &mut gh, request, now_ms)
}
