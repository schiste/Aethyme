//! Where cargo keeps a unit, in either build directory layout.

use super::*;

/// How a profile directory stores a unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UnitLayout {
    /// Before Cargo 1.100: `.fingerprint/<package>-<hash>/`, with outputs in
    /// the shared `deps/` and `examples/` and in `build/<package>-<hash>/`.
    Shared,
    /// Since Cargo 1.100: everything in `build/<package>/<hash>/`, as
    /// `fingerprint/`, `out/` and, for a build-script run, `run/`.
    PerUnit,
}

/// One unit's directory, before its fingerprint is judged.
pub(super) struct UnitDirectory {
    pub(super) layout: UnitLayout,
    pub(super) package: String,
    pub(super) hash: String,
    /// `<package>-<hash>` or `<package>/<hash>`, as the layout names it.
    pub(super) name: String,
    pub(super) fingerprint: PathBuf,
}

/// Every unit directory of `profile`. A target built by cargos on both sides
/// of 1.100 holds both layouts, and their units supersede each other.
pub(super) fn unit_directories(profile: &Path) -> Vec<UnitDirectory> {
    let names = |directory: &Path| -> Vec<String> {
        if !is_real_directory(directory) {
            return Vec::new();
        }
        std::fs::read_dir(directory)
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut found = Vec::new();
    let shared = profile.join(".fingerprint");
    for name in names(&shared) {
        if let Some((package, hash)) = unit_name(&name) {
            found.push(UnitDirectory {
                layout: UnitLayout::Shared,
                package: package.to_string(),
                hash: hash.to_string(),
                fingerprint: shared.join(&name),
                name: name.clone(),
            });
        }
    }
    let build = profile.join("build");
    for package in names(&build) {
        for hash in names(&build.join(&package)) {
            let name = format!("{package}/{hash}");
            // The same check as a shared name's: a hash of 16 hex digits.
            if unit_name(&format!("{package}-{hash}")).is_some_and(|(_, tail)| tail == hash)
                && is_real_directory(&build.join(&name))
            {
                found.push(UnitDirectory {
                    layout: UnitLayout::PerUnit,
                    package: package.clone(),
                    fingerprint: build.join(&name).join("fingerprint"),
                    hash,
                    name,
                });
            }
        }
    }
    found.retain(|unit| is_real_directory(&unit.fingerprint));
    found
}

/// The files of a [`UnitLayout::PerUnit`] unit's `out/`, not deeper. Empty
/// for a build-script run, whose `out/` holds whatever the script wrote.
pub(super) fn unit_outputs(unit_directory: &Path) -> Vec<Output> {
    let out = unit_directory.join("out");
    if is_real_directory(&unit_directory.join("run")) || !is_real_directory(&out) {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(out) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let metadata = entry.metadata().ok().filter(std::fs::Metadata::is_file)?;
            Some(Output {
                path: entry.path(),
                bytes: metadata.len(),
            })
        })
        .collect()
}

/// When cargo last compiled a [`UnitLayout::PerUnit`] unit of `profile`: the
/// newest modification of a unit's fingerprint directory. Since 1.100 a
/// recompile moves no directory above the unit's own, so the times of the
/// profile and of `build/` say nothing. `Err` once `expired` says to stop.
pub(crate) fn last_unit_write(
    profile: &Path,
    expired: &mut impl FnMut() -> bool,
) -> Result<Option<SystemTime>, ()> {
    let _span = crate::phase_telemetry::span("cargo_target_last_unit_write");
    let mut newest = None;
    for unit in unit_directories(profile) {
        if expired() {
            return Err(());
        }
        if unit.layout == UnitLayout::PerUnit {
            let modified = std::fs::symlink_metadata(&unit.fingerprint)
                .and_then(|metadata| metadata.modified())
                .ok();
            newest = newest.max(modified);
        }
    }
    Ok(newest)
}
