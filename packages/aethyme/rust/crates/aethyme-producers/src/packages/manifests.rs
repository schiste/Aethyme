//! Which paths are package manifests, and what each package is called.

/// Classify a path as a package manifest, returning the
/// `manifest_kind` tag if accepted, or `None` if rejected.
///
/// Mirrors the engine's structure → configs predicate chain
/// (generated → cache → doc → operational config) followed by the
/// narrow 3-name basename equality that the engine's
/// `classify_config_type` ultimately tags as `"manifest"`.
///
/// The reject chain at the top is mostly defensive for the three
/// accepted basenames — `generated/Cargo.toml` could otherwise
/// sneak through. Keeping the chain identical to the configs
/// producer means policy changes only need to land in one place
/// per pass, never copy-pasted across producers.
pub(super) fn classify_manifest(path: &str) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();

    // 1. Generated — engine's `is_generated`.
    if lower.contains("generated") || lower.ends_with(".min.js") || lower.ends_with(".lock") {
        return None;
    }

    // 2. Cache — engine's first branch in `classify_file`.
    if lower.contains("__pycache__")
        || lower.contains(".pytest_cache")
        || lower.contains(".mypy_cache")
    {
        return None;
    }

    // 3. Doc — engine's second branch.
    if lower.ends_with(".md")
        || lower.ends_with(".mdx")
        || lower.ends_with(".rst")
        || lower.ends_with("readme")
    {
        return None;
    }

    // 4. Manifest kind — basename equality against the narrow
    // 3-name set. Engine's `classify_config_type` uses `ends_with`
    // for the same three names, but every path that reaches it
    // already passed `is_operational_config_path`'s basename gate,
    // so basename equality is the actual binding predicate.
    let file_name = lower.rsplit('/').next().unwrap_or(&lower);
    match file_name {
        "cargo.toml" => Some("cargo"),
        "package.json" => Some("npm"),
        "pyproject.toml" => Some("pyproject"),
        _ => None,
    }
}

/// Extract the manifest's parent directory, relative to the repo
/// root. Returns `"."` for repo-root manifests (e.g. top-level
/// `Cargo.toml`) so the [`Package::new`] non-empty-path invariant
/// is never violated.
///
/// The producer chose `"."` rather than the empty string because
/// `Package::new` rejects empty inputs; `"."` is the conventional
/// POSIX "current directory" marker and round-trips cleanly when
/// downstream consumers join it with sibling paths.
pub(super) fn parent_dir_or_root(manifest_path: &str) -> &str {
    match manifest_path.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => ".",
    }
}

/// Derive the package name from the manifest's parent directory,
/// falling back to the repo name when the manifest sits at the
/// repo root.
///
/// This is the Phase 4.7 placeholder — Phase 4.8 will parse the
/// manifest's own `name` field (cargo `[package].name`, npm
/// `"name"`, pyproject `[project].name`) and use the basename only
/// as a fallback when that field is absent or unparseable. The
/// schema's [`Package::name`] doc already promises that fallback
/// shape, so this code matches the documented behavior even while
/// the parsing layer is unwritten.
pub(super) fn package_name(dir: &str, repo: &str) -> String {
    if dir == "." {
        // Repo-root manifest: there is no parent basename, so use
        // the repo name. Without this fallback, root manifests
        // would all get name="." which is technically non-empty
        // but semantically meaningless.
        return repo.to_string();
    }
    // dir basename. `rsplit('/').next()` returns the last segment
    // (or the whole string if no `/`). Both cases yield a sensible
    // name for nested packages like `packages/foo/Cargo.toml`
    // ("foo") or top-level dirs like `frontend/package.json`
    // ("frontend").
    dir.rsplit('/').next().unwrap_or(repo).to_string()
}
