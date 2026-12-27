//! Activating managed storage and beginning its owners.

use super::*;

impl HostResourceCoordinator {
    /// Explicitly advance the managed-storage floor on this already-open host
    /// database. Ordinary coordinator opens preserve the shared schema-v1
    /// floor so older repository worktrees remain usable until every writer is
    /// coordinated for activation.
    ///
    /// The stored canonical path and, on Unix, device/inode are checked at
    /// several transaction boundaries to detect observed alias drift or file
    /// replacement. They cannot atomically pin SQLite's internal file handle
    /// against a hostile replacement between checks. Callers must coordinate
    /// host-wide writers and treat these checks as stale-path detection, not as
    /// protection from an uncooperative path replacer.
    #[allow(
        dead_code,
        reason = "managed-storage schema activation awaits coordinated host-wide writer quiescence"
    )]
    pub(crate) fn activate_managed_storage_schema(
        &mut self,
        confirmation: ManagedStorageSchemaActivationConfirmation,
    ) -> Result<(), HostResourceError> {
        let opened_identity = self.database_identity.as_ref().ok_or_else(|| {
            HostResourceError::InvalidRequest(
                "managed-storage activation requires an opened file-backed host database".into(),
            )
        })?;
        if opened_identity != &confirmation.database_identity {
            return Err(HostResourceError::InvalidRequest(
                "managed-storage schema confirmation is bound to a different opened host database"
                    .into(),
            ));
        }
        opened_identity.ensure_current_path_identity()?;

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        opened_identity.ensure_current_path_identity()?;
        preflight_existing_store_versions_through(&tx, MANAGED_STORAGE_SCHEMA_VERSION)?;
        opened_identity.ensure_current_path_identity()?;
        migrate_managed_storage_schema(&tx)?;
        validate_schema(&tx)?;
        validate_managed_storage_schema(&tx)?;
        opened_identity.ensure_current_path_identity()?;
        tx.commit()?;
        Ok(())
    }

    /// Hold the exact preparation-cache exclusive lease while managing one
    /// finite materialization directory. The caller supplies the resolved
    /// preparation-cache root from this broker's storage context; this API does
    /// not constrain arbitrary child-process writes or prove child quiescence.
    #[allow(
        dead_code,
        reason = "managed preparation consumer remains disabled until its ownership fences are qualified"
    )]
    pub(crate) fn begin_managed_storage_owner<'a>(
        &'a mut self,
        grant: HostResourceGrant,
        repository: &str,
        preparation_cache_root: &Path,
        materialization: &str,
        ttl_seconds: u64,
    ) -> Result<ManagedStorageOwner<'a>, HostResourceError> {
        ManagedStorageOwner::new(
            self,
            grant,
            repository,
            preparation_cache_root,
            materialization,
            ttl_seconds,
        )
    }

    /// Begin root-set inventory using the same exact preparation-cache lease
    /// and per-root scanner as the existing single-root owner. This does not
    /// resolve profile selectors or authorize materialization growth.
    #[allow(
        dead_code,
        reason = "managed profile callers are staged separately from root-set inventory"
    )]
    pub(crate) fn begin_managed_storage_root_set_owner<'a>(
        &'a mut self,
        grant: HostResourceGrant,
        repository: &str,
        preparation_cache_root: &Path,
        binding: &ManagedStorageRootSetBinding,
        ttl_seconds: u64,
    ) -> Result<ManagedStorageOwner<'a>, HostResourceError> {
        let materialization = binding.first_materialization()?;
        let mut owner = ManagedStorageOwner::new(
            self,
            grant,
            repository,
            preparation_cache_root,
            materialization,
            ttl_seconds,
        )?;
        // Validate the complete binding against the same owner grant before
        // handing the owner to a caller. The returned scan is intentionally
        // discarded; scanning begins only when the caller explicitly polls.
        drop(owner.begin_root_set_inventory_scan(binding)?);
        Ok(owner)
    }

    /// Read one exact durable claim so a restarted owner can distinguish an
    /// outstanding reservation from measured, uncertain, or released storage.
    #[allow(
        dead_code,
        reason = "managed preparation consumer remains disabled until its ownership fences are qualified"
    )]
    pub(crate) fn managed_storage_claim(
        &self,
        repository: &str,
        filesystem_id: &str,
        claim_id: &str,
    ) -> Result<Option<ManagedStorageClaim>, HostResourceError> {
        validate_managed_storage_identifier("repository", repository)?;
        validate_managed_storage_identifier("filesystem_id", filesystem_id)?;
        validate_managed_storage_identifier("claim_id", claim_id)?;
        load_managed_storage_claim(&self.conn, repository, filesystem_id, claim_id)
    }
}
