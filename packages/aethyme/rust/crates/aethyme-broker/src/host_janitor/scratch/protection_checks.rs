//! Which paths are in use and must be kept.

use super::*;

pub(super) fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Why `scratchpad` must be kept regardless of its age, if it must.
pub fn protected(scratchpad: &Path, cwds: &Cwds, live_scratch: &[PathBuf]) -> Option<&'static str> {
    let real = canonical(scratchpad);
    if live_scratch
        .iter()
        .any(|live| live.starts_with(&real) || real.starts_with(live))
    {
        return Some("aethyme_session_scratch");
    }
    match cwds {
        Cwds::Unknown(_) => Some("process_cwds_unknown"),
        Cwds::Known(cwds) if cwds.iter().any(|cwd| cwd.starts_with(&real)) => {
            Some("process_cwd_inside")
        }
        Cwds::Known(_) => None,
    }
}
