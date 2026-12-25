//! What retirement would force or keep, and closed worktrees.

use super::*;

/// One closed checkout that retirement would force-remove.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcRetirementWouldForce {
    pub session_id: i64,
    /// Time since the deadline anchor (`closed_at`, or `cleanup_completed_at`
    /// for the leftover folder of a cleaned session), in milliseconds.
    pub age_ms: i64,
    /// The transient keep codes the deadline would override.
    pub overridden_codes: Vec<String>,
}

/// One closed checkout the checkout retirement lane keeps on purpose.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcRetirementKeep {
    pub session_id: i64,
    /// The precondition (`checkout_retirement_kept_<reason>`).
    pub reason: String,
    /// The refusing step's own words, bounded, when it had any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub kept_at_ms: i64,
    pub attempts: u32,
}

/// Closed sessions whose checkout is still on disk.
///
/// A state-only close (`finish close`) keeps the worktree and branch, and
/// nothing else in the retention picture singles those out: one agent that
/// ended every task that way left 42 checkouts and 22 GB behind while status
/// listed one session. Counting them is cheap -- session rows plus one `stat`
/// each -- and the bytes come from recorded sizes, so this never walks a tree
/// and its byte total is a floor while `unmeasured_count` is non-zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct ClosedWorktreeSummary {
    /// Broker-created checkouts of closed sessions still on disk.
    pub count: usize,
    /// Recorded bytes of those checkouts; a floor when `unmeasured_count > 0`.
    pub estimated_bytes: u64,
    /// Those checkouts nobody has sized yet.
    pub unmeasured_count: usize,
    /// Closed adopted checkouts still on disk. The broker did not create
    /// them and never removes them; they are counted so they are not
    /// invisible.
    pub adopted_count: usize,
    /// Retained worktrees the plan listed without judging eligibility,
    /// because the health-check budget ran out first (#460). The count of
    /// eligible ones is a floor while this is non-zero.
    #[serde(default)]
    pub eligibility_not_inspected_count: usize,
    /// Where to see which of them GC would reclaim, and why the rest are
    /// retained. `None` when there is nothing to review.
    pub command: Option<String>,
}

impl ClosedWorktreeSummary {
    /// Summarize from a cleanup plan and the closed session rows it came
    /// from. Only rows closed state-only count: a `cleaned` row whose
    /// directory survived is a failed removal, which cleanup reports itself.
    pub(crate) fn from_cleanup(
        plan: &crate::CleanupPlan,
        sessions: &[crate::Session],
        main_root: &Path,
    ) -> Self {
        let closed = |session: &crate::Session| {
            session.cleanup_state == crate::SessionCleanupState::Closed
                && session.cleanup_completed_at.is_none()
        };
        let mut summary = Self::default();
        for item in plan.worktrees.iter().filter(|item| item.worktree_present) {
            if !sessions
                .iter()
                .any(|session| session.id == item.session_id && closed(session))
            {
                continue;
            }
            summary.count += 1;
            match item.estimated_bytes {
                Some(bytes) => {
                    summary.estimated_bytes = summary.estimated_bytes.saturating_add(bytes)
                }
                None => summary.unmeasured_count += 1,
            }
        }
        let canonical_main =
            std::fs::canonicalize(main_root).unwrap_or_else(|_| main_root.to_path_buf());
        summary.adopted_count = sessions
            .iter()
            .filter(|session| session.origin == crate::SessionOrigin::Adopted && closed(session))
            .filter(|session| {
                let path = Path::new(&session.worktree_path);
                path.is_dir()
                    && !std::fs::canonicalize(path).is_ok_and(|path| path == canonical_main)
            })
            .count();
        summary.eligibility_not_inspected_count = plan.eligibility_not_inspected_count;
        if summary.count > 0 || summary.adopted_count > 0 {
            summary.command = Some("aethyme broker gc plan".into());
        }
        summary
    }
}
