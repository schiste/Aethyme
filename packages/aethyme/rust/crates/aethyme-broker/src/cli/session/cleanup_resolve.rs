//! `broker cleanup resolve`.

use super::*;

/// `broker cleanup resolve <session-id> --archive [--confirm <sha256>]`.
fn open_cleanup_resolve_broker(read_only_snapshot: bool) -> Result<Broker, UsageError> {
    if read_only_snapshot {
        return open_broker(true);
    }
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    Ok(Broker::open_for_cleanup_resolve(&cwd)?)
}

pub(super) fn run_cleanup_resolve(parsed: Parsed) -> Result<(), UsageError> {
    let usage = "usage: aethyme broker finish cleanup resolve <session-id>... --archive [--batch] [--retire] [--allow-adopted] [--archive-ignored-directories] [--confirm <sha256>] [--json]";
    let Some((command, ids)) = parsed.positional.split_first() else {
        return Err(UsageError::Message(usage.into()));
    };
    if command != "resolve" || ids.is_empty() {
        return Err(UsageError::Message(usage.into()));
    }
    let ids: Vec<i64> = ids
        .iter()
        .map(|id| {
            id.parse()
                .map_err(|_| UsageError::Message("session IDs must be integers".into()))
        })
        .collect::<Result<_, _>>()?;
    // Reject ambiguous scope before opening state or inspecting a checkout.
    let ids = crate::cleanup_batch::validated_targets(&ids)?;
    if !parsed.archive {
        return Err(UsageError::Message(format!(
            "cleanup resolve requires --archive; {usage}"
        )));
    }
    if parsed.read_only_snapshot && parsed.confirm.is_some() {
        return Err(UsageError::Message(
            "recovery apply requires the current writable repository database".into(),
        ));
    }
    let mut broker = open_cleanup_resolve_broker(parsed.read_only_snapshot)?;
    // Pass the flag to both the plan and its `--confirm`: it is part of
    // what the digest describes.
    let _ignored_directories = parsed
        .archive_ignored_directories
        .then(crate::cleanup_resolve::ArchiveIgnoredDirectoriesScope::enter);
    if parsed.cleanup_batch || ids.len() > 1 {
        return run_cleanup_resolve_batch(&mut broker, &ids, &parsed);
    }
    let id = ids[0];
    match parsed.confirm.as_deref() {
        None => {
            let plan = if parsed.retire || parsed.allow_adopted {
                broker.cleanup_resolve_retirement_plan(id, parsed.allow_adopted)?
            } else {
                broker.cleanup_resolve_plan(id)?
            };
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                render_cleanup_resolve_plan(&plan);
            }
        }
        Some(confirm) => {
            let outcome = if parsed.retire || parsed.allow_adopted {
                broker.cleanup_resolve_retirement_apply(id, confirm, parsed.allow_adopted)?
            } else {
                broker.cleanup_resolve_apply(id, confirm)?
            };
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&outcome)?);
            } else {
                out!("Archived session {id} to {}", outcome.archive.display());
                match &outcome.cleanup_error {
                    None => out!("Removed its worktree {}.", outcome.plan.worktree_path),
                    Some(error) => out!(
                        "Warning: the archive is verified, but removing the worktree failed: {error}"
                    ),
                }
            }
        }
    }
    Ok(())
}

