//! Scores and levels.

use super::*;

pub(super) fn config_path(map: &RepositoryMap, id: &str) -> Option<String> {
    map.configs
        .iter()
        .find(|config| config.id == id)
        .map(|config| config.path.clone())
}

pub(super) fn is_generic_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "utils" | "helpers" | "common" | "misc" | "temp"
    )
}

pub(super) fn is_supported_language(language: &str) -> bool {
    matches!(
        language,
        "python"
            | "rust"
            | "typescript"
            | "javascript"
            | "php"
            | "go"
            | "java"
            | "kotlin"
            | "ruby"
            | "c_sharp"
            | "c"
            | "cpp"
            | "swift"
            | "scala"
            | "elixir"
    )
}

pub(super) fn is_code_path(path: &str) -> bool {
    path.ends_with(".py")
        || path.ends_with(".rs")
        || path.ends_with(".ts")
        || path.ends_with(".js")
        || path.ends_with(".tsx")
        || path.ends_with(".jsx")
        || path.ends_with(".php")
        || path.ends_with(".go")
        || path.ends_with(".java")
        || path.ends_with(".kt")
        || path.ends_with(".rb")
        || path.ends_with(".cs")
        || path.ends_with(".c")
        || path.ends_with(".cpp")
        || path.ends_with(".swift")
        || path.ends_with(".scala")
        || path.ends_with(".ex")
        || path.ends_with(".gd")
}
