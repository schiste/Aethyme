//! Record, synchronise and suppress advisories.

use super::*;

impl BrokerStore {
    // ── non-blocking advisories ─────────────────────────────────────

    /// Persist one immutable advisory idempotently by producer identity.
    /// Reusing an identity with different data is refused rather than
    /// rewriting historical evidence.
    pub fn record_advisory(&mut self, advisory: &NewAdvisory) -> Result<Advisory, BrokerError> {
        let paths_json =
            serde_json::to_string(&advisory.paths).expect("serializing advisory paths cannot fail");
        let evidence_json = serde_json::to_string(&advisory.evidence)
            .expect("serializing advisory evidence cannot fail");
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO advisories (
                 identity, audience, producer, session_id, severity,
                 queue_entry_id, integration_sha, paths_json, evidence_json,
                 created_at, resolution_state
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'outstanding')",
            params![
                advisory.identity,
                advisory.audience.as_str(),
                advisory.producer.as_str(),
                advisory.session_id,
                advisory.severity.as_str(),
                advisory.queue_entry_id,
                advisory.integration_sha,
                paths_json,
                evidence_json,
                now,
            ],
        )?;
        tx.commit()?;

        let stored = self
            .advisory_by_identity(&advisory.identity)?
            .expect("insert or existing advisory identity must resolve");
        if stored.audience != advisory.audience
            || stored.producer != advisory.producer
            || stored.session_id != advisory.session_id
            || stored.severity != advisory.severity
            || stored.queue_entry_id != advisory.queue_entry_id
            || stored.integration_sha != advisory.integration_sha
            || stored.paths != advisory.paths
            || stored.evidence != advisory.evidence
        {
            return Err(BrokerError::AdvisoryIdentityConflict(
                advisory.identity.clone(),
            ));
        }
        Ok(stored)
    }

    /// Persist the current bounded maintainer snapshot and advance only its
    /// explicit lifecycle states. Session-facing coordination advisories are
    /// never selected by this operation.
    pub(crate) fn sync_maintainer_recommendations(
        &mut self,
        snapshot: &crate::recommendations::RecommendationSnapshot,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let current_identities = snapshot
            .recommendations
            .iter()
            .map(|recommendation| recommendation.identity.as_str())
            .collect::<BTreeSet<_>>();
        let saturated_kinds = snapshot
            .saturated_kinds
            .iter()
            .map(|kind| kind.as_str())
            .collect::<BTreeSet<_>>();
        let tx = self.conn.transaction()?;

        for recommendation in &snapshot.recommendations {
            let advisory = recommendation.to_new_advisory();
            let paths_json = serde_json::to_string(&advisory.paths)
                .expect("serializing maintainer recommendation paths cannot fail");
            let evidence_json = serde_json::to_string(&advisory.evidence)
                .expect("serializing maintainer recommendation evidence cannot fail");
            let existing = tx
                .query_row(
                    "SELECT audience, producer, resolution_state, evidence_json, suppressed_at
                     FROM advisories WHERE identity = ?1",
                    [&advisory.identity],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, Option<i64>>(4)?,
                        ))
                    },
                )
                .optional()?;
            match existing {
                None => {
                    tx.execute(
                        "INSERT INTO advisories (
                             identity, audience, producer, session_id, severity,
                             queue_entry_id, integration_sha, paths_json, evidence_json,
                             created_at, resolution_state
                         ) VALUES (?1, 'maintainer', ?2, NULL, ?3, NULL, NULL,
                                   ?4, ?5, ?6, 'outstanding')",
                        params![
                            advisory.identity,
                            advisory.producer.as_str(),
                            advisory.severity.as_str(),
                            paths_json,
                            evidence_json,
                            now,
                        ],
                    )?;
                }
                Some((audience, producer, resolution_state, previous_evidence, suppressed_at)) => {
                    if audience != crate::AdvisoryAudience::Maintainer.as_str()
                        || producer != advisory.producer.as_str()
                    {
                        return Err(BrokerError::AdvisoryIdentityConflict(
                            advisory.identity.clone(),
                        ));
                    }
                    let previous = if suppressed_at.is_some() {
                        AdvisoryResolutionState::Suppressed
                    } else {
                        AdvisoryResolutionState::parse(&resolution_state)?
                    };
                    let next = match previous {
                        AdvisoryResolutionState::Suppressed => AdvisoryResolutionState::Suppressed,
                        AdvisoryResolutionState::Acknowledged
                            if previous_evidence == evidence_json =>
                        {
                            AdvisoryResolutionState::Acknowledged
                        }
                        _ => AdvisoryResolutionState::Outstanding,
                    };
                    tx.execute(
                        "UPDATE advisories
                         SET severity = ?2, paths_json = ?3, evidence_json = ?4,
                             resolution_state = ?5,
                             acknowledged_at = CASE
                                 WHEN ?5 = 'acknowledged' THEN acknowledged_at ELSE NULL END,
                             suppressed_at = CASE
                                 WHEN ?6 = 1 THEN suppressed_at ELSE NULL END,
                             resolved_at = NULL, resolution_evidence = NULL
                         WHERE identity = ?1",
                        params![
                            advisory.identity,
                            advisory.severity.as_str(),
                            paths_json,
                            evidence_json,
                            if next == AdvisoryResolutionState::Suppressed {
                                AdvisoryResolutionState::Acknowledged.as_str()
                            } else {
                                next.as_str()
                            },
                            i64::from(next == AdvisoryResolutionState::Suppressed),
                        ],
                    )?;
                }
            }
        }

        let candidates = {
            let mut statement = tx.prepare(
                "SELECT id, identity, evidence_json
                 FROM advisories
                 WHERE audience = 'maintainer'
                   AND resolution_state IN ('outstanding', 'acknowledged')
                   AND suppressed_at IS NULL
                 ORDER BY id",
            )?;
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        for (id, identity, evidence_json) in candidates {
            if current_identities.contains(identity.as_str()) {
                continue;
            }
            let evidence = serde_json::from_str::<Vec<crate::AdvisoryEvidence>>(&evidence_json)
                .map_err(|source| BrokerError::InvalidAdvisoryJson {
                    id,
                    field: "evidence_json",
                    source,
                })?;
            let kind = evidence
                .iter()
                .find(|item| item.kind == "recommendation_kind")
                .map(|item| item.summary.as_str());
            if !kind.is_some_and(|kind| saturated_kinds.contains(kind)) {
                continue;
            }
            tx.execute(
                "UPDATE advisories
                 SET resolution_state = 'resolved', resolved_at = ?2,
                     resolution_evidence = 'bounded_clean_window'
                 WHERE id = ?1
                   AND resolution_state IN ('outstanding', 'acknowledged')",
                params![id, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Suppress a maintainer recommendation without affecting session
    /// coordination delivery. Suppression remains in force across new samples.
    pub fn suppress_maintainer_advisory(&mut self, id: i64) -> Result<Advisory, BrokerError> {
        let existing = self
            .advisory(id)?
            .ok_or(BrokerError::AdvisoryNotFound(id))?;
        if existing.audience != crate::AdvisoryAudience::Maintainer {
            return Err(BrokerError::AdvisorySuppressionNotAllowed(id));
        }
        if existing.resolution_state == AdvisoryResolutionState::Suppressed {
            return Ok(existing);
        }
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE advisories
             SET resolution_state = 'acknowledged', suppressed_at = ?2,
                 acknowledged_at = NULL, resolved_at = NULL,
                 resolution_evidence = NULL
             WHERE id = ?1",
            params![id, now],
        )?;
        tx.commit()?;
        self.advisory(id)?.ok_or(BrokerError::AdvisoryNotFound(id))
    }
}
