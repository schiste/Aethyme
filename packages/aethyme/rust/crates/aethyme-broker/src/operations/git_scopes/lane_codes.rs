//! Stable reason codes for an unavailable lane.

use super::*;

pub(super) fn unavailable(reason: &str) -> BrokerOpError {
    BrokerOpError::InvalidCoordinatedOperation {
        reason: format!("{UNAVAILABLE_PREFIX}{reason}; use the repository-wide spelling"),
    }
}

/// `push.followTags` is set: the strict spelling would stop following tags.
pub(crate) const LANE_PUSH_FOLLOWS_TAGS: &str = "push_follow_tags";

/// `coordination.session_hooks_hold_repository_lock = true`, and a hook the
/// opt-out names exists (or the operation is a commit).
pub(crate) const LANE_SESSION_HOOKS_HOLD_LOCK: &str = "session_hooks_hold_repository_lock";

/// The caller declared `--scope`; a session commit lane is derived, never declared.
pub(crate) const LANE_DECLARED_SCOPE: &str = "declared_scope";

/// The operation's session is missing or closed.
pub(crate) const LANE_NO_LIVE_SESSION: &str = "no_live_session";

/// The argv is not one of the closed profiles (`unrecognized resource profile`).
pub(crate) const LANE_NOT_STRICT_SPELLING: &str = "not_strict_spelling";

/// A `--force-with-lease` replacement: never a closed profile.
pub(crate) const LANE_FORCE_WITH_LEASE: &str = "force_with_lease_push";

/// A push that writes a branch other than the caller's own session branch.
pub(crate) const LANE_NOT_SESSION_BRANCH: &str = "not_session_branch";

/// The admission budget ran out while proving the footprint.
pub(crate) const LANE_ADMISSION_TIMED_OUT: &str = "admission_timed_out";

/// A probe failed for a reason that is not one of the coded refusals.
pub(crate) const LANE_PROBE_FAILED: &str = "probe_failed";

/// A refusal whose text is not in [`LANE_REASONS`]; a test keeps this empty.
pub(crate) const LANE_UNCLASSIFIED: &str = "unclassified";

/// Stable reason codes for every refusal [`unavailable`] can produce, keyed by
/// the start of its human detail. Codes are recorded in operation journals and
/// aggregated by `operations stats`, so they are never renamed.
const LANE_REASONS: &[(&str, &str)] = &[
    ("ambient Git routing", "ambient_git_override"),
    (
        "session branch is not a plain branch name",
        "session_branch_not_plain",
    ),
    (
        "the commit does not run in the session's worktree",
        "commit_outside_session_worktree",
    ),
    ("a main-checkout commit", "main_checkout_commit"),
    (
        "the worktree belongs to another repository",
        "foreign_repository_worktree",
    ),
    (
        "HEAD is not the session's own branch",
        "head_not_session_branch",
    ),
    ("resource evidence was truncated", "evidence_truncated"),
    (
        "common Git directory identity",
        "common_directory_identity_unavailable",
    ),
    (
        "exact local ref inventory failed",
        "ref_evidence_unreadable",
    ),
    ("non-UTF-8 ref inventory", "ref_evidence_unreadable"),
    ("malformed ref inventory", "ref_evidence_unreadable"),
    ("unrecognized object format", "ref_evidence_unreadable"),
    ("duplicate exact ref evidence", "ref_evidence_unreadable"),
    ("non-UTF-8 remote ref evidence", "ref_evidence_unreadable"),
    ("non-UTF-8 hook directory", "hook_directory_unreadable"),
    ("incomplete hook directory", "hook_directory_unreadable"),
    ("ambiguous hook directory", "hook_directory_unreadable"),
    (
        "hook directory inventory failed",
        "hook_directory_unreadable",
    ),
    ("hook state is unreadable", "hook_directory_unreadable"),
    ("a reference-transaction hook", "reference_transaction_hook"),
    ("a pre-push hook", "pre_push_hook"),
    (
        "push.followTags is unreadable",
        "push_follow_tags_unreadable",
    ),
    ("shallow", "shallow_repository"),
    ("unrecognized resource profile", LANE_NOT_STRICT_SPELLING),
    (
        "Git configuration inventory failed",
        "config_inventory_unreadable",
    ),
    (
        "non-UTF-8 configuration inventory",
        "config_inventory_unreadable",
    ),
    ("malformed Git configuration", "config_inventory_unreadable"),
    ("a mirror or push URL", "push_url_or_mirror"),
    ("a custom SSH command", "custom_ssh_command"),
    ("repository extension", "repository_extension"),
    ("a URL rewrite", "url_rewrite"),
    ("the ext transport", "ext_transport"),
    (
        "a custom remote helper or pack program",
        "custom_remote_program",
    ),
    (
        "nonstandard remote fetch mapping",
        "nonstandard_remote_fetch",
    ),
    (
        "unrecognized Git configuration evidence",
        "unrecognized_config",
    ),
];

/// The stable reason code for an error a footprint proof returned.
pub(crate) fn lane_unavailable_code(error: &BrokerOpError) -> &'static str {
    match error {
        BrokerOpError::InvalidCoordinatedOperation { reason } => reason
            .strip_prefix(UNAVAILABLE_PREFIX)
            .and_then(|detail| {
                LANE_REASONS
                    .iter()
                    .find(|(prefix, _)| detail.starts_with(*prefix))
            })
            .map_or(LANE_UNCLASSIFIED, |(_, code)| *code),
        BrokerOpError::AdmissionTimedOut { .. } => LANE_ADMISSION_TIMED_OUT,
        _ => LANE_PROBE_FAILED,
    }
}
