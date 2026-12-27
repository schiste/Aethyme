//! Open the store of a repository.

use super::*;

impl BrokerStore {
    /// Whether this store cannot write: a read-only snapshot (opened
    /// read-only or `query_only`). An unreadable answer counts as read-only,
    /// so a caller skips its write rather than attempt it.
    pub(crate) fn is_read_only(&self) -> bool {
        !matches!(
            self.conn
                .query_row("PRAGMA query_only", [], |row| row.get::<_, i64>(0)),
            Ok(0)
        ) || self
            .conn
            .is_readonly(rusqlite::DatabaseName::Main)
            .unwrap_or(true)
    }

    /// A controller may outlive a compatible open and then wait behind an
    /// upgrade. Re-read compatibility before changing checkout ownership.
    pub(crate) fn require_live_schema_compatible(&self) -> Result<(), BrokerError> {
        schema::require_live_schema_compatible(&self.conn)
    }

    /// Open (creating and migrating if needed) the broker database for a
    /// repository root: `<repo>/.aethyme/broker.db`, or wherever
    /// [`crate::BROKER_DB_ENV`] points.
    pub fn open_in_repo(repo_root: &Path) -> Result<Self, BrokerError> {
        let repository_root = {
            let _span = crate::phase_telemetry::span("store_resolve_root");
            canonical_main_root(repo_root)?
        };
        let path = crate::broker_db_path(&repository_root)?;
        Self::open_resolved_repository(repository_root, &path)
    }

    pub(super) fn open_resolved_repository(
        repository_root: PathBuf,
        path: &Path,
    ) -> Result<Self, BrokerError> {
        // Complete the strict, read-only marker and repository-scope checks
        // before graph-fence enrollment can write any repository metadata.
        // An ordinary open must refuse an interrupted marker publication
        // without changing the checkout on its way to that refusal.
        let binding_scope = {
            let _span = crate::phase_telemetry::span("store_identity_capture");
            super::super::repository_identity::RepositoryBindingScope::capture(
                &repository_root,
                path,
            )?
        };
        {
            let _span = crate::phase_telemetry::span("store_graph_fence");
            enroll_repository_graph_fence(&repository_root)?;
        }
        let mut store = {
            let _span = crate::phase_telemetry::span("store_verified_open");
            super::super::fresh_database::open_in_repo(&repository_root, path)?
        };
        let _span = crate::phase_telemetry::span("store_binding_and_event_flush");
        if store.binding_scope.is_none() {
            store.binding_scope = Some(binding_scope);
        }
        store.ensure_repository_binding_scope()?;
        if let Err(error) = store.flush_broker_event_sink(&repository_root) {
            crate::warn_unrecorded(
                "retry pending broker event JSONL mirror",
                Err::<(), _>(error),
            );
        }
        Ok(store)
    }
}
