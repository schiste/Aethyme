//! `broker advanced worktree-root`, `start`, `start-agent`, `adopt`, `prepare`, `agents`, `handoff`, `finish`, `close`, `cleanup` and `worktrees`: a session's life cycle.

use super::*;

/// Entry point for the router. Returns a process exit code.
/// `--agent` when given, else `AETHYME_AGENT`. Resolved in the agent's own
/// process, because promotion can run from a different one (issue rescue: a
/// later `submit` or queue drain would otherwise credit whoever triggered it).
pub(super) fn session_agent_identity(explicit: Option<&str>) -> Option<String> {
    explicit
        .map(str::to_string)
        .or_else(|| crate::attribution::agent_from_env().map(|identity| identity.render()))
}

pub(super) fn session_context_value(
    explicit: Option<&String>,
    environment: &[&str],
) -> Option<String> {
    explicit
        .cloned()
        .or_else(|| environment.iter().find_map(|name| std::env::var(name).ok()))
}

pub(super) fn session_context(parsed: &Parsed) -> Result<crate::SessionContext, UsageError> {
    // Optional: every caller written before short names existed must keep
    // working. An explicit value is validated; without one a new session
    // takes its name from the task, while `--reuse` passes none so the store
    // keeps the name the session already has.
    let short_name = match parsed.short_name.as_deref() {
        Some(value) => Some(
            crate::validate_session_short_name(value)
                .map_err(|message| UsageError::Message(message.into()))?,
        ),
        None if parsed.reuse => None,
        None => parsed
            .task
            .as_deref()
            .and_then(crate::derive_session_short_name),
    };
    Ok(crate::SessionContext::new(
        session_context_value(
            parsed.repo_name.as_ref(),
            &[
                "AETHYME_SESSION_REPO_NAME",
                "AETHYME_CHAU7_REPO_NAME",
                "AETHYME_REPO_NAME",
            ],
        ),
        session_context_value(
            parsed.tab_name.as_ref(),
            &["AETHYME_SESSION_TAB_NAME", "AETHYME_CHAU7_TAB_NAME"],
        ),
        session_context_value(
            parsed.ai_provider.as_ref(),
            &[
                "AETHYME_SESSION_AI_PROVIDER",
                "AETHYME_CHAU7_AI_PROVIDER",
                "AETHYME_AI_PROVIDER",
            ],
        ),
    )
    .with_short_name(short_name))
}

#[derive(serde::Serialize)]
struct SessionActionOutput<'a, T: serde::Serialize> {
    #[serde(flatten)]
    report: &'a T,
    tab_rename: &'a crate::chau7_mcp::SessionTabRename,
    /// The repository's working agreement; set by `start`, `--reuse` and
    /// `--adopt`, the moments an agent is about to begin work.
    #[serde(skip_serializing_if = "Option::is_none")]
    guidance: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    guidance_source: Option<crate::session_guidance::GuidanceSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    guidance_warning: Option<&'a str>,
    /// The repository's `[authorization]` grants, shown with the agreement.
    #[serde(skip_serializing_if = "Option::is_none")]
    standing_authorizations: Option<StandingAuthorizationsOutput>,
    /// The session's scratch directory (`null` when it has none); set by
    /// `start`, `--reuse` and `--adopt`.
    #[serde(skip_serializing_if = "Option::is_none")]
    scratch_dir: Option<Option<&'a std::path::Path>>,
    /// What to put there, or why there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    scratch_dir_note: Option<std::borrow::Cow<'a, str>>,
    /// Other sessions that look like the same work; omitted when none.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    duplicate_work: &'a [crate::DuplicateWork],
    #[serde(flatten)]
    scopes: Option<&'a SessionScopeOutput>,
    /// Cached, path-only advisory for explicit planned leases.
    #[serde(skip_serializing_if = "Option::is_none")]
    planned_path_pr_overlaps: Option<&'a crate::PlannedPathPrOverlapCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    phase_timings_ms: Option<&'a std::collections::BTreeMap<String, u64>>,
}

#[derive(serde::Serialize)]
struct SessionScopeOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    knowledge_context: Option<serde_json::Value>,
    /// Omitted when the scope is unavailable; an empty array means no match.
    #[serde(skip_serializing_if = "Option::is_none")]
    scope_overlaps: Option<Vec<crate::ScopeOverlap>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope_overlaps_warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_context: Option<crate::broker::TaskContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    semantic_patch: Option<crate::broker::semantic_patch::SemanticPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    semantic_patch_warning: Option<String>,
}

/// `[authorization]` as `broker start --json` reports it: each key, and the
/// lines the human output prints.
#[derive(serde::Serialize)]
struct StandingAuthorizationsOutput {
    #[serde(flatten)]
    grants: crate::session_guidance::StandingAuthorizations,
    lines: Vec<&'static str>,
}

/// One warning line per other session that looks like the same work.
fn render_duplicate_work(session_id: i64, duplicates: &[crate::DuplicateWork]) {
    for duplicate in duplicates {
        let target = match (duplicate.reason, duplicate.pull_request) {
            (crate::DuplicateWorkReason::SameBranch, _) => "the same branch".to_string(),
            (crate::DuplicateWorkReason::TaskMentionsPath, _) => {
                "a file path named in both tasks".to_string()
            }
            (crate::DuplicateWorkReason::SameTask, _) => "the same normalized task".to_string(),
            (_, Some(pr)) => format!("PR #{pr}"),
            (_, None) => "the same pull request".to_string(),
        };
        out!(
            "warning: session {} ({}) also works on {target}{}: {}",
            duplicate.session_id,
            duplicate.status.as_str(),
            if duplicate.reason == crate::DuplicateWorkReason::TaskMentionsPr {
                " (named in its task)"
            } else {
                ""
            },
            duplicate.task.as_deref().unwrap_or("(no task)")
        );
    }
    if let Some(first) = duplicates.first() {
        out!(
            "         coordinate first: aethyme broker advanced note send --session {session_id} \
             --to-session {} --message \"<who continues, who stops>\"",
            first.session_id
        );
    }
}

fn render_tab_rename(outcome: &crate::chau7_mcp::SessionTabRename) {
    match outcome {
        crate::chau7_mcp::SessionTabRename::Renamed { title, .. } => {
            out!("Chau7 tab title set to {title:?}.");
        }
        crate::chau7_mcp::SessionTabRename::NotApplicable { reason } => {
            out!("Chau7 tab rename not applicable: {reason}");
        }
        crate::chau7_mcp::SessionTabRename::Pending { reason } => {
            out!("Warning: Chau7 tab rename pending: {reason}");
        }
        crate::chau7_mcp::SessionTabRename::Refused { reason } => {
            out!("Warning: Chau7 tab rename refused: {reason}");
        }
    }
}

// Keep optional CLI metadata explicit while sharing the existing adopt/start serializer.
#[allow(clippy::too_many_arguments)]
fn session_action_json<T: serde::Serialize>(
    report: &T,
    tab_rename: &crate::chau7_mcp::SessionTabRename,
    guidance: Option<&crate::session_guidance::SessionGuidance>,
    duplicate_work: &[crate::DuplicateWork],
    scopes: Option<&SessionScopeOutput>,
    planned_path_pr_overlaps: Option<&crate::PlannedPathPrOverlapCheck>,
    phase_timings_ms: Option<&std::collections::BTreeMap<String, u64>>,
    scratch: Option<&crate::broker::SessionScratch>,
) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(&SessionActionOutput {
        report,
        tab_rename,
        guidance: guidance.map(|guidance| guidance.lines.as_slice()),
        guidance_source: guidance.map(|guidance| guidance.source),
        guidance_warning: guidance.and_then(|guidance| guidance.warning.as_deref()),
        standing_authorizations: guidance.map(|guidance| StandingAuthorizationsOutput {
            grants: guidance.authorizations,
            lines: guidance.authorizations.agreement_lines(),
        }),
        scratch_dir: scratch.map(|scratch| scratch.path.as_deref()),
        scratch_dir_note: scratch.map(scratch_note),
        duplicate_work,
        scopes,
        planned_path_pr_overlaps,
        phase_timings_ms,
    })
}

/// Appended to the scratch instruction when the session has a directory:
/// `/tmp` by name is the one temp path no variable redirects, and nothing
/// records or removes what lands there.
const SCRATCH_NOT_TMP: &str = "Logs and throwaway checkouts go there too; never write to /tmp by name (no variable redirects it and nothing removes it).";

/// What to put in the scratch directory, or why there is none.
fn scratch_note(scratch: &crate::broker::SessionScratch) -> std::borrow::Cow<'_, str> {
    if scratch.path.is_some() {
        format!("{} {SCRATCH_NOT_TMP}", scratch.note).into()
    } else {
        scratch.note.as_str().into()
    }
}

/// The session's scratch directory, under the working agreement.
fn render_scratch(scratch: &crate::broker::SessionScratch) {
    match &scratch.path {
        Some(path) => {
            out!("Scratch directory: {}", path.display());
            out!("  {}", scratch_note(scratch));
        }
        None => out!(
            "note: no scratch directory for this session: {}",
            scratch.note
        ),
    }
}

fn render_planned_path_pr_overlaps(check: &crate::PlannedPathPrOverlapCheck) {
    if !check.cache_available {
        out!(
            "warning: planned-path open-PR overlap is unavailable: {}",
            check
                .warning
                .as_deref()
                .unwrap_or("the cached listing could not be checked")
        );
        return;
    }
    for overlap in &check.overlaps {
        let shown = overlap.files.iter().take(5).cloned().collect::<Vec<_>>();
        out!(
            "Heads-up: open PR #{} also changes planned path(s) {} ({}); this is path-only, line conflicts are not evaluated",
            overlap.pr,
            shown.join(", "),
            overlap.url,
        );
    }
    if !check.unknown_prs.is_empty() {
        let prs = check
            .unknown_prs
            .iter()
            .take(5)
            .map(|pr| format!("#{pr}"))
            .collect::<Vec<_>>()
            .join(", ");
        out!(
            "note: planned-path overlap is unknown for open PR(s) {prs}; their cached changed paths are unavailable"
        );
    }
    if check.listing_may_be_truncated {
        out!(
            "note: the cached open-PR listing reached its {}-PR limit; additional open PRs may be omitted",
            check.checked_open_pr_limit
        );
    }
}

/// The working agreement, as a compact numbered block. A disabled agreement
/// prints nothing; an ignored configuration prints why.
fn render_guidance(guidance: &crate::session_guidance::SessionGuidance) {
    if let Some(warning) = &guidance.warning {
        out!("warning: {warning}");
    }
    if !guidance.lines.is_empty() {
        out!("Working agreement:");
        for (index, line) in guidance.lines.iter().enumerate() {
            out!("  {}. {line}", index + 1);
        }
    }
    // Policy rather than guidance: shown even when the agreement is off.
    out!("Standing authorizations ([authorization] in .aethyme/config.toml):");
    for line in guidance.authorizations.agreement_lines() {
        out!("  - {line}");
    }
}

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

