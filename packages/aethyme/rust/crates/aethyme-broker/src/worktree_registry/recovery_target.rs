//! Recording the exact target of a fresh registry recovery.

use super::*;

impl FreshRootRegistryRecoveryGuard {
    pub(crate) fn record_exact_target(&mut self) -> io::Result<()> {
        if self.exclusion.is_none() {
            return Err(invalid("recovery registry exclusion is not held"));
        }
        let current = observe_fresh_root_registry_locked(
            &self.host_operation_database,
            &self.root,
            &self.expected_marker,
            self.expected_source,
        )?;
        if current.state == FreshRootRegistryState::MissingDatabase {
            return Err(invalid("fresh recovery registry is still missing"));
        }
        if current.state == FreshRootRegistryState::ExactTargetRow {
            self.observation = current;
            return Ok(());
        }
        let count = current
            .row_count
            .ok_or_else(|| invalid("registry row count is unavailable"))?;
        if count >= MAX_RECORDS {
            return Err(invalid(
                "worktree registry is full; recovery did not prune or change it",
            ));
        }

        let root = fs::canonicalize(&self.root)?;
        if root != self.root {
            return Err(invalid("recovery root changed its reserved path"));
        }
        let record = RootRecord {
            schema_version: 1,
            root: root.clone(),
            repository_key: self.expected_marker.repository_key.clone(),
            repository_root: self.expected_marker.repository_root.clone(),
            source: self.expected_source,
            identity: directory_identity(&root, &real_directory(&root)?)?,
            origin_identity: directory_identity(
                &self.expected_marker.repository_root,
                &real_directory(&self.expected_marker.repository_root)?,
            )?,
        };
        let payload = serde_json::to_string(&record).map_err(invalid)?;
        if payload.len() > MAX_RECORD_BYTES {
            return Err(invalid(
                "worktree root identity exceeds registry byte limit",
            ));
        }
        marker_matches(&record)?;

        let mut connection = open_existing_registry_for_write(&self.host_operation_database)?;
        connection
            .pragma_update(None, "synchronous", "FULL")
            .map_err(invalid)?;
        let transaction = connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(invalid)?;
        let existing = retained_registration(&transaction, &root)?;
        if existing.is_some() {
            return Err(invalid(
                "target registry row changed after recovery observation",
            ));
        }
        let count: usize = transaction
            .query_row("SELECT count(*) FROM roots", [], |row| row.get(0))
            .map_err(invalid)?;
        if count >= MAX_RECORDS {
            return Err(invalid(
                "worktree registry became full; recovery did not prune or change it",
            ));
        }
        transaction
            .execute(
                "INSERT INTO roots(key,payload) VALUES(?1,?2)",
                params![record_key(&root), payload],
            )
            .map_err(invalid)?;
        transaction.commit().map_err(invalid)?;
        drop(connection);
        sync_registry_database(&self.host_operation_database)?;
        self.observation = observe_fresh_root_registry_locked(
            &self.host_operation_database,
            &self.root,
            &self.expected_marker,
            self.expected_source,
        )?;
        if self.observation.state != FreshRootRegistryState::ExactTargetRow {
            return Err(invalid(
                "durable target row did not verify after recovery insert",
            ));
        }
        Ok(())
    }

    pub(super) fn create_or_acquire_recovery_lock(&mut self) -> io::Result<()> {
        let directory = registry_directory(&self.host_operation_database)?;
        match fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                validate_recovery_registry_directory(&directory, &metadata)?;
            }
            Ok(_) => return Err(invalid("worktree registry directory changed type")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                create_recovery_registry_directory(&self.host_operation_database)?;
            }
            Err(error) => return Err(error),
        }
        let lock_path = registry_path(&self.host_operation_database)?.with_extension("lock");
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
        }
        match options.open(&lock_path) {
            Ok(file) => {
                let opened_metadata = file.metadata()?;
                validate_recovery_regular_file(&lock_path, &opened_metadata, true)?;
                let opened_identity = recovery_artifact_identity(&opened_metadata);
                file.sync_all()?;
                sync_registry_namespace(&self.host_operation_database)?;
                let named_before_lock = fs::symlink_metadata(&lock_path)?;
                if recovery_artifact_identity(&named_before_lock) != opened_identity {
                    return Err(invalid(
                        "new recovery lock changed before exclusion was acquired",
                    ));
                }
                self.exclusion = Some(
                    crate::file_lock::ExclusiveFileLock::try_acquire(file)?.ok_or_else(|| {
                        io::Error::new(io::ErrorKind::WouldBlock, "new registry lock is busy")
                    })?,
                );
                let named_after_lock = fs::symlink_metadata(&lock_path)?;
                if recovery_artifact_identity(&named_after_lock) != opened_identity {
                    return Err(invalid(
                        "new recovery lock changed while exclusion was acquired",
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                self.exclusion = Some(registry_lock(&self.host_operation_database, false)?);
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }
}
