//! The environment commands `broker advanced trust` asks a person to approve.

use std::path::Path;

use sha2::{Digest, Sha256};

use super::super::{BrokerOpError, GatePolicy, PolicySource, read_record, record_path};
use super::approval::record_file;
use super::{Unit, policy};
use crate::environments::compile::{CompiledComponent, compile_component};
use crate::environments::spec::EnvironmentsFile;
use crate::git::GitRepo;

/// Every environments file that may be used for this repository, plus the
/// commands recorded for its live environments (what a wake or restart runs).
/// Empty unless approval is required.
pub(in super::super) fn sources(
    main_root: &Path,
    checkout_root: &Path,
) -> Result<Vec<PolicySource>, BrokerOpError> {
    let repo = GitRepo::discover(checkout_root)?;
    match policy::required(&repo, main_root, checkout_root) {
        Ok(Some(_)) => {}
        Ok(None) => return Ok(Vec::new()),
        Err(detail) => {
            eprintln!("warning: environment commands cannot be listed: {detail}");
            return Ok(Vec::new());
        }
    }
    let path = record_file(record_path(main_root)?, main_root, &repo)?;
    let approved = read_record(&path)?
        .map(|record| record.environment_commands)
        .unwrap_or_default();
    let mut listed: Vec<Unit> = Vec::new();
    let mut sources = Vec::new();
    for (label, components) in candidates(main_root, checkout_root) {
        let mut units = Vec::new();
        let mut commands = Vec::new();
        for (unit, shown) in components.iter().filter_map(Unit::of) {
            if !listed.contains(&unit) {
                listed.push(unit.clone());
                units.push(unit);
                commands.extend(shown);
            }
        }
        if units.is_empty() {
            continue;
        }
        let bytes = serde_json::to_vec(&units).expect("units are plain JSON");
        sources.push(PolicySource {
            source: label,
            trusted: units.iter().all(|unit| approved.contains(unit)),
            policy: GatePolicy {
                policy_sha256: format!("{:x}", Sha256::digest(bytes)),
                commands,
            },
            units,
        });
    }
    Ok(sources)
}

/// Components by where they come from. A file that does not parse is skipped
/// with a warning: nothing can be started from it either.
fn candidates(
    main_root: &Path,
    checkout_root: &Path,
) -> Vec<(&'static str, Vec<CompiledComponent>)> {
    let warn = |what: &str, error: String| eprintln!("warning: {what}: {error}");
    let mut found = Vec::new();
    match crate::environments::load_repository_file(checkout_root) {
        Ok(Some(loaded)) => match loaded.value {
            Ok(file) => found.push(("environments:checkout", components(&file))),
            Err(diagnostic) => warn("the checkout's environments file", diagnostic.render()),
        },
        Ok(None) => {}
        Err(error) => warn("the checkout's environments file", error.to_string()),
    }
    match crate::environments::shared::declared_file(main_root) {
        Ok(Some(file)) => {
            found.push(("environments:default_branch", components(&file)));
            let shared = file.shared.iter().map(|spec| &spec.reference);
            let prebuild = file.prebuild.iter().map(|spec| &spec.reference);
            for reference in shared.chain(prebuild) {
                match crate::environments::shared::file_at_ref(main_root, reference) {
                    Ok(Some(file)) => found.push(("environments:ref", components(&file))),
                    Ok(None) => {}
                    Err(error) => warn(reference, error),
                }
            }
        }
        Ok(None) => {}
        Err(error) => warn("the default branch's environments file", error),
    }
    match crate::environments::store::EnvironmentStore::open_default_read_only()
        .and_then(|store| store.map(|store| store.list(None)).transpose())
    {
        Ok(records) => found.push((
            "environments:recorded",
            records
                .unwrap_or_default()
                .into_iter()
                .filter(|record| record.phase.retains_worktree())
                .filter(|record| record.main_root.as_deref().map(Path::new) == Some(main_root))
                .flat_map(|record| record.snapshot.components)
                .collect(),
        )),
        Err(error) => warn("recorded environments", error.to_string()),
    }
    found
}

/// Every component of every profile of one file.
fn components(file: &EnvironmentsFile) -> Vec<CompiledComponent> {
    file.profiles
        .iter()
        .flat_map(|profile| &profile.components)
        .map(|component| compile_component(file, component))
        .collect()
}
