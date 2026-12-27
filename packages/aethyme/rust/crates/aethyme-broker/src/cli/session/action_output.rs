//! What `start` and `adopt` report.

use super::*;

#[derive(serde::Serialize)]
struct SessionActionOutput<'a, T: serde::Serialize> {
    #[serde(flatten)]
    pub(super) report: &'a T,
    pub(super) tab_rename: &'a crate::chau7_mcp::SessionTabRename,
    /// The repository's working agreement; set by `start`, `--reuse` and
    /// `--adopt`, the moments an agent is about to begin work.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) guidance: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) guidance_source: Option<crate::session_guidance::GuidanceSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) guidance_warning: Option<&'a str>,
    /// The repository's `[authorization]` grants, shown with the agreement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) standing_authorizations: Option<StandingAuthorizationsOutput>,
    /// The session's scratch directory (`null` when it has none); set by
    /// `start`, `--reuse` and `--adopt`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) scratch_dir: Option<Option<&'a std::path::Path>>,
    /// What to put there, or why there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) scratch_dir_note: Option<std::borrow::Cow<'a, str>>,
    /// Other sessions that look like the same work; omitted when none.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub(super) duplicate_work: &'a [crate::DuplicateWork],
    #[serde(flatten)]
    pub(super) scopes: Option<&'a SessionScopeOutput>,
    /// Cached, path-only advisory for explicit planned leases.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) planned_path_pr_overlaps: Option<&'a crate::PlannedPathPrOverlapCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) phase_timings_ms: Option<&'a std::collections::BTreeMap<String, u64>>,
}

#[derive(serde::Serialize)]
pub(super) struct SessionScopeOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) knowledge_context: Option<serde_json::Value>,
    /// Omitted when the scope is unavailable; an empty array means no match.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) scope_overlaps: Option<Vec<crate::ScopeOverlap>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) scope_overlaps_warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) task_context: Option<crate::broker::TaskContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) semantic_patch: Option<crate::broker::semantic_patch::SemanticPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) semantic_patch_warning: Option<String>,
}

/// `[authorization]` as `broker start --json` reports it: each key, and the
/// lines the human output prints.
#[derive(serde::Serialize)]
struct StandingAuthorizationsOutput {
    #[serde(flatten)]
    pub(super) grants: crate::session_guidance::StandingAuthorizations,
    pub(super) lines: Vec<&'static str>,
}

/// One warning line per other session that looks like the same work.
pub(super) fn render_duplicate_work(session_id: i64, duplicates: &[crate::DuplicateWork]) {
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

pub(super) fn render_tab_rename(outcome: &crate::chau7_mcp::SessionTabRename) {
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
pub(super) fn session_action_json<T: serde::Serialize>(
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
