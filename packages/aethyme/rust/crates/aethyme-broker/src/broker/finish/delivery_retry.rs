//! Asking again after a fetch whether a session's work was delivered.

use super::*;

impl Broker {
    /// [`Broker::head_delivery`] for `finish`. When the answer is "not
    /// delivered", or cannot be decided, on a default branch that nobody
    /// fetched in the last minute, fetch it once and ask again.
    ///
    /// The session's pull request is usually merged minutes before `finish`,
    /// so the local copy of the default branch is older than the merge. On it
    /// the work reads as undelivered, or its landing search compares the
    /// session with every commit merged since and passes its query limit.
    ///
    /// Returns a note when the fetch failed: the answer then rests on the last
    /// fetched copy.
    pub(super) fn head_delivery_after_refresh<'q>(
        &mut self,
        session: &Session,
        checkout: &GitRepo,
        head: &str,
        queue: &'q [MergeQueueEntry],
        abandoning: bool,
    ) -> Result<(HeadDelivery<'q>, Option<String>), BrokerOpError> {
        let first = self.head_delivery(session, checkout, head, queue);
        if !worth_a_fetch(&first, abandoning) {
            return first.map(|delivery| (delivery, None));
        }
        let Some(default) = crate::session_push::tracked_default(&self.repo) else {
            return first.map(|delivery| (delivery, None));
        };
        if self
            .reusable_default_branch_fetch_age_ms(&default)
            .is_some()
        {
            return first.map(|delivery| (delivery, None));
        }
        let _span = crate::phase_telemetry::span("finish_delivery_refresh");
        let main_root = self.main_root.clone();
        if let Err(note) = self.fetch_default_branch(session.id, &default, None, &main_root) {
            return match first {
                Ok(delivery) => Ok((delivery, Some(note))),
                Err(BrokerOpError::RepresentationUnavailable { reason }) => {
                    Err(BrokerOpError::RepresentationUnavailable {
                        reason: format!("{reason}; {note}"),
                    })
                }
                Err(error) => Err(error),
            };
        }
        if self.repo.resolve_ref(&default.tracking_ref).as_deref() == Some(default.commit.as_str())
        {
            return first.map(|delivery| (delivery, None));
        }
        self.head_delivery(session, checkout, head, queue)
            .map(|delivery| (delivery, None))
    }
}

/// Whether a newer default branch could change this answer. Abandoning closes
/// over undelivered work anyway, so only an undecided answer is worth it then.
fn worth_a_fetch(answer: &Result<HeadDelivery<'_>, BrokerOpError>, abandoning: bool) -> bool {
    match answer {
        Ok(delivery) => !abandoning && delivery.unsubmitted_commits > 0,
        Err(BrokerOpError::RepresentationUnavailable { .. }) => true,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_undecided_or_undelivered_answer_is_worth_a_fetch() {
        let answer = |unsubmitted_commits| {
            Ok(HeadDelivery {
                latest_for_head: None,
                visible_entry: None,
                representation: None,
                on_remote_default: false,
                default_landing: None,
                head_is_delivered: unsubmitted_commits == 0,
                unsubmitted_commits,
            })
        };
        assert!(!worth_a_fetch(&answer(0), false));
        assert!(worth_a_fetch(&answer(2), false));
        assert!(!worth_a_fetch(&answer(2), true));
        // A search over its limit is undecided whether or not work is abandoned.
        let undecided = || {
            Err(BrokerOpError::RepresentationUnavailable {
                reason: "needs 1006712 candidate/path queries".into(),
            })
        };
        assert!(worth_a_fetch(&undecided(), false));
        assert!(worth_a_fetch(&undecided(), true));
    }
}
