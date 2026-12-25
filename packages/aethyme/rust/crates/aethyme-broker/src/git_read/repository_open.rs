//! Opening a repository for in-process reads.

use super::*;

impl InProcess {
    /// A fresh open per query: gitoxide caches `packed-refs` by modification
    /// time only, which a same-second rewrite would defeat.
    pub(super) fn open(root: &Path, kind: ReadKind) -> Result<Self, Fallback> {
        let options = gix::open::Options::default().bail_if_untrusted(true);
        let repo = gix::open_opts(root, options).map_err(|_| Fallback::Open)?;
        if repo.git_dir_trust() != gix::sec::Trust::Full {
            return Err(Fallback::Untrusted);
        }
        if repo.object_hash() != gix::hash::Kind::Sha1 {
            return Err(Fallback::Format);
        }
        let other_ref_storage = repo
            .config_snapshot()
            .string("extensions.refStorage")
            .is_some_and(|storage| !storage.eq_ignore_ascii_case(b"files"));
        if other_ref_storage || !known_extensions_only(repo.common_dir()) {
            return Err(Fallback::Format);
        }
        if kind == ReadKind::IsAncestor && !ancestry_walk_unbounded_ok() {
            return Err(Fallback::Deadline);
        }
        if configured_off(repo.common_dir()) {
            return Err(Fallback::Disabled);
        }
        let reader = Self { repo };
        reader.require_unmodified_history(kind)?;
        Ok(reader)
    }

    /// Grafts and replace refs change what Git reports for every query here;
    /// shallow boundaries change ancestry. Their presence leaves the query to
    /// Git, whose current semantics each call site was written against.
    fn require_unmodified_history(&self, kind: ReadKind) -> Result<(), Fallback> {
        match std::fs::symlink_metadata(self.repo.common_dir().join("info/grafts")) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(Fallback::HistoryOverride),
        }
        let references = self.repo.references().map_err(|_| Fallback::Gix)?;
        let mut replaced = references
            .prefixed("refs/replace/")
            .map_err(|_| Fallback::Gix)?;
        if replaced.next().is_some() {
            return Err(Fallback::HistoryOverride);
        }
        if kind == ReadKind::IsAncestor && self.repo.is_shallow().map_err(|_| Fallback::Gix)? {
            return Err(Fallback::HistoryOverride);
        }
        Ok(())
    }

    /// Run `query` with `packed-refs` unchanged around it.
    pub(super) fn guarded<T>(
        &self,
        query: impl FnOnce(&Self) -> Result<T, Fallback>,
    ) -> Result<T, Fallback> {
        let packed = self.repo.common_dir().join("packed-refs");
        let before = FileStamp::of(&packed)?;
        // gitoxide may already hold a snapshot from opening, and reloads only
        // on a strictly newer mtime; reread it so every lookup sees a
        // snapshot no older than `before`. An absent file drops the snapshot.
        if before.0.is_some() {
            self.repo
                .refs
                .force_refresh_packed_buffer()
                .map_err(|_| Fallback::Gix)?;
        }
        let value = query(self)?;
        if FileStamp::of(&packed)? != before {
            return Err(Fallback::ConcurrentRefUpdate);
        }
        Ok(value)
    }
}
