//! What `resources memory` shows and does.

use super::paused_state::{GuardState, Paused};
use super::{service, thresholds, watcher};

/// How long the guard keeps its hands off after a manual resume.
const HOLD_MS: i64 = 10 * 60 * 1_000;

#[derive(Debug, serde::Serialize)]
pub(crate) struct Status {
    pub(crate) available_pct: Option<u32>,
    pub(crate) watching: bool,
    pub(crate) paused: Vec<Paused>,
    /// Set while a manual resume keeps the guard from pausing.
    pub(crate) hold_until_ms: Option<i64>,
}

pub(crate) fn status() -> Status {
    let directory = crate::host_state::default_host_state_dir().filter(|path| path.is_dir());
    let mut state = directory
        .as_deref()
        .map(GuardState::load)
        .unwrap_or_default();
    state.forget_ended();
    Status {
        available_pct: thresholds::available_pct(),
        watching: directory
            .as_deref()
            .is_some_and(|path| service::take_lock(path).is_none()),
        paused: state.paused,
        hold_until_ms: Some(state.hold_until_ms).filter(|until| *until > thresholds::now_ms()),
    }
}

/// Continue every paused process and hold the guard off. Returns how many.
pub(crate) fn resume_all() -> std::io::Result<usize> {
    let Some(directory) = crate::host_state::default_host_state_dir() else {
        return Ok(0);
    };
    std::fs::create_dir_all(&directory)?;
    let mut state = GuardState::load(&directory);
    state.forget_ended();
    state.hold_until_ms = thresholds::now_ms() + HOLD_MS;
    state.save(&directory)?;
    let paused = state.paused.clone();
    let available = thresholds::available_pct().unwrap_or(0);
    for process in &paused {
        watcher::resume(&directory, &mut state, process, available);
    }
    Ok(paused.len() - state.paused.len())
}
