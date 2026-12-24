//! Verifying a generation checkout and its metadata.

use super::*;

/// Digest all private Git files before invoking Git while loading a generation.
pub(crate) fn generation_metadata_digest(root: &Path) -> Result<String, ComposeError> {
    Ok(generation_files(&root.join(".git"), false)?
        .id()
        .to_string())
}

pub(crate) fn verify_generation_checkout(
    root: &Path,
    snapshot: &SourceSnapshot,
    tree: &str,
    commit: &str,
) -> Result<(), ComposeError> {
    if generation_files(root, true)? != *snapshot {
        return Err(ComposeError::Git("generation source differs".into()));
    }
    let commit = CommitOid::parse(commit)?;
    if collaboration_archive::raw_commit_tree(root, &commit)? != tree
        || collaboration_archive::snapshot_of_commit(root, &commit)? != *snapshot
        || text_of(&repo_git(root, &["rev-parse", "--verify", "HEAD"], None)?) != commit.as_str()
    {
        return Err(ComposeError::Git(
            "generation Git/source mapping differs".into(),
        ));
    }
    Ok(())
}