pub(super) fn render_start_base(base: &crate::SessionStartBase) {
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

pub(super) fn render_worktree_placement(placement: &crate::WorktreePlacement) {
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

pub(super) fn render_preparation_status(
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

pub(super) fn render_finish_report(report: &crate::FinishReport) {
    out!(
        "Finish session {}: {}",
        report.session_id,
        report.status.as_str()
    );
    out!("  {}", report.summary);
    out!("  worktree: {}", report.worktree_path);
    if let Some(entry_id) = report.latest_queue_entry_id {
        let status = report
            .latest_queue_status
            .map(|status| status.as_str())
            .unwrap_or("unknown");
        out!("  latest queue: qid {entry_id} ({status})");
    }
    out!(
        "  delivery: submitted={}, promoted={}, published={}",
        if report.delivery.submitted {
            "yes"
        } else {
            "no"
        },
        if report.delivery.promoted {
            "yes"
        } else {
            "no"
        },
        if report.delivery.published {
            "yes"
        } else {
            "no"
        },
    );
    if !report.dirty_paths.is_empty() {
        out!("  dirty paths: {}", capped_join(&report.dirty_paths, 8));
    }
    if report.unsubmitted_commits > 0 {
        out!("  unsubmitted commits: {}", report.unsubmitted_commits);
    }
    out!(
        "  pending work: {} ({} dirty paths, {} unsubmitted commits{})",
        if report.pending_work.present {
            "yes"
        } else {
            "no"
        },
        report.pending_work.dirty_path_count,
        report.pending_work.unsubmitted_commits,
        if report.pending_work.worktree_missing {
            ", worktree missing"
        } else {
            ""
        },
    );
    if report.leases_held.is_empty() {
        out!("  leases held: none recorded");
    } else {
        // Past tense once closed: closing released these, and the list is
        // handoff history rather than a claim of current ownership (#141).
        if report.cleanup.completed {
            out!("  leases at close:");
        } else {
            out!("  leases held:");
        }
        for lease in &report.leases_held {
            out!(
                "    {} {} {} (expires {}, released {})",
                lease.kind.as_str(),
                match lease.state {
                    crate::FinishLeaseState::Active => "active",
                    crate::FinishLeaseState::Released => "released",
                    crate::FinishLeaseState::Expired => "expired",
                },
                lease.path,
                lease
                    .expires_at
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "never".into()),
                lease
                    .released_at
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "never".into()),
            );
        }
    }
    match &report.last_gate {
        Some(gate) => out!(
            "  last gate: {} {} on tree {} at {} ({})",
            gate.gate,
            gate.status.as_str(),
            short_commit(&gate.tree_hash),
            gate.recorded_at,
            match gate.cache_source {
                crate::FinishGateCacheSource::Executed => "executed",
                crate::FinishGateCacheSource::CacheHit => "cache hit",
            }
        ),
        None => out!("  last gate: none recorded"),
    }
    match &report.last_graph_integrity {
        Some(graph) => out!(
            "  last graph integrity: {} on tree {} under policy {} at {}",
            graph.status.as_str(),
            short_commit(&graph.tree_hash),
            short_commit(&graph.policy_digest),
            graph.recorded_at,
        ),
        None => out!("  last graph integrity: none recorded"),
    }
    out!(
        "  cleanup safe: {}",
        if report.cleanup_safe { "yes" } else { "no" }
    );
    out!(
        "  physical cleanup: requested={}, kept={}, attempted={}, completed={}, reclaimed={} bytes",
        report.cleanup.requested,
        report.cleanup.kept,
        report.cleanup.attempted,
        report.cleanup.completed,
        report.cleanup.reclaimed_bytes,
    );
    out!(
        "    worktree: {} ({})",
        report.worktree_path,
        if report.cleanup.worktree_removed {
            "removed"
        } else {
            "retained"
        }
    );
    if let Some(branch) = &report.cleanup.branch_ref {
        out!(
            "    branch: {}{} ({})",
            branch,
            report
                .cleanup
                .branch_tip
                .as_deref()
                .map(|tip| format!(" at {tip}"))
                .unwrap_or_default(),
            if report.cleanup.branch_removed {
                "removed"
            } else {
                "retained"
            }
        );
    }
    if let Some(action) = &report.cleanup.recovery_action {
        out!("    recovery: {action}");
    }
    for warning in &report.warnings {
        out!("  warning: {warning}");
    }
    if report.next_commands.is_empty() {
        out!("  next: none");
    } else {
        out!("  next:");
        for command in &report.next_commands {
            out!("    run: {command}");
        }
    }
    out!(
        "  recommended next: {}",
        report.recommended_next_action.as_deref().unwrap_or("none")
    );
}

pub(super) fn render_cleanup_sweep_report(report: &crate::CleanupSweepReport, detail: bool) {
    out!(
        "Cleanup {}: {} retained broker-owned worktrees, {} eligible",
        if report.applied { "apply" } else { "plan" },
        report.plan.retained_worktree_count,
        report.plan.eligible_worktree_count,
    );
    out!(
        "  retained: {}; reclaimable now: {}; branches: {} retained, {} eligible",
        human_bytes(report.plan.estimated_retained_bytes),
        human_bytes(report.plan.estimated_reclaimable_bytes),
        report.plan.retained_branch_count,
        report.plan.eligible_branch_count,
    );
    out!("  reviewed plan digest: {}", report.plan.digest);
    if let Some(cursor) = report.plan.batch_last_session {
        out!("  next batch cursor: --after-session {cursor}");
    }
    render_capped(&report.plan.worktrees, GC_LIST_CAP, detail, |item| {
        out!(
            "  session {}: {} ({}) — {}",
            item.session_id,
            item.disposition.as_str(),
            item.estimated_bytes
                .map(human_bytes)
                .unwrap_or_else(|| "size unavailable".into()),
            item.reason,
        );
        out!("    {}", item.worktree_path);
        if let Some(branch_tip) = &item.branch_tip {
            out!("    {} at {}", item.branch_ref, branch_tip);
        }
        for command in &item.inspection_commands {
            out!("    inspect: {command}");
        }
        if !item.eligible() {
            out!("    explicit discard: {}", item.force_cleanup_command);
        }
    });
    if report.applied {
        out!(
            "  removed: {}",
            if report.removed_session_ids.is_empty() {
                "none".into()
            } else {
                report
                    .removed_session_ids
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        for failure in &report.failures {
            out!(
                "  retained session {} after revalidation: {}",
                failure.session_id,
                failure.reason
            );
        }
        if report.artifact_directories_reclaimed > 0 {
            out!(
                "  build output reclaimed from kept worktrees: {} ({} director{})",
                human_bytes(report.artifact_bytes_reclaimed),
                report.artifact_directories_reclaimed,
                if report.artifact_directories_reclaimed == 1 {
                    "y"
                } else {
                    "ies"
                }
            );
        }
    } else if report.plan.eligible_worktree_count > 0 || report.plan.eligible_branch_count > 0 {
        let scope = match (report.plan.closed_before_ms, report.plan.batch_limit) {
            (Some(before), Some(limit)) => format!(
                " --closed-before-ms {before} --after-session {} --limit {limit}",
                report.plan.after_session.unwrap_or(0)
            ),
            _ => String::new(),
        };
        out!(
            "  apply: aethyme broker finish cleanup --all-cleaned{scope} --apply --confirm {}",
            report.plan.digest
        );
    }
}

pub(super) fn render_handoff_report(report: &crate::SessionHandoffReport) {
    let handoff = &report.handoff;
    out!(
        "Session {} handoff: {} (event {} at {})",
        handoff.session_id,
        handoff.status.as_str(),
        report.event_id,
        report.recorded_at
    );
    if let Some(entry_id) = handoff.latest_queue_entry_id {
        let status = handoff
            .latest_queue_status
            .map(|status| status.as_str())
            .unwrap_or("unknown");
        out!("  latest queue: qid {entry_id} ({status})");
    }
    out!(
        "  delivery: submitted={}, promoted={}, published={}",
        if handoff.delivery.submitted {
            "yes"
        } else {
            "no"
        },
        if handoff.delivery.promoted {
            "yes"
        } else {
            "no"
        },
        if handoff.delivery.published {
            "yes"
        } else {
            "no"
        },
    );
    out!(
        "  pending work: {} ({} dirty paths, {} unsubmitted commits{})",
        if handoff.pending_work.present {
            "yes"
        } else {
            "no"
        },
        handoff.pending_work.dirty_path_count,
        handoff.pending_work.unsubmitted_commits,
        if handoff.pending_work.worktree_missing {
            ", worktree missing"
        } else {
            ""
        },
    );
    let active = handoff
        .leases_held
        .iter()
        .filter(|lease| lease.state == crate::FinishLeaseState::Active)
        .count();
    let released = handoff
        .leases_held
        .iter()
        .filter(|lease| lease.state == crate::FinishLeaseState::Released)
        .count();
    let expired = handoff
        .leases_held
        .iter()
        .filter(|lease| lease.state == crate::FinishLeaseState::Expired)
        .count();
    out!(
        "  leases: {} recorded ({} active, {} released, {} expired)",
        handoff.leases_held.len(),
        active,
        released,
        expired
    );
    match &handoff.last_gate {
        Some(gate) => out!(
            "  last gate: {} {} on tree {} at {} ({})",
            gate.gate,
            gate.status.as_str(),
            short_commit(&gate.tree_hash),
            gate.recorded_at,
            match gate.cache_source {
                crate::FinishGateCacheSource::Executed => "executed",
                crate::FinishGateCacheSource::CacheHit => "cache hit",
            }
        ),
        None => out!("  last gate: none recorded"),
    }
    match &handoff.last_graph_integrity {
        Some(graph) => out!(
            "  last graph integrity: {} on tree {} under policy {} at {}",
            graph.status.as_str(),
            short_commit(&graph.tree_hash),
            short_commit(&graph.policy_digest),
            graph.recorded_at,
        ),
        None => out!("  last graph integrity: none recorded"),
    }
    out!(
        "  cleanup safe: {}",
        if handoff.cleanup_safe { "yes" } else { "no" }
    );
    out!(
        "  next: {}",
        handoff.recommended_next_action.as_deref().unwrap_or("none")
    );
}

pub(super) fn resolve_handoff_worktree(path: &std::path::Path) -> Result<PathBuf, UsageError> {
    if path.exists() {
        return Ok(crate::GitRepo::discover(path)?.root().to_path_buf());
    }
    let mut existing = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| UsageError::Message(format!("cannot resolve cwd: {error}")))?
            .join(path)
    };
    let mut missing_tail = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            return Ok(existing);
        };
        missing_tail.push(name.to_os_string());
        if !existing.pop() {
            return Ok(existing);
        }
    }
    let mut resolved = existing.canonicalize().unwrap_or(existing);
    for name in missing_tail.into_iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}

/// Record what a new session says it will work on, and say what happened.
///
/// Parsed here so a malformed `--claim` fails before the session exists rather
/// than leaving one half-described. Reported in the same breath because a
/// silent capture would make "no collisions" and "nothing recorded"
/// indistinguishable.
fn capture_declared_scopes(
    broker: &mut crate::Broker,
    session_id: i64,
    task: Option<&str>,
    declared: &[String],
    quiet: bool,
) -> Result<SessionScopeOutput, UsageError> {
    let mut parsed = Vec::with_capacity(declared.len());
    for text in declared {
        let (kind, value, operation) =
            crate::parse_scope_argument(text).map_err(UsageError::Message)?;
        parsed.push((kind, value, operation));
    }
    let report = broker.capture_session_scopes(session_id, &parsed, task)?;
    let (scope_overlaps, scope_overlaps_warning) = if report.declared > 0 || report.derived > 0 {
        match broker.scope_overlaps_snapshot() {
            Ok(overlaps) => (
                Some(
                    overlaps
                        .into_iter()
                        .filter(|overlap| {
                            overlap.session_a == session_id || overlap.session_b == session_id
                        })
                        .collect(),
                ),
                None,
            ),
            Err(error) => (None, Some(error.to_string())),
        }
    } else if let Some(reason) = &report.degraded {
        (None, Some(reason.clone()))
    } else {
        (Some(Vec::new()), None)
    };

    if !quiet {
        if report.declared > 0 || report.derived > 0 {
            out!(
                "Scope: {} declared, {} derived from the task",
                report.declared,
                report.derived
            );
            if let Some(overlaps) = &scope_overlaps {
                for overlap in overlaps {
                    let other = if overlap.session_a == session_id {
                        overlap.session_b
                    } else {
                        overlap.session_a
                    };
                    out!(
                        "  {} with session {}: {}",
                        overlap.severity.as_str(),
                        other,
                        overlap.explanation
                    );
                    out!("    {}", overlap.suggestion);
                }
                if overlaps.is_empty() {
                    out!("  no other live session names these targets");
                }
            } else if let Some(warning) = &scope_overlaps_warning {
                out!("  scope overlaps unavailable: {warning}");
            }
        } else if let Some(reason) = &report.degraded {
            // Never let an empty scope set read as a clean bill of health.
            out!("Scope: none recorded — {reason}");
        }
    }
    if !quiet && let Some(context) = &report.task_context {
        if !context.paths.is_empty() {
            out!("Suggested starting paths: {:?}", context.paths);
        }
        for anchor in &context.source_anchors {
            let source = &anchor.source;
            out!(
                "Start at {}:{} ({})",
                source.path,
                source.line,
                source.symbol
            );
            for caller in &anchor.callers {
                out!(
                    "  Caller at {}:{} ({})",
                    caller.path,
                    caller.line,
                    caller.symbol
                );
            }
        }
        for result in &context.observed_baseline {
            out!(
                "Last observed baseline {} {} (run {})",
                result.gate,
                result.status.as_str(),
                result.run_id
            );
        }
        if let Some(gates) = &context.suggested_gates
            && !gates.is_empty()
        {
            out!("Suggested gates: {gates:?}");
        }
    }
    let knowledge_context =
        if aethyme_engine::knowledge_service::context::enabled(broker.main_root()) {
            let intent = format!("{} {}", declared.join(" "), task.unwrap_or_default());
            broker
                .store_ref()
                .session(session_id)
                .ok()
                .and_then(|session| crate::agent_hook::knowledge::scope(&session, &intent))
        } else {
            None
        };
    if !quiet && let Some(view) = &knowledge_context {
        out!("Untrusted public evidence (verify sources) {view}");
    }
    Ok(SessionScopeOutput {
        knowledge_context,
        scope_overlaps,
        scope_overlaps_warning,
        task_context: report.task_context,
        semantic_patch: None,
        semantic_patch_warning: None,
    })
}

