//! Opening and keying a repository context.

use super::*;

impl Repository {
    pub(super) fn open(path: &Path) -> io::Result<(Self, Broker)> {
        let mut broker = Broker::open_snapshot(path).map_err(other)?;
        let binding = broker
            .store()
            .repository_worktree_binding()
            .map_err(other)?;
        let scope = broker
            .store()
            .binding_scope
            .clone()
            .ok_or_else(|| io::Error::other("repository identity unavailable"))?;
        // Reuse the selected-owner snapshot validation, including canonical
        // repository/common/database paths, rather than treating a UUID alone
        // as proof that this database belongs to the selected repository.
        let verified = crate::BrokerStore::open_snapshot_at_in_repo(
            &scope.repository_root,
            &scope.broker_db_path,
        )
        .map_err(other)?;
        if verified.repository_worktree_binding().map_err(other)? != binding {
            return Err(io::Error::other("repository binding changed during open"));
        }
        let uuid = scope
            .repository_uuid
            .filter(|uuid| Some(uuid) == binding.repository_uuid.as_ref())
            .ok_or_else(|| io::Error::other("job service requires a verified repository UUID"))?;
        let repository = Self {
            root_identity: identity(&fs::metadata(&scope.repository_root)?),
            common_identity: identity(&fs::metadata(&scope.git_common_dir)?),
            root: scope.repository_root,
            common_dir: scope.git_common_dir,
            broker_database: scope.broker_db_path,
            uuid,
        };
        Ok((repository, broker))
    }

    pub(super) fn key(&self) -> io::Result<String> {
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
    }
}

impl ContextVolumes {
    pub(super) fn any_known(&self) -> bool {
        self.runtime.is_some() || self.root.is_some() || self.common.is_some()
    }
}
