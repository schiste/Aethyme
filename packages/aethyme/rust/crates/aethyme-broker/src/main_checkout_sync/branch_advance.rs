//! One attempt to fast-forward the main checkout: this moves its branch.

use super::*;

/// [`attempt`] with the test hook [`move_step`] runs between its tree and
/// ref updates.
pub(crate) fn attempt_with(
    checkout: &GitRepo,
    main_root: &Path,
    options: AttemptOptions,
    between: &mut dyn FnMut() -> bool,
) -> Attempt {
    let mut observed = Observed::default();
    let root_text = main_root.to_string_lossy().into_owned();
    let quoted_root = crate::broker::shell_quote(&root_text);
    let status_command = format!("git -C {quoted_root} status --short --branch");
    let held = |observed: Observed, reason, message: &str, command: &str| Attempt {
        outcome: SyncOutcome::Held(Hold {
            reason,
            message: message.to_string(),
            command: command.to_string(),
            paths: Vec::new(),
        }),
        observed,
        overlap_check: None,
        fast_forward: None,
    };

    let Ok(branch) = checkout.current_branch() else {
        return held(
            observed,
            SyncReason::InspectionFailed,
            "could not determine the current branch",
            &status_command,
        );
    };
    if branch == "HEAD" {
        return held(
            observed,
            SyncReason::Detached,
            "the checkout is detached",
            &status_command,
        );
    }
    observed.branch = Some(branch.clone());
    match checkout.in_progress_operation() {
        Ok(None) => {}
        Ok(Some(operation)) => {
            return held(
                observed,
                SyncReason::OperationInProgress,
                operation,
                &status_command,
            );
        }
        Err(_) => {
            return held(
                observed,
                SyncReason::InspectionFailed,
                "could not verify that no Git operation is in progress",
                &status_command,
            );
        }
    }
    // A session adopted on the primary checkout means an agent works in it:
    // moving HEAD under that agent is never this attempt's decision.
    match adopted_session_hold(main_root) {
        Ok(None) => {}
        Ok(Some(in_use)) => {
            let session = in_use.session_id;
            let age = human_age(crate::clock::epoch_ms() - in_use.last_activity_at);
            observed.blocking_session_id = Some(session);
            return held(
                observed,
                SyncReason::LiveSession,
                &format!(
                    "live broker session {session} works in this checkout ({}; last activity {age} ago)",
                    in_use.why
                ),
                &format!("aethyme broker status --session {session}"),
            );
        }
        Err(()) => {
            return held(
                observed,
                SyncReason::InspectionFailed,
                "could not verify that no live broker session works in this checkout",
                "aethyme broker status",
            );
        }
    }
    // An interrupted move is resolved before anything else: never report
    // Current and never start a move while one is unresolved.
    match read_marker(main_root) {
        Ok(None) => {}
        Ok(Some(marker)) => match resolve_marker(checkout, main_root, &marker) {
            Recovery::Cleared(kind) => {
                crate::phase_telemetry::add(
                    if kind == "finished" {
                        "main_checkout_marker_finished"
                    } else {
                        "main_checkout_marker_rolled_back"
                    },
                    Duration::ZERO,
                );
            }
            Recovery::Hold(reason, message) => {
                crate::phase_telemetry::add("main_checkout_marker_unresolved", Duration::ZERO);
                let command = interrupted_commands(main_root, Some(&marker)).remove(0);
                return held(observed, reason, &message, &command);
            }
        },
        Err(error) => {
            let command = interrupted_commands(main_root, None).remove(2);
            return held(observed, SyncReason::Interrupted, &error, &command);
        }
    }
    let Some((upstream_ref, upstream_commit)) = checkout.tracking_upstream() else {
        return Attempt {
            outcome: SyncOutcome::NoUpstream,
            observed,
            overlap_check: None,
            fast_forward: None,
        };
    };
    observed.upstream_ref = Some(upstream_ref.clone());
    observed.upstream_head = Some(upstream_commit.clone());
    let default_ref = checkout
        .upstream_default()
        .map_or_else(|| upstream_ref.clone(), |(reference, _)| reference);
    let default_branch = default_ref
        .split_once('/')
        .map_or(default_ref.as_str(), |(_, branch)| branch)
        .to_string();
    if default_ref != upstream_ref || branch != default_branch {
        return held(
            observed,
            SyncReason::NotOnDefaultBranch,
            &format!(
                "the checkout is on {branch} (tracking {upstream_ref}), not on the default branch {default_ref}"
            ),
            &format!(
                "git -C {quoted_root} switch {}",
                crate::broker::shell_quote(&default_branch)
            ),
        );
    }
    let Ok(head) = checkout.head_commit() else {
        return held(
            observed,
            SyncReason::InspectionFailed,
            "could not determine the checkout HEAD",
            &status_command,
        );
    };
    observed.head = Some(head.clone());
    if head == upstream_commit {
        observed.behind = Some(0);
        observed.ahead = Some(0);
        return Attempt {
            outcome: SyncOutcome::Current,
            observed,
            overlap_check: None,
            fast_forward: None,
        };
    }
    observed.behind = checkout.commit_count_between(&head, &upstream_commit).ok();
    observed.ahead = checkout.commit_count_between(&upstream_commit, &head).ok();
    if checkout.is_ancestor(&upstream_commit, &head) {
        let range = format!("{upstream_ref}..HEAD");
        return held(
            observed,
            SyncReason::LocalCommits,
            "the checkout has commits that its upstream does not contain",
            &format!(
                "git -C {quoted_root} log --oneline --decorate {}",
                crate::broker::shell_quote(&range)
            ),
        );
    }
    if !checkout.is_ancestor(&head, &upstream_commit) {
        let range = format!("HEAD...{upstream_ref}");
        return held(
            observed,
            SyncReason::LocalCommits,
            "the checkout and its upstream have diverged",
            &format!(
                "git -C {quoted_root} log --oneline --decorate --left-right {}",
                crate::broker::shell_quote(&range)
            ),
        );
    }
    let merge_command = format!(
        "git -C {quoted_root} merge --ff-only {}",
        crate::broker::shell_quote(&upstream_ref)
    );
    if !options.allow_move {
        return held(
            observed,
            SyncReason::Disabled,
            "automatic main-checkout sync is off ([main_checkout] auto_sync = false)",
            &merge_command,
        );
    }
    match (
        checkout.config_get("core.sparseCheckout").as_deref(),
        checkout.has_hidden_index_entries(),
    ) {
        (Some("true"), _) | (_, Ok(true)) => {
            return held(
                observed,
                SyncReason::HiddenLocalState,
                "sparse checkout, assume-unchanged or skip-worktree entries hide local state",
                &format!("git -C {quoted_root} ls-files -v"),
            );
        }
        (_, Err(_)) => {
            return held(
                observed,
                SyncReason::InspectionFailed,
                "could not list index entry flags",
                &status_command,
            );
        }
        _ => {}
    }
    // Local changes, read once: nothing in this attempt changes them.
    let Ok(local) = local_changes(checkout) else {
        return held(
            observed,
            SyncReason::InspectionFailed,
            "could not list the local changes",
            &status_command,
        );
    };
    observed.local_changes = Some(local.count);
    observed.broker_paths_ignored = Some(local.broker_paths_ignored);

    let mut current = head.clone();
    let mut steps = 0usize;
    let mut overlap_total = Duration::ZERO;
    let mut forward_total = Duration::ZERO;
    let mut stop: Option<Hold> = None;
    let stop_with = |reason, message: String, command: &str, paths: Vec<String>| {
        Some(Hold {
            reason,
            message,
            command: command.to_string(),
            paths,
        })
    };
    while current != upstream_commit
        && steps < options.max_steps
        && options
            .deadline
            .is_none_or(|deadline| Instant::now() < deadline)
    {
        let planned_at = Instant::now();
        let plan = {
            let _span = crate::phase_telemetry::span("main_checkout_overlap_check");
            plan_step(checkout, &current, &upstream_commit, options.step_max_paths)
        };
        let Ok((target, changes)) = plan else {
            overlap_total += planned_at.elapsed();
            stop = stop_with(
                SyncReason::InspectionFailed,
                "could not list the update's paths".into(),
                &status_command,
                Vec::new(),
            );
            break;
        };
        let paths = changes
            .iter()
            .map(|(_, path)| path.clone())
            .collect::<Vec<_>>();
        // Tracked local changes the update would touch may still be
        // Aethyme's own generated output, provably reproducible; untracked
        // and ignored files in the way always hold.
        let tracked_overlap = overlapping_paths(&paths, &local.tracked, &[]);
        let mut blocking = overlapping_paths(&paths, &[], &local.untracked)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        blocking.extend(ignored_collisions(main_root, &changes));
        let generated = judge_generated(
            checkout,
            main_root,
            &target,
            &tracked_overlap,
            &options.regenerable_outputs,
        );
        blocking.extend(generated.held.iter().map(|(path, _)| path.clone()));
        overlap_total += planned_at.elapsed();
        if !blocking.is_empty() {
            let blocking = blocking.into_iter().collect::<Vec<_>>();
            let mut message = overlap_message(&blocking);
            if !generated.held.is_empty() {
                message.push_str(&generated_hold_advice(&quoted_root, &generated.held));
            }
            stop = stop_with(
                SyncReason::LocalChangesOverlap,
                message,
                &status_command,
                blocking,
            );
            break;
        }
        if !options.allow_filters {
            match filters_apply(checkout, &paths) {
                Ok(false) => {}
                Ok(true) => {
                    stop = stop_with(
                        SyncReason::FiltersConfigured,
                        "clean/smudge filters (for example Git LFS) apply to paths the update changes, and they can run programs or reach the network; set [main_checkout] allow_filters = true to allow them".into(),
                        &merge_command,
                        Vec::new(),
                    );
                    break;
                }
                Err(_) => {
                    stop = stop_with(
                        SyncReason::InspectionFailed,
                        "could not check which filters apply to the update".into(),
                        &status_command,
                        Vec::new(),
                    );
                    break;
                }
            }
        }
        if !options.allow_dirty && local.count > 0 {
            stop = stop_with(
                SyncReason::DeferredToBackground,
                format!(
                    "{} local change(s): `status` moves only a clean checkout; the background sync or a mutating command will",
                    local.count
                ),
                &status_command,
                Vec::new(),
            );
            break;
        }
        let still_same = checkout.current_branch().ok().as_deref() == Some(branch.as_str())
            && checkout.head_commit().ok().as_deref() == Some(current.as_str())
            && checkout
                .tracking_upstream()
                .is_some_and(|(current_ref, current_commit)| {
                    current_ref == upstream_ref && current_commit == upstream_commit
                });
        if !still_same {
            stop = stop_with(
                SyncReason::ChangedDuringPreflight,
                "the checkout changed during fast-forward preflight".into(),
                &status_command,
                Vec::new(),
            );
            break;
        }
        let forward_started = Instant::now();
        let result = {
            let _span = crate::phase_telemetry::span("main_checkout_fast_forward");
            move_step_replacing(
                checkout,
                main_root,
                &branch,
                &current,
                &target,
                &generated.replace,
                between,
            )
        };
        forward_total += forward_started.elapsed();
        match result {
            StepResult::Moved => {
                crate::phase_telemetry::add("main_checkout_step", Duration::ZERO);
                current = target;
                steps += 1;
            }
            StepResult::Refused(message) => {
                stop = stop_with(
                    SyncReason::GitRefused,
                    format!(
                        "Git refused to fast-forward without touching local changes: {message}"
                    ),
                    &merge_command,
                    Vec::new(),
                );
                break;
            }
            StepResult::Interrupted => {
                stop = stop_with(
                    SyncReason::Interrupted,
                    "the move stopped between its tree update and its ref update".into(),
                    &interrupted_commands(main_root, None)[0],
                    Vec::new(),
                );
                break;
            }
            StepResult::Unresolved(message) => {
                stop = stop_with(
                    SyncReason::Interrupted,
                    message,
                    &interrupted_commands(main_root, None)[0],
                    Vec::new(),
                );
                break;
            }
        }
    }
    let overlap_check = Some(overlap_total);
    let fast_forward = (steps > 0 || forward_total > Duration::ZERO).then_some(forward_total);
    observed.head = Some(current.clone());
    observed.behind = checkout
        .commit_count_between(&current, &upstream_commit)
        .ok();
    observed.ahead = Some(0);
    if steps > 0 {
        let commits = checkout.commit_count_between(&head, &current).unwrap_or(0);
        return Attempt {
            outcome: SyncOutcome::Advanced {
                from: head,
                to: current,
                commits,
                remaining: stop,
            },
            observed,
            overlap_check,
            fast_forward,
        };
    }
    let hold = stop.unwrap_or_else(|| Hold {
        reason: SyncReason::InspectionFailed,
        message: "no step fitted in this attempt's budget".into(),
        command: status_command,
        paths: Vec::new(),
    });
    Attempt {
        outcome: SyncOutcome::Held(hold),
        observed,
        overlap_check,
        fast_forward,
    }
}
