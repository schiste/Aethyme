//! Confirm, resolve and hand off base incidents.

use super::*;

impl super::super::BrokerStore {
    pub(crate) fn confirm_base_incident(
        &mut self,
        owner: i64,
        run: i64,
        base: &str,
        tree: &str,
        test_ids: &[String],
        repair_pr: Option<i64>,
    ) -> Result<BaseFailureIncident, BrokerError> {
        check_oid(base)?;
        check_oid(tree)?;
        if repair_pr.is_some_and(|number| number <= 0) {
            return Err(invalid("repair PR must be positive"));
        }
        let ids = normalize_test_ids(test_ids)?;
        let encoded = serde_json::to_string(&ids).map_err(|error| invalid(error.to_string()))?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1 AND status <> 'cleaned')",
            [owner],
            |row| row.get(0),
        )?;
        if !active {
            return Err(invalid("repair owner must be an open session"));
        }
        let p = proof(&tx, run)?;
        if p.tree_hash != tree
            || p.status != "fail"
            || p.cleared
            || p.exit_code.is_none_or(|code| code == 0)
            || !matches!(
                p.failure_class.as_deref(),
                Some("test_failure" | "build_failure")
            )
        {
            return Err(invalid(
                "confirmation requires an uncleared test/build failure on the exact base tree with nonzero exit",
            ));
        }
        let existing = tx
            .query_row(
                "SELECT id FROM base_failure_incidents WHERE base_commit = ?1 AND gate_name = ?2
                AND definition_hash = ?3 AND execution_profile_hash = ?4 AND resolved_at IS NULL",
                params![base, p.gate_name, p.definition_hash, p.profile],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        if let Some(id) = existing {
            let record = get(&tx, id)?;
            tx.commit()?;
            return Ok(record);
        }
        let open: i64 = tx.query_row(
            "SELECT COUNT(*) FROM base_failure_incidents WHERE resolved_at IS NULL",
            [],
            |row| row.get(0),
        )?;
        if open >= MAX_OPEN_BASE_FAILURE_INCIDENTS as i64 {
            return Err(invalid(
                "open incident capacity reached; resolve existing incidents first",
            ));
        }
        // Keep only bounded resolved metadata. No active incident is discarded,
        // and no source gate or session row is pinned by this advisory registry.
        tx.execute("DELETE FROM base_failure_incidents WHERE resolved_at IS NOT NULL AND id NOT IN (
            SELECT id FROM base_failure_incidents WHERE resolved_at IS NOT NULL ORDER BY id DESC LIMIT ?1)",
            [RETAIN_RESOLVED_BASE_FAILURE_INCIDENTS as i64])?;
        tx.execute(
            "INSERT INTO base_failure_incidents (
            base_commit, tree_hash, gate_name, definition_hash, execution_profile_hash,
            owner_session_id, repair_pr, test_ids_json, confirmed_run_id, confirmed_at, confirmed_run_created_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                base,
                tree,
                p.gate_name,
                p.definition_hash,
                p.profile,
                owner,
                repair_pr,
                encoded,
                run,
                super::super::now_ms(),
                p.created_at
            ],
        )?;
        let record = get(&tx, tx.last_insert_rowid())?;
        tx.commit()?;
        Ok(record)
    }

    pub(crate) fn resolve_base_incident(
        &mut self,
        id: i64,
        run: i64,
        base: &str,
        tree: &str,
    ) -> Result<BaseFailureIncident, BrokerError> {
        check_oid(base)?;
        check_oid(tree)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record = get(&tx, id)?;
        // Idempotence after gate history reclamation; different proof is refused.
        if record.resolved_at.is_some() {
            if record.resolved_run_id == Some(run)
                && record.resolved_base_commit.as_deref() == Some(base)
            {
                tx.commit()?;
                return Ok(record);
            }
            return Err(invalid("incident already resolved with a different proof"));
        }
        let p = proof(&tx, run)?;
        if p.tree_hash != tree
            || p.status != "pass"
            || p.exit_code != Some(0)
            || p.cleared
            || p.gate_name != record.gate_name
            || p.definition_hash != record.definition_hash
            || p.profile != record.execution_profile_hash
            || run <= record.confirmed_run_id
        {
            return Err(invalid(
                "resolution requires a newer uncleared passing base run with the same gate definition and execution profile",
            ));
        }
        if p.created_at < record.confirmed_run_created_at {
            return Err(invalid("passing proof predates the confirmed failure"));
        }
        let resolved_at = super::super::now_ms();
        tx.execute(
            "UPDATE base_failure_incidents SET resolved_run_id = ?2, resolved_base_commit = ?3,
            resolved_at = ?4 WHERE id = ?1 AND resolved_at IS NULL",
            params![id, run, base, resolved_at],
        )?;
        // Resolving may grow the terminal set; prune here as well as on insert.
        tx.execute("DELETE FROM base_failure_incidents WHERE resolved_at IS NOT NULL AND id NOT IN (
            SELECT id FROM base_failure_incidents WHERE resolved_at IS NOT NULL ORDER BY id DESC LIMIT ?1)",
            [RETAIN_RESOLVED_BASE_FAILURE_INCIDENTS as i64])?;
        // The just-resolved record can be older than retained history. Return
        // its exact updated snapshot, even if the bounded history discarded it.
        let mut result = record;
        result.resolved_run_id = Some(run);
        result.resolved_base_commit = Some(base.into());
        result.resolved_at = Some(resolved_at);
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn handoff_base_incident(
        &mut self,
        id: i64,
        expected_owner: i64,
        next_owner: i64,
        reason: &str,
    ) -> Result<BaseFailureIncident, BrokerError> {
        if id <= 0 || expected_owner <= 0 || next_owner <= 0 || expected_owner == next_owner {
            return Err(invalid(
                "handoff requires positive incident and distinct owner ids",
            ));
        }
        if reason.trim().is_empty() || reason.len() > 1000 || reason.chars().any(char::is_control) {
            return Err(invalid(
                "handoff requires a reason of at most 1000 bytes without control characters",
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record = get(&tx, id)?;
        if record.resolved_at.is_some() || record.owner_session_id != expected_owner {
            return Err(invalid(
                "incident resolved or owner changed; inspect current record before retrying handoff",
            ));
        }
        let next_open: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1 AND status <> 'cleaned')",
            [next_owner],
            |row| row.get(0),
        )?;
        if !next_open {
            return Err(invalid("new repair owner must be an open session"));
        }
        tx.execute("UPDATE base_failure_incidents SET owner_session_id = ?2 WHERE id = ?1 AND owner_session_id = ?3 AND resolved_at IS NULL",
            params![id, next_owner, expected_owner])?;
        let payload = serde_json::json!({
            "incident_id": id, "previous_owner_session_id": expected_owner,
            "owner_session_id": next_owner, "reason": reason,
        })
        .to_string();
        super::super::insert_event(
            &tx,
            super::super::now_ms(),
            "base_failure.handoff",
            Some(next_owner),
            Some(&payload),
        )?;
        let updated = get(&tx, id)?;
        tx.commit()?;
        Ok(updated)
    }
}
