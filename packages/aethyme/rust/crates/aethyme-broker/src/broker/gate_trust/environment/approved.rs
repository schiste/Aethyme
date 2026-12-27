//! Environment entries in the gate trust record.

use std::path::Path;

use super::super::{
    BrokerOpError, PolicySource, RECORD_SCHEMA_VERSION, read_record, record_path, record_trust,
    write_record,
};
use super::Unit;
use super::approval::record_file;
#[cfg(test)]
use crate::environments::compile::CompiledComponent;
use crate::git::GitRepo;

/// Oldest entries are dropped past this; the bound only keeps the file small.
const MAX_APPROVED_UNITS: usize = 1024;

/// What to record: only what the person was shown. `None` when a gate or
/// prepare policy to be recorded is not the one displayed.
pub(in super::super) fn as_shown(
    current: Vec<PolicySource>,
    shown: &[PolicySource],
) -> Option<Vec<PolicySource>> {
    let displayed = |entry: &PolicySource| {
        shown.iter().any(|seen| {
            seen.source == entry.source && seen.policy.policy_sha256 == entry.policy.policy_sha256
        })
    };
    let mut sources: Vec<PolicySource> = current
        .into_iter()
        .filter(|entry| entry.units.is_empty())
        .collect();
    if sources
        .iter()
        .any(|entry| !entry.trusted && !displayed(entry))
    {
        return None;
    }
    sources.extend(shown.iter().filter(|s| !s.units.is_empty()).cloned());
    Some(sources)
}

/// Record every source not yet trusted: gate and prepare policies by digest,
/// environment sources by the components they list.
pub(in super::super) fn record_pending(
    main_root: &Path,
    checkout: &Path,
    sources: &[PolicySource],
    source: &str,
) -> Result<(), BrokerOpError> {
    let (environment, gates): (Vec<_>, Vec<_>) = sources
        .iter()
        .filter(|entry| !entry.trusted)
        .partition(|entry| !entry.units.is_empty());
    if !gates.is_empty() {
        let digests = gates
            .iter()
            .map(|entry| entry.policy.policy_sha256.as_str())
            .collect::<Vec<_>>();
        record_trust(main_root, &digests, source)?;
    }
    if !environment.is_empty() {
        let units = environment
            .iter()
            .flat_map(|entry| entry.units.iter().cloned())
            .collect::<Vec<_>>();
        let repo = GitRepo::discover(checkout)?;
        let path = record_file(record_path(main_root)?, main_root, &repo)?;
        add(&path, main_root, &units)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;

/// Record `units` as approved in the record at `path`.
fn add(path: &Path, main_root: &Path, units: &[Unit]) -> Result<(), BrokerOpError> {
    let mut record = read_record(path)?.unwrap_or_default();
    record.schema_version = RECORD_SCHEMA_VERSION;
    record.repository = main_root.to_string_lossy().into_owned();
    for unit in units {
        record.environment_commands.retain(|entry| entry != unit);
        record.environment_commands.push(unit.clone());
    }
    let excess = record
        .environment_commands
        .len()
        .saturating_sub(MAX_APPROVED_UNITS);
    record.environment_commands.drain(..excess);
    write_record(path, &record)
}

/// Approve components under a test's own host state directory.
#[cfg(test)]
pub(crate) fn approve_for_host_state(
    host_state_dir: &Path,
    checkout: &Path,
    components: &[CompiledComponent],
) {
    let repo = GitRepo::discover(checkout).unwrap();
    let main_root = repo.main_root().unwrap();
    let base = super::super::record_path_for_host_state(&main_root, host_state_dir).unwrap();
    let path = record_file(base, &main_root, &repo).unwrap();
    let units: Vec<Unit> = components
        .iter()
        .filter_map(|component| Unit::of(component).map(|(unit, _)| unit))
        .collect();
    add(&path, &main_root, &units).unwrap();
}
