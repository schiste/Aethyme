//! The delivery, leases, gate and graph facts of a finish report.

use super::*;

impl Broker {
    pub(in super::super) fn finish_delivery(
        &self,
        entry: Option<&MergeQueueEntry>,
    ) -> FinishDelivery {
        let Some(entry) = entry else {
            return FinishDelivery::default();
        };
        let promoted = matches!(
            entry.status,
            MergeStatus::Promoted | MergeStatus::ExternallyLanded
        );
        let promotion_commit = details_string_value(entry.details_json.as_deref(), "commit");
        let published = entry.status == MergeStatus::ExternallyLanded
            || (promoted
                && promotion_commit.as_deref().is_some_and(|promotion| {
                    self.repo
                        .tracking_upstream()
                        .is_some_and(|(_, upstream)| self.repo.is_ancestor(promotion, &upstream))
                }));
        FinishDelivery {
            submitted: true,
            promoted,
            published,
            promotion_commit,
        }
    }

    pub(in super::super) fn finish_leases(
        &self,
        session_id: i64,
        at_ms: i64,
    ) -> Result<Vec<FinishLease>, BrokerOpError> {
        let mut leases = self
            .store
            .session_leases(session_id)?
            .into_iter()
            .map(|lease| FinishLease {
                path: if Path::new(&lease.path).is_absolute() {
                    "<absolute-path-redacted>".into()
                } else {
                    lease.path
                },
                kind: lease.kind,
                state: if lease.released_at.is_some() {
                    FinishLeaseState::Released
                } else if lease
                    .expires_at
                    .is_some_and(|expires_at| expires_at <= at_ms)
                {
                    FinishLeaseState::Expired
                } else {
                    FinishLeaseState::Active
                },
                expires_at: lease.expires_at,
                released_at: lease.released_at,
            })
            .collect::<Vec<_>>();
        leases.sort_by(|a, b| {
            (
                a.path.as_str(),
                a.kind.as_str(),
                a.state,
                a.expires_at,
                a.released_at,
            )
                .cmp(&(
                    b.path.as_str(),
                    b.kind.as_str(),
                    b.state,
                    b.expires_at,
                    b.released_at,
                ))
        });
        Ok(leases)
    }

    pub(in super::super) fn finish_last_gate(
        &self,
        session_id: i64,
    ) -> Result<Option<FinishGateRun>, BrokerOpError> {
        let Some(event) = self.store.latest_session_gate_event(session_id)? else {
            return Ok(None);
        };
        let Some(payload) = event
            .payload_json
            .as_deref()
            .and_then(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())
        else {
            return Ok(None);
        };
        let Some(gate) = payload.get("gate").and_then(serde_json::Value::as_str) else {
            return Ok(None);
        };
        let Some(tree_hash) = payload.get("tree").and_then(serde_json::Value::as_str) else {
            return Ok(None);
        };
        let (status, cache_source) = if event.kind == crate::events::GATE_CACHED {
            let Some(status) = payload
                .get("cached_status")
                .and_then(serde_json::Value::as_str)
                .and_then(|status| GateStatus::parse(status).ok())
            else {
                return Ok(None);
            };
            (status, FinishGateCacheSource::CacheHit)
        } else {
            let Some(status) = event
                .kind
                .strip_prefix("gate.")
                .and_then(|status| GateStatus::parse(status).ok())
            else {
                return Ok(None);
            };
            (status, FinishGateCacheSource::Executed)
        };
        Ok(Some(FinishGateRun {
            gate: gate.to_string(),
            status,
            tree_hash: tree_hash.to_string(),
            recorded_at: event.ts,
            cache_source,
        }))
    }

    pub(in super::super) fn finish_last_graph_integrity(
        &self,
        session_id: i64,
    ) -> Result<Option<FinishGraphIntegrity>, BrokerOpError> {
        let Some(event) = self
            .store
            .latest_session_graph_integrity_event(session_id)?
        else {
            return Ok(None);
        };
        let Some(payload) = event
            .payload_json
            .as_deref()
            .and_then(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())
        else {
            return Ok(None);
        };
        let Some(status) = payload
            .get("status")
            .and_then(serde_json::Value::as_str)
            .and_then(crate::GraphIntegrityStatus::parse)
        else {
            return Ok(None);
        };
        let Some(tree_hash) = payload.get("tree").and_then(serde_json::Value::as_str) else {
            return Ok(None);
        };
        let Some(policy_digest) = payload.get("policy").and_then(serde_json::Value::as_str) else {
            return Ok(None);
        };
        let changed_paths = payload
            .get("changed_paths")
            .and_then(serde_json::Value::as_array)
            .map(|paths| {
                paths
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        Ok(Some(FinishGraphIntegrity {
            status,
            tree_hash: tree_hash.to_string(),
            policy_digest: policy_digest.to_string(),
            engine_version: payload
                .get("engine_version")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            changed_paths,
            recorded_at: event.ts,
        }))
    }
}
