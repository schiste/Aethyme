//! The base, placement and preparation of a new session.

use super::*;

/// The base a session's branch was cut from, and what that base carries
/// relative to the default branch in both directions.
///
/// Shared by `start` and `start-agent` because both select a base and both open
/// pull requests from it. `start-agent` is the detached case, where nobody is
/// watching the terminal -- which is exactly why it cannot be the one surface
/// that stays silent about an inherited gap (#290).
fn human_age(seconds: u64) -> String {
    match seconds {
        0..=89 => format!("{seconds}s"),
        90..=5_399 => format!("{}m", seconds / 60),
        5_400..=172_799 => format!("{}h", seconds / 3_600),
        _ => format!("{}d", seconds / 86_400),
    }
}

pub(in super::super) fn render_start_base(base: &crate::SessionStartBase) {
    out!(
        "Start base: {} at {} ({})",
        base.ref_name,
        short_commit(&base.commit),
        base.evidence.as_str()
    );
    let default_ref = || base.default_ref.as_deref().unwrap_or("the default branch");
    if base.fetched == Some(false) {
        let age = base
            .cached_ref_age_seconds
            .map(|seconds| format!(", last fetched {} ago", human_age(seconds)))
            .unwrap_or_default();
        out!(
            "note: could not refresh {} ({}){age}; the session starts from that cached copy",
            default_ref(),
            base.fetch_error.as_deref().unwrap_or("fetch failed")
        );
    }
    if let Some(bypassed) = &base.bypassed_integration {
        let counts = format!(
            "{} commit(s) behind and {} ahead",
            bypassed.behind_default_commits.unwrap_or(0),
            bypassed.ahead_default_commits.unwrap_or(0)
        );
        match bypassed.reason {
            crate::IntegrationBypassReason::BehindUpstream => {
                out!(
                    "warning: {} is {counts} of {}; started from {} instead, so this \
                     session does not inherit the gap",
                    bypassed.ref_name,
                    default_ref(),
                    default_ref()
                );
                if let Some(command) = &bypassed.recovery_command {
                    out!("         bring integration back in line with `{command}`");
                }
            }
            crate::IntegrationBypassReason::VerifyOnly => out!(
                "note: local promotion was removed, so the session starts from {} rather \
                 than {} ({counts})",
                default_ref(),
                bypassed.ref_name
            ),
        }
    }
    // Integration is normally ahead of the default branch. Behind means it
    // stopped following, and every session cut from it inherits the gap —
    // silently, because the line above looks identical either way.
    if let Some(behind) = base.behind_default_commits
        && behind > 0
    {
        out!(
            "warning: this base is {behind} commit(s) behind {}; a branch cut \
             from it carries that gap into its pull request",
            default_ref()
        );
        out!(
            "         inspect with `aethyme broker status`, or start \
             from the default branch if integration is not the base you want."
        );
    }
    // Ahead is the designed state: integration carries promoted work the default
    // branch has not published. It is also the state that puts other sessions'
    // commits into this session's pull request, and nothing printed above
    // separates 0 from 20.
    //
    // Deliberately a note rather than a warning. In a repository that promotes
    // this is true at almost every start, and a warning that always fires stops
    // being read. Escalating it belongs with the merge-path detection in #290
    // phase 1.2, which can tell whether pull requests are how work ships here;
    // until then the count is the signal.
    if let Some(ahead) = base.ahead_default_commits
        && ahead > 0
    {
        out!(
            "note: this base is {ahead} commit(s) ahead of {}; a pull request \
             opened from this branch carries them alongside your own work",
            default_ref()
        );
    }
}

pub(in super::super) fn render_worktree_placement(placement: &crate::WorktreePlacement) {
    let boundary = if placement.outside_repository {
        "outside the repository"
    } else {
        "inside the repository fallback"
    };
    out!(
        "Worktree root: {} ({}, {boundary})",
        placement.root.display(),
        placement.source.as_str()
    );
    if let Some(reason) = &placement.fallback_reason {
        out!("Warning: external worktree placement was unavailable: {reason}");
    }
}

pub(in super::super) fn render_preparation_status(
    status: &crate::PreparationStatus,
    json: bool,
) -> Result<(), UsageError> {
    if json {
        out!("{}", serde_json::to_string_pretty(status)?);
        return Ok(());
    }
    out!(
        "Preparation {:?} for session {}: {}",
        status.state,
        status.session_id,
        status.reason
    );
    if let Some(digest) = &status.expected_digest {
        out!("Expected digest: {}", short_sha(digest));
    }
    if !status.missing_outputs.is_empty() {
        out!("Missing outputs:");
        for path in &status.missing_outputs {
            out!("  {path}");
        }
    }
    if let Some(activity) = &status.current_operation {
        out!(
            "Now: {}",
            crate::preparation::cache_activity::describe_holder(activity, now_ms())
        );
    }
    if let Some(next_action) = &status.next_action {
        if status.authorized_by_policy {
            out!("Next: {next_action} (standing authorization: run it now, no need to ask)");
        } else {
            out!("Next: {next_action}");
        }
    }
    Ok(())
}
