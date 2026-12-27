//! Which clean-up steps run and where their tools are.

use super::*;

/// Steps a pass runs: the routine ones only when the daily routine runs,
/// the escalation ones whenever the tier reaches theirs.
pub fn steps_for(tier: Tier, routine: bool) -> Vec<ToolStep> {
    STEPS
        .iter()
        .copied()
        .filter(|step| {
            if step.tier == Tier::Routine {
                routine
            } else {
                tier >= step.tier
            }
        })
        .collect()
}

/// Where tools are looked up: the legacy script's PATH, fixed (a LaunchAgent
/// inherits almost no environment).
pub fn search_path(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".volta/bin"),
        home.join(".cargo/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ]
}

pub fn resolve(program: &str, path: &[PathBuf]) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    path.iter().map(|dir| dir.join(program)).find(|candidate| {
        std::fs::metadata(candidate)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    })
}
