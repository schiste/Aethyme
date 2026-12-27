//! The configured regenerable names.

use super::*;

impl AutoCleanupPolicy {
    /// Whether a configured `regenerable` glob names this directory (or
    /// link), relative to the worktree root. `*` may cross `/` here, as it
    /// always has for directory roots.
    pub(super) fn configured_regenerable_dir(&self, relative_dir: &str) -> bool {
        !self.regenerable.is_empty() && Self::glob_set(&self.regenerable).is_match(relative_dir)
    }

    /// Whether a configured `regenerable` glob names this standalone regular
    /// file by its whole path relative to the worktree root. Stricter than
    /// the directory match so a pattern written for directories does not
    /// reach files in unrelated places: `*`, `?` and `[...]` stay within one
    /// path component, and a pattern containing `**` never names a file.
    pub(super) fn configured_regenerable_file(&self, relative_file: &str) -> bool {
        !self.regenerable.is_empty() && file_glob_set(&self.regenerable).is_match(relative_file)
    }
}

/// The matcher [`AutoCleanupPolicy::configured_regenerable_file`] uses.
pub(super) fn file_glob_set(globs: &[String]) -> globset::GlobSet {
    let mut builder = globset::GlobSetBuilder::new();
    for glob in globs.iter().filter(|glob| !glob.contains("**")) {
        if let Ok(glob) = globset::GlobBuilder::new(glob)
            .literal_separator(true)
            .build()
        {
            builder.add(glob);
        }
    }
    builder
        .build()
        .unwrap_or_else(|_| globset::GlobSet::empty())
}

/// A `[cleanup] regenerable` glob is valid when it compiles and matches none
/// of [`GLOB_PROBES`], under either the directory or the file rule.
pub(super) fn validate_regenerable_glob(glob: &str) -> Result<(), String> {
    let matcher = globset::Glob::new(glob)
        .map_err(|error| format!("[cleanup] regenerable glob {glob:?}: {error}"))?
        .compile_matcher();
    if let Some(probe) = GLOB_PROBES.iter().find(|probe| matcher.is_match(probe)) {
        return Err(format!(
            "[cleanup] regenerable glob {glob:?} matches {probe:?}; it may only name regenerable output"
        ));
    }
    Ok(())
}