/// Print the worktree report: what holds work that exists nowhere else, first.
///
/// The summary leads with bytes that cannot be reclaimed by any policy, because
/// that is the number a reader acts on -- every other figure in a storage
/// report is already answerable by `broker storage`.
pub(super) fn render_worktree_report(report: &crate::WorktreeReport) {
    if report.rows.is_empty() {
        if report.deferred_checks.is_empty() {
            out!("No worktrees on this host.");
        } else {
            out!(
                "No worktrees were confirmed before the report budget ended. Deferred checks: {}.",
                report.deferred_checks.join(", ")
            );
        }
        return;
    }
    out!(
        "{} worktree(s), {}. {} hold work that exists nowhere else ({}).",
        report.rows.len(),
        human_bytes(report.total_bytes),
        report.unique_work_count,
        human_bytes(report.unique_work_bytes),
    );
    if report.unique_work_count > 0 {
        out!("No cleanup can reclaim those; each needs a push-or-discard decision.");
    }
    if report.unmeasured_count > 0 {
        out!(
            "Sizes are floors: {} worktree(s) were not measured within the {} s budget. \
             `aethyme broker advanced worktrees --measure` walks every one.",
            report.unmeasured_count,
            crate::WORKTREE_REPORT_SIZE_BUDGET.as_secs()
        );
    }
    if !report.deferred_checks.is_empty() {
        out!("Deferred checks: {}.", report.deferred_checks.join(", "));
    }
    out!();
    for row in &report.rows {
        let state = match &row.work {
            crate::WorkState::Uncommitted { files } => {
                format!("uncommitted ({files} file(s))")
            }
            crate::WorkState::Unpushed { commits } => {
                format!("unpushed ({commits} commit(s))")
            }
            crate::WorkState::Recoverable => "recoverable".to_string(),
            crate::WorkState::NotACheckout => "not a checkout".to_string(),
            crate::WorkState::PrunableRegistration => "prunable registration".to_string(),
            crate::WorkState::NotInspected => {
                "not inspected; treat as holding unique work".to_string()
            }
        };
        let idle = row
            .idle_days
            .map(|days| format!("{days}d idle"))
            .unwrap_or_else(|| "-".to_string());
        let git = match (row.git.as_ref(), row.git_registered, row.git_error.as_ref()) {
            (Some(git), _, _) => {
                let mut flags = Vec::new();
                if git.detached {
                    flags.push("detached");
                }
                if git.locked {
                    flags.push("locked");
                }
                if git.prunable {
                    flags.push("prunable");
                }
                if flags.is_empty() {
                    String::new()
                } else {
                    format!("  [git: {}]", flags.join(", "))
                }
            }
            (None, Some(false), _) => "  [git: unregistered]".to_string(),
            (None, _, Some(error)) => {
                let reason = error.split_whitespace().collect::<Vec<_>>().join(" ");
                format!("  [git state unknown: {reason}]")
            }
            _ => String::new(),
        };
        out!(
            "  {:<22} {:>9}  {:<26} {:<10} {}{}{}",
            truncate(&row.repository, 22),
            match row.size {
                crate::SizeSource::Unmeasured => "?".to_string(),
                _ => human_bytes(row.bytes),
            },
            state,
            idle,
            row.branch.as_deref().unwrap_or("-"),
            if row.live { "  [live session]" } else { "" },
            git,
        );
    }
}

fn scanner_boundary_summary(preferred_outside_repository: bool) -> &'static str {
    if preferred_outside_repository {
        "outside the repository"
    } else {
        "not verified outside the repository"
    }
}

/// `broker advanced worktree-root`.
pub(super) fn run_worktree_root(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.is_empty() {
        if parsed.confirm.is_some() {
            return Err(UsageError::Message(
                "worktree-root status does not accept --confirm".into(),
            ));
        }
        let broker = open_broker(parsed.read_only_snapshot)?;
        let plan = broker.worktree_root_plan()?;
        return display_worktree_root_plan(&plan, parsed.json);
    }
    if parsed.positional.len() == 2 && parsed.positional[0] == "recovery" {
        if parsed.read_only_snapshot {
            return Err(UsageError::Message(
                "worktree-root recovery requires the current writable repository database, not a compatibility snapshot".into(),
            ));
        }
        match parsed.positional[1].as_str() {
            "plan" => {
                if parsed.confirm.is_some() {
                    return Err(UsageError::Message(
                        "worktree-root recovery plan does not accept --confirm".into(),
                    ));
                }
                let broker = open_broker_for_explicit_worktree_root_recovery()?;
                let plan = broker.fresh_worktree_root_recovery_plan()?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&plan)?);
                } else {
                    out!("Fresh worktree-root recovery plan");
                    out!("Repository: {}", plan.repository_root.display());
                    out!(
                        "Exact root: {} ({:?})",
                        plan.worktree_root.display(),
                        plan.layout
                    );
                    out!("Root source: {}", plan.source.as_str());
                    out!("Registry state: {:?}", plan.registry.state);
                    out!("Applicable: {}", plan.can_apply);
                    if let Some(reason) = &plan.refusal {
                        out!("Refusal: {reason}");
                    }
                    out!("Plan digest: {}", plan.digest);
                    out!(
                        "Apply only after reviewing this exact recovery plan: aethyme broker advanced worktree-root recovery apply --confirm {}",
                        plan.digest
                    );
                }
            }
            "apply" => {
                let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                    UsageError::Message(
                        "worktree-root recovery apply requires --confirm <sha256> from its plan"
                            .into(),
                    )
                })?;
                let mut broker = open_broker_for_explicit_worktree_root_recovery()?;
                broker.apply_fresh_worktree_root_recovery(confirm)?;
                let binding = broker.store().repository_worktree_binding()?;
                if parsed.json {
                    out!("{}", serde_json::to_string_pretty(&binding)?);
                } else {
                    out!(
                        "Fresh worktree-root recovery completed: {}",
                        binding
                            .worktree_root
                            .as_deref()
                            .unwrap_or(Path::new("<unknown>"))
                            .display()
                    );
                }
            }
            _ => {
                return Err(UsageError::Message(
                    "worktree-root recovery action must be plan or apply".into(),
                ));
            }
        }
        return Ok(());
    }
    if parsed.positional.len() != 4 || parsed.positional[0] != "binding" {
        return Err(UsageError::Message(
            "usage: aethyme broker advanced worktree-root [--json] | recovery plan [--json] | recovery apply --confirm <sha256> [--json] | binding plan <exact-root> <keyed_container|direct_root> [--json] | binding apply <exact-root> <keyed_container|direct_root> --confirm <sha256> [--json]".into(),
        ));
    }
    let action = parsed.positional[1].as_str();
    if parsed.read_only_snapshot {
        return Err(UsageError::Message(
            "worktree-root binding requires the current writable repository database, not a compatibility snapshot".into(),
        ));
    }
    let root = Path::new(&parsed.positional[2]);
    let layout = match parsed.positional[3].as_str() {
        "keyed_container" => {
            crate::store::repository_binding::RepositoryWorktreeRootLayout::KeyedContainer
        }
        "direct_root" => crate::store::repository_binding::RepositoryWorktreeRootLayout::DirectRoot,
        _ => {
            return Err(UsageError::Message(
                "worktree-root binding layout must be keyed_container or direct_root".into(),
            ));
        }
    };
    match action {
        "plan" => {
            if parsed.confirm.is_some() {
                return Err(UsageError::Message(
                    "worktree-root binding plan does not accept --confirm".into(),
                ));
            }
            let broker = open_broker(false)?;
            let plan = broker.legacy_worktree_root_binding_plan(root, layout)?;
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                out!("Legacy worktree-root binding plan");
                out!("Repository: {}", plan.repository_root.display());
                out!(
                    "Exact root: {} ({})",
                    plan.worktree_root.display(),
                    plan.layout
                );
                out!("Retained root source: {}", plan.source.as_str());
                out!("Plan digest: {}", plan.digest);
                out!(
                    "Apply only after reviewing this exact root and digest: aethyme broker advanced worktree-root binding apply '{}' {} --confirm {}",
                    plan.worktree_root.display(),
                    plan.layout,
                    plan.digest
                );
            }
        }
        "apply" => {
            let confirm = parsed.confirm.as_deref().ok_or_else(|| {
                UsageError::Message(
                    "worktree-root binding apply requires --confirm <sha256> from its plan".into(),
                )
            })?;
            let mut broker = open_broker_for_explicit_worktree_root_recovery()?;
            broker.apply_legacy_worktree_root_binding(root, layout, confirm)?;
            if parsed.json {
                let binding = broker.store().repository_worktree_binding()?;
                out!("{}", serde_json::to_string_pretty(&binding)?);
            } else {
                out!("Legacy worktree root bound: {}", root.display());
                out!(
                    "Startup recovery will run on the next broker open after identity verification."
                );
            }
        }
        _ => {
            return Err(UsageError::Message(
                "worktree-root binding action must be plan or apply".into(),
            ));
        }
    }
    Ok(())
}

fn display_worktree_root_plan(
    plan: &crate::WorktreeRootPlan,
    as_json: bool,
) -> Result<(), UsageError> {
    if as_json {
        out!("{}", serde_json::to_string_pretty(plan)?);
    } else {
        out!("Repository: {}", plan.repository_root.display());
        out!("Repository key: {}", plan.repository_key);
        if let (Some(root), Some(source)) = (&plan.preferred_root, plan.preferred_source) {
            out!(
                "Preferred worktree root: {} ({})",
                root.display(),
                source.as_str()
            );
            out!(
                "Scanner boundary: {}",
                scanner_boundary_summary(plan.preferred_outside_repository)
            );
        } else {
            out!("Preferred worktree root: unavailable");
        }
        if let Some(reason) = &plan.preferred_unavailable_reason {
            out!("Warning: {reason}");
        }
        if let Some(fallback) = &plan.host_state_fallback_root {
            out!(
                "Default used while the configured root is unavailable: {}",
                fallback.display()
            );
        }
        out!(
            "Legacy fallback: {} (used only when host state is unavailable)",
            plan.legacy_fallback_root.display()
        );
    }
    Ok(())
}

/// The operator-only explicit override for registering a new session on the
/// main checkout. Environment variables cannot authorize this exception.
/// #284 proposal 9: a session on the main checkout lands work on the default
/// branch before any gate runs, so a NEW one needs an explicit
/// `--allow-main-checkout`. A session that already lives there may still be
/// re-entered (`--reuse`, `--take-over`), which keeps existing setups working.
/// The checkout is compared by file identity, so a symlink, a trailing slash,
/// `..` or a different letter case cannot disguise the main checkout.
fn refuse_new_session_on_main_checkout(
    broker: &mut crate::Broker,
    path: &std::path::Path,
    allow_main_checkout: bool,
) -> Result<(), UsageError> {
    if allow_main_checkout {
        return Ok(());
    }
    let checkout = crate::GitRepo::discover(path)?;
    if !same_file(checkout.root(), &broker.main_root_path()) {
        return Ok(());
    }
    let root = checkout.root().to_string_lossy().into_owned();
    if broker.store().session_for_worktree(&root)?.is_some() {
        return Ok(());
    }
    Err(crate::BrokerOpError::AdoptMainCheckoutRefused { path: root }.into())
}

/// Whether two paths name the same directory, by device and inode where the
/// platform has them; otherwise by canonical path.
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
    }
}

/// Why `broker start` reused a session instead of creating one.
pub(super) struct AutoReuse {
    candidate: crate::StartReuseCandidate,
    /// The command that forces a new session for the same task.
    force_new: String,
}

impl AutoReuse {
    fn why(&self) -> String {
        self.candidate.describe()
    }

    fn json(&self, dirty_paths: &[String], restore_status: &str) -> serde_json::Value {
        serde_json::json!({
            "dirty_paths": dirty_paths,
            "restore_status": restore_status,
            "reused": true,
            "session_id": self.candidate.session_id,
            "reason": self.candidate.reason.as_str(),
            "pull_request": self.candidate.pull_request,
            "owner": self.candidate.owner,
            "parked": self.candidate.parked,
            "why": self.why(),
            "force_new": self.force_new,
        })
    }
}

const MISSING_TASK: &str = "a session needs a task: pass --task \"<what this session is for>\"";

/// `broker adopt`.
pub(super) fn run_adopt(parsed: Parsed) -> Result<(), UsageError> {
    run_adopt_with(parsed, None)
}

