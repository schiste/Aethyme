//! What a command does at its start to kick the worker.

use super::*;

/// The variable that turns the ledger on (`1`) or off (`0`); by default it
/// is on except for a host state directory under the system temporary
/// directory (test fixtures and scratch runs).
pub const ENABLE_ENV: &str = "AETHYME_STORAGE_LEDGER";

/// Whether this host state directory gets the start-of-command check,
/// worker starts and root registration.
pub fn enabled(host_state: &Path) -> bool {
    match std::env::var(ENABLE_ENV).as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => !crate::host_state::path_is_ephemeral(host_state),
    }
}

/// The check every broker command runs first. `None` to continue; an exit
/// code after a refusal.
pub fn command_start(args: &[String]) -> Option<u8> {
    let host_state = crate::host_state::default_host_state_dir()?;
    if !host_state.is_dir() || !enabled(&host_state) {
        return None;
    }
    let executable = std::env::current_exe().ok();
    if !start_check_allowed(args, executable.as_deref()) {
        return None;
    }
    let cwd = std::env::current_dir().ok();
    let decision = decide(
        &host_state,
        &writes_to(args),
        cwd.as_deref(),
        &mut |path| crate::disk_headroom::available_bytes(path),
        &mut || crate::warn_unrecorded("start the storage worker", spawn_worker()),
    );
    let refusal = decision.refuse?;
    eprintln!("Error: {refusal}");
    Some(crate::exit_status::ENVIRONMENT)
}

/// Whether `path` is where `update apply` stages a payload:
/// `<temp>/<.tmpXXXX>/payload/aethyme`.
pub fn update_payload(path: &Path) -> bool {
    let temp = std::env::temp_dir();
    let canonical_temp = fs::canonicalize(&temp).unwrap_or_else(|_| temp.clone());
    let staging = path.parent();
    let tempdir = staging.and_then(Path::parent);
    let named = staging
        .and_then(Path::file_name)
        .is_some_and(|name| name == crate::update::PAYLOAD_DIRECTORY)
        && tempdir
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(".tmp"));
    named
        && tempdir.and_then(Path::parent).is_some_and(|parent| {
            parent == temp
                || parent == canonical_temp
                || fs::canonicalize(parent).is_ok_and(|parent| parent == canonical_temp)
        })
}
