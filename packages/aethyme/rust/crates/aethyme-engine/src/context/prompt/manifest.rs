//! Which areas and files to start with.

use super::*;

/// Describe a manifest file with a one-line summary.
pub(super) fn describe_manifest(root: &Path, path: &str) -> String {
    let content = match fs::read_to_string(root.join(path)) {
        Ok(c) => c,
        Err(_) => return "project manifest".to_string(),
    };

    let name = path.rsplit('/').next().unwrap_or(path);
    match name {
        "composer.json" => extract_json_field(&content, "description")
            .unwrap_or_else(|| "PHP dependencies".to_string()),
        "package.json" => extract_json_field(&content, "description")
            .unwrap_or_else(|| "JS/Node dependencies".to_string()),
        "Cargo.toml" => "Rust project manifest".to_string(),
        "pyproject.toml" | "setup.py" | "setup.cfg" => "Python project manifest".to_string(),
        "Gemfile" => "Ruby dependencies".to_string(),
        "go.mod" => "Go module definition".to_string(),
        _ => "project manifest".to_string(),
    }
}

/// Extract a string field from a JSON file (quick and dirty, no full parse).
fn extract_json_field(content: &str, field: &str) -> Option<String> {
    let pattern = format!("\"{}\"", field);
    let pos = content.find(&pattern)?;
    let rest = &content[pos + pattern.len()..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    if !after_colon.starts_with('"') {
        return None;
    }
    let value_start = 1; // skip opening quote
    let value_end = after_colon[value_start..].find('"')?;
    Some(after_colon[value_start..value_start + value_end].to_string())
}
