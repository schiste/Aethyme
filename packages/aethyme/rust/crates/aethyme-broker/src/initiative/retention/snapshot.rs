use super::*;
use crate::{GcPlan, SessionCleanupState};

impl Broker {
    /// Do not hold a write transaction or open any payloads while planning.
    pub fn initiative_gc_plan(
        &self,
        gc: &GcPlan,
        roots: &Roots,
        session: i64,
        grace_ms: i64,
        clearance: Visibility,
    ) -> io::Result<Plan> {
        let _span = crate::phase_telemetry::span("initiative_gc_plan");
        if !enabled()
            || !gc.deferred_checks.is_empty()
            || !gc.blockers.is_empty()
            || clearance != Visibility::Private
        {
            return Err(io::Error::other("incomplete or unauthorized GC plan"));
        }
        let store = self.store_ref();
        let mut statement=store.connection().prepare("SELECT key,value FROM meta WHERE key GLOB 'knowledge.initiative.v1.*' ORDER BY key LIMIT 4097").map_err(io::Error::other)?;
        let mut rows = statement.query([]).map_err(io::Error::other)?;
        let mut records = BTreeMap::new();
        let mut remaining = 16 * 1024 * 1024usize;
        while let Some(row) = rows.next().map_err(io::Error::other)? {
            let key: String = row.get(0).map_err(io::Error::other)?;
            let value: String = row.get(1).map_err(io::Error::other)?;
            remaining = remaining
                .checked_sub(value.len())
                .filter(|_| records.len() < 4096)
                .ok_or_else(|| io::Error::other("inventory scan deferred"))?;
            let item: Initiative = serde_json::from_str(&value)?;
            if key != registry::key(item.owner_session) {
                return Err(io::Error::other("owner mismatch"));
            }
            let owner = store
                .session(item.owner_session)
                .map_err(io::Error::other)?;
            let cleaned_at = if owner.cleanup_state == SessionCleanupState::Cleaned {
                owner.cleanup_completed_at
            } else {
                None
            };
            records.insert(item.owner_session, Record { item, cleaned_at });
        }
        Snapshot {
            gc_digest: &gc.digest,
            roots,
            records,
        }
        .plan(session, crate::clock::epoch_ms(), grace_ms)
    }
}
