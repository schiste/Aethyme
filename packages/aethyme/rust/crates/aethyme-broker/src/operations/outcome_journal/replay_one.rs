//! Replaying one journal.

use super::*;

impl Broker {
    pub(super) fn replay_one_outcome_journal(
        &mut self,
        id: i64,
        path: &Path,
        trigger: &'static str,
    ) -> ReplayResult {
        let MatchedJournal {
            journal,
            status,
            row: current,
        } = match self.matching_outcome_journal(id, path) {
            Ok(matched) => matched,
            Err(reason) => {
                // A file another process removed between listing and reading
                // was simply replayed by that process.
                if !path.exists() {
                    return ReplayResult::Discarded;
                }
                if reason.starts_with("database read failed") {
                    return ReplayResult::Pending;
                }
                set_aside(path, id, "refused", &reason, None, None, None);
                return ReplayResult::Refused;
            }
        };
        if !matches!(
            current.status,
            OperationStatus::Running | OperationStatus::OutcomeUnknown
        ) {
            return self.settled_row_meets_journal(path, &journal, status, &current, "replay");
        }
        let mut details = serde_json::from_str::<serde_json::Value>(&journal.details_json)
            .ok()
            .filter(serde_json::Value::is_object)
            .unwrap_or_else(|| json!({}));
        details["outcome_journal"] = json!({
            "replayed_by": trigger,
            "replayed_at": now_ms(),
            "child_finished_at": journal.child_finished_at,
            "writer_pid": journal.writer_pid,
            "status_before_replay": current.status.as_str(),
        });
        match self.store().settle_coordinated_operation(
            &journal.binding(&current.command_json),
            status,
            journal.exit_code,
            &details.to_string(),
            REPLAY_ATTEMPT_WAIT,
        ) {
            Ok(OperationSettlement::Recorded(_)) => {
                remove_journal(path);
                ReplayResult::Replayed
            }
            Ok(OperationSettlement::AlreadySettled(settled)) => {
                self.settled_row_meets_journal(path, &journal, status, &settled, "replay")
            }
            Ok(OperationSettlement::Mismatch(changed)) => {
                set_aside(
                    path,
                    id,
                    "refused",
                    &format!(
                        "operation {id} changed while replaying (now session {})",
                        changed.session_id
                    ),
                    None,
                    None,
                    None,
                );
                ReplayResult::Refused
            }
            Ok(OperationSettlement::Missing) => {
                set_aside(
                    path,
                    id,
                    "refused",
                    &format!("operation {id} disappeared while replaying"),
                    None,
                    None,
                    None,
                );
                ReplayResult::Refused
            }
            Err(error) => {
                if !is_busy(&error) {
                    crate::warn_unrecorded::<(), _>(
                        "replay a pending coordinated operation outcome",
                        Err(error),
                    );
                }
                ReplayResult::Pending
            }
        }
    }
}
