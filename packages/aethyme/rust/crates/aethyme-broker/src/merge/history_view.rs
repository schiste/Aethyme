//! Reading the history view with the shared Git lanes held.

use super::*;

/// Run `read` with the shared lanes held, if the history view is the plain one
/// and no repository-wide write is running or unresolved. A busy lane or an
/// unresolved writer is retried, polling, for up to `wait`.
///
/// Why no lane is held across planning and replay: narrow writers -- other
/// sessions' pushes, commits and fetches -- hold these lanes shared and never
/// change the history view, so submit need not exclude them. A
/// repository-wide writer, the only kind that can, needs the lanes
/// exclusively; it cannot hold them while this shared hold lasts, and the
/// operation journal read under it (`HistoryViewSnapshot`) tells a later
/// reading whether one ran in between. Pinned object IDs alone do NOT make a
/// plan or replay immune: their Git calls honour replace refs and grafts, so
/// the same IDs can yield another graph and another tree. That is why the
/// view is read before planning and proven unchanged both before the plan is
/// reused and after the replay and base-tree capture, and why a replay that
/// cannot be proven is rebuilt once or refused, never verified. Replays write
/// only objects (`merge-tree --write-tree`, `commit-tree`), never a ref.
pub(super) fn read_plain_history_view<T>(
    main_root: &Path,
    repo: &GitRepo,
    store: &crate::BrokerStore,
    wait: std::time::Duration,
    mut read: impl FnMut(&crate::BrokerStore, &str) -> Result<T, crate::BrokerError>,
) -> HistoryViewRead<T> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        let unavailable =
            match crate::operations::try_acquire_local_repository_read_lanes(main_root, repo) {
                Ok(Some((repository, lanes))) => {
                    // Do not plan under a history view the lanes do not make
                    // complete: a shallow boundary, replace ref, or graft keeps the
                    // fresh-plan behavior.
                    if !repo.has_complete_unmodified_history().unwrap_or(false) {
                        return HistoryViewRead::NotApplicable(VIEW_OVERRIDDEN);
                    }
                    match crate::operations::has_unresolved_repository_wide_mutation(
                        store,
                        &repository,
                    ) {
                        Ok(false) => {
                            let result = match read(store, &repository) {
                                Ok(value) => HistoryViewRead::Read(value),
                                Err(error) => {
                                    crate::warn_unrecorded(
                                        "read coordinated operations for submission-plan reuse",
                                        Err::<(), _>(error),
                                    );
                                    HistoryViewRead::Unavailable(VIEW_UNREADABLE)
                                }
                            };
                            drop(lanes);
                            return result;
                        }
                        Ok(true) => VIEW_WIDE_WRITE_UNRESOLVED,
                        Err(error) => {
                            crate::warn_unrecorded(
                                "inspect coordinated operations for submission-plan reuse",
                                Err::<(), _>(error),
                            );
                            return HistoryViewRead::Unavailable(VIEW_UNREADABLE);
                        }
                    }
                }
                Ok(None) => match crate::operations::local_repository_has_coordination_key(repo) {
                    Ok(false) => return HistoryViewRead::NotApplicable(VIEW_NO_COORDINATION_KEY),
                    Ok(true) => VIEW_LANES_BUSY,
                    Err(error) => {
                        crate::warn_unrecorded(
                            "resolve the coordination key for submission-plan reuse",
                            Err::<(), _>(error),
                        );
                        return HistoryViewRead::Unavailable(VIEW_UNREADABLE);
                    }
                },
                // Lock files that cannot be opened cannot be held by a
                // coordinated repository-wide writer either: it refuses on the
                // same error. Nothing to coordinate against, as before.
                Err(error) => {
                    crate::warn_unrecorded(
                        "acquire the shared Git lanes for submission-plan reuse",
                        Err::<(), _>(error),
                    );
                    return HistoryViewRead::NotApplicable(VIEW_LANES_UNOPENABLE);
                }
            };
        if std::time::Instant::now() >= deadline {
            return HistoryViewRead::Unavailable(unavailable);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

impl Broker {
    /// The consumer's own reading of the history view, waiting briefly for a
    /// repository-wide writer to release the lanes.
    pub(super) fn read_consumer_history_view(
        &self,
        main_root: &Path,
    ) -> HistoryViewRead<HistoryViewSnapshot> {
        read_submission_history_view(
            main_root,
            self.repo_handle(),
            self.store_ref(),
            CONSUMER_VIEW_WAIT,
        )
    }
}
