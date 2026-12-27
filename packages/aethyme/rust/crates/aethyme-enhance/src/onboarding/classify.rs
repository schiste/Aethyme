//! What a tracked path is, by its name.

use super::*;

pub(in crate::onboarding) fn path_in_root(root: &str, name: &str, paths: &HashSet<String>) -> bool {
    paths.contains(&join_repo_path(root, name))
}

pub(in crate::onboarding) fn path_extension(path: &str) -> Option<&str> {
    file_name(path)
        .rsplit_once('.')
        .map(|(_, extension)| extension)
}

pub(in crate::onboarding) fn is_source_path(path: &str) -> bool {
    matches!(
        path_extension(path),
        Some("rs" | "py" | "js" | "jsx" | "ts" | "tsx" | "go" | "php")
    )
}

pub(in crate::onboarding) fn is_executable_entrypoint(path: &str) -> bool {
    matches!(
        file_name(path),
        "main.rs" | "main.py" | "app.py" | "manage.py" | "main.go" | "index.ts" | "index.js"
    )
}
