//! Removing superseded units.

use super::*;

/// Move superseded units under `target` into `staging` (created on first
/// use, on the target's volume), oldest first, until at least `wanted_bytes`
/// logical bytes are staged, no candidate remains, or `deadline` passes.
pub(crate) fn prune_superseded_units(
    target: &Path,
    staging: &Path,
    wanted_bytes: u64,
    deadline: Instant,
) -> PruneOutcome {
    prune_superseded_units_in(target, staging, wanted_bytes, deadline, UnitScope::Any)
}

/// [`prune_superseded_units`] limited to the units `scope` admits.
pub(crate) fn prune_superseded_units_in(
    target: &Path,
    staging: &Path,
    wanted_bytes: u64,
    deadline: Instant,
    scope: UnitScope,
) -> PruneOutcome {
    let mut outcome = PruneOutcome::default();
    if wanted_bytes == 0 {
        return outcome;
    }
    let mut candidates = Vec::new();
    for profile in profiles(target) {
        let found = superseded_units(&profile);
        match scope {
            UnitScope::Any => candidates.extend(
                found
                    .into_iter()
                    .filter(|unit| unit.read_at <= unit.successor_built_at),
            ),
            UnitScope::Worker(rule) => {
                let local = local_packages(&profile, &found);
                for unit in found {
                    let is_local = local.contains(&unit.package);
                    if worker_prunable(rule, is_local, unit.read_at) {
                        candidates.push(unit);
                    } else if is_local {
                        outcome.in_use += 1;
                    } else {
                        outcome.not_local += 1;
                    }
                }
            }
        }
    }
    outcome.candidates = candidates.len() as u64;
    candidates.sort_by(|left, right| {
        left.built_at
            .cmp(&right.built_at)
            .then_with(|| left.directory_name.cmp(&right.directory_name))
    });
    let mut outputs_by_profile: BTreeMap<PathBuf, BTreeMap<String, Vec<Output>>> = BTreeMap::new();
    let mut staging_ready = false;
    let mut sequence = 0_u64;
    for unit in candidates {
        if outcome.bytes >= wanted_bytes {
            break;
        }
        if Instant::now() >= deadline {
            outcome.deadline_stopped = true;
            break;
        }
        if !staging_ready {
            if std::fs::create_dir(staging).is_err() || !is_real_directory(staging) {
                break;
            }
            staging_ready = true;
        }
        if unit.layout == UnitLayout::PerUnit {
            // One directory holds the whole unit, so one rename takes it.
            let directory = unit.profile.join("build").join(&unit.directory_name);
            let bytes = unit_outputs(&directory)
                .iter()
                .fold(unit.bytes, |sum, output| sum.saturating_add(output.bytes));
            sequence += 1;
            let destination = staging.join(format!("{sequence:06}-{}-{}", unit.package, unit.hash));
            if std::fs::rename(&directory, destination).is_ok() {
                outcome.units += 1;
                outcome.bytes = outcome.bytes.saturating_add(bytes);
                outcome.staged.push(format!(
                    "{}/build/{}",
                    unit.profile_name, unit.directory_name
                ));
            }
            continue;
        }
        let outputs = outputs_by_profile
            .entry(unit.profile.clone())
            .or_insert_with(|| {
                let mut found = outputs_by_hash(&unit.profile.join("deps"));
                for (hash, mut more) in outputs_by_hash(&unit.profile.join("examples")) {
                    found.entry(hash).or_default().append(&mut more);
                }
                found
            });
        let mut stage = |source: &Path| -> bool {
            sequence += 1;
            let Some(name) = source.file_name() else {
                return false;
            };
            let destination = staging.join(format!("{sequence:06}-{}", name.to_string_lossy()));
            std::fs::rename(source, destination).is_ok()
        };
        let fingerprint = unit.profile.join(".fingerprint").join(&unit.directory_name);
        if !stage(&fingerprint) {
            // Cannot prove the unit gone without its fingerprint going
            // first; leave the rest of it.
            continue;
        }
        let mut staged_bytes = unit.bytes;
        for output in outputs.remove(&unit.hash).unwrap_or_default() {
            if stage(&output.path) {
                staged_bytes = staged_bytes.saturating_add(output.bytes);
            }
        }
        let build = unit.profile.join("build").join(&unit.directory_name);
        if std::fs::symlink_metadata(&build).is_ok() {
            stage(&build);
        }
        outcome.units += 1;
        outcome.bytes = outcome.bytes.saturating_add(staged_bytes);
        outcome.staged.push(format!(
            "{}/.fingerprint/{}",
            unit.profile_name, unit.directory_name
        ));
    }
    outcome
}

/// How many of `staged` (as [`PruneOutcome::staged`] names them) exist again
/// under `target`: units cargo rebuilt with the very hash a prune removed,
/// which means the prune misjudged them as unused.
pub(crate) fn rebuilt_units(target: &Path, staged: &[String]) -> u64 {
    staged
        .iter()
        .filter(|relative| {
            let relative = Path::new(relative.as_str());
            relative
                .components()
                .all(|component| matches!(component, std::path::Component::Normal(_)))
                && is_real_directory(&target.join(relative))
        })
        .count() as u64
}
