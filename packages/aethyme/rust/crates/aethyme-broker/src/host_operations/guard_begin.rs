//! Beginning a host operation.

use super::*;

impl HostOperationGuard {
    pub fn begin_default(
        remote_key: &str,
        provider: OperationProvider,
        effect: OperationEffect,
    ) -> Result<Self, HostOperationError> {
        Self::begin(
            &default_host_operation_db_path()?,
            remote_key,
            provider,
            effect,
        )
    }

    pub fn begin(
        database: &Path,
        remote_key: &str,
        provider: OperationProvider,
        effect: OperationEffect,
    ) -> Result<Self, HostOperationError> {
        Self::begin_with_deadline(database, remote_key, provider, effect, None)
    }

    pub(crate) fn begin_with_deadline(
        database: &Path,
        remote_key: &str,
        provider: OperationProvider,
        effect: OperationEffect,
        deadline: Option<std::time::Instant>,
    ) -> Result<Self, HostOperationError> {
        validate_remote_key(remote_key)?;
        if !matches!(
            effect,
            OperationEffect::Write | OperationEffect::Destructive
        ) {
            return Err(HostOperationError::InvalidEffect);
        }
        let state_directory = database
            .parent()
            .ok_or(HostOperationError::StateDirectoryUnavailable)?;
        create_private_directory(state_directory)?;
        let lock = HostRemoteLock::acquire_with_deadline(state_directory, remote_key, deadline)?;
        let conn = open_database_with_deadline(database, deadline)?;
        recover_or_block(&conn, remote_key)?;
        let operation_id = random_hex(&conn, 16)?;
        let now = now_ms();
        conn.execute(
            "INSERT INTO host_operations (
               operation_id, remote_key, provider, effect, status,
               holder_pid, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, 'prepared', ?5, ?6, ?6)",
            params![
                operation_id,
                remote_key,
                provider.as_str(),
                effect.as_str(),
                i64::from(std::process::id()),
                now,
            ],
        )?;
        let operation = load_operation(&conn, &operation_id)?
            .ok_or_else(|| HostOperationError::NotFound(operation_id.clone()))?;
        Ok(Self {
            conn,
            _lock: lock,
            operation,
            terminal: false,
        })
    }

    pub fn operation(&self) -> &HostOperation {
        &self.operation
    }
}
