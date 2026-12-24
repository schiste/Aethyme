//! A private clone of one commit, removed on every exit. It borrows the source
//! objects and checks out nothing but the catalogue.
use super::*;
use crate::knowledge_service::curate::source::git;

pub(super) struct Checkout {
    path: PathBuf,
}

impl Checkout {
    pub(super) fn of(root: &Path, scratch: &Path, head: &str) -> Result<Self, Refusal> {
        let _span = crate::phase_spans::span("knowledge_publish_clone");
        let failed = (
            "unavailable",
            "The temporary clone could not be created in the scratch directory.",
        );
        std::fs::create_dir_all(scratch).map_err(|_| failed)?;
        let scratch = scratch.canonicalize().map_err(|_| failed)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let clone = Self {
            path: scratch.join(format!("clone-{}-{nanos}", std::process::id())),
        };
        let (from, to) = (root.to_str(), clone.path.to_str());
        let (from, to) = from.zip(to).ok_or(failed)?;
        let quiet = ["-c", "core.hooksPath=/dev/null"];
        let clone_args = ["clone", "--quiet", "--shared", "--no-checkout", from, to];
        git(root, &[&quiet[..], &clone_args].concat()).map_err(|_| failed)?;
        git(&clone.path, &["update-ref", "--no-deref", "HEAD", head]).map_err(|_| failed)?;
        // A commit without a catalogue has nothing to check out.
        let checkout = ["checkout", "--quiet", head, "--", ".aethyme/knowledge"];
        let _ = git(&clone.path, &[&quiet[..], &checkout].concat());
        // Curation's own rule decides whether this place may be written.
        if !crate::knowledge_service::enrollment::isolated(&clone.path) {
            return Err((
                "denied",
                "The scratch directory is inside a managed repository, so no isolated clone can be made there.",
            ));
        }
        Ok(clone)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Checkout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
