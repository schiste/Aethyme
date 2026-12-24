//! Validating a binding against requests and Git.

use super::*;

impl Binding {
    /// A resolver request must name both halves of this binding exactly:
    /// the accepted commit and the snapshot retained by this wave.
    pub(crate) fn validate_request_baseline(
        &self,
        request: &ResolutionRequest,
        wave: &Wave,
    ) -> Result<(), WaveError> {
        if request.baseline().commit != self.accepted_commit
            || request.baseline().snapshot_id != self.source
            || self.source.as_str() != wave.spec.baseline
        {
            return Err(WaveError::Invalid(
                "resolver request baseline differs from the prior completion".into(),
            ));
        }
        Ok(())
    }

    /// Verify that the accepted commit still materializes the exact source
    /// snapshot and tree stated by the private completion.
    pub(crate) fn validate_git_binding(
        &self,
        store: &mut CollaborationStore,
        repo: &Path,
    ) -> Result<(), WaveError> {
        if archive::raw_commit_tree(repo, &self.accepted_commit)? != self.completion.accepted_tree
            || archive::snapshot_of_commit(repo, &self.accepted_commit)?.id() != self.source
        {
            return Err(WaveError::Invalid(
                "prior completion accepted commit no longer matches its source".into(),
            ));
        }
        verify_historical_seed_binding_git(store, repo, &self.key, &self.completion, &self.previous)
    }

    /// Completion artifacts are rooted independently of a later revision.
    /// Check the completion record and accepted source before relying on them.
    pub(crate) fn validate_retained_completion(
        &self,
        store: &CollaborationStore,
    ) -> Result<(), WaveError> {
        let body: Vec<u8> = store.read_connection().query_row(
            "SELECT body FROM local_controller_completions WHERE id=?1",
            [self.key.as_str()],
            |row| row.get(0),
        )?;
        let object = archive::ObjectDigest::of(&body).hex();
        for (kind, reference) in [
            ("object", object.as_str()),
            ("snapshot", self.source.as_str()),
        ] {
            let rooted: bool = store.read_connection().query_row(
                "SELECT EXISTS(SELECT 1 FROM local_controller_completion_roots WHERE completion=?1 AND kind=?2 AND reference=?3)",
                rusqlite::params![self.key.as_str(), kind, reference],
                |row| row.get(0),
            )?;
            if !rooted {
                return Err(WaveError::Invalid(format!(
                    "prior completion {kind} {reference} is no longer retained"
                )));
            }
        }
        Ok(())
    }
}
