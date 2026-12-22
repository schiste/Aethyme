//! Questions and answers, shared by every worktree of one repository. Numbers
//! only grow, so an answer never depends on which agent asked.
use super::*;
use std::fs::{self, File};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    Waiting,
    Approved,
    Rejected,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Question {
    pub record: String,
    pub wording: String,
    pub status: Status,
    pub changed_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Ledger {
    pub questions: BTreeMap<u64, Question>,
}

pub(super) fn path(common: &Path) -> PathBuf {
    common.join("aethyme/knowledge-approvals.json")
}

pub(super) fn read(common: &Path) -> Outcome<Ledger> {
    match fs::read(path(common)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "unavailable"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Ledger::default()),
        Err(_) => Err("unavailable"),
    }
}

/// Read, change and replace the file under one lock. A failed change writes nothing.
pub(super) fn update<T>(
    common: &Path,
    change: impl FnOnce(&mut Ledger) -> Outcome<T>,
) -> Outcome<T> {
    let target = path(common);
    fs::create_dir_all(target.parent().ok_or("unavailable")?).map_err(|_| "unavailable")?;
    let lock = File::create(target.with_extension("lock")).map_err(|_| "unavailable")?;
    lock.lock().map_err(|_| "unavailable")?;
    let mut ledger = read(common)?;
    let result = change(&mut ledger)?;
    let bytes = serde_json::to_vec(&ledger).map_err(|_| "unavailable")?;
    let temporary = target.with_extension("tmp");
    fs::write(&temporary, bytes).map_err(|_| "unavailable")?;
    fs::rename(&temporary, &target).map_err(|_| "unavailable")?;
    Ok(result)
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
