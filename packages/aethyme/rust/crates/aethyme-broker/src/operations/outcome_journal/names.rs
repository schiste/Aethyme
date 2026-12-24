//! Journal names and ids.

use super::*;

pub(crate) fn command_sha256(command_json: &str) -> String {
    format!("{:x}", Sha256::digest(command_json.as_bytes()))
}

pub(crate) fn outcome_journal_dir(db_path: &Path) -> Option<PathBuf> {
    Some(db_path.parent()?.join(OUTCOME_JOURNAL_DIR))
}

pub(super) fn journal_file_name(operation_id: i64) -> String {
    format!("operation-{operation_id}.json")
}

pub(super) fn journal_operation_id(file_name: &str) -> Option<i64> {
    file_name
        .strip_prefix("operation-")?
        .strip_suffix(".json")?
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
}
