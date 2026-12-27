//! Whether a classification says anything, and combining two.

use super::*;

impl CommitClassification {
    /// Whether the author declared anything at all.
    ///
    /// Distinguishing "declared nothing" from "declared empty" matters for
    /// [`classification_conflicts`]: a commit with no trailers is the ordinary
    /// case and must not be reported as disagreeing with its own diff.
    ///
    /// `model` is deliberately not counted. This gates conflict detection,
    /// which compares declarations against the diff, and there is nothing in a
    /// diff that can contradict who wrote it.
    pub fn is_empty(&self) -> bool {
        self.areas.is_empty()
            && self.surfaces.is_empty()
            && self.risk.is_none()
            && self.requested.is_empty()
    }

    /// Merge the classifications of every commit in a change.
    ///
    /// Union, never intersection, for the same reason declarations may only
    /// escalate: one commit touching `auth` makes the change touch `auth`,
    /// whatever the others say. The highest declared risk wins.
    pub fn merge(parts: impl IntoIterator<Item = Self>) -> Self {
        let mut merged = Self::default();
        for part in parts {
            merged.areas.extend(part.areas);
            merged.surfaces.extend(part.surfaces);
            merged.requested.extend(part.requested);
            // First declaration wins. Commits are merged oldest-first and a
            // change has one author, so a later commit that omits the trailer
            // is silence, not a retraction.
            merged.model = merged.model.take().or(part.model);
            merged.boundary_exempt = merged.boundary_exempt.take().or(part.boundary_exempt);
            merged.risk = match (merged.risk.take(), part.risk) {
                (Some(current), Some(other)) => Some(if risk_rank(&other) > risk_rank(&current) {
                    other
                } else {
                    current
                }),
                (current, other) => current.or(other),
            };
        }
        merged
    }
}
