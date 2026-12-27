//! Replace a session with a successor.

use super::*;

impl BrokerStore {
    /// The session that took over `session_id`'s checkout when `start --adopt
    /// --replace-stale` replaced it, or `None` when it was not replaced.
    ///
    /// Replacements record [`crate::events::SESSION_REPLACED`]. Earlier binaries wrote
    /// no such event, so a replaced record is also recognised by what its one
    /// transaction left behind: the predecessor was cleaned at the very
    /// millisecond its successor was created, at the identical recorded path.
    /// Physical cleanup removes the checkout first and cannot share that
    /// timestamp with a new session at the same path; an ambiguous match is
    /// `None`.
    pub(crate) fn session_replacement_successor(
        &self,
        session_id: i64,
    ) -> Result<Option<i64>, BrokerError> {
        let recorded: Option<String> = self
            .conn
            .query_row(
                "SELECT payload_json FROM events
                 WHERE session_id = ?1 AND kind = ?2
                 ORDER BY id DESC LIMIT 1",
                params![session_id, crate::events::SESSION_REPLACED],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if let Some(payload) = recorded {
            return Ok(serde_json::from_str::<serde_json::Value>(&payload)
                .ok()
                .and_then(|value| value.get("successor_session_id")?.as_i64()));
        }
        let mut stmt = self.conn.prepare(
            "SELECT successor.id FROM sessions AS replaced
             JOIN sessions AS successor
               ON successor.worktree_path = replaced.worktree_path
              AND successor.created_at = replaced.cleanup_completed_at
              AND successor.id > replaced.id
             WHERE replaced.id = ?1
               AND replaced.status = 'cleaned'
               AND replaced.cleanup_state = 'cleaned'
             LIMIT 2",
        )?;
        let successors = stmt
            .query_map([session_id], |row| row.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(match successors.as_slice() {
            [only] => Some(*only),
            _ => None,
        })
    }

    /// Atomically close one stale session, register its replacement, and
    /// claim the reviewed path plan. The replaced session's leases are
    /// deleted in this same transaction.
    pub fn replace_session_with_leases(
        &mut self,
        replaced_id: i64,
        new: &NewSession,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.replace_session_with_context_and_leases(
            replaced_id,
            new,
            &SessionContext::default(),
            planned_paths,
        )
    }

    pub fn replace_session_with_context_and_leases(
        &mut self,
        replaced_id: i64,
        new: &NewSession,
        context: &SessionContext,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.replace_session_with_context_and_leases_and_base_observation(
            super::super::SessionReplacementOptions {
                replaced_id,
                new,
                context,
                planned_paths,
                base_observation: None,
            },
        )
    }

    pub(crate) fn replace_session_with_context_and_leases_and_base_observation(
        &mut self,
        options: super::super::SessionReplacementOptions<'_>,
    ) -> Result<Session, BrokerError> {
        let super::super::SessionReplacementOptions {
            replaced_id,
            new,
            context,
            planned_paths,
            base_observation,
        } = options;
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE sessions
             SET status = 'cleaned', cleanup_state = 'cleaned', closed_at = ?2,
                 cleanup_completed_at = ?2, updated_at = ?2
             WHERE id = ?1 AND status != 'cleaned'",
            params![replaced_id, now],
        )?;
        if changed == 0 {
            return Err(BrokerError::SessionNotFound(replaced_id));
        }
        record_lease_releases_in_tx(&tx, replaced_id, None, None, now, "session_replaced", true)?;
        delete_session_base_observation(&tx, replaced_id)?;
        release_checkpoint_pin_in_tx(&tx, replaced_id, now)?;
        tx.execute("DELETE FROM leases WHERE session_id = ?1", [replaced_id])?;
        tx.execute(
            "DELETE FROM session_foreign_files WHERE session_id = ?1",
            [replaced_id],
        )?;
        insert_event(&tx, now, "session.cleaned", Some(replaced_id), None)?;
        let id = insert_session(&tx, new, context, now)?;
        // "Cleaned" here retires the record, not the checkout: the successor
        // keeps working in it. Record the handover so cleanup can tell this
        // alias from a cleaned session whose own checkout may still exist.
        insert_event(
            &tx,
            now,
            crate::events::SESSION_REPLACED,
            Some(replaced_id),
            Some(&serde_json::json!({ "successor_session_id": id }).to_string()),
        )?;
        if let Some(base_observation) = base_observation {
            write_session_base_observation(&tx, id, base_observation)?;
        }
        insert_session_context_event(&tx, id, context, now)?;
        insert_planned_explicit_leases(&tx, id, planned_paths, now)?;
        tx.commit()?;
        self.session(id)
    }
}
