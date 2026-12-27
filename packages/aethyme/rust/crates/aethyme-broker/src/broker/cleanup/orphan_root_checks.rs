//! Pinning an orphan root and checking it is still the same one.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl PinnedOrphanRoot {
    pub(super) fn open(
        path: &Path,
        proof: &crate::events::FinishCleanupRecoveryProof,
    ) -> Result<Option<Self>, String> {
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("cannot resolve orphan root: {error}"))?;
        if canonical.to_str() != Some(proof.worktree_path.as_str()) {
            return Err("orphan root path changed; preserved it for inspection".into());
        }
        let parent_path = canonical
            .parent()
            .ok_or_else(|| "orphan root has no parent directory".to_string())?;
        let leaf = canonical
            .file_name()
            .ok_or_else(|| "orphan root has no final path component".to_string())?;
        let (mut ancestors, ancestry_bindings) = open_directory_chain(parent_path)
            .map_err(|error| format!("cannot pin orphan root parent: {error}"))?;
        let parent = ancestors
            .pop()
            .ok_or_else(|| "orphan root parent chain is empty".to_string())?;
        let name = c_name(leaf).map_err(|error| format!("invalid orphan root name: {error}"))?;
        let root = match open_directory_at(parent.as_raw_fd(), &name) {
            Ok(root) => root,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("cannot pin orphan root: {error}")),
        };
        let metadata = root
            .metadata()
            .map_err(|error| format!("cannot inspect pinned orphan root: {error}"))?;
        let identity = unix_file_identity(&metadata);
        if !metadata.is_dir() || identity != (proof.worktree_device, proof.worktree_inode) {
            return Err("orphan root identity changed; preserved it for inspection".into());
        }
        let generation = crate::root_generation::read_fd(root.as_raw_fd());
        if !proof
            .root_generation_sha256
            .as_deref()
            .is_some_and(crate::root_generation::valid_digest)
            || generation.as_deref() != proof.root_generation_sha256.as_deref()
        {
            return Err(
                "orphan root generation changed or is unavailable; preserved it for inspection"
                    .into(),
            );
        }
        let root_generation_sha256 = proof.root_generation_sha256.clone().ok_or_else(|| {
            "orphan root generation is unavailable; preserved it for inspection".to_string()
        })?;
        let root_filesystem_identity = filesystem_identity(root.as_raw_fd())
            .map_err(|error| format!("cannot inspect orphan root volume: {error}"))?;
        let root_mount_identity = mount_identity(root.as_raw_fd())
            .map_err(|error| format!("cannot inspect orphan root mount: {error}"))?;
        if metadata.dev() != parent.metadata().map_err(|error| error.to_string())?.dev()
            || filesystem_identity(parent.as_raw_fd()).map_err(|error| error.to_string())?
                != root_filesystem_identity
            || mount_identity(parent.as_raw_fd()).map_err(|error| error.to_string())?
                != root_mount_identity
        {
            return Err("orphan root is a mount point; preserved it for inspection".into());
        }
        let pinned = Self {
            _ancestors: ancestors,
            ancestry_bindings,
            parent,
            root,
            name,
            identity,
            root_generation_sha256,
            filesystem_identity: root_filesystem_identity,
            mount_identity: root_mount_identity,
        };
        pinned.ensure_binding()?;
        Ok(Some(pinned))
    }

    pub(super) fn ensure_binding(&self) -> Result<(), String> {
        for binding in &self.ancestry_bindings {
            let named = stat_at(binding.parent_fd, &binding.name)
                .map_err(|error| format!("cannot recheck orphan parent binding: {error}"))?;
            if !named.is_some_and(|entry| {
                entry.device == binding.identity.0
                    && entry.inode == binding.identity.1
                    && orphan_kind(entry.mode) == OrphanResidueKind::Directory
            }) {
                return Err("orphan parent path changed; preserved it for inspection".into());
            }
        }
        let named = stat_at(self.parent.as_raw_fd(), &self.name)
            .map_err(|error| format!("cannot recheck orphan root binding: {error}"))?;
        if named.is_some_and(|entry| {
            entry.device == self.identity.0
                && entry.inode == self.identity.1
                && mode_has_type(entry.mode, libc::S_IFDIR)
        }) {
            if crate::root_generation::read_fd(self.root.as_raw_fd()).as_deref()
                == Some(self.root_generation_sha256.as_str())
            {
                Ok(())
            } else {
                Err(
                    "orphan root generation changed or is unavailable; preserved it for inspection"
                        .into(),
                )
            }
        } else {
            Err("orphan root binding changed; preserved it for inspection".into())
        }
    }
}
