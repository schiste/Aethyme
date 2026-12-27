//! Whether one knowledge read is on: an explicit environment value, else the
//! repository's `[knowledge]` setting. Curation, validation gates, approval and
//! writes never ask here.
use std::ffi::OsStr;
use std::path::Path;
use std::sync::OnceLock;

/// Whether the repository holding a path enables knowledge reading. The host
/// installs it, under its own configuration trust rule; without one (engine
/// binary, Windows) only the environment turns a read on.
pub type Setting = fn(&Path) -> bool;

static SETTING: OnceLock<Setting> = OnceLock::new();

pub fn install(setting: Setting) {
    let _ = SETTING.set(setting);
}

/// The setting is read only when `variable` is unset.
pub fn on(variable: &str, root: &Path) -> bool {
    resolve(std::env::var_os(variable).as_deref(), || {
        SETTING
            .get()
            .is_some_and(|enabled| enabled(&super::companion::checkout(root)))
    })
}

/// An explicit value wins in both directions: only `1` is on.
fn resolve(explicit: Option<&OsStr>, setting: impl FnOnce() -> bool) -> bool {
    match explicit {
        Some(value) => value == "1",
        None => setting(),
    }
}

/// For gates the repository setting must not open.
pub fn explicitly_on(variables: &[&str]) -> bool {
    variables
        .iter()
        .all(|name| std::env::var_os(name).is_some_and(|value| value == "1"))
}

#[cfg(test)]
mod tests;
