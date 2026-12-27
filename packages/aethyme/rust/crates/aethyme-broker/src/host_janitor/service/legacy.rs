//! Finding the earlier service.

use super::*;

/// The shell-script janitor this service replaces, when it is still there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LegacyService {
    pub label: &'static str,
    pub unit_path: PathBuf,
    pub unit_present: bool,
    pub scheduler_state: &'static str,
    pub advice: String,
    pub next_action: String,
}

/// Detect the legacy LaunchAgent in `home` (`state` answers launchd).
pub fn legacy_service_in(
    home: &Path,
    uid: u32,
    state: impl FnOnce(u32, &str) -> LabelState,
) -> Option<LegacyService> {
    let unit_path = home
        .join(UNIT_DIRECTORY)
        .join(format!("{LEGACY_LABEL}.plist"));
    let unit_present = std::fs::symlink_metadata(&unit_path).is_ok();
    let loaded = state(uid, LEGACY_LABEL);
    if !unit_present && loaded != LabelState::Loaded {
        return None;
    }
    Some(LegacyService {
        label: LEGACY_LABEL,
        unit_present,
        scheduler_state: state_name(loaded),
        advice: format!(
            "the legacy disk-janitor LaunchAgent ({LEGACY_LABEL}) is still installed; it does \
             the same work every 30 minutes without the cheap tick, and unlinks old files inside \
             extracted Cargo crates (leaving crates Cargo will not re-extract). Remove it once \
             this service is active."
        ),
        next_action: format!(
            "launchctl bootout gui/{uid}/{LEGACY_LABEL}; rm {}",
            unit_path.display()
        ),
        unit_path,
    })
}

pub fn legacy_service() -> Option<LegacyService> {
    let home = home().ok()?;
    legacy_service_in(&home, uid(), label_state)
}
