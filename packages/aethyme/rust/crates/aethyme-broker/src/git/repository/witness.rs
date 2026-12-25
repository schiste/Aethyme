//! Evidence that a spawned worktree is the one recorded.

use super::*;

impl GitRepo {
    /// Capture the filesystem identity tuple for this linked-worktree instance. It is
    /// suitable as spawn-time cleanup provenance only when captured from the
    /// `GitRepo` returned by worktree creation and stored with that session.
    /// Unsupported platforms and ambiguous filesystem state return `None`;
    /// callers must then leave automatic removal disabled for that session.
    pub(crate) fn spawned_worktree_instance_witness(
        &self,
    ) -> Option<crate::events::SpawnedWorktreeInstanceWitness> {
        #[cfg(unix)]
        {
            self.spawned_worktree_instance_witness_unix()
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    #[cfg(unix)]
    fn spawned_worktree_instance_witness_unix(
        &self,
    ) -> Option<crate::events::SpawnedWorktreeInstanceWitness> {
        use std::os::unix::fs::MetadataExt;

        fn directory_identity(path: &Path) -> Option<(u64, u64)> {
            use std::os::unix::fs::MetadataExt;

            let metadata = fs::symlink_metadata(path).ok()?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return None;
            }
            Some((metadata.dev(), metadata.ino()))
        }

        let root = self.root.canonicalize().ok()?;
        let (worktree_device, worktree_inode) = directory_identity(&root)?;
        let pointer_path = root.join(".git");
        let mut pointer_options = fs::OpenOptions::new();
        pointer_options.read(true);
        use std::os::unix::fs::OpenOptionsExt;
        pointer_options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let pointer = pointer_options.open(&pointer_path).ok()?;
        let pointer_metadata = pointer.metadata().ok()?;
        if !pointer_metadata.is_file() {
            return None;
        }
        let git_pointer_device = pointer_metadata.dev();
        let git_pointer_inode = pointer_metadata.ino();
        let mut pointer_bytes = Vec::new();
        pointer.take(4097).read_to_end(&mut pointer_bytes).ok()?;
        if pointer_bytes.len() > 4096 {
            return None;
        }
        let pointer_text = std::str::from_utf8(&pointer_bytes).ok()?;
        let pointed_admin = pointer_text
            .lines()
            .find_map(|line| line.strip_prefix("gitdir:"))?
            .trim();
        let pointed_admin = PathBuf::from(pointed_admin);
        let pointed_admin = if pointed_admin.is_absolute() {
            pointed_admin
        } else {
            root.join(pointed_admin)
        };
        let pointed_admin_metadata = fs::symlink_metadata(&pointed_admin).ok()?;
        if pointed_admin_metadata.file_type().is_symlink() || !pointed_admin_metadata.is_dir() {
            return None;
        }
        let pointer_admin = pointed_admin.canonicalize().ok()?;
        let git_admin = PathBuf::from(
            run_git(&root, &["rev-parse", "--absolute-git-dir"])
                .ok()?
                .trim(),
        )
        .canonicalize()
        .ok()?;
        if pointer_admin != git_admin {
            return None;
        }
        let (git_admin_device, git_admin_inode) = directory_identity(&git_admin)?;

        let git_common = self.git_common_dir().ok()?.canonicalize().ok()?;
        let (git_common_device, git_common_inode) = directory_identity(&git_common)?;
        if git_admin == git_common {
            return None;
        }
        let (generation_device, generation_inode, root_generation_sha256) =
            crate::root_generation::read_path_with_identity(&root)?;
        if (generation_device, generation_inode) != (worktree_device, worktree_inode) {
            return None;
        }
        #[cfg(target_os = "macos")]
        let volume_uuids = (|| {
            use crate::worktree_registry::stable_volume_uuid_for_object as volume;
            Some(crate::events::SpawnedWorktreeVolumeUuids {
                worktree: volume(&root, worktree_device, worktree_inode).ok()?,
                git_pointer: volume(&pointer_path, git_pointer_device, git_pointer_inode).ok()?,
                git_admin: volume(&git_admin, git_admin_device, git_admin_inode).ok()?,
                git_common: volume(&git_common, git_common_device, git_common_inode).ok()?,
            })
        })();
        #[cfg(not(target_os = "macos"))]
        let volume_uuids = None;
        let root_metadata = fs::symlink_metadata(&root).ok()?;
        if root_metadata.file_type().is_symlink()
            || !root_metadata.is_dir()
            || (root_metadata.dev(), root_metadata.ino()) != (worktree_device, worktree_inode)
        {
            return None;
        }

        Some(crate::events::SpawnedWorktreeInstanceWitness {
            schema_version: if volume_uuids.is_some() { 3 } else { 2 },
            worktree_path: root.to_str()?.to_string(),
            worktree_device,
            worktree_inode,
            git_pointer_device,
            git_pointer_inode,
            git_admin_path: git_admin.to_str()?.to_string(),
            git_admin_device,
            git_admin_inode,
            git_common_path: git_common.to_str()?.to_string(),
            git_common_device,
            git_common_inode,
            root_generation_sha256: Some(root_generation_sha256),
            volume_uuids,
        })
    }
}
