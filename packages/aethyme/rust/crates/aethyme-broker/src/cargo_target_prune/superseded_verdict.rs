//! Which units are superseded.

use super::*;

/// Every unit of this profile that a newer generation superseded, with when
/// that generation was built (the caller judges whether it is still used).
pub(super) fn superseded_units(profile: &Path) -> Vec<Unit> {
    let Ok(entries) = std::fs::read_dir(profile.join(".fingerprint")) else {
        return Vec::new();
    };
    let profile_name = profile
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut generations: BTreeMap<(String, Vec<String>), Vec<Unit>> = BTreeMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((package, hash)) = unit_name(&name) else {
            continue;
        };
        let path = entry.path();
        if !is_real_directory(&path) {
            continue;
        }
        let Some(facts) = fingerprint_facts(&path) else {
            continue;
        };
        generations
            .entry((package.to_string(), facts.kinds))
            .or_default()
            .push(Unit {
                profile: profile.to_path_buf(),
                package: package.to_string(),
                profile_name: profile_name.clone(),
                directory_name: name.clone(),
                hash: hash.to_string(),
                built_at: facts.built_at,
                read_at: facts.read_at,
                successor_built_at: facts.built_at,
                bytes: facts.bytes,
            });
    }
    let mut superseded = Vec::new();
    for (_, mut units) in generations {
        if units.len() < 2 {
            continue;
        }
        units.sort_by_key(|unit| unit.built_at);
        let newest_built_at = units.last().map(|unit| unit.built_at);
        let Some(newest_built_at) = newest_built_at else {
            continue;
        };
        units.pop();
        superseded.extend(
            units
                .into_iter()
                .filter(|unit| unit.built_at < newest_built_at)
                .map(|mut unit| {
                    unit.successor_built_at = newest_built_at;
                    unit
                }),
        );
    }
    superseded
}

struct FingerprintFacts {
    /// The unit kinds: its hash files.
    pub(super) kinds: Vec<String>,
    /// Newest file modification: when the unit was last built.
    pub(super) built_at: SystemTime,
    /// Newest file access: when a build last considered the unit.
    pub(super) read_at: SystemTime,
    pub(super) bytes: u64,
}

/// Facts of one fingerprint directory. `None` when it holds no recognisable
/// hash file or a file cannot be inspected: such a unit is never a candidate.
fn fingerprint_facts(directory: &Path) -> Option<FingerprintFacts> {
    let mut facts = FingerprintFacts {
        kinds: Vec::new(),
        built_at: SystemTime::UNIX_EPOCH,
        read_at: SystemTime::UNIX_EPOCH,
        bytes: 0,
    };
    for entry in std::fs::read_dir(directory).ok()? {
        let entry = entry.ok()?;
        let metadata = std::fs::symlink_metadata(entry.path()).ok()?;
        if !metadata.is_file() {
            return None;
        }
        let modified = metadata.modified().ok()?;
        let accessed = metadata.accessed().ok()?;
        facts.built_at = facts.built_at.max(modified);
        facts.read_at = facts.read_at.max(accessed).max(modified);
        facts.bytes = facts.bytes.saturating_add(metadata.len());
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.ends_with(".json")
            || name.starts_with("dep-")
            || name.starts_with("output-")
            || name == "invoked.timestamp")
        {
            facts.kinds.push(name);
        }
    }
    if facts.kinds.is_empty() {
        return None;
    }
    facts.kinds.sort();
    Some(facts)
}