/// [`run_adopt`], also reporting that a plain `start` chose to reuse.
pub(super) fn run_adopt_with(
    parsed: Parsed,
    auto_reuse: Option<&AutoReuse>,
) -> Result<(), UsageError> {
    let reuse_started = std::time::Instant::now();
    let context = session_context(&parsed)?;
    let path = parsed
        .positional
        .first()
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir().map_err(|e| UsageError::Message(e.to_string()))?);
    let mode = match (parsed.reuse, parsed.replace_stale) {
        (true, true) => {
            return Err(UsageError::Message(
                "--reuse and --replace-stale are mutually exclusive".into(),
            ));
        }
        (true, false) => crate::AdoptMode::Reuse,
        (false, true) => crate::AdoptMode::ReplaceStale,
        (false, false) => crate::AdoptMode::New,
    };
    if parsed.sync_integration && mode != crate::AdoptMode::Reuse {
        return Err(UsageError::Message(
            "--sync-integration requires --reuse".into(),
        ));
    }
    if mode != crate::AdoptMode::Reuse && parsed.task.is_none() {
        return Err(UsageError::Message(MISSING_TASK.into()));
    }
    // Open only after the flags are known to be consistent: a writable open
    // runs startup maintenance, which a refused command must not trigger.
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    warn_stale_broker_binary(&broker);
    // A retired checkout is not a Git repository until it is restored. Its
    // recorded path must not be the main checkout, even for reuse.
    let restoring =
        mode == crate::AdoptMode::Reuse && crate::broker::may_be_retired_checkout(&path);
    if restoring && !parsed.allow_main_checkout {
        let main = broker.main_root_path();
        let absolute = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
        if same_file(&path, &main) || absolute == main {
            return Err(crate::BrokerOpError::AdoptMainCheckoutRefused {
                path: main.to_string_lossy().into_owned(),
            }
            .into());
        }
    }
    // A checkout the broker retired after its session closed is recreated
    // from the session branch, or refused with the archive holding its
    // leftovers; reuse never fails on a missing path.
    // A restore that did not complete (its partial checkout could not be
    // removed) blocks adopting anything at the path until it is resolved.
    let mut checkout_restored = None;
    if mode == crate::AdoptMode::Reuse {
        let absolute = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
        if crate::cleanup_resolve::restore_incomplete(&absolute) {
            return Err(UsageError::Message(
                crate::broker::restore_incomplete_reason(&absolute),
            ));
        }
        if crate::broker::may_be_retired_checkout(&path) {
            broker.recreate_retired_checkout(&absolute)?;
            checkout_restored = crate::broker::take_last_checkout_restore();
        }
    }
    // Check the actual restored repository as well as ordinary adoption.
    refuse_new_session_on_main_checkout(&mut broker, &path, parsed.allow_main_checkout)?;
    let previous_session = if mode == crate::AdoptMode::Reuse {
        let canonical_path = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        broker
            .store()
            .session_for_worktree(canonical_path.to_string_lossy().as_ref())?
    } else {
        None
    };
    // Reusing a session another live agent holds is the attachment #393
    // describes; it needs `--take-over` like any other command for it.
    if let Some(previous) = previous_session.as_ref() {
        admit_caller(broker.store(), previous.id, parsed.take_over)?;
    }
    // Only a reused session that has a task keeps one; every other path
    // creates a session, and a session without a task is invisible to peers.
    if parsed.task.is_none()
        && previous_session
            .as_ref()
            .is_none_or(|previous| previous.task.is_none())
    {
        return Err(UsageError::Message(MISSING_TASK.into()));
    }
    let agent_identity = session_agent_identity(parsed.agent.as_deref());
    let report = broker.adopt_with_options_and_context(
        &path,
        parsed.task.as_deref(),
        crate::AdoptOptions {
            mode,
            sync_integration: parsed.sync_integration,
            planned_paths: parsed.planned_paths,
        },
        agent_identity.as_deref(),
        context,
    )?;
    if auto_reuse.is_some() {
        // The reuse's own checkout preparation (a parked checkout's restore
        // and the base refresh), as the start's allocation is for a new one.
        crate::session_churn::record(
            broker.store_ref(),
            crate::session_churn::ChurnEvent::StartReuseHit,
        );
        crate::session_churn::record_prepare(broker.store_ref(), reuse_started.elapsed());
    }
    let restore_status: String = match &checkout_restored {
        None => "the checkout was present; nothing was restored".into(),
        Some(restored) => match &restored.snapshot {
            Some(snapshot) => format!("restored from its snapshot: {}", snapshot.status),
            None => format!(
                "recreated on branch {} at {}",
                restored.branch,
                short_commit(&restored.head)
            ),
        },
    };
    let reuse_dirty_paths: Vec<String> = if auto_reuse.is_some() {
        crate::GitRepo::discover(std::path::Path::new(&report.session.worktree_path))
            .and_then(|repo| repo.dirty_paths())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    if let Some(auto) = auto_reuse {
        // On stderr so `--json` stays parseable: what an agent must know
        // before it builds on a session it did not just create.
        eprintln!(
            "note: `start` reused session {} ({}); pass --new to create a new session instead",
            report.session.id,
            auto.why()
        );
        eprintln!("note: checkout restore: {restore_status}");
        if reuse_dirty_paths.is_empty() {
            eprintln!("note: the reused checkout has no uncommitted paths");
        } else {
            eprintln!(
                "WARNING: the reused checkout has {} uncommitted path(s) from the earlier work: {}{}",
                reuse_dirty_paths.len(),
                reuse_dirty_paths
                    .iter()
                    .take(10)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                if reuse_dirty_paths.len() > 10 {
                    ", ..."
                } else {
                    ""
                }
            );
        }
    }
    telemetry::set_metric_session(report.session.id);
    bind_caller_as_holder(broker.store(), report.session.id);
    let tab_rename = crate::chau7_mcp::rename_session_tab_if_applicable(
        &report.session,
        previous_session
            .as_ref()
            .and_then(|session| session.short_name.as_deref()),
        broker
            .main_root()
            .file_name()
            .and_then(|name| name.to_str()),
    );
    for renamed in &report.renamed_targets {
        out!(
            "Renamed target: {} is now {}{}",
            renamed.from,
            renamed.to,
            match (renamed.promoted_entry_id, renamed.promoted_session_id) {
                (Some(entry), Some(session)) =>
                    format!(" (queue entry {entry}, session {session})"),
                _ => String::new(),
            }
        );
        out!("  port this session's changes onto the new path before submitting");
    }
    let guidance = crate::session_guidance::load(broker.main_root());
    let session = &report.session;
    // A reused session gets a fresh scratch directory; the old one is
    // retired once nothing uses it.
    let scratch = match report.outcome {
        crate::AdoptOutcome::Reused => broker.fresh_session_scratch(session.id),
        crate::AdoptOutcome::Created | crate::AdoptOutcome::Replaced => {
            broker.ensure_session_scratch(session.id)
        }
    };
    let planned_path_pr_overlaps = broker.cached_planned_path_pr_overlaps(
        session,
        &report.planned_explicit_leases,
        crate::clock::epoch_ms(),
    );
    if parsed.json {
        // Scope is recorded in both output modes: `--json` is the form
        // agents use, so skipping capture there drops it for most callers.
        let scopes = capture_declared_scopes(
            &mut broker,
            session.id,
            parsed.task.as_deref(),
            &parsed.declared_scopes,
            true,
        )?;
        let duplicates = broker.duplicate_work_for(session);
        let mut text = session_action_json(
            &report,
            &tab_rename,
            Some(&guidance),
            &duplicates,
            Some(&scopes),
            planned_path_pr_overlaps.as_ref(),
            None,
            Some(&scratch),
        )?;
        // A restore from a recovery archive (and a detached checkout when
        // the branch moved) is part of the answer.
        if let Some(restored) = &checkout_restored
            && let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(object) = value.as_object_mut()
        {
            object.insert("restore".into(), serde_json::to_value(restored)?);
            text = serde_json::to_string_pretty(&value)?;
        }
        if let Some(auto) = auto_reuse
            && let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(object) = value.as_object_mut()
        {
            object.insert(
                "start_reuse".into(),
                auto.json(&reuse_dirty_paths, &restore_status),
            );
            text = serde_json::to_string_pretty(&value)?;
        }
        out!("{}", text);
    } else {
        if let Some(restored) = &checkout_restored {
            for line in restored.lines() {
                out!("{line}");
            }
        }
        match report.outcome {
            crate::AdoptOutcome::Created => out!(
                "Created session {} on the existing worktree — {} on branch {}",
                session.id,
                session.worktree_path,
                session.branch
            ),
            crate::AdoptOutcome::Reused => {
                out!(
                    "Reusing session {} — worktree {} on branch {}",
                    session.id,
                    session.worktree_path,
                    session.branch
                );
                if let Some(auto) = auto_reuse {
                    out!(
                        "Reused session {} instead of creating a new one: {}. \
                         To start a new session anyway: {}",
                        session.id,
                        auto.why(),
                        auto.force_new
                    );
                }
            }
            crate::AdoptOutcome::Replaced => out!(
                "Replaced the prior session with session {} on the existing worktree — {} on branch {}",
                session.id,
                session.worktree_path,
                session.branch
            ),
        }
        if let Some(freshness) = &report.base_freshness {
            out!(
                "Base check: {} at {} ({})",
                freshness.relation.as_str(),
                short_commit(&freshness.target_commit),
                freshness
                    .source
                    .map(crate::SessionStartBaseEvidence::as_str)
                    .unwrap_or("unknown source")
            );
            if freshness.previous_observation_stale {
                match freshness.previous_observation_age_seconds {
                    Some(age) => out!(
                        "note: the prior base observation was {age}s old; the selected base was rechecked against the {}s reporting window",
                        freshness.max_age_seconds
                    ),
                    None => out!(
                        "note: the prior base observation age was unknown; the selected base was checked at this handoff"
                    ),
                }
            }
        }
        render_tab_rename(&tab_rename);
        if let Some(drift) = &report.default_branch
            && drift.behind > 0
        {
            out!(
                "{}: this worktree is {} commit(s) behind {}{}; catch up with \
                 `aethyme broker sync --session {}`",
                if drift.would_conflict {
                    "warning"
                } else {
                    "note"
                },
                drift.behind,
                drift.reference,
                if drift.would_conflict {
                    format!(
                        " and catching up would conflict in {}",
                        drift.conflicting_paths.join(", ")
                    )
                } else {
                    String::new()
                },
                session.id
            );
        }
        if let Some(note) = &report.default_branch_note {
            out!("note: {note}");
        }
        let _scope_capture = capture_declared_scopes(
            &mut broker,
            session.id,
            parsed.task.as_deref(),
            &parsed.declared_scopes,
            false,
        )?;
        if std::path::Path::new(&session.worktree_path) == broker.main_root() {
            out!(
                "note: main-checkout session — verification is advisory here \
                 (commits land on main before gates run); use a worktree \
                 session for enforced verification."
            );
        }
        // Pre-existing uncommitted work is not this session's, but the
        // repository's own pre-push gate validates the whole snapshot,
        // so it will fail the first push for reasons the session cannot
        // see. Saying so at adopt time is cheaper than discovering it
        // one rejected push at a time.
        if let Ok(repo) = crate::GitRepo::discover(std::path::Path::new(&session.worktree_path))
            && let Ok(dirty) = repo.dirty_paths()
            && !dirty.is_empty()
        {
            let shown = dirty.iter().take(5).cloned().collect::<Vec<_>>();
            out!(
                "warning: {} uncommitted path(s) already present in this checkout \
                 before the session began: {}{}",
                dirty.len(),
                shown.join(", "),
                if dirty.len() > shown.len() {
                    format!(", and {} more", dirty.len() - shown.len())
                } else {
                    String::new()
                }
            );
            out!(
                "         they are not owned by this session, and a repository \
                 pre-push gate validates the whole snapshot — commit or set them \
                 aside, or adopt an isolated worktree instead."
            );
        }
        if let Some(sync) = &report.integration_sync {
            let summary = match sync.outcome {
                crate::AdoptIntegrationSyncOutcome::AlreadyCurrent => "already current",
                crate::AdoptIntegrationSyncOutcome::FastForwarded => "fast-forwarded",
            };
            out!(
                "Integration synchronization: {summary} ({} -> {}, {} at {})",
                short_commit(&sync.before_head),
                short_commit(&sync.after_head),
                sync.integration_branch,
                short_commit(&sync.integration_head),
            );
        }
        if let Some(carried) = &report.carried_ownership {
            out!(
                "Ownership: carried from session {} (baseline {}); its {} unsubmitted commit(s) stay session-owned",
                carried.from_session,
                short_commit(&carried.baseline),
                carried.pending_owned_commits,
            );
        }
        if let Some(drift) = &report.integration_drift {
            out!(
                "Integration drift: {} (session HEAD {}, {} HEAD {}; {} ahead, {} behind)",
                drift.relation.as_str(),
                short_commit(&drift.session_head),
                drift.integration_branch,
                short_commit(&drift.integration_head),
                drift.ahead_commits,
                drift.behind_commits,
            );
            if !drift.overlapping_changed_paths.is_empty() {
                out!("Overlapping changed paths:");
                for path in &drift.overlapping_changed_paths {
                    out!("  {path}");
                }
            }
            if let Some(warning) = &drift.warning {
                out!("Warning: {warning}");
            }
            out!("Safe next action: {}", drift.safe_next_action);
        }
        render_guidance(&guidance);
        render_scratch(&scratch);
        render_planned_explicit_leases(&report.planned_explicit_leases);
        super::leases::render_lease_overlaps(&report.lease_overlaps);
        if let Some(check) = &planned_path_pr_overlaps {
            render_planned_path_pr_overlaps(check);
        }
        render_preparation_status(&report.preparation, false)?;
        if let Some(line) = broker.pr_overlap_heads_up(session) {
            out!("{line}");
        }
        render_duplicate_work(session.id, &broker.duplicate_work_for(session));
    }
    Ok(())
}

