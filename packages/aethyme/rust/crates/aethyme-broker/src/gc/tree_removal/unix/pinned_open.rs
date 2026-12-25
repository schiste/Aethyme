//! The pinned root of a tree and opening it.

use super::*;

pub(in super::super) struct PinnedTreeRemoval {
    pub(super) parent: File,
    pub(super) name: CString,
    pub(super) root: File,
    pub(in super::super) object_identity: TreeObjectIdentity,
    pub(in super::super) filesystem_identity: Vec<u8>,
    pub(super) mount_identity: Vec<u8>,
    pub(super) refuse_special_nodes: bool,
    /// Take entry types from the listing and unlink without a per-entry
    /// `fstatat` (see the public method of the same name).
    pub(super) trust_listing_types: bool,
}

impl PinnedTreeRemoval {
    pub(in super::super) fn open(path: &Path) -> io::Result<Self> {
        Self::open_optional(path)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "tree root does not exist"))
    }

    pub(in super::super) fn open_optional(path: &Path) -> io::Result<Option<Self>> {
        crate::git::ensure_fresh_git_verdict_io()?; // every pinned removal: never on a cached Git verdict
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()?.join(path)
        };
        let leaf = absolute.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "tree root has no leaf name")
        })?;
        let parent_path = absolute.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "tree root has no parent")
        })?;

        // Resolve only explicitly supported platform aliases. General
        // canonicalization could follow a replaced ancestor symlink and
        // redirect removal to a different tree.
        let canonical_parent = canonical_parent_without_arbitrary_symlinks(parent_path)?;
        let parent = open_directory_chain(&canonical_parent)?;
        let name = c_name(leaf)?;
        let root = match open_directory_at(parent.as_raw_fd(), &name) {
            Ok(root) => root,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let metadata = root.metadata()?;
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "tree root is not a directory",
            ));
        }
        let object_identity = TreeObjectIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
        };
        let root_filesystem_identity = filesystem_identity(root.as_raw_fd())?;
        let root_mount_identity = mount_identity(root.as_raw_fd())?;
        if metadata.dev() != parent.metadata()?.dev()
            || filesystem_identity(parent.as_raw_fd())? != root_filesystem_identity
            || mount_identity(parent.as_raw_fd())? != root_mount_identity
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to remove a mount-point root",
            ));
        }

        Ok(Some(Self {
            parent,
            name,
            root,
            object_identity,
            filesystem_identity: root_filesystem_identity,
            mount_identity: root_mount_identity,
            refuse_special_nodes: false,
            trust_listing_types: false,
        }))
    }
}
