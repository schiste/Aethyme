//! Profile ranks and the components that rules enable.

use crate::environments::compile::CompiledEnvironment;
use crate::environments::spec::EnvironmentsFile;
use crate::environments::validate::effective_rank;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::collections::BTreeSet;

pub(super) fn rank_of(file: &EnvironmentsFile, profile: &str) -> Option<u32> {
    file.profiles
        .iter()
        .enumerate()
        .find(|(_, p)| p.name == profile)
        .map(|(index, p)| effective_rank(index, p))
}

pub fn profile_rank(file: &EnvironmentsFile, profile: &str) -> Option<u32> {
    rank_of(file, profile)
}

pub(super) fn rule_set(patterns: &[String]) -> Result<GlobSet, String> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(
            GlobBuilder::new(pattern)
                .literal_separator(true)
                .build()
                .map_err(|error| format!("{pattern:?}: {error}"))?,
        );
    }
    builder.build().map_err(|error| error.to_string())
}

/// The minimum profile for `paths` under `file`'s rules.
/// Optional components of `snapshot` that `paths` enable through their
/// `enabled_by` globs (E20).
pub fn enabled_components(
    snapshot: &CompiledEnvironment,
    paths: &[String],
) -> Result<BTreeSet<String>, String> {
    let mut enabled = BTreeSet::new();
    for component in snapshot
        .components
        .iter()
        .filter(|c| c.optional && !c.enabled_by.is_empty())
    {
        let set = rule_set(&component.enabled_by)?;
        if paths.iter().any(|path| set.is_match(path.as_str())) {
            enabled.insert(component.name.clone());
        }
    }
    Ok(enabled)
}
