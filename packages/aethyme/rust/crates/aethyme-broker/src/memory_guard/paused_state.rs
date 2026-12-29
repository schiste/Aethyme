//! Which processes are paused, on disk: a watcher that ends must not leave a
//! stopped process nobody knows about.

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Paused {
    pub(crate) pid: i32,
    /// The kernel's start time: a reused pid is another process.
    pub(crate) start: u64,
    /// The program's name, never its arguments.
    pub(crate) program: String,
    pub(crate) footprint_mib: u64,
    pub(crate) paused_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct GuardState {
    #[serde(default)]
    pub(super) paused: Vec<Paused>,
    /// Nothing is paused before this time: the operator resumed by hand.
    #[serde(default)]
    pub(super) hold_until_ms: i64,
}

impl GuardState {
    pub(super) fn load(directory: &Path) -> Self {
        std::fs::read(directory.join("memory-guard.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub(super) fn save(&self, directory: &Path) -> std::io::Result<()> {
        let staged = directory.join(format!("memory-guard.json.{}", std::process::id()));
        std::fs::write(&staged, serde_json::to_vec(self)?)?;
        std::fs::rename(staged, directory.join("memory-guard.json"))
    }

    /// Forget processes that ended. True when any had.
    pub(super) fn forget_ended(&mut self) -> bool {
        let before = self.paused.len();
        self.paused
            .retain(|process| super::signals::is_running(process.pid, process.start));
        self.paused.len() != before
    }
}
