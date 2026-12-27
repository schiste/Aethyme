//! Running a repository's prebuilds.

use super::{OutcomeReporter, PrebuildReport, load_states, run_one};
use crate::environments::lifecycle::Lifecycle;
use crate::environments::spec::HostEnvironmentsFile;
use std::path::Path;

/// Look at every prebuild the default branch declares for `main_root` and do
/// what each needs. `force` (`env prebuild --run`) builds a missing template
/// now, ignoring the gate and an earlier failure; `only` limits it to one.
pub fn run_for_repository(
    lifecycle: &mut Lifecycle,
    main_root: &Path,
    host: &HostEnvironmentsFile,
    force: bool,
    only: Option<&str>,
    reporter: &mut dyn OutcomeReporter,
) -> Result<Vec<PrebuildReport>, String> {
    let Some(file) = super::super::shared::declared_file(main_root)? else {
        return Ok(Vec::new());
    };
    if file.prebuild.is_empty() {
        return Ok(Vec::new());
    }
    let repo = crate::GitRepo::discover(main_root).map_err(|e| e.to_string())?;
    let repository = crate::gates::git_origin_fingerprint(&repo);
    let mut states = load_states(lifecycle, &repository);
    let mut reports = Vec::new();
    for spec in file
        .prebuild
        .iter()
        .filter(|s| only.is_none_or(|n| n == s.name))
    {
        let mut state = states.remove(&spec.name).unwrap_or_default();
        let report = run_one(
            lifecycle,
            main_root,
            &repository,
            host,
            spec,
            &mut state,
            force,
            reporter,
        )
        .unwrap_or_else(|error| PrebuildReport {
            name: spec.name.clone(),
            reference: spec.reference.clone(),
            result: "error",
            detail: Some(error),
            commit: None,
            digest: None,
            run: None,
            pruned: Vec::new(),
            outcome: None,
        });
        let encoded = serde_json::to_string(&state).map_err(|e| e.to_string())?;
        lifecycle
            .store
            .set_prebuild_state(
                &repository,
                &spec.name,
                &main_root.to_string_lossy(),
                &encoded,
            )
            .map_err(|e| e.to_string())?;
        reports.push(report);
    }
    if let Some(only) = only
        && reports.is_empty()
    {
        return Err(format!(
            "the default branch declares no [[prebuild]] named {only:?}"
        ));
    }
    Ok(reports)
}
