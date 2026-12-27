//! What is known about parked sessions.

use super::*;

impl Broker {
    /// Whether `session`'s parked checkout held work Git does not name: its
    /// snapshot held more than its HEAD (staged, unstaged or untracked
    /// files, an operation in progress), or that HEAD was not on the session
    /// branch. Decided when the checkout was parked and recorded with it
    /// (`ParkedCheckout::snapshot`), so a branch that moves later cannot turn
    /// a clean park into one, nor the reverse. `false` for a session that is
    /// not parked.
    pub(crate) fn parked_holds_unsaved_work(&self, session: &Session) -> bool {
        self.parked_checkout(session.id)
            .is_some_and(|parked| parked.snapshot.is_some())
    }

    /// The commit a parked session's checkout was parked at, while its
    /// checkout is absent and the kept branch still holds that commit: the
    /// auto-close lanes judge a parked session by it instead of by a
    /// checkout's HEAD. `None` for any other session, and for a parked
    /// session that held unsaved work: it has no clean checkout to judge,
    /// so no lane may take it for one.
    pub(crate) fn parked_head(&self, session: &Session) -> Option<String> {
        if !std::fs::symlink_metadata(&session.worktree_path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return None;
        }
        let parked = self.parked_checkout(session.id)?;
        if parked.snapshot.is_some() {
            return None;
        }
        let tip = self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{}", parked.branch))?;
        (parked.path == session.worktree_path
            && parked.branch == session.branch
            && tip == parked.head)
            .then_some(parked.head)
    }

    /// Of `sessions`, those [`Self::parked_head`] would answer for, judged
    /// by branch tips the caller already listed: the parked records are read
    /// once and no Git runs, so a queue can ask for every session it holds.
    pub(crate) fn cleanly_parked_among<'a>(
        &self,
        sessions: impl Iterator<Item = &'a Session>,
        tips: &BTreeMap<String, String>,
    ) -> std::collections::BTreeSet<i64> {
        let parked = self
            .store_ref()
            .meta_get(CHECKOUT_PARKED_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<BTreeMap<i64, ParkedCheckout>>(&value).ok())
            .unwrap_or_default();
        sessions
            .filter(|session| {
                parked.get(&session.id).is_some_and(|parked| {
                    parked.snapshot.is_none()
                        && parked.path == session.worktree_path
                        && parked.branch == session.branch
                        && tips.get(&format!("refs/heads/{}", parked.branch)) == Some(&parked.head)
                        && std::fs::symlink_metadata(&session.worktree_path)
                            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                })
            })
            .map(|session| session.id)
            .collect()
    }

    /// Park `session_id` as the pass would, without its judgement: record
    /// the commit the kept branch holds and remove the checkout (tests only).
    #[cfg(test)]
    pub(crate) fn park_for_test(&mut self, session_id: i64) {
        let session = self.store_ref().session(session_id).unwrap();
        let head = self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{}", session.branch))
            .expect("the session branch exists");
        let record = ParkedCheckout {
            branch: session.branch.clone(),
            head,
            path: session.worktree_path.clone(),
            parked_at_ms: crate::clock::epoch_ms(),
            snapshot: None,
        };
        self.update_meta_json(
            CHECKOUT_PARKED_KEY,
            |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                insert_parked_bounded(stored, session_id, record.clone(), PARK_MEMO_MAX);
            },
        )
        .unwrap();
        self.repo
            .worktree_remove_registered(Path::new(&session.worktree_path), true)
            .unwrap();
    }

    /// [`Self::park_for_test`] for a checkout holding unsaved work: the
    /// snapshot is taken and recorded as a dirty park records it (tests only).
    #[cfg(test)]
    pub(crate) fn park_dirty_for_test(&mut self, session_id: i64) {
        let session = self.store_ref().session(session_id).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        let snapshot = self
            .snapshot_for_retirement_within(&session, &worktree, Duration::from_secs(60))
            .expect("the checkout can be snapshotted");
        let record = ParkedCheckout {
            branch: session.branch.clone(),
            head: snapshot.head,
            path: session.worktree_path.clone(),
            parked_at_ms: crate::clock::epoch_ms(),
            snapshot: Some(snapshot.envelope),
        };
        self.update_meta_json(
            CHECKOUT_PARKED_KEY,
            |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                insert_parked_bounded(stored, session_id, record.clone(), PARK_MEMO_MAX);
            },
        )
        .unwrap();
        self.repo
            .worktree_remove_registered(&worktree, true)
            .unwrap();
    }

    /// The command that restores `session_id`'s parked checkout: the prepare
    /// command when the repository declares a preparation (the restore marks
    /// it stale), otherwise a no-op `exec`, which does not depend on one.
    pub(crate) fn parked_restore_command(&self, session_id: i64) -> String {
        match crate::preparation::load_config(self.main_root()) {
            Ok(Some(_)) => restore_and_prepare_command(session_id),
            _ => restore_only_command(session_id),
        }
    }
}
