//! Containment and push stage spans.

use super::*;

/// Whether `candidate` is the session worktree or lives inside it.
///
/// Compared after canonicalization so a symlinked temporary directory -- the
/// normal shape of a scratch checkout on macOS -- is not mistaken for a
/// different tree.
pub(crate) fn is_within(candidate: &Path, root: &Path) -> bool {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    canonical(candidate).starts_with(canonical(root))
}

/// Time one stage of a brokered `git push` as `name`, and nothing otherwise.
///
/// The coordinated lane also carries fetches and gh writes; only a push's
/// stages are named, so `push_git` in a push's telemetry splits into the
/// remote reads, the lock wait and the push process itself.
pub(super) fn push_stage_span(
    push: bool,
    name: &'static str,
) -> Option<crate::phase_telemetry::Span> {
    push.then(|| crate::phase_telemetry::span(name))
}
