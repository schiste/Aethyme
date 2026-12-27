//! A private clone of one commit, removed on every exit. It borrows the source
//! objects and checks out nothing but the catalogue.
use super::*;
use crate::knowledge_service::curate::source::git;

pub(super) struct Checkout {
    /// A randomly named directory only this user can enter.
    holder: tempfile::TempDir,
}

impl Checkout {
    pub(super) fn of(root: &Path, scratch: &Path, head: &str) -> Result<Self, Refusal> {
        let _span = crate::phase_spans::span("knowledge_publish_clone");
        let failed = (
            "unavailable",
            "The temporary clone could not be created in the scratch directory.",
        );
        // The system temporary directory is itself a link on macOS.
        if scratch != std::env::temp_dir()
            && std::fs::symlink_metadata(scratch).is_ok_and(|meta| !meta.is_dir())
        {
            return Err(("denied", "The scratch directory is a link or a file."));
        }
        let scratch = scratch.canonicalize().map_err(|_| failed)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix("knowledge-publish-");
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let clone = Self {
            holder: builder.tempdir_in(scratch).map_err(|_| failed)?,
        };
        let path = clone.path();
        let (from, to) = root.to_str().zip(path.to_str()).ok_or(failed)?;
        let quiet = ["-c", "core.hooksPath=/dev/null"];
        let clone_args = ["clone", "--quiet", "--shared", "--no-checkout", from, to];
        git(root, &[&quiet[..], &clone_args].concat()).map_err(|_| failed)?;
        git(&path, &["update-ref", "--no-deref", "HEAD", head]).map_err(|_| failed)?;
        // A commit without a catalogue has nothing to check out.
        let checkout = ["checkout", "--quiet", head, "--", ".aethyme/knowledge"];
        let _ = git(&path, &[&quiet[..], &checkout].concat());
        // Curation's own rule decides whether this place may be written.
        if !crate::knowledge_service::enrollment::isolated(&path) {
            return Err((
                "denied",
                "The scratch directory is inside a managed repository, so no isolated clone can be made there.",
            ));
        }
        Ok(clone)
    }

    pub(super) fn path(&self) -> PathBuf {
        self.holder.path().join("clone")
    }
}