/// `broker start`.
fn record_start_response_timings(
    phases: &mut std::collections::BTreeMap<String, u64>,
    command_started: std::time::Instant,
    response_started: std::time::Instant,
) {
    phases.insert(
        "response_preparation".into(),
        u64::try_from(response_started.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    // Excludes serialization/output and metric persistence; the outer command
    // metric measures through output. Totals overlap the individual phases.
    phases.insert(
        "total_before_output".into(),
        u64::try_from(command_started.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    telemetry::set_command_metric_details(serde_json::json!({"phase_timings_ms": phases}));
}

fn record_start_render_timings(
    phases: &mut std::collections::BTreeMap<String, u64>,
    render_started: std::time::Instant,
) {
    phases.insert(
        "human_render_and_advisories".into(),
        u64::try_from(render_started.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    telemetry::set_command_metric_details(serde_json::json!({"phase_timings_ms": phases}));
}

/// The reuse decision for a `start`, from the caller's identity and the
/// existing sessions.
fn plan_start_reuse(
    broker: &mut Broker,
    task: &str,
    agent_identity: Option<&str>,
    tab_flag: Option<&String>,
) -> crate::StartReusePlan {
    use crate::session_holder::{AGENT_PID_ENV, Caller, ProcessTable, caller_in};
    let table = ProcessTable::snapshot();
    let caller = match &table {
        Some(table) => caller_in(table, std::env::var(AGENT_PID_ENV).ok().as_deref()),
        None => Caller::Unidentified,
    };
    let tab_name = session_context_value(
        tab_flag,
        &["AETHYME_SESSION_TAB_NAME", "AETHYME_CHAU7_TAB_NAME"],
    );
    broker.plan_start_reuse(&crate::StartReuseRequest {
        task,
        pull_request: None,
        agent_identity,
        tab_name: tab_name.as_deref(),
        caller: &caller,
        table: table.as_ref(),
    })
}

/// The suggestion a start prints when it created a session although
/// existing ones of the caller match the same work.
fn reuse_suggestion_json(plan: &crate::StartReusePlan, forced_new: bool) -> serde_json::Value {
    serde_json::json!({
        "reused": false,
        "forced_new": forced_new,
        "duplicate_candidates": plan.duplicate_candidates,
        "reason": plan.suggestion_reason,
        "suggestions": plan.suggestions,
    })
}

pub(super) fn run_start(parsed: Parsed) -> Result<(), UsageError> {
    let command_started = std::time::Instant::now();
    Broker::reject_integration_based_review_task(parsed.pull_request)?;
    let context = session_context(&parsed)?;
    let reuse_parsed = parsed.clone();
    let task = parsed
        .task
        .ok_or(UsageError::Message("start requires --task".into()))?;
    if parsed.stack_on.is_some() && parsed.base.is_some() {
        return Err(UsageError::Message(
            "--stack-on and --base cannot be combined: a stacked session starts at its parent's tip"
                .into(),
        ));
    }
    let open_started = std::time::Instant::now();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    warn_stale_broker_binary(&broker);
    let agent_identity = session_agent_identity(parsed.agent.as_deref());
    let open_ms = u64::try_from(open_started.elapsed().as_millis()).unwrap_or(u64::MAX);
    // `--stack-on` resolves the parent before any worktree exists; its tip is
    // the explicit base. Without it, a start run from inside another live
    // session's worktree is pointed at the flag rather than guessed at.
    let stack_plan = match parsed.stack_on {
        Some(parent) => Some(broker.stack_start_plan(parent)?),
        None => None,
    };
    let stack_hint = if stack_plan.is_none() && parsed.base.is_none() {
        stack_on_hint(&broker)
    } else {
        None
    };
    let explicit_base = stack_plan
        .as_ref()
        .map(|plan| plan.parent_tip.clone())
        .or_else(|| parsed.base.clone());
    // Checkout lifecycle phase 6: continue the caller's own idle or parked
    // session for the same work instead of creating another. `--new`, an
    // explicit base and a stacked start always create.
    let reuse_plan = plan_start_reuse(
        &mut broker,
        &task,
        agent_identity.as_deref(),
        parsed.tab_name.as_ref(),
    );
    if !parsed.new_session
        && explicit_base.is_none()
        && let Some(candidate) = reuse_plan.reuse.clone()
    {
        let auto = AutoReuse {
            force_new: format!(
                "aethyme broker start --new --task {}",
                serde_json::to_string(&task).unwrap_or_else(|_| "\"...\"".into())
            ),
            candidate,
        };
        let mut adopt = reuse_parsed;
        adopt.reuse = true;
        adopt.positional = vec![auto.candidate.worktree_path.clone()];
        adopt.task = Some(task.clone());
        let reused_id = auto.candidate.session_id;
        drop(broker);
        match run_adopt_with(adopt, Some(&auto)) {
            Ok(()) => return Ok(()),
            Err(error) => {
                let reason = match &error {
                    UsageError::Message(message) | UsageError::Exit { message, .. } => {
                        message.clone()
                    }
                    _ => "the reuse was refused".to_string(),
                };
                eprintln!(
                    "note: could not reuse session {reused_id} ({reason}); starting a new session instead"
                );
                broker = open_broker(parsed.read_only_snapshot)?;
            }
        }
    }
    let allocation_started = std::time::Instant::now();
    let allocation = {
        let _span = crate::phase_telemetry::span("session_start_checkout_prepare");
        broker.start_worktree_with_planned_paths_and_context_timed(
            &task,
            &parsed.planned_paths,
            agent_identity.as_deref(),
            context,
            explicit_base.as_deref(),
        )
    };
    let allocation_ms = u64::try_from(allocation_started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let crate::broker::TimedStartReport {
        report,
        mut phase_timings_ms,
    } = match allocation {
        Ok(report) => report,
        Err(error) => {
            // A failed allocation has no report: preserve observed coarse
            // phases without claiming unobserved internal phases were zero.
            telemetry::set_command_metric_details(
                serde_json::json!({"phase_timings_ms": {"broker_open": open_ms, "session_allocation": allocation_ms}}),
            );
            return Err(error.into());
        }
    };
    phase_timings_ms.insert("broker_open".into(), open_ms);
    phase_timings_ms.insert("session_allocation".into(), allocation_ms);
    {
        use crate::session_churn::{ChurnEvent, record, record_prepare};
        record(broker.store_ref(), ChurnEvent::StartNew);
        record_prepare(
            broker.store_ref(),
            std::time::Duration::from_millis(allocation_ms),
        );
        if reuse_plan.duplicate_candidates > 0 {
            record(broker.store_ref(), ChurnEvent::StartDuplicateCandidate);
        }
        if !reuse_plan.suggestions.is_empty() {
            record(broker.store_ref(), ChurnEvent::StartReuseSuggested);
        }
    }
    let stack = match &stack_plan {
        Some(plan) => Some(broker.record_session_stack(report.session.id, plan)?),
        None => None,
    };
    if let Some(hint) = &stack_hint {
        eprintln!("{hint}");
    }
    let response_started = std::time::Instant::now();
    // One line on stderr, so `--json` stays parseable: agents that read the
    // primary checkout while it trails the default branch read stale code.
    {
        let _span = crate::phase_telemetry::span("main_checkout_reminder");
        if let Some(line) = crate::main_checkout_sync::start_reminder(
            broker.store_ref(),
            broker.main_root(),
            crate::clock::epoch_ms(),
        ) {
            eprintln!("{line}");
        }
    }
    // `start-agent` binds nothing: the agent it spawns is a different process
    // from its caller, and binds on its own first command.
    telemetry::set_metric_session(report.session.id);
    bind_caller_as_holder(broker.store(), report.session.id);
    let tab_rename = crate::chau7_mcp::rename_session_tab_if_applicable(
        &report.session,
        None,
        broker
            .main_root()
            .file_name()
            .and_then(|name| name.to_str()),
    );
    let guidance = crate::session_guidance::load(broker.main_root());
    let session = &report.session;
    let scratch_started = std::time::Instant::now();
    let scratch = broker.ensure_session_scratch(session.id);
    phase_timings_ms.insert(
        "session_scratch".into(),
        u64::try_from(scratch_started.elapsed().as_millis()).unwrap_or(u64::MAX),
    );
    let planned_path_pr_overlaps = broker.cached_planned_path_pr_overlaps(
        session,
        &report.planned_explicit_leases,
        crate::clock::epoch_ms(),
    );
    let recipe = crate::broker::semantic_patch::recipe_name(&task).map(|name| {
        if report.start_base.evidence != crate::SessionStartBaseEvidence::FetchedDefaultBranch {
            return Err(
                "semantic patches require a session based on the fetched default branch".into(),
            );
        }
        let scratch_dir = scratch
            .path
            .as_deref()
            .ok_or("no session scratch directory")?;
        broker.prepare_semantic_patch(session, name, scratch_dir)
    });
    if parsed.json {
        let mut scopes = capture_declared_scopes(
            &mut broker,
            session.id,
            Some(task.as_str()),
            &parsed.declared_scopes,
            true,
        )?;
        match recipe {
            Some(Ok(candidate)) => scopes.semantic_patch = Some(candidate),
            Some(Err(warning)) => scopes.semantic_patch_warning = Some(warning),
            None => {}
        }
        let duplicates = broker.duplicate_work_for(session);
        record_start_response_timings(&mut phase_timings_ms, command_started, response_started);
        let rendered = session_action_json(
            &report,
            &tab_rename,
            Some(&guidance),
            &duplicates,
            Some(&scopes),
            planned_path_pr_overlaps.as_ref(),
            Some(&phase_timings_ms),
            Some(&scratch),
        )?;
        let reuse_note = (reuse_plan.duplicate_candidates > 0 || parsed.new_session)
            .then(|| reuse_suggestion_json(&reuse_plan, parsed.new_session));
        match (&stack, &stack_plan, reuse_note) {
            (None, _, None) => out!("{rendered}"),
            (stack, plan, reuse_note) => {
                let mut value: serde_json::Value = serde_json::from_str(&rendered)?;
                if let (Some(stack), Some(plan)) = (stack, plan) {
                    value["stack"] = serde_json::to_value(stack)?;
                    value["stack"]["parent_pushed"] = serde_json::json!(plan.parent_pushed);
                }
                if let Some(note) = reuse_note {
                    value["start_reuse"] = note;
                }
                out!("{}", serde_json::to_string_pretty(&value)?);
            }
        }
    } else {
        record_start_response_timings(&mut phase_timings_ms, command_started, response_started);
        let render_started = std::time::Instant::now();
        out!(
            "Started session {} — worktree {} on branch {}",
            session.id,
            session.worktree_path,
            session.branch
        );
        render_tab_rename(&tab_rename);
        let _scope_capture = capture_declared_scopes(
            &mut broker,
            session.id,
            Some(task.as_str()),
            &parsed.declared_scopes,
            false,
        )?;
        match recipe {
            Some(Ok(candidate)) => {
                out!(
                    "Semantic patch {:?} rewrote {} calls in {} files. Verification {}. Review {:?}",
                    candidate.recipe,
                    candidate.replacements,
                    candidate.files.len(),
                    candidate.gate_status,
                    candidate.patch_file,
                );
                if let Some(diagnostic) = candidate.gate_diagnostic {
                    out!("Warning: semantic patch verification unavailable ({diagnostic:?})");
                }
            }
            Some(Err(warning)) => out!("Warning: semantic patch unavailable ({warning:?})"),
            None => {}
        }
        render_start_base(&report.start_base);
        if let (Some(stack), Some(plan)) = (&stack, &stack_plan) {
            out!(
                "Stacked on session {} ({} at {}); its draft PR will target {}.{}",
                stack.parent_session_id,
                stack.parent_branch,
                short_commit(&stack.parent_tip),
                stack.base_branch,
                if plan.parent_pushed {
                    ""
                } else {
                    " The parent branch is not pushed at this tip yet: push the parent before `push --pr` here."
                }
            );
        }
        render_worktree_placement(&report.worktree_placement);
        render_guidance(&guidance);
        render_scratch(&scratch);
        render_planned_explicit_leases(&report.planned_explicit_leases);
        super::leases::render_lease_overlaps(&report.lease_overlaps);
        if let Some(check) = &planned_path_pr_overlaps {
            render_planned_path_pr_overlaps(check);
        }
        render_preparation_status(&report.preparation, false)?;
        if let Some(line) = broker.pr_overlap_heads_up(session) {
            out!("{line}");
        }
        render_duplicate_work(session.id, &broker.duplicate_work_for(session));
        if let Some(reason) = reuse_plan.suggestion_reason
            && !parsed.new_session
        {
            for candidate in &reuse_plan.suggestions {
                out!(
                    "suggestion: session {} ({}) looks like the same work ({}); {reason}, so a \
                     new session was created. To continue it instead: cd {} && aethyme broker \
                     start --reuse --task \"...\"",
                    candidate.session_id,
                    candidate.status.as_str(),
                    candidate.describe(),
                    candidate.worktree_path
                );
            }
        }
        // Transcript archiving on by default: while the first-run wait runs,
        // say so where a person starting work will read it.
        for line in crate::transcripts::start_notice_lines() {
            out!("{line}");
        }
        out!("Worktree: cd {}", session.worktree_path);
        record_start_render_timings(&mut phase_timings_ms, render_started);
        out!(
            "Startup phase timings (ms): {}",
            serde_json::to_string(&phase_timings_ms)?
        );
    }
    Ok(())
}

/// The hint for a `start` run from inside another live session's worktree.
fn stack_on_hint(broker: &Broker) -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    let checkout = crate::GitRepo::discover(&cwd).ok()?;
    let root = checkout.root().to_string_lossy().into_owned();
    if std::path::Path::new(&root) == broker.main_root() {
        return None;
    }
    let session = broker.store_ref().session_for_worktree(&root).ok()??;
    (!session.status.is_closed()).then(|| {
        format!(
            "note: started from inside session {id}'s worktree; the new session starts from the \
             default branch. To build on session {id}'s unmerged work instead, start with \
             `--stack-on {id}`.",
            id = session.id
        )
    })
}

/// `broker start-agent`.
pub(super) fn run_start_agent(parsed: Parsed) -> Result<(), UsageError> {
    let command_started = std::time::Instant::now();
    Broker::reject_integration_based_review_task(parsed.pull_request)?;
    let context = session_context(&parsed)?;
    let task = parsed
        .task
        .ok_or(UsageError::Message("start-agent requires --task".into()))?;
    let cmd = parsed
        .cmd
        .ok_or(UsageError::Message("start-agent requires --cmd".into()))?;
    let open_started = std::time::Instant::now();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    warn_stale_broker_binary(&broker);
    let agent_identity = session_agent_identity(parsed.agent.as_deref());
    let open_ms = u64::try_from(open_started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let allocation_started = std::time::Instant::now();
    let allocation = broker.start_agent_report_with_context_timed(
        &task,
        &cmd,
        agent_identity.as_deref(),
        context,
        parsed.base.as_deref(),
    );
    let allocation_ms = u64::try_from(allocation_started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let crate::broker::TimedStartReport {
        report,
        mut phase_timings_ms,
    } = match allocation {
        Ok(report) => report,
        Err(error) => {
            telemetry::set_command_metric_details(
                serde_json::json!({"phase_timings_ms": {"broker_open": open_ms, "session_allocation": allocation_ms}}),
            );
            return Err(error.into());
        }
    };
    phase_timings_ms.insert("broker_open".into(), open_ms);
    phase_timings_ms.insert("session_allocation".into(), allocation_ms);
    telemetry::set_metric_session(report.session.id);
    let response_started = std::time::Instant::now();
    let tab_rename = crate::chau7_mcp::rename_session_tab(
        &report.session,
        None,
        broker
            .main_root()
            .file_name()
            .and_then(|name| name.to_str()),
    );
    let session = &report.session;
    if parsed.json {
        let duplicates = broker.duplicate_work_for(session);
        record_start_response_timings(&mut phase_timings_ms, command_started, response_started);
        out!(
            "{}",
            session_action_json(
                &report,
                &tab_rename,
                None,
                &duplicates,
                None,
                None,
                Some(&phase_timings_ms),
                None,
            )?
        );
    } else {
        record_start_response_timings(&mut phase_timings_ms, command_started, response_started);
        let render_started = std::time::Instant::now();
        out!(
            "Started session {} (pid {}) — worktree {} on branch {}\nLog: {}",
            session.id,
            session.pid.unwrap_or(-1),
            session.worktree_path,
            session.branch,
            session.log_path.as_deref().unwrap_or("-"),
        );
        render_tab_rename(&tab_rename);
        render_start_base(&report.start_base);
        render_worktree_placement(&report.worktree_placement);
        render_duplicate_work(session.id, &broker.duplicate_work_for(session));
        record_start_render_timings(&mut phase_timings_ms, render_started);
        out!(
            "Startup phase timings (ms): {}",
            serde_json::to_string(&phase_timings_ms)?
        );
    }
    Ok(())
}

/// `broker prepare`.
/// How long `prepare` waits for a shared preparation cache another session
/// holds when `--wait` is not given.
///
/// Shared caches are serialized host-wide, so two sessions preparing at once
/// is ordinary contention, not an error. Refusing immediately made the caller
/// poll by hand: measured on 2026-11-11, 29% of `prepare` runs in the busiest
/// repository exited with "exclusive key is held" and were simply retried.
/// `--wait 0s` keeps the fail-fast behaviour.
pub(super) const DEFAULT_PREPARE_SHARED_CACHE_WAIT: std::time::Duration =
    std::time::Duration::from_secs(600);

pub(super) fn run_prepare(parsed: Parsed) -> Result<(), UsageError> {
    let session_id = parsed
        .session
        .ok_or_else(|| UsageError::Message("prepare requires --session <id>".into()))?;
    match parsed.positional.first().map(String::as_str) {
        Some("status") => {
            if parsed.positional.len() != 1 {
                return Err(UsageError::Message(
                    "prepare status accepts no additional arguments".into(),
                ));
            }
            if parsed.offline || parsed.wait.is_some() {
                return Err(UsageError::Message(
                    "--offline and --wait apply only to preparation execution".into(),
                ));
            }
            let broker = open_broker(true)?;
            let status = broker.preparation_status(session_id)?;
            render_preparation_status(&status, parsed.json)?;
        }
        None => {
            let wait = parsed
                .wait
                .as_deref()
                .map(parse_resource_duration)
                .transpose()?
                .unwrap_or(DEFAULT_PREPARE_SHARED_CACHE_WAIT);
            let mut broker = open_broker(parsed.read_only_snapshot)?;
            let report = broker.prepare_session(session_id, parsed.offline, wait)?;
            telemetry::set_command_metric_details(report.metric_details());
            if parsed.json {
                out!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                out!(
                    "Preparation {:?} for session {} (digest {})",
                    report.state,
                    report.session_id,
                    short_sha(&report.digest)
                );
                for step in &report.steps {
                    out!(
                        "  {}: {} (exit {:?})",
                        step.name,
                        if step.succeeded { "passed" } else { "failed" },
                        step.exit_code
                    );
                }
                if report.shared_cache_coordinated {
                    out!("Shared cache: coordinated host-wide");
                }
                out!("Next: {}", report.next_action);
            }
        }
        Some(other) => {
            return Err(UsageError::Message(format!(
                "unknown prepare action {other:?}; expected status or no action"
            )));
        }
    }
    Ok(())
}

/// `broker agents`.
pub(super) fn run_agents(parsed: Parsed) -> Result<(), UsageError> {
    // A report, never a decision: it may reuse changed-path answers.
    crate::worktree_watch::allow_reuse_for_this_command();
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let (overlaps, views) = if parsed.read_only_snapshot {
        (
            broker.lease_overlaps_snapshot()?,
            broker.agents_snapshot(now_ms())?,
        )
    } else {
        (broker.refresh_leases()?, broker.agents(now_ms())?)
    };
    let overlap_pairs = broker.overlap_pairs_snapshot(&overlaps);
    if parsed.json {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "agents": views,
                "overlaps": overlaps,
                "overlap_pairs": overlap_pairs,
            }))?
        );
    } else if views.is_empty() {
        out!(
            "No live sessions. Start one with `aethyme broker start --task \"...\" --short-name \"<short name>\"`."
        );
    } else {
        out!(
            "{:<4} {:<8} {:<8} {:<24} TASK",
            "ID",
            "STATUS",
            "ORIGIN",
            "BRANCH"
        );
        for view in views {
            out!(
                "{:<4} {:<8} {:<8} {:<24} {}",
                view.session.id,
                view.derived_status.as_str(),
                view.session.origin.as_str(),
                view.session.branch,
                view.session.task.as_deref().unwrap_or("-"),
            );
        }
        print_overlap_warnings(&overlap_pairs);
    }
    Ok(())
}

/// `broker owners`: the sessions behind landed commits (#1238).
pub(super) fn run_owners(parsed: Parsed) -> Result<(), UsageError> {
    let range = parsed
        .commits
        .clone()
        .ok_or_else(|| UsageError::Message("owners requires --commits <from>..<to>".into()))?;
    if let Some(extra) = parsed.positional.first() {
        return Err(UsageError::Message(format!(
            "owners takes no positional arguments; got {extra:?}"
        )));
    }
    let broker = open_broker(parsed.read_only_snapshot)?;
    let report = broker.owners(&range, &parsed.planned_paths, now_ms())?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let scope = if report.paths.is_empty() {
        String::new()
    } else {
        format!(" touching {}", report.paths.join(", "))
    };
    out!(
        "{} commit(s) in {}{}{}.",
        report.commits.len(),
        report.range,
        scope,
        if report.truncated {
            format!(" (newest {} only)", crate::MAX_OWNER_COMMITS)
        } else {
            String::new()
        }
    );
    if report.owners.is_empty() {
        out!("No owning session found.");
    } else {
        out!(
            "{:<6} {:<8} {:<5} {:<6} {:<40} COMMITS",
            "ID",
            "STATUS",
            "LIVE",
            "PR",
            "BRANCH"
        );
        for owner in &report.owners {
            out!(
                "{:<6} {:<8} {:<5} {:<6} {:<40} {}",
                owner.session_id,
                owner.status.as_str(),
                if owner.live { "yes" } else { "no" },
                owner
                    .pull_request
                    .map(|number| format!("#{number}"))
                    .unwrap_or_else(|| "-".into()),
                owner.branch,
                owner
                    .commits
                    .iter()
                    .map(|sha| &sha[..sha.len().min(9)])
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
    }
    if !report.unowned.is_empty() {
        out!(
            "Without an owning session: {}",
            report
                .unowned
                .iter()
                .map(|sha| &sha[..sha.len().min(9)])
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    Ok(())
}

/// `broker handoff`.
pub(super) fn run_handoff(parsed: Parsed) -> Result<(), UsageError> {
    // Refuse a malformed selector before the writable open below, whose
    // startup maintenance a refused command must not trigger.
    match (parsed.session, parsed.worktree.as_deref()) {
        (Some(_), Some(_)) => {
            return Err(UsageError::Message(
                "handoff takes either --session <id> or --worktree <path>, not both".into(),
            ));
        }
        (None, None) => {
            return Err(UsageError::Message(
                "handoff requires --session <id> or --worktree <path>".into(),
            ));
        }
        _ => {}
    }
    let broker = open_broker(parsed.read_only_snapshot)?;
    let report = match (parsed.session, parsed.worktree.as_deref()) {
        (Some(session), None) => broker.latest_handoff_for_session(session)?,
        (None, Some(worktree)) => {
            let worktree = resolve_handoff_worktree(worktree)?;
            broker.latest_handoff_for_worktree(&worktree)?
        }
        (Some(_), Some(_)) => {
            return Err(UsageError::Message(
                "handoff takes either --session <id> or --worktree <path>, not both".into(),
            ));
        }
        (None, None) => {
            return Err(UsageError::Message(
                "handoff requires --session <id> or --worktree <path>".into(),
            ));
        }
    };
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_handoff_report(&report);
    }
    Ok(())
}

/// What `broker finish` gives its closing Git checks when `--timeout` is
/// absent. The checks are read-only until the close, so the limit only bounds
/// a hung Git; it was 10 s until 2026-11-11, when 640 of 4,490 recorded
/// finishes (14%) had expired at it and been retried by hand with the doubled
/// value the refusal prints. Successful finishes ran 12 s at the median and
/// 44 s at the 90th percentile end to end.
const FINISH_GIT_DEADLINE_SECONDS: u64 = 60;

/// `broker finish`.
pub(super) fn run_finish(parsed: Parsed) -> Result<(), UsageError> {
    let session = parsed
        .session
        .ok_or(UsageError::Message("finish requires --session <id>".into()))?;
    let abandon_reason = abandon_reason(&parsed)?;
    let timeout_seconds = parsed
        .timeout_seconds
        .unwrap_or(FINISH_GIT_DEADLINE_SECONDS);
    if !(1..=86_400).contains(&timeout_seconds) {
        return Err(UsageError::Message(
            "finish --timeout must be between 1 and 86400 seconds".into(),
        ));
    }
    // Open outside the deadline: opening runs host-wide maintenance (the
    // autonomous artifact sweep) whose cost depends on every repository on the
    // machine, not on this session, and would otherwise spend the budget
    // before the first finish check runs.
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    telemetry::set_metric_repository(broker.main_root());
    let options = crate::FinishOptions {
        keep_worktree: parsed.keep_worktree,
    };
    let report = match crate::git::with_git_deadline(
        std::time::Duration::from_secs(timeout_seconds),
        || -> Result<_, UsageError> {
            Ok(match abandon_reason {
                Some(reason) => broker.finish_abandoning_unpushed(session, options, reason)?,
                None => broker.finish_with_options(session, options)?,
            })
        },
    ) {
        Ok(report) => report,
        Err(error) => {
            // Read the record back rather than infer it: the deadline can
            // fall before the close or, for an artifact read, after it.
            let state = broker
                .store()
                .session(session)
                .ok()
                .map(|record| record.status);
            return Err(finish_error_context(error, timeout_seconds, session, state));
        }
    };
    if report.status == crate::FinishStatus::Blocked {
        let message = "session is not ready to finish";
        if parsed.json {
            let mut value = serde_json::to_value(&report)?;
            value
                .as_object_mut()
                .expect("finish report is an object")
                .insert(
                    "error".into(),
                    serde_json::json!({
                        "code": crate::exit_status::REFUSED,
                        "message": message,
                    }),
                );
            out!("{}", serde_json::to_string_pretty(&value)?);
            return Err(UsageError::SilentExit(crate::exit_status::REFUSED));
        }
        render_finish_report(&report);
        return Err(UsageError::Exit {
            message: message.into(),
            code: crate::exit_status::REFUSED,
        });
    }
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_finish_report(&report);
    }
    // After the report: the session is closed either way, and a repack that
    // cannot be started must not turn a finished session into a failure.
    if let Ok(Some(estimate)) = broker.maybe_start_object_store_maintenance() {
        eprintln!(
            "note: started a background `git gc --no-prune` for about {estimate} loose Git objects"
        );
    }
    Ok(())
}

fn finish_error_context(
    error: UsageError,
    timeout_seconds: u64,
    session: i64,
    state: Option<crate::SessionStatus>,
) -> UsageError {
    let (message, exit_code) = match error {
        UsageError::Message(message) => (message, None),
        UsageError::Exit { message, code } => (message, Some(code)),
        other => return other,
    };
    let timed_out = message.contains("did not finish within")
        || (message.contains("git ")
            && (message.contains(" timed out after ")
                || message.contains(" was not started: the command's deadline")));
    if !timed_out {
        let next = match state {
            Some(state) if !state.is_closed() => format!(
                "session {session} is still {} and nothing was closed; inspect \
                 `aethyme broker status --json`, address the original error, then retry finish",
                state.as_str()
            ),
            Some(state) => format!(
                "session {session} is already {}; do not retry finish: inspect \
                 `aethyme broker advanced handoff --session {session}` and \
                 `aethyme broker status --json`",
                state.as_str()
            ),
            None => format!(
                "the session record could not be read back; inspect \
                 `aethyme broker status --full --json` before retrying, and \
                 `aethyme broker advanced handoff --session {session}` if the session is already closed"
            ),
        };
        let message = format!("{message}; {next}");
        return match exit_code {
            Some(code) => UsageError::Exit { message, code },
            None => UsageError::Message(message),
        };
    }
    // Name what was waited on (the Git command and its limit), what state the
    // session was left in, and the one next step that state allows (#494).
    let next = match state {
        Some(state) if !state.is_closed() => format!(
            "session {session} is still {} and nothing was closed, so retrying is safe: \
             `aethyme broker finish --session {session} --timeout {}`; if it times out again, \
             check `aethyme broker status --json` for a process holding the repository",
            state.as_str(),
            timeout_seconds.saturating_mul(2).min(86_400)
        ),
        Some(state) => format!(
            "session {session} is already {}; only its follow-up work timed out, so do not \
             retry finish: inspect `aethyme broker advanced handoff --session {session}` and \
             `aethyme broker status --json`",
            state.as_str()
        ),
        None => format!(
            "the session record could not be read back; inspect \
             `aethyme broker status --full --json` \
             before retrying, and `aethyme broker advanced handoff --session {session}` if the \
             session is already closed"
        ),
    };
    let message =
        format!("finish timed out after {timeout_seconds}s waiting on Git ({message}); {next}");
    match exit_code {
        Some(code) => UsageError::Exit { message, code },
        None => UsageError::Message(message),
    }
}

/// `--abandon --reason` as one decision: abandoning unpushed work without
/// saying why would leave the record as empty as the silent close it replaces,
/// and a reason without `--abandon` authorizes nothing.
fn abandon_reason(parsed: &Parsed) -> Result<Option<&str>, UsageError> {
    let reason = parsed
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty());
    match (parsed.abandon, reason) {
        (true, Some(reason)) => Ok(Some(reason)),
        (true, None) => Err(UsageError::Message(
            "--abandon requires --reason \"<why>\"; the reason is recorded with the abandoned commits"
                .into(),
        )),
        (false, Some(_)) => Err(UsageError::Message(
            "--reason is only meaningful with --abandon".into(),
        )),
        (false, None) => Ok(None),
    }
}

/// `broker close`.
pub(super) fn run_close(parsed: Parsed) -> Result<(), UsageError> {
    let session = parsed
        .session
        .ok_or(UsageError::Message("close requires --session <id>".into()))?;
    let abandon_reason = abandon_reason(&parsed)?;
    if parsed.duplicate_of.is_some() && abandon_reason.is_some() {
        return Err(UsageError::Message(
            "--duplicate-of cannot be combined with --abandon".into(),
        ));
    }
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    match (abandon_reason, parsed.duplicate_of) {
        (Some(reason), _) => broker.close_abandoning_unpushed(session, reason)?,
        (_, Some(other)) => broker.close_duplicate_session(session, other)?,
        _ => broker.close(session)?,
    }
    if parsed.json {
        out!("{}", serde_json::json!({ "closed": session }));
    } else {
        out!(
            "Session {session} closed; checkout and branch remain available. Policy may reclaim known ignored build artifacts. \
             Next task on the same worktree: `aethyme broker start --adopt --task \"...\" --short-name \"<short name>\"`."
        );
    }
    Ok(())
}

/// `broker heartbeat`.
/// `broker task`: show or update what a session is working on.
pub(super) fn run_task(parsed: Parsed) -> Result<(), UsageError> {
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let session_id = match parsed.session {
        Some(id) => id,
        None => {
            let cwd = std::env::current_dir().map_err(|e| UsageError::Message(e.to_string()))?;
            let checkout = crate::GitRepo::discover(&cwd)?;
            broker
                .store()
                .session_for_worktree(checkout.root().to_string_lossy().as_ref())?
                .ok_or(UsageError::Message(
                    "this checkout has no broker session; pass --session <id>".into(),
                ))?
                .id
        }
    };
    let mut changed = false;
    if let Some(task) = parsed.task.as_deref() {
        let previous = broker.store().set_session_task(session_id, task)?;
        changed = previous.as_deref() != Some(task);
        let by_agent = matches!(
            crate::session_holder::caller(),
            crate::session_holder::Caller::Agent(_)
        );
        crate::task_context::record_update(
            broker.main_root(),
            session_id,
            previous.as_deref(),
            task,
            by_agent,
        );
    }
    let session = broker.store().session(session_id)?;
    let original = broker.store().original_session_task(session_id)?;
    if parsed.json {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "session_id": session_id,
                "task": session.task,
                "original_task": original,
                "changed": changed,
            }))?
        );
        return Ok(());
    }
    out!(
        "Session {session_id} task: {}",
        session.task.as_deref().unwrap_or("(none)")
    );
    if let Some(original) = original.filter(|original| session.task.as_ref() != Some(original)) {
        out!("Original task: {original}");
    }
    Ok(())
}

pub(super) fn run_heartbeat(
    parsed: Parsed,
    heartbeat: crate::session_holder::TaskLeaseHeartbeat,
) -> Result<(), UsageError> {
    let session_id = parsed.session.ok_or(UsageError::Message(
        "heartbeat requires --session <id>".into(),
    ))?;
    match heartbeat {
        crate::session_holder::TaskLeaseHeartbeat::Renewed
        | crate::session_holder::TaskLeaseHeartbeat::Current
        | crate::session_holder::TaskLeaseHeartbeat::Upgraded => {
            if parsed.json {
                out!(
                    "{}",
                    serde_json::json!({
                        "session_id": session_id,
                        "state": heartbeat.as_str(),
                    })
                );
            } else {
                match heartbeat {
                    crate::session_holder::TaskLeaseHeartbeat::Upgraded => {
                        out!("Enabled the guarded task lease for session {session_id}.")
                    }
                    crate::session_holder::TaskLeaseHeartbeat::Renewed => {
                        out!("Renewed the guarded task lease for session {session_id}.")
                    }
                    _ => out!("Session {session_id}'s task lease is current."),
                }
            }
            Ok(())
        }
        crate::session_holder::TaskLeaseHeartbeat::NotHolder => Err(UsageError::Message(format!(
            "this process is not the recorded holder of session {session_id}"
        ))),
        crate::session_holder::TaskLeaseHeartbeat::LegacyProtected => {
            Err(UsageError::Message(format!(
                "session {session_id} has a legacy or unsupported holder binding; it remains protected from task-lease expiry"
            )))
        }
    }
}

/// `broker worktrees`.
pub(super) fn run_worktrees(parsed: Parsed) -> Result<(), UsageError> {
    let mut broker = open_broker(parsed.read_only_snapshot)?;
    let sizing = if parsed.measure {
        crate::WorktreeSizing::Measure
    } else {
        crate::WorktreeSizing::Bounded {
            budget: crate::WORKTREE_REPORT_SIZE_BUDGET,
        }
    };
    let report = broker.worktree_report(sizing)?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render_worktree_report(&report);
    }
    Ok(())
}

