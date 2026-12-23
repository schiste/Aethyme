//! What each agent has been shown about one session: record IDs and digests,
//! by agent key, in the main checkout's Git directory.
use super::super::hook_state_path;
use super::*;

/// Agents remembered per session; the least recently told are forgotten first.
const CAPACITY: usize = 64;

pub(super) struct Shown {
    pub path: std::path::PathBuf,
    pub value: Value,
    pub lock: crate::file_lock::ExclusiveFileLock,
}

/// `None` when another call holds it: that attempt is skipped, unrecorded.
pub(super) fn open(main: &Path, session: i64) -> Option<Shown> {
    let path = hook_state_path(main, "knowledge/shown", session)?;
    std::fs::create_dir_all(path.parent()?).ok()?;
    let file = crate::file_lock::open_lock_file(&path.with_extension("lock")).ok()?;
    let lock = crate::file_lock::ExclusiveFileLock::try_acquire(file).ok()??;
    let value = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({"agents":{}}));
    Some(Shown { path, value, lock })
}

impl Shown {
    pub(super) fn put(&mut self, agent: &str, mut state: Value) {
        state["at_ms"] = json!(crate::clock::epoch_ms());
        self.value["agents"][agent] = state;
        while let Some(agents) = self.value["agents"].as_object_mut()
            && agents.len() > CAPACITY
            && let Some(oldest) = agents
                .iter()
                .min_by_key(|(_, state)| state["at_ms"].as_i64())
                .map(|(agent, _)| agent.clone())
        {
            agents.remove(&oldest);
        }
    }

    pub(super) fn save(&self) {
        save_hook_state(Some(&self.path), &self.value);
    }
}

/// Forget what this agent was shown, in every session. State nothing has
/// written for a month is removed on the way.
pub(super) fn forget(main: &Path, agent: &str) {
    let Ok(files) = std::fs::read_dir(main.join(super::paths::DIRECTORY)) else {
        return;
    };
    let month = std::time::Duration::from_secs(30 * 24 * 60 * 60);
    for file in files.flatten() {
        let modified = file.metadata().and_then(|meta| meta.modified()).ok();
        let age = modified.and_then(|at| at.elapsed().ok());
        if age.is_some_and(|age| age > month) {
            crate::warn_unrecorded(
                "remove old knowledge delivery state",
                std::fs::remove_file(file.path()),
            );
            continue;
        }
        let name = file.file_name();
        let session = name.to_str().and_then(|name| {
            let id = name.strip_prefix("shown-")?.strip_suffix(".json")?;
            id.parse::<i64>().ok()
        });
        if let Some(mut shown) = session.and_then(|id| open(main, id))
            && let Some(agents) = shown.value["agents"].as_object_mut()
            && agents.remove(agent).is_some()
        {
            shown.save();
        }
    }
}
