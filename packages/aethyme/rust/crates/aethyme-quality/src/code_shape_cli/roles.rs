//! Which files are analyzed and which count as behavior.

use std::path::Path;

pub(super) fn supported(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("py" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs")
    )
}

pub(super) fn excluded(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let components = path.components().filter_map(|c| c.as_os_str().to_str());
    components.into_iter().any(|c| {
        matches!(
            c,
            "tests"
                | "test"
                | "__tests__"
                | "fixtures"
                | "__fixtures__"
                | "e2e"
                | "load_tests"
                | "load-tests"
                | "migrations"
                | "migration_history"
                | "generated"
                | ".next"
                | "__pycache__"
                | "stories"
        )
    }) || s.contains(".test.")
        || s.contains(".spec.")
        || s.contains(".stories.")
        || path.file_name().and_then(|s| s.to_str()).is_some_and(|n| {
            n.starts_with("test_") && n.ends_with(".py") || n.ends_with("_test.py")
        })
}

pub(super) fn behavior(path: &Path, additional: &[String]) -> bool {
    let s = path.to_string_lossy();
    if additional
        .iter()
        .any(|p| s == *p || s.starts_with(&format!("{}/", p.trim_end_matches('/'))))
    {
        return false;
    }
    let parts: Vec<_> = s.split('/').collect();
    let name = parts.last().copied().unwrap_or("");
    if matches!(
        name,
        "index.ts"
            | "index.tsx"
            | "index.js"
            | "index.jsx"
            | "index.mjs"
            | "__init__.py"
            | "server.mjs"
            | "asgi.py"
            | "wsgi.py"
            | "urls.py"
            | "serializers.py"
            | "api_views.py"
            | "views.py"
            | "settings.py"
            | "types.ts"
    ) {
        return false;
    }
    if parts.iter().any(|p| {
        matches!(
            *p,
            "adapters" | "adapter" | "registry" | "config" | "types" | "contracts" | "schemas"
        )
    }) {
        return false;
    }
    if parts.len() == 4
        && parts[0] == "apps"
        && parts[2] == "src"
        && (name.starts_with("main.") || name.starts_with("App."))
    {
        return false;
    }
    if s == "backend/manage.py" {
        return false;
    }
    if matches!(parts.first(), Some(&"Agents" | &"devops" | &"scripts")) {
        return false;
    }
    !(name.starts_with("views_")
        || name.ends_with("_views.py")
        || name.ends_with("Api.ts")
        || name.ends_with("API.ts")
        || name.starts_with("registry.")
        || name.ends_with("Registry.ts")
        || name.ends_with("registry.py")
        || name.ends_with(".config.ts")
        || name.ends_with(".d.ts")
        || name.contains(".zod.")
        || name.contains(".schema."))
}
