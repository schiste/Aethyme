//! Writing the action-required drop of a train.

use super::*;

pub(super) fn write_train_action_required(
    candidate: &crate::store::VerifiedTrainSession,
    train_id: &str,
    reason: &str,
    files: &[String],
) {
    let directory = Path::new(&candidate.worktree_path).join(".aethyme");
    let write = (|| -> Result<(), std::io::Error> {
        std::fs::create_dir_all(&directory)?;
        let payload = serde_json::json!({
            "schema": "aethyme.broker.action-required/v1",
            "kind": "train_ejection",
            "train_id": train_id,
            "session_id": candidate.session_id,
            "jj_change_id": candidate.jj_change_id,
            "reason": reason,
            "conflicted_files": files,
            "next_command": format!("aethyme broker sync --session {}", candidate.session_id),
        });
        std::fs::write(
            directory.join("broker-action-required.md"),
            format!(
                "# Broker action required\n\nThis session was ejected from integration train {train_id}.\n\n```json\n{}\n```\n",
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
            ),
        )
    })();
    crate::warn_unrecorded("write train action-required notice", write);
}