/// `broker cleanup audit`.
fn run_cleanup_audit(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() > 1 {
        return Err(UsageError::Message(
            "cleanup audit takes no session id; it audits the whole repository".into(),
        ));
    }
    let broker = match parsed.repository.as_deref() {
        Some(path) => {
            let path = std::path::Path::new(path);
            if !path.is_dir() {
                return Err(UsageError::Message(format!(
                    "cleanup audit --repo takes a local repository path; {} is not a directory",
                    path.display()
                )));
            }
            if parsed.read_only_snapshot {
                crate::Broker::open_snapshot(path)?
            } else {
                crate::Broker::open(path)?
            }
        }
        None => open_broker(parsed.read_only_snapshot)?,
    };
    let audit = broker.cleanup_audit()?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&audit)?);
    } else {
        render_cleanup_audit(&audit, parsed.detail);
    }
    Ok(())
}

/// `broker cleanup jj-workspaces`: read-only, on a snapshot of the broker
/// database, so it can inspect any repository without writing to it.
fn run_cleanup_jj_workspaces(parsed: Parsed) -> Result<(), UsageError> {
    if parsed.positional.len() > 1 {
        return Err(UsageError::Message(
            "cleanup jj-workspaces takes no session id; it reports the whole repository".into(),
        ));
    }
    let broker = match parsed.repository.as_deref() {
        Some(path) => {
            let path = std::path::Path::new(path);
            if !path.is_dir() {
                return Err(UsageError::Message(format!(
                    "cleanup jj-workspaces --repo takes a local repository path; {} is not a directory",
                    path.display()
                )));
            }
            crate::Broker::open_snapshot(path)?
        }
        None => open_broker(true)?,
    };
    let report = {
        let _span = crate::phase_telemetry::span("jj_orphan_workspace_report");
        broker.jj_orphan_workspace_report()
    };
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    out!(
        "JJ workspaces: {} examined, {} would be forgotten (per pass: {})",
        report.examined,
        report.orphans.len(),
        if report.per_pass == 0 {
            "off".to_string()
        } else {
            report.per_pass.to_string()
        }
    );
    for (reason, count) in &report.kept_by_reason {
        out!("  kept {reason}: {count}");
    }
    if let Some(skipped) = &report.skipped {
        out!("  skipped: {skipped}");
    }
    if let Some(error) = &report.error {
        out!("  error: {error}");
    }
    if let Some(failure) = &report.last_removal_forget_failure {
        out!("  last failed forget at checkout removal: {failure}");
    }
    for orphan in &report.orphans {
        out!("  {}  {}", orphan.name, orphan.path.display());
    }
    Ok(())
}

