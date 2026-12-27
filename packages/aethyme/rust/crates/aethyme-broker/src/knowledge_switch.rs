//! `[knowledge] enabled` in `.aethyme/config.toml` turns on knowledge reading,
//! searching and automatic delivery for one repository. Absent means off.
//!
//! Read under the usual trust rule (committed on the fetched default branch,
//! else the main checkout's file), so a session branch cannot turn it on.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// Read once per process and main checkout.
static BY_ROOT: Mutex<BTreeMap<PathBuf, bool>> = Mutex::new(BTreeMap::new());

/// Give the engine's knowledge gates this repository setting, and publication
/// this checkout's scratch directory.
pub fn install() {
    aethyme_engine::knowledge_service::switch::install(enabled_for);
    aethyme_engine::knowledge_service::publish::install(scratch_for);
}

/// The scratch directory of the session whose worktree is `root`.
fn scratch_for(root: &Path) -> Option<PathBuf> {
    // The engine runs this, so the engine's recorder is the one drained.
    let _span = aethyme_engine::phase_spans::span("knowledge_publish_scratch");
    let broker = crate::Broker::open_snapshot(root).ok()?;
    let worktree = root.to_string_lossy();
    let session = broker.store_ref().session_for_worktree(&worktree).ok()??;
    broker.session_scratch_dir(session.id)
}

fn enabled_for(root: &Path) -> bool {
    let Ok(main_root) = crate::GitRepo::discover(root).and_then(|repo| repo.main_root()) else {
        return false;
    };
    let mut cached = BY_ROOT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *cached.entry(main_root).or_insert_with_key(|main_root| {
        let _span = crate::phase_telemetry::span("knowledge_switch");
        crate::merge::repository_config_checked(main_root)
            .ok()
            .flatten()
            .is_some_and(|(text, _)| enabled_in(&text))
    })
}

/// Anything but a boolean `true` leaves it off; a malformed value is counted.
fn enabled_in(text: &str) -> bool {
    let value = text.parse::<toml::Value>().ok();
    let Some(section) = value.as_ref().and_then(|value| value.get("knowledge")) else {
        return false;
    };
    let enabled = section.as_table().and_then(|table| {
        table
            .get("enabled")
            .map_or(Some(false), toml::Value::as_bool)
    });
    if enabled.is_none() {
        crate::phase_telemetry::add("knowledge_switch_invalid", Duration::ZERO);
    }
    enabled.unwrap_or(false)
}

#[cfg(test)]
mod tests;
