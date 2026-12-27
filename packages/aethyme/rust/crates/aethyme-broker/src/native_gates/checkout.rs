//! Reconstructing a checkout.

use super::*;

pub(super) struct Checkout {
    pub(super) _root: tempfile::TempDir,
    pub(super) repo: GitRepo,
}

pub(super) fn reconstruct_checkout_source(
    store: &CollaborationStore,
    id: &SourceSnapshotId,
    dest: &Path,
    limits: archive::ReconstructionLimits,
) -> Result<SourceSnapshot, NativeGateError> {
    archive::reconstruct_bounded(store, id, dest, limits).map_err(Into::into)
}

impl Checkout {
    pub(super) fn new(
        store: &CollaborationStore,
        repo: &Path,
        spec: &Spec,
    ) -> Result<Self, NativeGateError> {
        refuse_git_redirects()?;
        let root = tempfile::tempdir()?;
        checked_checkout_placement(root.path(), repo)?;
        let source = root.path().join("source");
        let retained = archive::retained(store, &snapshot(&spec.subject)?)?
            .ok_or(NativeGateError::Mismatch)?;
        if retained.entry_count > 8192 || retained.content_bytes > 256 * 1024 * 1024 {
            return Err(NativeGateError::Unsupported("retained source bound".into()));
        }
        let manifest = reconstruct_checkout_source(
            store,
            &snapshot(&spec.subject)?,
            &source,
            crate::execution_snapshot::RECONSTRUCTION_LIMITS,
        )?;
        if manifest.entries().len() > 8192 {
            return Err(NativeGateError::Unsupported("source path bound".into()));
        }
        if manifest.entries().iter().any(|entry| {
            entry.path().rsplit(|byte| *byte == b'/').next() == Some(b".gitattributes".as_slice())
        }) {
            return Err(NativeGateError::Unsupported(
                "attribute/filter execution requires a separately appointed hermetic Git profile"
                    .into(),
            ));
        }
        let metadata = root.path().join("metadata");
        bounded_git(
            repo,
            &[
                "clone",
                "--shared",
                "--bare",
                "--no-tags",
                "--config",
                "core.hooksPath=/dev/null",
                "--config",
                "core.attributesFile=/dev/null",
                "--config",
                "core.autocrlf=false",
                "--config",
                "core.symlinks=true",
                "--config",
                "core.fileMode=true",
                "--config",
                "core.fsmonitor=false",
                "--template=",
                "--",
                repo.to_str().ok_or(NativeGateError::Mismatch)?,
                metadata.to_str().ok_or(NativeGateError::Mismatch)?,
            ],
        )?;
        let gitdir = metadata.to_str().ok_or(NativeGateError::Mismatch)?;
        bounded_git(repo, &["--git-dir", gitdir, "config", "core.bare", "false"])?;
        bounded_git(
            repo,
            &[
                "--git-dir",
                gitdir,
                "config",
                "core.worktree",
                source.to_str().ok_or(NativeGateError::Mismatch)?,
            ],
        )?;
        std::fs::write(source.join(".git"), format!("gitdir: {gitdir}\n"))?;
        bounded_git(&source, &["update-ref", "--no-deref", "HEAD", &spec.commit])?;
        bounded_git(&source, &["read-tree", &spec.commit])?;
        let discovered = GitRepo::discover(&source)?;
        if discovered.head_commit()? != spec.commit
            || physical_snapshot(&source)?.id() != manifest.id()
            || discovered.working_tree_hash_at("native_gate_tree_hash")? != spec.tree
        {
            return Err(NativeGateError::Mismatch);
        }
        Ok(Self {
            _root: root,
            repo: discovered,
        })
    }
}
