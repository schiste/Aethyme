//! What status says about a checkout that is behind.

use super::*;

pub(super) fn human_age(ms: i64) -> String {
    let minutes = ms.max(0) / 60_000;
    if minutes < 120 {
        format!("{minutes} min")
    } else if minutes < 48 * 60 {
        format!("{} h", minutes / 60)
    } else {
        format!("{} d", minutes / (24 * 60))
    }
}

/// `main-checkout.behind`: the primary checkout is behind its default branch
/// by more than the configured threshold, or the timer lane's fetch has been
/// failing that long. Read from the recorded state; Git is asked only to refresh
/// a HEAD that moved, and about a checkout recorded on no branch.
pub(crate) fn status_advice(
    store: &crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> Vec<crate::StatusAdvice> {
    interrupted_advice(main_root)
        .into_iter()
        .chain(behind_advice(store, main_root, now_ms))
        .collect()
}

pub(super) fn behind_advice(
    store: &crate::BrokerStore,
    main_root: &Path,
    now_ms: i64,
) -> Option<crate::StatusAdvice> {
    let state = load_current_state(store, main_root, now_ms)?;
    if state_detached_by_jj(&state, main_root) {
        return None;
    }
    let (config, config_problem) = load_config(main_root);
    let reason = behind_verdict(&state, &config, now_ms)?;
    let stuck = stuck_verdict(&state, &config, now_ms);
    let root_text = main_root.to_string_lossy().into_owned();
    let quoted_root = crate::broker::shell_quote(&root_text);
    let upstream = state
        .upstream_ref
        .clone()
        .unwrap_or_else(|| "its upstream".into());
    let behind = state.behind.unwrap_or(0);
    let since = state
        .last_sync_at
        .map(|at| format!("last synced {} ago", human_age(now_ms - at)))
        .unwrap_or_else(|| "never synced by the broker".into());
    let path_count = state.blocking_paths.len() as u64 + state.blocking_paths_omitted;
    let stuck_prefix = stuck.map_or_else(String::new, |held_ms| {
        format!(
            "main checkout is stuck: held ({reason}) for {} and {behind} commit(s) behind {upstream}; it does not move by itself. ",
            human_age(held_ms)
        )
    });
    let detached = left_its_branch(&state).then(|| left_branch_recovery(main_root));
    let summary = if let Some((operation, _)) = &detached {
        format!(
            "main checkout is on no branch (detached){operation}, so it no longer follows its default branch ({since}). Someone switched it by hand or by mistake: ask its owner before restoring it, and read code in your session worktree, not the main checkout"
        )
    } else {
        format!(
            "{stuck_prefix}main checkout is {behind} commit(s) behind {upstream} ({since}); held: {reason}{}. Read code in your session worktree, not the main checkout",
            if path_count > 0 {
                format!(
                    " by {path_count} path(s): {}{}",
                    state.blocking_paths.join(", "),
                    if state.blocking_paths_omitted > 0 {
                        format!(" (and {} more)", state.blocking_paths_omitted)
                    } else {
                        String::new()
                    }
                )
            } else if let (Some(_), Some(detail)) = (state.blocking_session_id, &state.detail) {
                format!(": {detail}")
            } else {
                String::new()
            }
        )
    };
    let mut evidence = vec![
        format!("checkout: {root_text}"),
        format!("branch: {}", state.branch.as_deref().unwrap_or("unknown")),
        format!(
            "behind: {behind}; ahead: {}",
            state.ahead.map_or("unknown".into(), |n| n.to_string())
        ),
        format!("reason: {reason}"),
    ];
    if let Some(at) = state.last_sync_at {
        evidence.push(format!("last_sync_at: {at}"));
    }
    if let Some(at) = state.last_attempt_at {
        evidence.push(format!(
            "last_attempt_at: {at} ({})",
            state.trigger.as_deref().unwrap_or("unknown trigger")
        ));
    }
    if let Some(detail) = &state.detail {
        evidence.push(format!("detail: {detail}"));
    }
    if let Some(session) = state.blocking_session_id {
        evidence.push(format!("blocking session: {session}"));
    }
    for path in &state.blocking_paths {
        evidence.push(format!("blocking path: {path}"));
    }
    if state.blocking_paths_omitted > 0 {
        evidence.push(format!(
            "blocking paths not listed: {}",
            state.blocking_paths_omitted
        ));
    }
    if state.fetch_failures > 0 {
        evidence.push(format!(
            "fetch failures in a row: {}{}",
            state.fetch_failures,
            state
                .fetch_error
                .as_deref()
                .map(|error| format!(" ({error})"))
                .unwrap_or_default()
        ));
    }
    if let Some(problem) = config_problem {
        evidence.push(format!("config: {problem}"));
    }
    let mut commands = Vec::new();
    if let Some(command) = &state.next_command {
        commands.push(command.clone());
    }
    if let Some((_, Some(command))) = detached {
        commands.push(command);
    }
    match reason {
        "local_changes_overlap" if !state.blocking_paths.is_empty() => {
            commands.push(format!(
                "git -C {quoted_root} diff --stat -- {}",
                state
                    .blocking_paths
                    .iter()
                    .map(|path| crate::broker::shell_quote(path.as_str()))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        "fetch_failed" => {
            if let Some((remote, branch)) = upstream.split_once('/') {
                commands.push(format!(
                    "git -C {quoted_root} fetch {} {}",
                    crate::broker::shell_quote(remote),
                    crate::broker::shell_quote(branch)
                ));
            }
        }
        "disabled" => {
            commands.push("set [main_checkout] auto_sync = true in .aethyme/config.toml".into())
        }
        "live_session" => {
            if let Some(session) = state.blocking_session_id {
                commands.push(format!("aethyme broker status --session {session}"));
                commands.push(format!(
                    "aethyme broker finish --session {session}   # once that session's work is done, so the checkout can move"
                ));
            }
        }
        _ => {}
    }
    if stuck.is_some() {
        commands.extend(stuck_recovery_commands(&state));
        if reason == "local_changes_overlap" && !state.blocking_paths.is_empty() {
            evidence.push(format!(
                "if these paths are regenerable output, declare them as owner policy instead: [main_checkout] regenerable_outputs = [{}] in .aethyme/config.toml",
                state
                    .blocking_paths
                    .iter()
                    .map(|path| format!("{path:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        evidence.push(format!(
            "stuck: held at least {} (thresholds: {} h, {} commits; [main_checkout] stuck_hold_hours, stuck_behind_commits)",
            stuck.map_or_else(String::new, human_age),
            config.stuck_hold_hours,
            config.stuck_behind_commits
        ));
    }
    commands.push("aethyme broker status --full --json".into());
    let mut seen = std::collections::BTreeSet::new();
    commands.retain(|command| seen.insert(command.clone()));
    Some(crate::StatusAdvice {
        id: ADVICE_ID,
        severity: if stuck.is_some() {
            crate::StatusAdviceSeverity::Blocked
        } else {
            crate::StatusAdviceSeverity::Warning
        },
        reason: if left_its_branch(&state) {
            "the primary checkout was moved off its branch, so it no longer follows the remote default branch and tools that expect a branch there can refuse to run"
        } else if stuck.is_some() {
            "the primary checkout is held and trails its remote default branch past the stuck threshold; it will not move until its hold is resolved"
        } else {
            "the primary checkout trails its remote default branch, so anything reading it sees stale code"
        },
        summary,
        session_id: None,
        queue_entry_id: None,
        evidence,
        commands,
    })
}