fn run_cleanup_resolve_batch(
    broker: &mut Broker,
    ids: &[i64],
    parsed: &Parsed,
) -> Result<(), UsageError> {
    match parsed.confirm.as_deref() {
        None => {
            let plan = broker.cleanup_resolve_batch_plan(ids, parsed.allow_adopted)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                out!(
                    "Recovery batch {}: {} exact targets",
                    plan.digest,
                    plan.targets.len()
                );
                for target in &plan.targets {
                    if target.already_removed {
                        out!(
                            "  session {}: already removed; no new removal",
                            target.session_id
                        );
                        continue;
                    }
                    match &target.blocker {
                        Some(blocker) => out!(
                            "  session {}: kept — {}",
                            target.session_id,
                            advisory_text(blocker)
                        ),
                        None => out!(
                            "  session {}: archive then retire {}; {} unlanded commits, {} of patches and preserved files",
                            target.session_id,
                            advisory_text(target.worktree_path.as_deref().unwrap_or_default()),
                            target
                                .unlanded_commits
                                .map_or_else(|| "unknown".into(), |count| count.to_string()),
                            target
                                .preserved_file_bytes
                                .map(human_bytes)
                                .unwrap_or_else(|| "unknown".into()),
                        ),
                    }
                }
                out!("  apply: {}", plan.apply_command);
            }
        }
        Some(confirm) => {
            let outcome = broker.cleanup_resolve_batch_apply(ids, confirm, parsed.allow_adopted)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&outcome)?);
            } else {
                out!(
                    "Recovery batch: {} worktrees removed; {} targets retained",
                    outcome.removed_count,
                    outcome.remaining_session_ids.len()
                );
                for result in &outcome.results {
                    if result.already_removed {
                        out!(
                            "  session {}: already removed; no new removal",
                            result.session_id
                        );
                    }
                    if let Some(error) = &result.error {
                        out!(
                            "  session {}: kept — {}",
                            result.session_id,
                            advisory_text(error)
                        );
                    }
                    if let Some(archive) = &result.outcome {
                        out!(
                            "  session {}: archive {}",
                            result.session_id,
                            advisory_text(&archive.archive.to_string_lossy())
                        );
                        if let Some(error) = &archive.cleanup_error {
                            out!(
                                "  Warning: session {} retained — {}",
                                result.session_id,
                                advisory_text(error)
                            );
                        }
                    }
                }
                if !outcome.remaining_session_ids.is_empty() {
                    out!(
                        "  next: review a new --batch plan for the remaining exact session IDs {:?}",
                        outcome.remaining_session_ids
                    );
                }
            }
            if !outcome.remaining_session_ids.is_empty() {
                return Err(UsageError::SilentExit(crate::exit_status::FAILED));
            }
        }
    }
    Ok(())
}

fn render_cleanup_resolve_plan(plan: &crate::CleanupResolvePlan) {
    out!(
        "Resolve plan {} for session {}: {}",
        plan.digest,
        plan.session_id,
        plan.disposition.as_str()
    );
    out!("  worktree: {}", plan.worktree_path);
    out!("  why cleanup refuses it: {}", plan.reason);
    out!("  head: {}", plan.head);
    let landing = match &plan.landing {
        crate::RecoveryLandingAssessment::Verdict(crate::LandingVerdict::Landed {
            evidence,
            ..
        }) => {
            format!("landed ({})", evidence.as_str())
        }
        crate::RecoveryLandingAssessment::Verdict(crate::LandingVerdict::NotLanded {
            truncated,
            ..
        }) => {
            if *truncated {
                "not proved landed (search truncated)".to_string()
            } else {
                "not landed".to_string()
            }
        }
        crate::RecoveryLandingAssessment::NotEvaluatedForRecovery { .. } => {
            "landing not evaluated; recovery preserves target-absent commits".to_string()
        }
    };
    out!("  committed work: {landing}");
    out!(
        "  archive would hold: {} unlanded commit(s) in a bundle; staged patch {}; unstaged patch {}; {} untracked file(s), {}; {} protected ignored file(s), {}",
        plan.unlanded_commits.len(),
        human_bytes(plan.staged_patch_bytes),
        human_bytes(plan.unstaged_patch_bytes),
        plan.untracked_files.len(),
        human_bytes(plan.untracked_bytes),
        plan.ignored_files.len(),
        human_bytes(plan.ignored_bytes),
    );
    out!("  archive root: {}", plan.archive_root.display());
    out!(
        "  ignored roots: {}; policy-approved generated output may be discarded",
        plan.ignored_paths.len()
    );
    out!("  apply: {}", plan.apply_command);
    out!("  discard instead: {}", plan.discard_command);
}
