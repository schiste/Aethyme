//! Building the graph.

use super::*;

pub(super) fn classify_file_role(path: &str, language: Option<&str>, generated: bool) -> FileRole {
    if generated {
        return FileRole::Generated;
    }
    let lower = path.to_ascii_lowercase();
    if lower.contains("__pycache__")
        || lower.contains(".pytest_cache")
        || lower.contains(".mypy_cache")
    {
        return FileRole::Cache;
    }
    if lower.ends_with(".md")
        || lower.ends_with(".mdx")
        || lower.ends_with(".rst")
        || lower.ends_with("readme")
    {
        return FileRole::Doc;
    }
    if is_operational_config_path(&lower) {
        return FileRole::Config;
    }
    if lower.contains("test") || lower.contains("spec") {
        return FileRole::Test;
    }
    if language.is_some_and(is_code_language) {
        return FileRole::Source;
    }
    if lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".svg")
        || lower.ends_with(".db")
        || lower.ends_with(".sqlite")
        || lower.ends_with(".tres")
        || lower.ends_with(".tscn")
    {
        return FileRole::Asset;
    }
    FileRole::Unknown
}

fn is_code_language(language: &str) -> bool {
    !matches!(
        language,
        "markdown" | "yaml" | "json" | "toml" | "plain" | "other"
    )
}

pub(super) fn classify_config_type(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with("cargo.toml")
        || lower.ends_with("package.json")
        || lower.ends_with("pyproject.toml")
    {
        "manifest".to_string()
    } else if lower.ends_with("project.godot") {
        "project".to_string()
    } else if lower.ends_with("dockerfile")
        || lower.ends_with("docker-compose.yml")
        || lower.ends_with("docker-compose.yaml")
    {
        "runtime".to_string()
    } else if lower.ends_with(".yaml") || lower.ends_with(".yml") {
        "yaml".to_string()
    } else if lower.ends_with(".toml") {
        "toml".to_string()
    } else if lower.ends_with(".json") {
        "json".to_string()
    } else {
        "config".to_string()
    }
}

pub(super) fn classify_doc_type(path: &str, title: &str) -> String {
    let lower_path = path.to_ascii_lowercase();
    let lower_title = title.to_ascii_lowercase();
    if lower_path.ends_with("readme.md") {
        "readme".to_string()
    } else if lower_path.contains("architecture") || lower_title.contains("architecture") {
        "architecture".to_string()
    } else if lower_path.contains("guide") || lower_title.contains("guide") {
        "guide".to_string()
    } else if lower_path.contains("spec") || lower_title.contains("spec") {
        "spec".to_string()
    } else {
        "documentation".to_string()
    }
}
