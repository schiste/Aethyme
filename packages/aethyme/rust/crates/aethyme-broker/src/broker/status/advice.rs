//! The advice attached to a status.

use super::*;

impl Broker {
    pub(in super::super) fn status_advice(
        &self,
        agents: &[AgentView],
        promoted_conflicts: &[PromotedConflict],
        queue: &[MergeQueueEntry],
        integration: (&str, &str),
        promotion: (Option<String>, Option<String>, Option<String>),
        checkouts: Option<&std::collections::BTreeMap<i64, CheckoutInspection>>,
    ) -> Vec<StatusAdvice> {
        use std::collections::BTreeMap;
        let (ignored_promotion_setting, promote_config_warning, ignored_break_glass_setting) =
            promotion;
        let (integration_branch, _) = integration;

        let mut advice = self.base_failure_incident_status_advice(Some(agents));
        advice.extend(self.object_store_advice());
        advice.extend(self.storage_ledger_advice());
        advice.extend(self.mcp_config_advice());
        if let Some(warning) = promote_config_warning {
            advice.push(StatusAdvice {
                id: "promote.mode-invalid",
                severity: StatusAdviceSeverity::Warning,
                reason: "unknown promotion mode is ignored; local promotion was removed",
                summary: warning,
                session_id: None,
                queue_entry_id: None,
                evidence: vec![".aethyme/config.toml [promote].mode".into()],
                commands: Vec::new(),
            });
        }
        if let Some(setting) = ignored_promotion_setting {
            advice.push(promotion_removed_advice(&setting));
        }
        if let Some(setting) = ignored_break_glass_setting {
            advice.push(break_glass_removed_advice(&setting));
        }
        let mut latest_queue_by_session = BTreeMap::new();
        for entry in queue {
            latest_queue_by_session.insert(entry.session_id, entry);
        }
        let agents_by_id: BTreeMap<i64, &AgentView> = agents
            .iter()
            .map(|agent| (agent.session.id, agent))
            .collect();

        for agent in agents {
            let Some(entry) = latest_queue_by_session.get(&agent.session.id) else {
                continue;
            };
            match entry.status {
                MergeStatus::Rejected => advice.push(rejected_submit_advice(agent, entry)),
                // A deferred entry is left `Submitted` rather than `Rejected`,
                // because no gate judged it. Without its own advice, `status`
                // would say nothing about work sitting unverified -- but a
                // `Submitted` entry is also the normal state of one in flight,
                // so only the explicit marker raises it.
                MergeStatus::Submitted if submission_was_deferred(entry) => {
                    advice.push(deferred_submit_advice(agent, entry));
                }
                MergeStatus::Conflict => advice.push(conflict_submit_advice(agent, entry)),
                _ => {}
            }
        }

        // Graph integrity is advice (#280): the latest verdict recorded for a
        // session's tree is reported here and never blocks anything.
        for agent in agents {
            if let Ok(Some(graph)) = self.finish_last_graph_integrity(agent.session.id)
                && let Some(row) = graph_integrity_advice(agent, &graph)
            {
                advice.push(row);
            }
        }

        let mut promoted_by_session: BTreeMap<i64, Vec<&PromotedConflict>> = BTreeMap::new();
        for conflict in promoted_conflicts {
            promoted_by_session
                .entry(conflict.session_id)
                .or_default()
                .push(conflict);
        }
        for (session_id, conflicts) in promoted_by_session {
            let worktree = agents_by_id
                .get(&session_id)
                .map(|agent| agent.session.worktree_path.as_str())
                .unwrap_or("");
            advice.push(promoted_conflict_advice(
                session_id,
                worktree,
                integration_branch,
                &conflicts,
            ));
        }

        for agent in agents.iter().filter(|_| checkouts.is_some()) {
            let Some(CheckoutInspection::Read {
                dirty,
                branch,
                head,
                recorded_branch_head,
            }) = checkouts.and_then(|checkouts| checkouts.get(&agent.session.id))
            else {
                continue;
            };
            if let Some(row) =
                checkout_drift_advice(agent, branch, head, recorded_branch_head.as_deref())
            {
                advice.push(row);
            }
            if !dirty.is_empty() {
                advice.push(dirty_worktree_advice(agent, dirty));
                continue;
            }
            if let Some(entry) = queue.iter().rev().find(|entry| {
                entry.session_id == agent.session.id
                    && &entry.head_commit == head
                    && matches!(
                        entry.status,
                        MergeStatus::Promoted | MergeStatus::ExternallyLanded
                    )
            }) {
                advice.push(promoted_clean_finish_advice(agent, entry));
            }
        }

        advice
    }

    pub(in super::super) fn stalled_coordinated_operation_advice(
        &self,
        operations: &[crate::types::CoordinatedOperation],
    ) -> Option<StatusAdvice> {
        let stalled = operations
            .iter()
            .filter(|operation| {
                let state = crate::operations::operation_liveness_view(operation).state;
                state == "progress_stale" || state == "heartbeat_stale"
            })
            .collect::<Vec<_>>();
        if stalled.is_empty() {
            return None;
        }
        // A quiet holder and a dead one are different claims, and only the
        // second justifies Blocked. The evidence line already prints the pid,
        // so the answer is available rather than inferred: a stale heartbeat
        // whose process is still alive is a slow operation, and saying it "may
        // have died" is what makes an operator re-issue work that is running.
        let heartbeat_stale = stalled.iter().any(|operation| {
            crate::operations::operation_liveness_view(operation).state == "heartbeat_stale"
                && operation.pid > 0
                && crate::operations::process_is_gone(operation.pid)
        });
        let subject = if stalled.len() == 1 {
            format!("operation {}", stalled[0].id)
        } else {
            format!("{} coordinated operations", stalled.len())
        };
        Some(StatusAdvice {
            id: "coordination.operation-stalled",
            severity: if heartbeat_stale {
                StatusAdviceSeverity::Blocked
            } else {
                StatusAdviceSeverity::Warning
            },
            reason: "running coordinated operation has stale progress or heartbeat",
            summary: format!(
                "{subject} has stopped reporting {}",
                if heartbeat_stale {
                    "a live heartbeat"
                } else {
                    "meaningful progress"
                }
            ),
            session_id: (stalled.len() == 1).then_some(stalled[0].session_id),
            queue_entry_id: None,
            evidence: stalled
                .iter()
                .map(|operation| {
                    format!(
                        "operation {} (session {}, pid {}): {}",
                        operation.id,
                        operation.session_id,
                        operation.pid,
                        crate::operations::operation_liveness_summary(operation)
                    )
                })
                .collect(),
            commands: if stalled.len() == 1 {
                vec![format!(
                    "aethyme broker advanced operations show {}",
                    stalled[0].id
                )]
            } else {
                vec!["aethyme broker advanced operations list".into()]
            },
        })
    }
}
