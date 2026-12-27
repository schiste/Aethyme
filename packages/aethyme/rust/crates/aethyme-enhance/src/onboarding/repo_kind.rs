//! The repository's kind and how to navigate it.

use super::*;

pub(in crate::onboarding) fn infer_repo_kind(
    repo_path: &Path,
    manifests: &[String],
    areas: &[Value],
) -> &'static str {
    let area_paths: HashSet<String> = areas
        .iter()
        .filter_map(|a| a.get("path").map(Value::py_str))
        .collect();
    if has_manifest(manifests, "pnpm-workspace.yaml")
        || area_paths.contains("packages")
        || area_paths.contains("apps")
    {
        return "monorepo";
    }
    if has_manifest(manifests, "Cargo.toml")
        && repo_path.join("src/lib.rs").exists()
        && !repo_path.join("src/main.rs").exists()
    {
        return "library";
    }
    if has_manifest(manifests, "composer.json") || area_paths.contains("public") {
        return "application";
    }
    if has_manifest(manifests, "go.mod") || area_paths.contains("cmd") {
        return "service";
    }
    if has_manifest(manifests, "pyproject.toml") && area_paths.contains("src") {
        return "library_or_service";
    }
    "repository"
}

pub(in crate::onboarding) fn navigation_recipes() -> Value {
    Value::Array(vec![
        obj(vec![
            (
                "purpose",
                Value::str("Broad repository orientation for a user request"),
            ),
            (
                "command",
                Value::str(
                    "aethyme explore --repo \"$PWD\" --request \"<task>\" --format answer-json",
                ),
            ),
        ]),
        obj(vec![
            ("purpose", Value::str("Quick deterministic repo summary")),
            (
                "command",
                Value::str("aethyme repo inspect \"$PWD\" --mode brief --json-output".to_string()),
            ),
        ]),
        obj(vec![
            ("purpose", Value::str("Trace likely impact before editing")),
            (
                "command",
                Value::str(
                    "aethyme graph callers \"$PWD\" \"<symbol-or-file>\" --json-output".to_string(),
                ),
            ),
        ]),
    ])
}

pub(in crate::onboarding) fn guess_primary_script(scripts: &Value) -> Option<&'static str> {
    ["dev", "start", "serve", "storybook"]
        .into_iter()
        .find(|candidate| scripts.get(candidate).is_some())
}
