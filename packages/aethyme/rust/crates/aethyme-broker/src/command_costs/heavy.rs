//! The commands that used much memory lately, for a quick look before a run.

use super::CommandCost;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// From here a command is heavy.
pub(super) const HEAVY_MIB: u64 = 1024;
const FILE: &str = "heavy-commands.json";
/// A command that stayed light this long is forgotten.
const FORGET_MS: i64 = 7 * 86_400_000;
const RECENT: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct HeavyCommand {
    pub(super) repository: Option<String>,
    pub(super) command: String,
    /// The peaks of its last recorded runs, oldest first.
    pub(super) recent_mib: Vec<u64>,
    pub(super) last_heavy_ms: i64,
}

impl HeavyCommand {
    /// At least half of its recent runs were heavy.
    pub(super) fn usually(&self) -> bool {
        let heavy = self.recent_mib.iter().filter(|mib| **mib >= HEAVY_MIB);
        heavy.count() * 2 >= self.recent_mib.len()
    }
}

pub(super) fn known(directory: &Path) -> Vec<HeavyCommand> {
    std::fs::read_to_string(directory.join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Add one finished run. A command enters the list with its first heavy run.
pub(super) fn learn(directory: &Path, cost: &CommandCost) -> std::io::Result<()> {
    let mut list = known(directory);
    let heavy = cost.peak_mib >= HEAVY_MIB;
    let same =
        |row: &HeavyCommand| row.command == cost.command && row.repository == cost.repository;
    let at = match list.iter().position(same) {
        Some(at) => at,
        None if heavy => {
            list.push(HeavyCommand {
                repository: cost.repository.clone(),
                command: cost.command.clone(),
                recent_mib: Vec::new(),
                last_heavy_ms: cost.ended_ms,
            });
            list.len() - 1
        }
        None => return Ok(()),
    };
    let row = &mut list[at];
    row.recent_mib.push(cost.peak_mib);
    let extra = row.recent_mib.len().saturating_sub(RECENT);
    row.recent_mib.drain(..extra);
    if heavy {
        row.last_heavy_ms = cost.ended_ms;
    }
    list.retain(|row| cost.ended_ms - row.last_heavy_ms < FORGET_MS);
    let next = directory.join("heavy-commands.next");
    std::fs::write(&next, serde_json::to_string(&list)?)?;
    std::fs::rename(next, directory.join(FILE))
}
