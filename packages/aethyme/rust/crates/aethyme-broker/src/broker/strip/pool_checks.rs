//! Whether a checkout is still in its pool.

use super::*;

/// A judge's place in the pass: its close time, then its id.
pub(super) fn judge_key(session: &Session) -> (i64, i64) {
    (
        session
            .closed_at
            .or(session.cleanup_completed_at)
            .unwrap_or(session.updated_at),
        session.id,
    )
}

impl PoolListing {
    /// Whether `path` is a real directory by its pool directory's listing,
    /// `None` when that listing is not available.
    pub(in super::super) fn exists(&mut self, path: &str, deadline: Instant) -> Option<bool> {
        let folder = Path::new(path);
        let (parent, name) = (folder.parent()?, folder.file_name()?);
        self.parents
            .entry(parent.to_path_buf())
            .or_insert_with(|| {
                let _span = crate::phase_telemetry::span("checkout_strip_folder_listing");
                // Each pool directory gets its own budget, from when it is
                // first needed: a listing that starts late in the pass is
                // not cut short by the time the pass already spent.
                let listed = list_directory_names(
                    parent,
                    deadline.min(Instant::now() + POOL_LISTING_BUDGET),
                );
                if listed.is_none() {
                    crate::phase_telemetry::add(
                        "checkout_strip_folder_listing_unavailable",
                        Duration::ZERO,
                    );
                }
                listed
            })
            .as_ref()
            .map(|names| names.contains(name))
    }
}
