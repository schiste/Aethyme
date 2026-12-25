//! What one retirement run shares between the checkouts it judges.

use super::*;

/// Evidence one retirement run takes once and shares with every session it
/// judges: no per-session re-reading of the live sessions, and one host-wide
/// open-file observation for the whole run (a judgement past its slice takes
/// another before its move).
pub(crate) struct RetireRun {
    pub(super) open_paths: Vec<(i64, crate::auto_cleanup::ResolvedWorktreePath)>,
    /// The run's open-file observation: `None` until the first checkout
    /// reaches the process-use precondition, then reused for every later
    /// one however old (the deleter re-checks before deleting anything).
    /// An observation that could not be taken completely is the error.
    pub(super) process_use: Option<Result<std::rc::Rc<crate::reclaim::OpenFileSnapshot>, String>>,
    /// When [`Self::process_use`] was observed.
    pub(super) process_use_taken_at: Option<Instant>,
    pub(super) deadline: Instant,
    /// Inline retirement at close.
    pub(super) inline: bool,
    /// The refusing step's own words for the last keep, if it had any.
    pub(super) keep_detail: Option<String>,
    /// The host-wide lock a judgement holds for its whole length so one
    /// Git inspection at a time runs on the checkouts' volume (the
    /// retirement lane process sets it); `None` judges without it.
    pub(super) volume_turn: Option<PathBuf>,
    /// Checkouts this run removed past their deadline, capped at
    /// [`super::retire_deadline::FORCED_PER_RUN`].
    pub(in super::super) forced: usize,
}

/// The least lap time left for a lane slice to start a judgement.
#[cfg(not(test))]
pub(super) const RETIRE_INSPECTION_MIN_LEFT: std::time::Duration =
    std::time::Duration::from_secs(60);

#[cfg(test)]
pub(super) const RETIRE_INSPECTION_MIN_LEFT: std::time::Duration =
    std::time::Duration::from_secs(1);

impl RetireRun {
    /// The run's sweep deadline.
    pub(in super::super) fn deadline(&self) -> Instant {
        self.deadline
    }

    /// How old the run's open-file observation is (`None`: not taken yet).
    pub(in super::super) fn process_use_age(&self) -> Option<std::time::Duration> {
        self.process_use_taken_at.map(|taken| taken.elapsed())
    }

    /// Make the run's open-file observation look `by` older.
    #[cfg(test)]
    pub(in super::super) fn age_process_use_for_test(&mut self, by: std::time::Duration) {
        self.process_use_taken_at = self
            .process_use_taken_at
            .and_then(|taken| taken.checked_sub(by));
    }

    /// The keep code when `worktree` overlaps the checkout of an open
    /// session other than `session_id`, or its overlap is unknown.
    pub(in super::super) fn open_session_keep(
        &self,
        session_id: i64,
        worktree: &Path,
    ) -> Option<&'static str> {
        let candidate = crate::auto_cleanup::ResolvedWorktreePath::resolve(worktree);
        for (open_id, open_path) in &self.open_paths {
            if *open_id == session_id {
                continue;
            }
            match crate::auto_cleanup::live_worktree_overlap(&candidate, open_path) {
                crate::auto_cleanup::LiveOverlapEvidence::Disjoint => {}
                crate::auto_cleanup::LiveOverlapEvidence::Overlap => return Some("open_session"),
                crate::auto_cleanup::LiveOverlapEvidence::Unknown => {
                    return Some("open_session_unknown");
                }
            }
        }
        None
    }
}
