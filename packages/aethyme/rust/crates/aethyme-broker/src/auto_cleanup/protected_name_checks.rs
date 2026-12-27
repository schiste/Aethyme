//! Which ignored names are protected and which are build output.

use super::*;

/// Whether any component of `relative` is a protected name
/// ([`protected_cache_entry`]). Judged by name only; nothing is opened.
pub(super) fn protected_ignored_path(relative: &str) -> bool {
    relative
        .trim_end_matches('/')
        .split('/')
        .any(protected_cache_entry)
}

/// Why a protected standalone ignored entry stays even though a configured
/// `regenerable` glob names it.
pub(super) const PROTECTED_NAME_REASON: &str =
    "has a protected name, which [cleanup] regenerable never releases";

/// The `.aethyme/config.toml` line that would release exactly this
/// standalone ignored file, or why no line can.
pub(crate) fn regenerable_file_config_line(relative_file: &str) -> Result<String, String> {
    if protected_ignored_path(relative_file) {
        return Err(
            "protected name: [cleanup] regenerable never releases it; review and delete it, or keep the checkout"
                .into(),
        );
    }
    const UNNAMEABLE: &str = "this path cannot be named by a [cleanup] regenerable pattern (it contains a backslash or a control character); review and delete it, or keep the checkout";
    // `globset::escape` leaves `\` as an escape and control characters make
    // the line unreadable, so neither can be named exactly.
    if relative_file
        .chars()
        .any(|character| character == '\\' || character.is_control())
    {
        return Err(UNNAMEABLE.into());
    }
    let glob = globset::escape(relative_file);
    if globset::Glob::new(&glob).is_err()
        || !file_glob_set(std::slice::from_ref(&glob)).is_match(relative_file)
    {
        return Err(UNNAMEABLE.into());
    }
    validate_regenerable_glob(&glob).map_err(|_| {
        "[cleanup] regenerable refuses a pattern naming it, since that pattern matches a secret or ordinary root-file name; review and delete it, or keep the checkout".to_string()
    })?;
    Ok(format!("[cleanup] regenerable = [{}]", toml_string(&glob)))
}

/// Whether `relative_dir` (no trailing slash) is a recognised build-output
/// directory of `worktree`, by [`BUILT_IN_REGENERABLE`]'s evidence rules or a
/// configured glob. `Some(true)` marks a Cargo target directory, where the
/// compiler's own `.aethyme`-named fingerprints are not Aethyme state.
pub(super) fn regenerable_dir(
    worktree: &Path,
    relative_dir: &str,
    policy: &AutoCleanupPolicy,
) -> Option<bool> {
    let path = worktree.join(relative_dir);
    let name = Path::new(relative_dir).file_name()?.to_str()?;
    let parent = path.parent()?;
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if !metadata.is_dir() && !metadata.file_type().is_symlink() {
        return None;
    }
    // Never probe an artifact-root symlink's target for a witness. Known
    // dependency/cache links themselves are disposable; their targets are not.
    if metadata.file_type().is_symlink() {
        return match name {
            "node_modules" | ".pnpm-store" | ".venv" | "__pycache__" | ".pytest_cache"
            | ".mypy_cache" | ".ruff_cache" => Some(false),
            _ if policy.configured_regenerable_dir(relative_dir) => Some(false),
            _ => None,
        };
    }
    let recognised = match name {
        "node_modules" | "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" => {
            Some(false)
        }
        ".hypothesis" if hypothesis_database(&path) => Some(false),
        "playwright-report" if playwright_html_report(&path) => Some(false),
        "test-results" if playwright_output_directory(&path) => Some(false),
        "target" if parent.join("Cargo.toml").is_file() || path.join("CACHEDIR.TAG").is_file() => {
            Some(true)
        }
        ".venv" if path.join("pyvenv.cfg").is_file() => Some(false),
        "build" | "dist"
            if BUILD_MANIFESTS
                .iter()
                .any(|manifest| parent.join(manifest).is_file()) =>
        {
            Some(false)
        }
        // Share the artifact-sweep catalog rather than silently leaving a
        // recognized package-manager store behind in whole-checkout cleanup.
        // The recursive safety scan still runs after this classification.
        _ => crate::artifact_catalog::unattended_witness(name, &[])
            .filter(|witness| witness.confirms(&path))
            .map(|_| false),
    };
    recognised
        .or_else(|| tagged_cache_without_protected_entries(&path).then_some(false))
        .or_else(|| {
            policy
                .configured_regenerable_dir(relative_dir)
                .then_some(false)
        })
}
