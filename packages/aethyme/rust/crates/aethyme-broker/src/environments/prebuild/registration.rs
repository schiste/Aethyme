//! Registering prebuilds after a fetch.

use super::PrebuildState;
use crate::environments::spec::EnvironmentsFile;
use std::path::Path;

/// After a fetch or merge moved the default branch (#1366): when the
/// default branch declares `[[prebuild]]`, record its prebuilds so the
/// supervisor looks at this repository, and start the supervisor if none
/// runs. Never fails the caller; `AETHYME_PREBUILD_NUDGE=0` turns it off.
pub fn nudge_after_fetch(main_root: &Path) {
    if !crate::background_config::enabled("AETHYME_PREBUILD_NUDGE") {
        return;
    }
    let Ok(Some(file)) = super::super::shared::declared_file(main_root) else {
        return;
    };
    if file.prebuild.is_empty() {
        return;
    }
    let Some(root) = super::super::logs::environments_directory() else {
        return;
    };
    if let Err(error) = register_prebuilds(main_root, &file) {
        eprintln!("warning: prebuild: could not record this repository's prebuilds: {error}");
        return;
    }
    let started = std::env::current_exe()
        .and_then(|exe| super::super::supervisor::ensure_running(&root, &exe));
    if let Err(error) = started {
        eprintln!("warning: prebuild: the environment supervisor did not start: {error}");
    }
}

/// Give every declared prebuild a state row (status `new` when it has none),
/// so the supervisor looks at the repository and stays up until it has.
fn register_prebuilds(main_root: &Path, file: &EnvironmentsFile) -> Result<(), String> {
    let repo = crate::GitRepo::discover(main_root).map_err(|e| e.to_string())?;
    let repository = crate::gates::git_origin_fingerprint(&repo);
    let mut store =
        super::super::store::EnvironmentStore::open_default().map_err(|e| e.to_string())?;
    let known: std::collections::BTreeSet<String> = store
        .prebuild_states()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|(repo, ..)| *repo == repository)
        .map(|(_, name, ..)| name)
        .collect();
    let fresh = serde_json::to_string(&PrebuildState::default()).map_err(|e| e.to_string())?;
    for spec in file
        .prebuild
        .iter()
        .filter(|spec| !known.contains(&spec.name))
    {
        store
            .set_prebuild_state(
                &repository,
                &spec.name,
                &main_root.to_string_lossy(),
                &fresh,
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
