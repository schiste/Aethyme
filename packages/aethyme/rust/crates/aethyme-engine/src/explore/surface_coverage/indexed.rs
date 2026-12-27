//! Modification times of the store and its fragments.

use super::*;

pub(in crate::explore) fn indexed_languages_from_graph_paths(paths: &[String]) -> Vec<String> {
    let mut languages = std::collections::BTreeSet::new();
    for path in paths {
        let logical = surface_logical_path(path);
        let extension = Path::new(&logical)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("");
        if let Some(language) = language_for_extension(extension) {
            languages.insert(language);
        }
    }
    languages.into_iter().map(str::to_string).collect()
}

pub(in crate::explore) fn language_for_extension(extension: &str) -> Option<&'static str> {
    match extension {
        "cs" => Some("csharp"),
        "go" => Some("go"),
        "java" => Some("java"),
        "js" | "jsx" | "mjs" => Some("javascript"),
        "php" => Some("php"),
        "py" => Some("python"),
        "rb" => Some("ruby"),
        "rs" => Some("rust"),
        "swift" => Some("swift"),
        "ts" | "tsx" => Some("typescript"),
        _ => None,
    }
}

pub(in crate::explore) fn indexed_frameworks_from_graph_paths(
    paths: &[String],
    semantic_hits: &[SurfaceSemanticHit],
) -> Vec<String> {
    let mut match_text = paths
        .iter()
        .map(|path| surface_path_match_text(path))
        .collect::<Vec<_>>()
        .join("\n");
    for hit in semantic_hits {
        match_text.push('\n');
        match_text.push_str(&surface_path_match_text(&hit.path));
        match_text.push('\n');
        match_text.push_str(&hit.terms.join("\n"));
    }

    let mut frameworks = std::collections::BTreeSet::new();
    if contains_any_text(
        &match_text,
        &["manage.py", "settings.py", "urls.py", "django"],
    ) {
        frameworks.insert("django");
    }
    if contains_any_text(
        &match_text,
        &[
            "rest_framework",
            "viewset",
            "serializers.py",
            "api_views.py",
        ],
    ) {
        frameworks.insert("django-rest-framework");
    }
    if contains_any_text(&match_text, &["fastapi", "apirouter"]) {
        frameworks.insert("fastapi");
    }
    if contains_any_text(&match_text, &["flask", "blueprint"]) {
        frameworks.insert("flask");
    }
    if contains_any_text(&match_text, &["next.config", "app/api/", "pages/api/"]) {
        frameworks.insert("nextjs");
    }
    if contains_any_text(
        &match_text,
        &["functions/_middleware", "middleware.ts", "middleware.js"],
    ) {
        frameworks.insert("edge-middleware");
    }
    if contains_any_text(
        &match_text,
        &[
            "cloudflare",
            "wrangler",
            "worker.js",
            "worker.mjs",
            "worker.ts",
        ],
    ) {
        frameworks.insert("cloudflare-workers");
    }
    if match_text.contains("proxy_surface") {
        frameworks.insert("edge-proxy");
    }
    if contains_any_text(&match_text, &["vercel.json", "vercel/"]) {
        frameworks.insert("vercel");
    }
    if contains_any_text(&match_text, &["netlify.toml", "netlify/functions"]) {
        frameworks.insert("netlify");
    }
    if contains_any_text(&match_text, &["config/routes.rb", "rails"]) {
        frameworks.insert("rails");
    }
    if contains_any_text(&match_text, &["axum", "actix_web", "rocket"]) {
        frameworks.insert("rust-web");
    }
    frameworks.into_iter().map(str::to_string).collect()
}

pub(in crate::explore) fn normalized_path(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}
