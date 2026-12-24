//! Rust binary entrypoints and their names.

use super::*;

pub(in crate::onboarding) fn is_rust_binary_entrypoint(path: &str) -> bool {
    path.ends_with("/src/main.rs")
        || path
            .split_once("/src/bin/")
            .is_some_and(|(_, tail)| tail.ends_with(".rs") && !tail.contains('/'))
}

pub(in crate::onboarding) fn rust_executable_name(
    repo_path: &Path,
    surface_files: &OnboardingFileSnapshot,
    source_path: &str,
) -> Option<String> {
    let crate_root = source_path
        .split_once("/src/")
        .map(|(root, _)| root)
        .or_else(|| source_path.strip_suffix("/src/main.rs"))?;
    let manifest_path = join_repo_path(crate_root, "Cargo.toml");
    if !surface_files.contains_file(&manifest_path) {
        return source_path
            .split_once("/src/bin/")
            .and_then(|(_, tail)| tail.strip_suffix(".rs"))
            .map(str::to_string);
    }
    let document = read_text(&repo_path.join(&manifest_path))
        .ok()?
        .parse::<toml::Value>()
        .ok()?;
    let relative_source = source_path.strip_prefix(&format!("{crate_root}/"))?;
    if let Some(bins) = document.get("bin").and_then(toml::Value::as_array) {
        for bin in bins {
            let name = bin.get("name").and_then(toml::Value::as_str);
            let declared_path = bin
                .get("path")
                .and_then(toml::Value::as_str)
                .unwrap_or("src/main.rs");
            if declared_path == relative_source {
                return name.map(str::to_string);
            }
        }
    }
    if let Some((_, tail)) = relative_source.split_once("src/bin/") {
        return tail.strip_suffix(".rs").map(str::to_string);
    }
    document
        .get("package")
        .and_then(|package| package.get("name"))
        .and_then(toml::Value::as_str)
        .map(str::to_string)
}
