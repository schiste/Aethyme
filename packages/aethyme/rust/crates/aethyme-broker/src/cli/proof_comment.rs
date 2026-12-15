//! `proof comment`: post or update the proof lane's summary on a session's
//! pull request. The comment is rendered from the ledger; the write goes
//! through the coordinated GitHub operation lane, never a direct `gh` write.

use super::proof_input::{main_root, session_facts};
use super::*;
use crate::proof_lane::{self, ProofConfig};

/// The `comments` array of the pull request, read with `gh` (read-only).
fn list_comments(
    root: &std::path::Path,
    repository: &str,
    pr: i64,
) -> Result<Vec<serde_json::Value>, UsageError> {
    let output = std::process::Command::new("gh")
        .current_dir(root)
        .args(["pr", "view", &pr.to_string(), "--repo", repository])
        .args(["--json", "comments"])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| UsageError::Message(format!("cannot run gh: {error}")))?;
    if !output.status.success() {
        return Err(UsageError::Message(format!(
            "cannot list comments of {repository}#{pr}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| UsageError::Message(format!("cannot parse the comment list: {error}")))?;
    Ok(json["comments"].as_array().cloned().unwrap_or_default())
}

/// Render the comment for `session_id` and upsert it. Returns the JSON
/// result (`aethyme.proof-comment/v1`).
pub(super) fn post(
    config: &ProofConfig,
    main_root: &std::path::Path,
    session_id: i64,
    pr_override: Option<i64>,
) -> Result<serde_json::Value, UsageError> {
    let facts = session_facts(session_id)?;
    let pr = pr_override
        .or_else(|| facts.pr.and_then(|pr| i64::try_from(pr).ok()))
        .ok_or_else(|| {
            UsageError::Message("the session has no pull request; pass --pr <number>".into())
        })?;
    let repo = crate::GitRepo::discover(&facts.checkout).map_err(|error| {
        UsageError::Message(format!("cannot open the session checkout: {error}"))
    })?;
    let repository = repo
        .resolve_remote_target("origin", None)
        .map_err(|error| UsageError::Message(format!("cannot resolve origin: {error}")))?
        .display_slug;
    let head = repo.resolve_ref("HEAD");
    let body = proof_lane::comment_body(
        config,
        main_root,
        session_id,
        u64::try_from(pr).ok(),
        head.as_deref(),
    );
    let _span = crate::phase_telemetry::span("proof_comment_upsert");
    let comments = list_comments(main_root, &repository, pr)?;
    let upsert = proof_lane::choose_comment(&comments, &body).map_err(UsageError::Message)?;
    let status = match upsert {
        proof_lane::Upsert::Create => "created",
        proof_lane::Upsert::Update(_) => "updated",
        proof_lane::Upsert::Unchanged(_) => "unchanged",
    };
    let mut operation_id = None;
    if let Some((args, reason)) = proof_lane::comment_gh_call(&upsert, body, pr, &repository) {
        let mut broker = open_broker(false)?;
        let report = broker
            .run_coordinated_operation(crate::CoordinatedCommand {
                session_id,
                provider: crate::OperationProvider::Github,
                repository: Some(repository.clone()),
                resolved_target: None,
                scope: Some(format!("pr/{pr}")),
                declared_effect: Some(crate::OperationEffect::Write),
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some(reason),
                args,
            })
            .map_err(to_usage)?;
        if !report.command_success {
            return Err(UsageError::Message(format!(
                "the coordinated GitHub write failed: {}",
                report.stderr.trim()
            )));
        }
        operation_id = Some(report.operation.id);
    }
    Ok(serde_json::json!({
        "schema": "aethyme.proof-comment/v1",
        "status": status,
        "repository": repository,
        "pr": pr,
        "operation_id": operation_id,
    }))
}

pub(super) fn run_comment(parsed: &Parsed) -> Result<(), UsageError> {
    let session_id = parsed
        .session
        .ok_or_else(|| UsageError::Message("proof comment requires --session <id>".into()))?;
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    let main_root = main_root(&cwd)?;
    let config = ProofConfig::load(&main_root).map_err(UsageError::Message)?;
    if !config.enabled {
        let value = serde_json::json!({"schema": "aethyme.proof-comment/v1", "status": "disabled"});
        return super::proof::print(parsed.json, &value, || {
            "Proof lane is disabled ([proof] enabled = false).".into()
        });
    }
    let value = post(&config, &main_root, session_id, parsed.pr_number)?;
    super::proof::print(parsed.json, &value, || {
        format!(
            "Proof comment {} on {}#{}.",
            value["status"].as_str().unwrap_or("?"),
            value["repository"].as_str().unwrap_or("?"),
            value["pr"]
        )
    })
}
