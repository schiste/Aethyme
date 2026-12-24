//! Blockers from unresolved operations.

use super::*;

impl Broker {
    pub(super) fn operation_blockers(
        &self,
        linked: &mut Vec<String>,
    ) -> Result<Vec<Blocker>, BrokerOpError> {
        let mut found = Vec::new();
        for operation in self.store_ref().pending_coordinated_operations()? {
            if operation.status != OperationStatus::OutcomeUnknown {
                continue;
            }
            let host = operation
                .host_operation_id
                .as_deref()
                .map(|hex| format!("; host operation {hex} is reconciled with it"))
                .unwrap_or_default();
            if let Some(hex) = &operation.host_operation_id {
                linked.push(hex.clone());
            }
            found.push(Blocker {
                id: format!("op:{}", operation.id),
                kind: BlockerKind::Operation,
                scope: BlockerScope::Repo,
                cause: format!(
                    "{} {} on {} ended with an unknown remote outcome; every remote write to it \
                     is blocked until an operator inspects the remote and records what happened{host}",
                    operation.provider.as_str(),
                    operation.effect.as_str(),
                    operation.repository,
                ),
                session_id: Some(operation.session_id),
                clear: format!("{} op:{} {OUTCOME_FLAGS}", UNBLOCK, operation.id),
                safe_to_clear_automatically: false,
                inspect: inspect_command(&operation.command_json, &operation.repository),
            });
        }
        Ok(found)
    }

    pub(super) fn host_operation_blockers(
        &self,
        linked: &[String],
    ) -> Result<Vec<Blocker>, BrokerOpError> {
        let database = self.host_operation_database_path()?;
        let keys = self.repository_coordination_keys();
        let mut found = Vec::new();
        for row in unresolved_host_operations(&database).map_err(host_read_error)? {
            if linked.contains(&row.operation_id) {
                continue;
            }
            if !remote_key_matches(&keys, &row.remote_key) {
                continue;
            }
            let holder_alive = process_alive(row.holder_pid);
            if row.status == "running" && holder_alive {
                // In progress, not blocked.
                continue;
            }
            found.push(Blocker {
                id: format!("hostop:{}", row.operation_id),
                kind: BlockerKind::HostOperation,
                scope: BlockerScope::Host,
                cause: format!(
                    "host operation for {} is {}{} and blocks every remote write to it from any \
                     clone on this host; its outcome must be decided from the remote",
                    row.remote_key,
                    row.status,
                    if holder_alive {
                        String::new()
                    } else {
                        format!(" (holder pid {} is gone)", row.holder_pid)
                    },
                ),
                session_id: None,
                clear: format!("{} hostop:{} {OUTCOME_FLAGS}", UNBLOCK, row.operation_id),
                safe_to_clear_automatically: false,
                inspect: None,
            });
        }
        Ok(found)
    }

    pub(super) fn captured_host_resource_db_path(&self) -> Result<&Path, BrokerOpError> {
        self.storage_context()
            .host_resource_db_path
            .as_deref()
            .ok_or_else(|| BrokerOpError::InvalidStorageContext {
                reason: "captured host resource database is unavailable".into(),
            })
    }
}
