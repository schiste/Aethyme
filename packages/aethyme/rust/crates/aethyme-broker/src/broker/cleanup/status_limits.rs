//! The Git status limits and deadline of one cleanup.

use super::*;

impl CleanupStatusLimits {
    pub(super) fn new(
        overall_deadline: Option<std::time::Instant>,
        output_bytes: usize,
        path_fields: usize,
    ) -> Self {
        let per_call_deadline =
            std::time::Instant::now() + crate::cleanup_resolve::cleanup_listing_allowance();
        Self {
            deadline: overall_deadline.map_or(per_call_deadline, |deadline| {
                deadline.min(per_call_deadline)
            }),
            output_bytes,
            path_fields,
        }
    }

    pub(super) fn for_removal(
        overall_deadline: Option<std::time::Instant>,
        output_bytes: usize,
        path_fields: usize,
        has_archive: bool,
    ) -> Self {
        if !has_archive {
            return Self::new(overall_deadline, output_bytes, path_fields);
        }
        Self {
            deadline: archive_cleanup_deadline(
                std::time::Instant::now(),
                overall_deadline,
                crate::git::active_git_deadline(),
            ),
            output_bytes,
            path_fields,
        }
    }
}

pub(super) fn archive_cleanup_deadline(
    now: std::time::Instant,
    overall_deadline: Option<std::time::Instant>,
    active_git_deadline: Option<std::time::Instant>,
) -> std::time::Instant {
    // Archive removal rechecks content, delivery prerequisites and the complete
    // bundle under the lifecycle claim. A status report's 15-second allowance
    // starves the last proof on large histories. Bound the entire proof phase
    // to one minute, preserving every earlier caller/worker deadline.
    let requested = now + std::time::Duration::from_secs(60);
    overall_deadline
        .into_iter()
        .chain(active_git_deadline)
        .fold(requested, std::cmp::min)
}
