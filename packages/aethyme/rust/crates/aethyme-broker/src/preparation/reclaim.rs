//! Requiring storage or reclaiming it.

use super::*;

impl Broker {
    /// Check the preparation's write volumes; under pressure, retire the
    /// shared package store and check again before refusing. The storage
    /// worker that removes the retired store and answers the refusal is
    /// started once.
    pub(super) fn require_storage_or_reclaim(
        &mut self,
        binding: Option<&crate::broker::PreparationCacheRootBinding>,
        session_id: i64,
        root: &Path,
        digest: &str,
        check: &dyn Fn() -> Result<(), PreparationError>,
    ) -> Result<(), BrokerOpError> {
        let Err(error) = check() else {
            return Ok(());
        };
        let retired = self.reclaim_package_store_under_pressure(binding, session_id, root, digest);
        if retired && check().is_ok() {
            self.start_storage_recovery_worker();
            return Ok(());
        }
        let error = BrokerOpError::from(error);
        if self.persist_storage_refusal(&error) || retired {
            self.start_storage_recovery_worker();
        }
        if retired {
            eprintln!(
                "next: the storage worker is removing the retired package store in the \
                 background; rerun `aethyme broker submit prepare --session {session_id}` once \
                 it has freed space (`aethyme broker status --json` reports storage advice \
                 meanwhile)"
            );
        }
        Err(error)
    }
}
