//! Durable binding transactions and reads from the store.

use super::*;

/// Binding-state commits must survive a host power loss. The ordinary broker
/// connection uses WAL/NORMAL for operational throughput, which can lose the
/// last committed transaction after power loss. Raise synchronous before the
/// immediate transaction, commit while FULL is active, then restore the
/// connection's prior mode after a successful commit or a rolled-back body.
/// If transaction start or commit reports an error, leave FULL active because
/// its outcome is uncertain and weakening subsequent writes would be unsafe.
pub(super) fn with_durable_binding_transaction<T>(
    conn: &mut Connection,
    operation: impl FnOnce(&Transaction<'_>) -> Result<T, BrokerError>,
) -> Result<T, BrokerError> {
    let previous_synchronous: i64 = conn.query_row("PRAGMA synchronous", [], |row| row.get(0))?;
    let raised_synchronous = previous_synchronous < 2;
    if raised_synchronous {
        conn.pragma_update(None, "synchronous", "FULL")?;
    }

    // Keep FULL active if BEGIN fails; do not assume its setup left the
    // connection in a state where lowering durability is safe.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    match operation(&tx) {
        Ok(value) => {
            // Do not restore NORMAL if commit fails: the transaction may have
            // committed durably, and every later binding write must continue
            // to use the stronger setting until the connection is reopened.
            tx.commit()?;
            if raised_synchronous {
                crate::warn_unrecorded(
                    "restore SQLite synchronous mode after durable binding commit",
                    conn.pragma_update(None, "synchronous", previous_synchronous),
                );
            }
            Ok(value)
        }
        Err(operation_error) => match tx.rollback() {
            Ok(()) => {
                if raised_synchronous {
                    crate::warn_unrecorded(
                        "restore SQLite synchronous mode after rolled-back binding transaction",
                        conn.pragma_update(None, "synchronous", previous_synchronous),
                    );
                }
                Err(operation_error)
            }
            Err(rollback_error) => Err(BrokerError::InvalidRepositoryWorktreeBinding(format!(
                "binding operation failed ({operation_error}); explicit rollback also failed ({rollback_error}); SQLite synchronous mode remains FULL or stronger"
            ))),
        },
    }
}

impl BrokerStore {
    /// Read the binding record selected by this store's captured repository scope.
    /// Missing or malformed evidence is a recovery condition; callers must not
    /// infer a root from current configuration.
    pub(crate) fn repository_worktree_binding(
        &self,
    ) -> Result<RepositoryWorktreeBinding, BrokerError> {
        read_repository_worktree_binding(&self.conn, self.binding_scope.as_ref())
    }

    pub(crate) fn repository_worktree_binding_optional(
        &self,
    ) -> Result<Option<RepositoryWorktreeBinding>, BrokerError> {
        read_repository_worktree_binding_optional(&self.conn, self.binding_scope.as_ref())
    }
}
