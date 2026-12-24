//! Errors, activity and component state.

use super::{ComponentRecord, EnvironmentStore, StoreError, now_ms, parse_service_phase};
use crate::managed_services::ManagedServicePhase;
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl EnvironmentStore {
    pub fn set_error(
        &mut self,
        env_id: &str,
        error: Option<&serde_json::Value>,
    ) -> Result<(), StoreError> {
        let json = error.map(serde_json::Value::to_string);
        self.conn.execute(
            "UPDATE environments SET last_error_json = ?2, updated_at = ?3 WHERE env_id = ?1",
            params![env_id, json, now_ms()],
        )?;
        Ok(())
    }

    pub fn record_activity(&mut self, env_id: &str, at: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE environments SET last_activity_at = max(coalesce(last_activity_at, 0), ?2)
             WHERE env_id = ?1",
            params![env_id, at],
        )?;
        Ok(())
    }

    /// Move one component's service phase, write-ahead: callers record the
    /// pending phase before the external operation. `settled -> intent`
    /// starts a new instance (a wake after a park) and increments `attempt`.
    pub fn set_component(
        &mut self,
        env_id: &str,
        component: &str,
        to: ManagedServicePhase,
        identity: Option<&serde_json::Value>,
        receipt: Option<&serde_json::Value>,
    ) -> Result<ComponentRecord, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<(String, i64)> = tx
            .query_row(
                "SELECT phase, attempt FROM environment_components
                 WHERE env_id = ?1 AND component = ?2",
                params![env_id, component],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((phase, attempt)) = current else {
            return Err(StoreError::NotFound(format!("{env_id}/{component}")));
        };
        let from = parse_service_phase(&phase)?;
        let new_instance =
            from == ManagedServicePhase::Settled && to == ManagedServicePhase::Intent;
        if !(to.may_follow(from) || new_instance) {
            return Err(StoreError::IllegalComponentTransition {
                env_id: env_id.into(),
                component: component.into(),
                from: from.as_str(),
                to: to.as_str(),
            });
        }
        let attempt = if new_instance { attempt + 1 } else { attempt };
        tx.execute(
            "UPDATE environment_components SET phase = ?3, attempt = ?4, updated_at = ?5,
               identity_json = coalesce(?6, CASE WHEN ?7 THEN NULL ELSE identity_json END),
               receipt_json = coalesce(?8, receipt_json)
             WHERE env_id = ?1 AND component = ?2",
            params![
                env_id,
                component,
                to.as_str(),
                attempt,
                now_ms(),
                identity.map(serde_json::Value::to_string),
                new_instance,
                receipt.map(serde_json::Value::to_string),
            ],
        )?;
        tx.commit()?;
        self.components(env_id)?
            .into_iter()
            .find(|c| c.component == component)
            .ok_or_else(|| StoreError::NotFound(format!("{env_id}/{component}")))
    }
}
