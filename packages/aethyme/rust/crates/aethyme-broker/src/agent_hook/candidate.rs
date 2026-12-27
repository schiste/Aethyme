//! One other live session considered for one path.

use super::*;

/// One other live session, considered for one path the agent is about to
/// write.
pub(super) struct Candidate<'a> {
    pub(super) session: &'a Session,
    /// The explicit claim covering the path, when the session made one. A
    /// claim announces what a session is about to do, so it is reported
    /// whether or not the file has changed yet.
    pub(super) claimed: Option<String>,
    /// Whether the last lease refresh recorded the path as changed. Only
    /// consulted when the current state cannot be read.
    implicitly_leased: bool,
    /// The base the session's change is measured from, when known.
    pub(super) base: Option<String>,
    /// [`file_stamp`] of the path in the session's worktree.
    stamp: String,
    /// Whether the session's working tree differs from its base at the path
    /// right now; `None` when that could not be determined.
    pub(super) changed: Option<bool>,
    /// The `-U0` diff read while deciding `changed`, reused to describe it.
    pub(super) diff: Option<String>,
}

impl<'a> Candidate<'a> {
    pub(super) fn new(session: &'a Session, path: &str, leases: &[crate::Lease]) -> Self {
        let mut claimed = None;
        let mut implicitly_leased = false;
        for lease in leases.iter().filter(|lease| {
            lease.session_id == session.id && crate::leases::paths_overlap(&lease.path, path)
        }) {
            if lease.kind == crate::LeaseKind::Explicit {
                claimed.get_or_insert_with(|| lease.path.clone());
            } else {
                implicitly_leased = true;
            }
        }
        Self {
            session,
            claimed,
            implicitly_leased,
            base: session
                .diff_base
                .clone()
                .or_else(|| session.adoption_base.clone()),
            stamp: file_stamp(&session.worktree_path, path),
            changed: None,
            diff: None,
        }
    }

    /// The once-per-change memory key. A claim keys on the claimed path, a
    /// change on the file itself, as before the change check existed, so an
    /// upgrade does not repeat notes already delivered.
    pub(super) fn seen_key(&self, path: &str) -> String {
        format!(
            "{path}|{}|{}|{}",
            self.session.id,
            self.claimed.as_deref().unwrap_or(path),
            self.stamp
        )
    }

    pub(super) fn cache_key(&self, path: &str) -> Option<String> {
        let base = self.base.as_deref()?;
        Some(format!("{}|{base}|{path}|{}", self.session.id, self.stamp))
    }

    /// Whether this session belongs in a note: it claimed the path, or it is
    /// changing the file now. A change that was reverted stays silent even
    /// while an old implicit lease still names the file.
    pub(super) fn announce(&self) -> bool {
        self.claimed.is_some() || self.changed.unwrap_or(self.implicitly_leased)
    }
}
