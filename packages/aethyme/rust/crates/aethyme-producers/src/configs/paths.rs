//! Which paths are operational configuration, and in which format.

use aethyme_graph_schema::NonCodeFormat;

/// Classify a path as a non-code file, returning the parsing
/// format if accepted, or `None` if rejected.
///
/// Mirrors the engine's `passes/structure.rs` precedence:
/// generated → cache → doc → operational config → (else, not a
/// config). The format mapping picks the *parser class* the
/// caller should reach for; see the module-level format-mapping
/// table for the full policy.
pub(super) fn classify_non_code(path: &str) -> Option<NonCodeFormat> {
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

    // 3. Doc — engine's second branch. Markdown is owned by the
    // future docs producer (commit 4.7.5), not this one.
    if lower.ends_with(".md")
        || lower.ends_with(".mdx")
        || lower.ends_with(".rst")
        || lower.ends_with("readme")
    {
        return None;
    }

    // 4. Operational config — engine's third branch.
    if !is_operational_config_path(&lower) {
        return None;
    }

    Some(format_for_config_path(&lower))
}

/// Shared predicate for operational configuration. Both the producer and
/// the repository map pass a lowercased repository-relative path.
pub fn is_operational_config_path(lower_path: &str) -> bool {
    let file_name = lower_path.rsplit('/').next().unwrap_or(lower_path);

    if matches!(
        file_name,
        "cargo.toml"
            | "package.json"
            | "pyproject.toml"
            | "project.godot"
            | "dockerfile"
            | "docker-compose.yml"
            | "docker-compose.yaml"
            | "tsconfig.json"
            | "jsconfig.json"
            | "turbo.json"
            | "biome.json"
            | "deno.json"
            | "deno.jsonc"
            | "pnpm-workspace.yaml"
            | "pnpm-workspace.yml"
    ) {
        return true;
    }

    if file_name.starts_with(".env")
        || file_name.starts_with(".gitignore")
        || file_name.starts_with(".dockerignore")
        || file_name.starts_with(".npmrc")
        || file_name.starts_with(".yarnrc")
        || file_name.starts_with(".prettierrc")
        || file_name.starts_with(".eslintrc")
        || file_name.starts_with(".stylelintrc")
        || file_name.starts_with(".editorconfig")
    {
        return true;
    }

    if lower_path.starts_with(".github/workflows/")
        || lower_path.contains("/.github/workflows/")
        || lower_path.starts_with("config/")
        || lower_path.contains("/config/")
        || lower_path.starts_with("configs/")
        || lower_path.contains("/configs/")
        || lower_path.starts_with("deploy/")
        || lower_path.contains("/deploy/")
        || lower_path.starts_with("deployment/")
        || lower_path.contains("/deployment/")
        || lower_path.starts_with("infra/")
        || lower_path.contains("/infra/")
        || lower_path.starts_with("k8s/")
        || lower_path.contains("/k8s/")
        || lower_path.starts_with("helm/")
        || lower_path.contains("/helm/")
    {
        return lower_path.ends_with(".yaml")
            || lower_path.ends_with(".yml")
            || lower_path.ends_with(".toml")
            || lower_path.ends_with(".json");
    }

    lower_path.ends_with(".env")
}

/// Map an already-accepted config path to its parser class.
///
/// Caller MUST have already passed the path through
/// `is_operational_config_path` — this helper does not re-validate.
/// Extension checks are ordered most-specific to least so
/// `docker-compose.yml` (matched by allow-list) still routes to
/// `Yaml`, while bare `Dockerfile` (no extension) falls to
/// `Plain`.
fn format_for_config_path(lower_path: &str) -> NonCodeFormat {
    let file_name = lower_path.rsplit('/').next().unwrap_or(lower_path);

    // Godot's project file gets its own discriminant — it's an
    // INI-shaped format that neither Toml nor Plain models well,
    // and downstream consumers may special-case it.
    if file_name == "project.godot" {
        return NonCodeFormat::Other("godot".into());
    }

    if lower_path.ends_with(".toml") {
        return NonCodeFormat::Toml;
    }
    if lower_path.ends_with(".yaml") || lower_path.ends_with(".yml") {
        return NonCodeFormat::Yaml;
    }
    if lower_path.ends_with(".json") || lower_path.ends_with(".jsonc") {
        return NonCodeFormat::Json;
    }

    // Dockerfile, docker-compose without an extension wouldn't hit
    // here (allow-list lowercases match exactly), dotfiles like
    // `.env`/`.gitignore`/`.prettierrc`, and bare `.env` at repo
    // root all land in Plain. The schema's Plain variant is the
    // catch-all for "we know it's a config, we don't know a
    // structured parser for it."
    NonCodeFormat::Plain
}
