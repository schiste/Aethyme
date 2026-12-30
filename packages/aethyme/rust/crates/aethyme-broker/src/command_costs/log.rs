//! Bounded logs of one JSON object per line.

use serde::{Serialize, de::DeserializeOwned};
use std::io::Write as _;
use std::path::Path;

/// What the watcher saw of agents' commands.
pub(super) const COSTS: &str = "command-costs.jsonl";
/// Commands that a rule would have sent to the queue.
pub(super) const REHEARSAL: &str = "queue-rehearsal.jsonl";
/// About 15,000 commands. The older half goes when it is reached.
const LIMIT: usize = 4 * 1024 * 1024;

pub(super) fn append(directory: &Path, file: &str, record: &impl Serialize) -> std::io::Result<()> {
    let path = directory.join(file);
    trim(&path, LIMIT)?;
    let line = serde_json::to_string(record)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(format!("{line}\n").as_bytes())
}

/// Drop the older half of a log over `limit`. Readers see the old file or the
/// new one, never a part.
pub(super) fn trim(path: &Path, limit: usize) -> std::io::Result<()> {
    if !std::fs::metadata(path).is_ok_and(|meta| meta.len() > limit as u64) {
        return Ok(());
    }
    let text = std::fs::read(path)?;
    let half = text.len() / 2;
    let from = text[half..]
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(half, |at| half + at + 1);
    let next = path.with_extension("jsonl.next");
    std::fs::write(&next, &text[from..])?;
    std::fs::rename(next, path)
}

/// Every record, oldest first. A line that cannot be read is left out.
pub(super) fn load<T: DeserializeOwned>(directory: &Path, file: &str) -> Vec<T> {
    std::fs::read_to_string(directory.join(file))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}
