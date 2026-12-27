//! Checks before the gates, and batch submit.

use super::*;

/// `broker submit`.
/// Refuse a submission whose tracked cross-process removals carry no contract
/// decision, before any gate starts building (#418).
///
/// Only a refusal is fatal. When the session cannot be inspected, the
/// preflight steps aside with a warning: submit reports that failure in its
/// own terms, and the contract gate on the merged tree stays authoritative.
pub(super) fn contract_preflight(
    broker: &mut crate::Broker,
    session: i64,
) -> Result<(), UsageError> {
    let inspected = (|| -> Result<Result<(), String>, String> {
        let info = broker
            .store()
            .session(session)
            .map_err(|error| format!("cannot load session {session}: {error}"))?;
        let repo_root = std::path::PathBuf::from(&info.worktree_path);
        crate::contract_check::preflight_submit_decision_with(&repo_root, || {
            let _span = crate::phase_telemetry::span("submit_contract_planning");
            let checkout = crate::GitRepo::discover(&repo_root)
                .map_err(|error| format!("cannot inspect the session worktree: {error}"))?;
            let plan = broker
                .submission_plan(session)
                .map_err(|error| format!("cannot plan the submission: {error}"))?;
            let base = checkout
                .merge_base("HEAD", &plan.integration_head)
                .map_err(|error| format!("cannot find the submission base: {error}"))?;
            let messages = plan
                .pending_owned_commit_ids()
                .iter()
                .map(|commit| checkout.commit_message(commit))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| format!("cannot read the pending commit messages: {error}"))?
                .join("\n");
            Ok((base, messages))
        })
    })();
    match inspected {
        Ok(verdict) => verdict.map_err(UsageError::Message),
        Err(reason) => {
            eprintln!(
                "warning: skipped the contract-decision preflight ({reason}); \
                 the contract gate still checks the merged tree."
            );
            Ok(())
        }
    }
}

/// `[review.file_rules]` before any gate runs: a measured blocking finding
/// refuses the submission; warnings, an invalid table and a change that could
/// not be measured are printed and never refuse.
pub(super) fn file_rules_preflight(
    broker: &crate::Broker,
    session: i64,
    json: bool,
) -> Result<Option<crate::FileRuleReport>, UsageError> {
    let report = match broker.session_file_rules(session) {
        Ok(report) => report,
        Err(reason) => {
            eprintln!("warning: skipped the [review.file_rules] check ({reason}).");
            return Ok(None);
        }
    };
    let Some(report) = report else {
        return Ok(None);
    };
    if report.blocked {
        if json {
            out!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "submitted": false,
                    "file_rules": report,
                }))?
            );
        }
        return Err(UsageError::Exit {
            message: format!("{}\nNothing was submitted.", report.refusal_message()),
            code: crate::exit_status::REFUSED,
        });
    }
    if !json {
        for line in report.warning_lines() {
            out!("Warning: {line}");
        }
    }
    Ok(Some(report))
}

pub(in super::super) fn run_submit_batch(
    parsed: Parsed,
    request: crate::merge::BatchRequest,
) -> Result<(), UsageError> {
    let id = parsed.session.ok_or_else(|| {
        UsageError::Message("submit batch requires a coordinator --session <id>".into())
    })?;
    if parsed.read_only_snapshot {
        return Err(super::super::read_only_refusal(
            &parsed,
            "broker submit batch",
            "run it from a live coordinator session",
        ));
    }
    crate::agent_hook::knowledge::refusal::checking(id);
    let result = open_broker(false)?.verify_batch(
        id,
        request,
        if parsed.no_cache {
            crate::CachePolicy::Bypass
        } else {
            crate::CachePolicy::Use
        },
    )?;
    crate::phase_telemetry::attach("batch_verification", result.metric_details());
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        out!("Batch verification {}", result.state);
        if result.state == "verified" {
            out!("{}", serde_json::to_string_pretty(&result)?);
        }
    }
    if result.state == "verified" {
        Ok(())
    } else {
        Err(UsageError::Exit {
            message: format!("batch verification {}", result.state),
            code: crate::exit_status::REFUSED,
        })
    }
}
