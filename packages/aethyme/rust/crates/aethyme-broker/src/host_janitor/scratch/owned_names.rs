//! Recognizing Aethyme's own scratch folders.

use super::*;

/// Whether a directory name inside the agent temp root is Aethyme's: the
/// command-temp alias container `ae<uid>`, the session scratch container and
/// its marker, or the janitor's own aside entries.
pub fn aethyme_owned_name(name: &str) -> bool {
    name.starts_with(".aethyme-")
        || name == crate::session_scratch::SCRATCH_CONTAINER
        || name == crate::session_scratch::SCRATCH_MARKER
        || name
            .strip_prefix("ae")
            .is_some_and(|uid| !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit()))
}

/// Live Aethyme scratch directories this process can name: the session
/// scratch and command temp directories in its environment.
pub fn live_aethyme_scratch() -> Vec<PathBuf> {
    [
        crate::session_scratch::SESSION_SCRATCH_ENV,
        crate::command_temp::COMMAND_TEMP_ENV,
    ]
    .iter()
    .filter_map(std::env::var_os)
    .filter(|value| !value.is_empty())
    .map(PathBuf::from)
    .map(|path| std::fs::canonicalize(&path).unwrap_or(path))
    .collect()
}

pub(super) fn aethyme_marker(name: &str) -> Option<String> {
    aethyme_owned_name(name).then(|| format!("aethyme_owned ({name})"))
}
