//! Components and transition history.

use super::{
    ComponentRecord, EnvironmentPhase, EnvironmentRecord, EnvironmentStore, StoreError, Transition,
    insert_transition, load_record, now_ms, parse_json, parse_phase, parse_service_phase,
};
use rusqlite::{TransactionBehavior, params};

impl EnvironmentStore {
    pub fn components(&self, env_id: &str) -> Result<Vec<ComponentRecord>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT component, runtime, phase, identity_json, receipt_json, attempt, updated_at
             FROM environment_components WHERE env_id = ?1",
        )?;
        let rows = statement.query_map(params![env_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })?;
        let mut components = Vec::new();
        for row in rows {
            let (component, runtime, phase, identity, receipt, attempt, updated_at) = row?;
            components.push(ComponentRecord {
                component,
                runtime,
                phase: parse_service_phase(&phase)?,
                identity: parse_json(identity)?,
                receipt: parse_json(receipt)?,
                attempt,
                updated_at,
            });
        }
        // Report in start order, which is the snapshot's order.
        if let Some(record) = self.get(env_id)? {
            let order: Vec<&str> = record
                .snapshot
                .components
                .iter()
                .map(|c| c.name.as_str())
                .collect();
            components.sort_by_key(|c| {
                order
                    .iter()
                    .position(|name| *name == c.component)
                    .unwrap_or(usize::MAX)
            });
        }
        Ok(components)
    }

    pub fn transitions(&self, env_id: &str, limit: usize) -> Result<Vec<Transition>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT seq, env_id, from_phase, to_phase, reason, actor, at, detail_json
             FROM environment_transitions WHERE env_id = ?1 ORDER BY seq DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![env_id, limit as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        })?;
        let mut transitions = Vec::new();
        for row in rows {
            let (seq, env_id, from, to, reason, actor, at, detail) = row?;
            transitions.push(Transition {
                seq,
                env_id,
                from: from.as_deref().map(parse_phase).transpose()?,
                to: parse_phase(&to)?,
                reason,
                actor,
                at,
                detail: parse_json(detail)?,
            });
        }
        transitions.reverse();
        Ok(transitions)
    }

    /// Compare-and-swap a phase change and record it. `expected_generation`
    /// is the generation the caller read; a concurrent change makes this
    /// fail with `Conflict` instead of overwriting it.
    #[allow(clippy::too_many_arguments)]
    pub fn transition(
        &mut self,
        env_id: &str,
        expected_generation: i64,
        to: EnvironmentPhase,
        reason: &str,
        actor: &str,
        detail: Option<serde_json::Value>,
    ) -> Result<EnvironmentRecord, StoreError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record =
            load_record(&tx, env_id)?.ok_or_else(|| StoreError::NotFound(env_id.into()))?;
        if record.phase_generation != expected_generation {
            return Err(StoreError::Conflict {
                env_id: env_id.into(),
                expected: expected_generation,
                actual: record.phase_generation,
            });
        }
        if !to.may_follow(record.phase) {
            return Err(StoreError::IllegalTransition {
                env_id: env_id.into(),
                from: record.phase.as_str(),
                to: to.as_str(),
            });
        }
        let parked_at = (to == EnvironmentPhase::Parked).then_some(now);
        tx.execute(
            "UPDATE environments SET phase = ?2, phase_generation = phase_generation + 1,
               updated_at = ?3,
               parked_at = CASE WHEN ?2 = 'parked' THEN ?4 ELSE NULL END
             WHERE env_id = ?1",
            params![env_id, to.as_str(), now, parked_at],
        )?;
        insert_transition(
            &tx,
            env_id,
            Some(record.phase),
            to,
            reason,
            actor,
            now,
            detail.as_ref(),
        )?;
        let updated =
            load_record(&tx, env_id)?.ok_or_else(|| StoreError::NotFound(env_id.into()))?;
        tx.commit()?;
        Ok(updated)
    }
}