pub(super) fn render_cleanup_audit(audit: &crate::CleanupAudit, detail: bool) {
    let target = &audit.target;
    out!("Cleanup audit: {}", audit.repository);
    out!(
        "  target: {} at {} ({}); local {} {}; integration {} {}",
        target.proof_ref,
        target.proof_commit,
        target.branch_source,
        target.local_ref,
        target.local_commit.as_deref().unwrap_or("(missing)"),
        target.integration_ref,
        target.integration_commit.as_deref().unwrap_or("(missing)"),
    );
    for warning in &audit.warnings {
        out!("  Warning: {warning}");
    }
    out!(
        "  {} item(s): {}",
        audit.summary.item_count,
        audit
            .summary
            .by_disposition
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(name, count)| format!("{name} {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    out!(
        "  work: {}",
        audit
            .summary
            .by_work_state
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(name, count)| format!("{name} {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    out!(
        "  measured: {}; removable now: {} in {} item(s); unmeasured: {}",
        human_bytes(audit.summary.measured_bytes),
        human_bytes(audit.summary.removable_bytes),
        audit.summary.removable_count,
        audit.summary.unmeasured_count,
    );
    render_capped(&audit.items, GC_LIST_CAP, detail, |item| {
        let owner = match &item.owner {
            crate::AuditOwner::Session {
                session_id, status, ..
            } => format!("session {session_id} ({status})"),
            crate::AuditOwner::None => "no session".into(),
        };
        out!(
            "  {}: {} [{}; work: {}] {}{}",
            owner,
            item.disposition.as_str(),
            item.checkout.as_str(),
            item.work_state,
            item.bytes
                .map(human_bytes)
                .unwrap_or_else(|| "size unavailable".into()),
            if item.removable { ", removable" } else { "" },
        );
        if let Some(path) = &item.path {
            out!("    {path}");
        }
        if item.tracked_changes + item.untracked_files > 0 {
            out!(
                "    uncommitted: {} tracked, {} untracked",
                item.tracked_changes,
                item.untracked_files
            );
        }
        for pr in &item.pull_requests {
            out!(
                "    recorded PR: {}#{} (observed: {}; at: {}; merged at: {})",
                pr.repository,
                pr.number,
                pr.observed_state.as_deref().unwrap_or("unknown"),
                pr.observed_at
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "unknown".into()),
                pr.merged_at
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "unknown".into())
            );
        }
        for evidence in &item.evidence {
            out!("    evidence: {evidence}");
        }
        if let Some(blocker) = &item.blocker {
            out!("    blocker: {blocker}");
        }
        out!("    next: {}", item.next_action);
    });
    out!("  cleanup plan digest: {}", audit.cleanup_plan_digest);
    match &audit.apply_command {
        Some(command) => out!("  apply: {command}"),
        None if audit.summary.removable_count > 0 => {
            out!("  apply: withheld (see the warning above)")
        }
        None => out!("  apply: none (nothing the reviewed plan may remove)"),
    }
}

