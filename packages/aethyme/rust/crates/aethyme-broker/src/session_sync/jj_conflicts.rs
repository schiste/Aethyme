//! Reporting the conflicts of a jj catch-up.

use super::*;

pub(super) fn write_jj_action_required(
    worktree: &Path,
    session_id: i64,
    change_ids: &[String],
    conflicted_files: &[String],
    resolution: &str,
) -> Result<(), BrokerOpError> {
    let directory = worktree.join(".aethyme");
    std::fs::create_dir_all(&directory).map_err(|error| {
        sync_refused(format!(
            "could not create action-required notice directory: {error}"
        ))
    })?;
    let payload = serde_json::json!({
        "schema": "aethyme.broker.action-required/v1",
        "kind": "jj_conflict",
        "session_id": session_id,
        "jj_change_ids": change_ids,
        "conflicted_files": conflicted_files,
        "resolution_command": resolution,
        "next_command": format!("aethyme broker sync --session {session_id}"),
    });
    let text = format!(
        "# Broker action required\n\nResolve the sync conflict before submitting this session.\n\n```json\n{}\n```\n",
        serde_json::to_string_pretty(&payload).map_err(|error| sync_refused(error.to_string()))?
    );
    std::fs::write(directory.join("broker-action-required.md"), text).map_err(|error| {
        sync_refused(format!(
            "could not write action-required conflict notice: {error}"
        ))
    })
}

pub(super) fn retain_current_tree_conflicts(
    conflicts_by_change: Vec<(String, Vec<String>)>,
    current_files: &[String],
) -> Vec<(String, Vec<String>)> {
    conflicts_by_change
        .into_iter()
        .filter_map(|(change_id, mut files)| {
            files.retain(|file| current_files.contains(file));
            (!files.is_empty()).then_some((change_id, files))
        })
        .collect()
}

pub(super) fn shell_quote(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}
