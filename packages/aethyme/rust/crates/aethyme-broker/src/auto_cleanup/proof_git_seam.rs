//! Limits of proof Git calls and the seam that replaces them in tests.

#[cfg(test)]
use super::*;

/// The most output one proof-3 listing may print before it counts as failed.
pub(super) const PROOF_GIT_OUTPUT_LIMIT: usize = 256 * 1024 * 1024;

/// Ignored entries one combined cleanliness listing may report before the
/// checkout counts as unknown (the ignored-path listing's own cap).
pub(super) const PROOF_IGNORED_ENTRY_LIMIT: usize = 16_384;

/// The longest ignored path one combined listing may report.
pub(super) const PROOF_IGNORED_PATH_BYTES: usize = 4_096;

#[cfg(test)]
thread_local! {
    /// Test seam: the script proof-3 listings run (with `/bin/sh`, so a
    /// freshly written script is never executed directly) instead of Git.
    pub(super) static PROOF_GIT_PROGRAM_FOR_TEST: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
    /// Test seam: the output limit of a proof-3 listing.
    pub(super) static PROOF_GIT_OUTPUT_LIMIT_FOR_TEST: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// Restores the previous proof-3 listing seams when dropped.
#[cfg(test)]
pub(crate) struct ProofGitSeam(Option<PathBuf>, Option<usize>);

#[cfg(test)]
impl Drop for ProofGitSeam {
    fn drop(&mut self) {
        PROOF_GIT_PROGRAM_FOR_TEST.with(|cell| cell.replace(self.0.take()));
        PROOF_GIT_OUTPUT_LIMIT_FOR_TEST.with(|cell| cell.set(self.1));
    }
}

/// Run this thread's proof-3 listings as `/bin/sh <script> <git args>`
/// instead of Git and/or with `output_limit`, until the guard drops.
#[cfg(test)]
pub(crate) fn proof_git_seam_for_test(
    script: Option<PathBuf>,
    output_limit: Option<usize>,
) -> ProofGitSeam {
    ProofGitSeam(
        PROOF_GIT_PROGRAM_FOR_TEST.with(|cell| cell.replace(script)),
        PROOF_GIT_OUTPUT_LIMIT_FOR_TEST.with(|cell| cell.replace(output_limit)),
    )
}

/// Whether this thread runs proof-3 listings through the test script seam.
#[cfg(test)]
pub(super) fn proof_git_seam_active() -> bool {
    PROOF_GIT_PROGRAM_FOR_TEST.with(|cell| cell.borrow().is_some())
}