/// `broker cleanup resolve <session-id> --archive [--confirm <sha256>]`.
fn open_cleanup_resolve_broker(read_only_snapshot: bool) -> Result<Broker, UsageError> {
    if read_only_snapshot {
        return open_broker(true);
    }
    let cwd = std::env::current_dir()
        .map_err(|err| UsageError::Message(format!("cannot resolve cwd: {err}")))?;
    Ok(Broker::open_for_cleanup_resolve(&cwd)?)
}

fn run_cleanup_resolve(parsed: Parsed) -> Result<(), UsageError> {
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

/// `broker cleanup`.
pub(super) fn run_cleanup(parsed: Parsed) -> Result<(), UsageError> {
    match parsed.positional.first().map(String::as_str) {
        Some("audit") => return run_cleanup_audit(parsed),
        Some("jj-workspaces") => return run_cleanup_jj_workspaces(parsed),
        Some("resolve") => return run_cleanup_resolve(parsed),
        _ => {}
    }
    let bulk_plan = parsed.all_cleaned && !parsed.apply;
    if parsed.read_only_snapshot && !bulk_plan {
        return Err(UsageError::Message(
            "cleanup apply and single-session removal require the current writable repository database; --read-only-snapshot is available only for the --all-cleaned plan".into(),
        ));
    }
    // Every check below reads only the parsed arguments. Each runs before the
    // broker opens: a writable open resumes GC maintenance and its bounded
    // sweep, so a command refused for a usage error must not reach it.
    let scope = if parsed.all_cleaned {
        if !parsed.positional.is_empty() || parsed.force || parsed.dry_run {
            return Err(UsageError::Message(
                "cleanup --all-cleaned takes no session id, --force, or --dry-run; planning is already the default and --apply removes only revalidated eligible worktrees"
                    .into(),
            ));
        }
        if !parsed.apply && parsed.confirm.is_some() {
            return Err(UsageError::Message(
                "cleanup --all-cleaned --confirm requires --apply; review the current plan first"
                    .into(),
            ));
        }
        let scope = match (parsed.closed_before_ms, parsed.cleanup_after_session, parsed.limit) {
            (None, None, None) => None,
            (Some(before), after, Some(limit)) if before > 0 && after.unwrap_or(0) >= 0 && (1..=1000).contains(&limit) => Some((before, after.unwrap_or(0), limit)),
            _ => return Err(UsageError::Message("scoped cleanup requires --closed-before-ms and --limit (1-1000), with optional non-negative --after-session".into())),
        };
        // Only the digest comparison needs the plan; its shape does not.
        if parsed.apply
            && !parsed.confirm.as_deref().is_some_and(|confirm| {
                confirm.len() == 64 && confirm.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            return Err(crate::BrokerOpError::CleanupConfirmationNotSha256.into());
        }
        scope
    } else {
        None
    };
    let single_session = if parsed.all_cleaned {
        None
    } else {
        if parsed.closed_before_ms.is_some()
            || parsed.cleanup_after_session.is_some()
            || parsed.limit.is_some()
        {
            return Err(UsageError::Message(
                "cleanup scope flags require --all-cleaned".into(),
            ));
        }
        if parsed.apply {
            return Err(UsageError::Message(
                "cleanup <session-id> does not take --apply; use the exact command after finish reports cleanup safe"
                    .into(),
            ));
        }
        // The table admits these for `--all-cleaned`; for one session they
        // would be dropped, and `--dry-run` would then clean for real.
        if let Some(flag) = [
            ("--dry-run", parsed.dry_run),
            ("--confirm", parsed.confirm.is_some()),
            ("--detail", parsed.detail),
        ]
        .into_iter()
        .find_map(|(flag, given)| given.then_some(flag))
        {
            return Err(UsageError::Exit {
                message: format!(
                    "cleanup <session-id> does not take {flag}; it applies to cleanup --all-cleaned"
                ),
                code: crate::exit_status::USAGE,
            });
        }
        let id: i64 = parsed
            .positional
            .first()
            .ok_or(UsageError::Message(
                "cleanup requires a session id or --all-cleaned".into(),
            ))?
            .parse()
            .map_err(|_| UsageError::Message("session id must be an integer".into()))?;
        Some(id)
    };
    // The default bulk plan is diagnostic and removes nothing. Read a
    // compatibility snapshot so an unavailable bound worktree root can be
    // reported as a blocked item instead of failing before planning. Apply
    // and single-session cleanup still use the strictly validated writable DB.
    let mut broker = open_broker(bulk_plan)?;
    if let Some(id) = single_session {
        broker.cleanup(id, parsed.force)?;
        if parsed.json {
            out!("{{\"cleaned\":{id}}}");
        } else {
            out!("Cleaned session {id}.");
        }
    } else {
        let report = broker.cleanup_cleaned_worktrees_scoped(
            parsed.apply,
            parsed.confirm.as_deref(),
            scope,
        )?;
        if parsed.json {
            out!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            render_cleanup_sweep_report(&report, parsed.detail);
        }
    }
    Ok(())
}

#[cfg(test)]
mod worktree_root_display_tests {
    #[test]
    fn an_unverified_preferred_root_is_not_reported_as_inside() {
        assert_eq!(
            super::scanner_boundary_summary(false),
            "not verified outside the repository"
        );
    }
}

#[cfg(test)]
mod finish_error_context_tests {
    use super::{UsageError, finish_error_context};

    #[test]
    fn unrelated_errors_retain_their_exit_code_and_actual_session_state() {
        for state in [
            Some(crate::SessionStatus::Active),
            Some(crate::SessionStatus::Closed),
            None,
        ] {
            let result = finish_error_context(
                UsageError::Exit {
                    message: "repository metadata is unreadable".into(),
                    code: 7,
                },
                1,
                42,
                state,
            );
            let UsageError::Exit { message, code } = result else {
                panic!("error class must be preserved");
            };
            assert_eq!(code, 7);
            assert!(message.starts_with("repository metadata is unreadable;"));
            assert!(message.contains("aethyme broker status"));
            assert!(!message.contains("--timeout 2"));
            match state {
                Some(crate::SessionStatus::Active) => {
                    assert!(message.contains("session 42 is still active and nothing was closed"));
                }
                Some(crate::SessionStatus::Closed) => {
                    assert!(message.contains("session 42 is already closed; do not retry finish"));
                }
                None => assert!(message.contains("record could not be read back")),
                _ => unreachable!(),
            }
        }
    }
    #[test]
    fn message_errors_remain_message_errors_with_state_guidance() {
        let result = finish_error_context(
            UsageError::Message("repository metadata is unreadable".into()),
            1,
            42,
            Some(crate::SessionStatus::Active),
        );
        let UsageError::Message(message) = result else {
            panic!("message errors must retain their class");
        };
        assert!(message.starts_with("repository metadata is unreadable;"));
        assert!(message.contains("session 42 is still active and nothing was closed"));
    }

    #[test]
    fn timeout_errors_keep_their_exit_code_and_bounded_retry_guidance() {
        let result = finish_error_context(
            UsageError::Exit {
                message: "git rev-parse --show-toplevel did not finish within 1s".into(),
                code: 7,
            },
            1,
            42,
            Some(crate::SessionStatus::Active),
        );
        let UsageError::Exit { message, code } = result else {
            panic!("timeout errors must retain their class");
        };
        assert_eq!(code, 7);
        assert!(message.contains("finish timed out after 1s"));
        assert!(message.contains("finish --session 42 --timeout 2"));
    }

    #[test]
    fn the_enriched_git_timeout_wording_still_gets_bounded_retry_guidance() {
        for text in [
            "git rev-parse timed out after 1.0 s (limit 1.0 s, outer command deadline) in a/b",
            "git status was not started: the command's deadline had no time left",
        ] {
            let result = finish_error_context(
                UsageError::Message(text.into()),
                1,
                42,
                Some(crate::SessionStatus::Active),
            );
            let UsageError::Message(message) = result else {
                panic!("timeout errors must retain their class");
            };
            assert!(message.contains("finish timed out after 1s"), "{message}");
        }
    }
}

#[cfg(test)]
mod scratch_output_tests {
    /// `start --json` carries the scratch directory and what to put there;
    /// a session without one says `null` and why; `start-agent` omits both.
    #[test]
    fn start_json_carries_the_scratch_directory() {
        let tab = crate::chau7_mcp::SessionTabRename::NotApplicable {
            reason: "test".into(),
        };
        let report = serde_json::json!({"id": 1});
        let scratch = crate::broker::SessionScratch {
            path: Some(std::path::PathBuf::from(
                "/pool/.aethyme-session-scratch/s1-1",
            )),
            note: crate::broker::scratch_instruction().into(),
        };
        let text =
            super::session_action_json(&report, &tab, None, &[], None, None, None, Some(&scratch))
                .unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["scratch_dir"], "/pool/.aethyme-session-scratch/s1-1");
        assert!(
            value["scratch_dir_note"]
                .as_str()
                .unwrap()
                .contains("AETHYME_SESSION_SCRATCH_DIR")
        );
        assert!(
            value["scratch_dir_note"]
                .as_str()
                .unwrap()
                .ends_with(super::SCRATCH_NOT_TMP),
            "the note steers away from /tmp by name"
        );

        let none = crate::broker::SessionScratch {
            path: None,
            note: "the session is closed".into(),
        };
        let text =
            super::session_action_json(&report, &tab, None, &[], None, None, None, Some(&none))
                .unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(value["scratch_dir"].is_null());
        assert!(value.as_object().unwrap().contains_key("scratch_dir"));
        assert_eq!(value["scratch_dir_note"], "the session is closed");

        let text =
            super::session_action_json(&report, &tab, None, &[], None, None, None, None).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(!value.as_object().unwrap().contains_key("scratch_dir"));
    }
}
