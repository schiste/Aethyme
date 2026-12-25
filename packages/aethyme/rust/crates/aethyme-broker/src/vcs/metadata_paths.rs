//! Which paths are workspace metadata.

use super::*;

/// Whether the ignored path `relative` is `.jj/` or an entry of it.
pub(crate) fn is_workspace_metadata_path(relative: &str) -> bool {
    relative.split('/').next() == Some(".jj")
}

/// [`is_shared_workspace_metadata`] for a caller that knows only the
/// checkout: the repository is the one the checkout's `.git` file names.
pub(crate) fn is_generated_workspace_metadata(worktree: &Path) -> bool {
    let main_root = || -> Option<std::path::PathBuf> {
        let pointer = fs::read_to_string(worktree.join(".git")).ok()?;
        let admin = worktree.join(pointer.strip_prefix("gitdir:")?.trim());
        let common = fs::read_to_string(admin.join("commondir")).ok()?;
        let common = admin.join(common.trim()).canonicalize().ok()?;
        Some(common.parent()?.to_path_buf())
    };
    main_root().is_some_and(|root| is_shared_workspace_metadata(&root, worktree))
}

/// What an interrupted removal may have left of a workspace's metadata:
/// nothing but the entries JJ generates, with the pointer, when it is still
/// there, naming this repository's store.
pub(crate) fn is_shared_workspace_residue(repository_root: &Path, worktree: &Path) -> bool {
    workspace_metadata(repository_root, worktree, MetadataCheck::Residue)
}

/// Recognize a linked workspace's generated metadata without treating an
/// independent JJ repository or unknown ignored files as disposable.
pub(crate) fn is_shared_workspace_metadata(repository_root: &Path, worktree: &Path) -> bool {
    workspace_metadata(repository_root, worktree, MetadataCheck::Complete)
}
