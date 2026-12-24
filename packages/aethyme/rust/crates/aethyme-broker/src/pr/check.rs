//! Checking one pull request for follow-up work.

use super::*;

pub fn check_pr_followup(
    broker: &mut Broker,
    options: PrCheckOptions,
) -> Result<PrCheckReport, BrokerOpError> {
    let main_root = broker.main_root_path();
    let head_branch = broker.repo_handle().current_branch()?;
    let Some(pr_value) = load_pr(&main_root, &head_branch, &options)? else {
        return Ok(no_open_pr_report(&options.target_branch, &head_branch));
    };
    let pr = pr_summary(&pr_value);
    let marker = marker_from_body(str_value(&pr_value, "body").unwrap_or_default());
    let checked_activity = marker != PrMarker::ThumbsUp;
    let comments = if checked_activity {
        activity_items(&pr_value, "comments", "comment")
    } else {
        Vec::new()
    };
    let reviews = if checked_activity {
        activity_items(&pr_value, "reviews", "review")
    } else {
        Vec::new()
    };
    let checks = if checked_activity {
        check_runs(&pr_value)
    } else {
        Vec::new()
    };
    let failing_checks = checks
        .iter()
        .filter(|check| check_is_failing(check))
        .cloned()
        .collect::<Vec<_>>();
    let activity_fingerprint = if checked_activity {
        Some(activity_fingerprint(&comments, &reviews, &checks))
    } else {
        None
    };
    let previous = broker
        .store()
        .pr_watch_state(&options.target_branch, pr.number)?;
    let previous_fingerprint = previous
        .as_ref()
        .map(|state| state.activity_fingerprint.clone());
    let new_activity = checked_activity
        && activity_fingerprint
            .as_ref()
            .map(|fingerprint| previous_fingerprint.as_deref() != Some(fingerprint.as_str()))
            .unwrap_or(false);
    let has_actionable_surface =
        !comments.is_empty() || !reviews.is_empty() || !failing_checks.is_empty();
    let should_dispatch = checked_activity && new_activity && has_actionable_surface;
    let decision = decision(marker, checked_activity, new_activity, should_dispatch);

    let prompt = if should_dispatch {
        Some(render_agent_prompt(
            &options,
            &pr,
            &comments,
            &reviews,
            &failing_checks,
        ))
    } else {
        None
    };
    let prompt_path = match prompt.as_deref() {
        Some(prompt) => Some(write_prompt(&main_root, pr.number, options.now_ms, prompt)?),
        None => None,
    };
    let dispatch = if should_dispatch {
        dispatch_to_agent(broker, &options, &pr, prompt_path.as_ref())?
    } else {
        PrDispatchReport {
            status: PrDispatchStatus::NotNeeded,
            session_id: None,
            prompt_path: prompt_path.as_deref().map(path_string),
            command: None,
            message: decision.summary.clone(),
        }
    };

    if should_persist_cursor(should_dispatch, options.dispatch) {
        broker.store().upsert_pr_watch_state(&NewPrWatchState {
            target_branch: options.target_branch.clone(),
            pr_number: pr.number,
            activity_fingerprint: activity_fingerprint.clone().unwrap_or_else(|| {
                previous
                    .as_ref()
                    .map(|state| state.activity_fingerprint.clone())
                    .unwrap_or_default()
            }),
            marker: marker.as_str().to_string(),
            last_dispatch_at: if matches!(
                dispatch.status,
                PrDispatchStatus::ExistingSessionPromptReady | PrDispatchStatus::SpawnedSession
            ) {
                Some(options.now_ms)
            } else {
                previous.as_ref().and_then(|state| state.last_dispatch_at)
            },
            last_agent_session_id: dispatch.session_id.or_else(|| {
                previous
                    .as_ref()
                    .and_then(|state| state.last_agent_session_id)
            }),
        })?;
    }

    let next_commands = next_commands(&options, &decision);

    Ok(PrCheckReport {
        target_branch: options.target_branch,
        head_branch,
        pr: Some(pr),
        marker,
        checked_activity,
        previous_fingerprint,
        activity_fingerprint,
        new_activity,
        comments,
        reviews,
        checks,
        failing_checks,
        decision,
        prompt_path: prompt_path.as_deref().map(path_string),
        dispatch,
        next_commands,
    })
}

pub(super) fn should_persist_cursor(should_dispatch: bool, dispatch_requested: bool) -> bool {
    !should_dispatch || dispatch_requested
}

fn no_open_pr_report(target_branch: &str, head_branch: &str) -> PrCheckReport {
    PrCheckReport {
        target_branch: target_branch.to_string(),
        head_branch: head_branch.to_string(),
        pr: None,
        marker: PrMarker::None,
        checked_activity: false,
        previous_fingerprint: None,
        activity_fingerprint: None,
        new_activity: false,
        comments: Vec::new(),
        reviews: Vec::new(),
        checks: Vec::new(),
        failing_checks: Vec::new(),
        decision: PrDecision {
            status: PrDecisionStatus::NoOpenPr,
            should_check_activity: false,
            should_dispatch: false,
            summary: format!(
                "no open PR found for branch {head_branch:?} targeting {target_branch:?}"
            ),
        },
        prompt_path: None,
        dispatch: PrDispatchReport {
            status: PrDispatchStatus::NotNeeded,
            session_id: None,
            prompt_path: None,
            command: None,
            message: "no open PR to inspect".into(),
        },
        next_commands: vec![format!(
            "gh pr list --state open --base {} --head {}",
            shell_word(target_branch),
            shell_word(head_branch)
        )],
    }
}
