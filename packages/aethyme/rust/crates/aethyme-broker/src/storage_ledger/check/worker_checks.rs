//! Whether this binary may start the worker, and which one.

use super::*;

/// Whether an executable is a temporary copy, not the installed binary: it
/// lies under the system temporary directory (the self-update's payload
/// staging, [`update_payload`], included).
pub fn ephemeral_executable(path: &Path) -> bool {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let temp = std::env::temp_dir();
    let canonical_temp = fs::canonicalize(&temp).unwrap_or_else(|_| temp.clone());
    update_payload(path) || canonical.starts_with(&canonical_temp) || path.starts_with(&temp)
}

/// Whether the start-of-command check may run at all (it may start the
/// worker or remove data inline): never from a temporary copy of the binary
/// such as the self-update's staged payload, and never for that payload's
/// verification (`broker quick-test`), which also sets [`ENABLE_ENV`]=`0`.
pub fn start_check_allowed(args: &[String], executable: Option<&Path>) -> bool {
    if args.first().map(String::as_str) == Some("quick-test") {
        return false;
    }
    executable.is_some_and(|executable| !ephemeral_executable(executable))
}

/// Where an installed `aethyme` usually is, in order.
pub fn install_locations(home: Option<&Path>) -> Vec<PathBuf> {
    let mut locations = Vec::new();
    if let Some(home) = home {
        locations.push(home.join(".local/bin/aethyme"));
        locations.push(home.join(".cargo/bin/aethyme"));
    }
    locations.push(PathBuf::from("/opt/homebrew/bin/aethyme"));
    locations.push(PathBuf::from("/usr/local/bin/aethyme"));
    locations
}

/// The binary the worker is started from: this executable when it is a
/// real install; otherwise the first known install location that is the
/// same file or reports exactly this build (`same_build`); `None` when none
/// qualifies (never the first `aethyme` on PATH, never a temporary copy).
pub fn worker_executable(
    current: &Path,
    candidates: &[PathBuf],
    same_build: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let named = current.file_name().and_then(|name| name.to_str()) == Some("aethyme");
    if named && !ephemeral_executable(current) {
        return Some(current.to_path_buf());
    }
    let current_canonical = fs::canonicalize(current).ok();
    candidates
        .iter()
        .filter(|candidate| candidate.is_file() && !ephemeral_executable(candidate))
        .find(|candidate| {
            fs::canonicalize(candidate)
                .ok()
                .is_some_and(|canonical| Some(&canonical) == current_canonical.as_ref())
                || same_build(candidate)
        })
        .cloned()
}
