//! Finding sessions by worktree fingerprint.

use super::*;

impl Broker {
    /// Resource leases name their worktree by digest; map it back to the
    /// session that owned the worktree.
    pub(super) fn sessions_by_worktree_fingerprint(
        &self,
        include_canonical: bool,
    ) -> Result<Vec<(String, i64, crate::SessionStatus)>, BrokerOpError> {
        let sessions = self.store_ref().resource_owner_rows()?;
        let mut mapped = Vec::new();
        for session in sessions {
            mapped.push((
                sha256_text(&session.worktree_path),
                session.id,
                session.status,
            ));
            if !include_canonical {
                continue;
            }
            // Most recorded checkouts are long gone. One `stat` says so for
            // a fraction of what resolving every component of a missing
            // path costs, and a path that does not resolve has no canonical
            // form either way.
            if !Path::new(&session.worktree_path).exists() {
                continue;
            }
            crate::phase_telemetry::add(
                "blockers_resource_lease_owner_canonicalized",
                std::time::Duration::ZERO,
            );
            if let Ok(canonical) = std::fs::canonicalize(&session.worktree_path) {
                mapped.push((
                    sha256_text(&canonical.to_string_lossy()),
                    session.id,
                    session.status,
                ));
            }
        }
        Ok(mapped)
    }
}
