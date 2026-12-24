//! Scores and levels.

pub(super) fn is_operational_config(path: &str, config_type: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    if lowered.contains("autosave") || lowered.contains("backup") || lowered.contains("/cache/") {
        return false;
    }
    matches!(
        config_type,
        "manifest" | "project" | "runtime" | "build" | "cargo" | "package" | "godot_project"
    ) || lowered.ends_with("cargo.toml")
        || lowered.ends_with("package.json")
        || lowered.ends_with("project.godot")
        || lowered.ends_with(".toml")
        || lowered.ends_with(".yaml")
        || lowered.ends_with(".yml")
}

pub(super) fn config_family_key(config_type: &str, path: &str) -> String {
    let lowered = path.to_ascii_lowercase();
    if lowered.ends_with("cargo.toml") {
        return "cargo".to_string();
    }
    if lowered.ends_with("package.json") {
        return "package".to_string();
    }
    if lowered.ends_with("project.godot") {
        return "godot_project".to_string();
    }
    if config_type.is_empty() {
        path.rsplit('.').next().unwrap_or("config").to_string()
    } else {
        config_type.to_string()
    }
}
