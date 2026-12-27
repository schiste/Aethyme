//! Telling sessions about open incidents.

use super::*;

impl Broker {
    pub(crate) fn base_failure_incident_status_advice(
        &self,
        agents: Option<&[crate::AgentView]>,
    ) -> Vec<crate::StatusAdvice> {
        let records = match self.base_failure_incidents() {
            Ok(records) => records
                .into_iter()
                .filter(|r| r.resolved_at.is_none())
                .collect::<Vec<_>>(),
            Err(error) => {
                return vec![crate::StatusAdvice {
                    id: "base.incidents-unavailable",
                    severity: crate::StatusAdviceSeverity::Warning,
                    reason: "base_failure_registry_unavailable",
                    summary: format!("Base-failure registry could not be read: {error}"),
                    session_id: None,
                    queue_entry_id: None,
                    evidence: Vec::new(),
                    commands: vec!["aethyme broker advanced gates incidents list --json".into()],
                }];
            }
        };
        if records.is_empty() {
            return Vec::new(); // No additional Git work for an empty registry.
        }
        let current_base = self
            .base_failure_current_base()
            .ok()
            .map(|(commit, _)| commit);
        let mut advice = records.iter().take(8).map(|record| {
            let base_matches = current_base.as_deref() == Some(record.base_commit.as_str());
            let owner_present = agents.map(|agents| agents.iter().any(|a| a.session.id == record.owner_session_id));
            crate::StatusAdvice {
                id: "base.failure-incident", severity: if base_matches { crate::StatusAdviceSeverity::Warning } else { crate::StatusAdviceSeverity::Notice },
                reason: if base_matches { "recorded_failure_on_fetched_base" } else { "prior_base_failure_not_requalified" },
                summary: format!("Incident {}: {} failed on recorded base {}; repair owner session {}{}. {}",
                    record.id, record.gate_name, record.base_commit, record.owner_session_id,
                    match owner_present { Some(true) => "", Some(false) => " (absent from current session inventory)", None => " (owner liveness not checked)" },
                    if base_matches { "Fetched base matches; compare the recorded profile before diagnosing again. Gates still run." }
                    else { "Current base is different or unknown; this failure has not been requalified. Gates still run." }),
                session_id: Some(record.owner_session_id), queue_entry_id: None,
                evidence: vec![format!("confirmed_run={} profile={} repair_pr={:?}", record.confirmed_run_id, record.execution_profile_hash, record.repair_pr),
                    format!("declared_test_count={}", record.test_ids.len())],
                commands: vec!["aethyme broker advanced gates incidents list --json".into()],
            }
        }).collect::<Vec<_>>();
        if records.len() > 8 {
            advice.push(crate::StatusAdvice {
                id: "base.incidents-omitted",
                severity: crate::StatusAdviceSeverity::Notice,
                reason: "bounded_base_failure_advice",
                summary: format!(
                    "{} additional unresolved base-failure incidents; inspect the bounded registry",
                    records.len() - 8
                ),
                session_id: None,
                queue_entry_id: None,
                evidence: Vec::new(),
                commands: vec!["aethyme broker advanced gates incidents list --json".into()],
            });
        }
        advice
    }

    /// Shared stderr notice for start/adopt and gate execution. Deliberately
    /// avoids a process/session inventory audit just to render an observation.
    pub(crate) fn warn_base_failure_incidents(&self) {
        for advice in self.base_failure_incident_status_advice(None) {
            eprintln!("[base-failure] {}", advice.summary);
        }
    }
}
