use std::fs;
use std::path::Path;

use crate::model::config::ConfigNode;

mod parsers;
mod scan;
use parsers::{extract_npm_deps, extract_python_deps};
use scan::{extract_json_keys, find_matching_brace};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ExternalDep {
    pub name: String,
    pub dep_type: String,
    pub source_config: String,
}

pub fn extract_external_deps(root: &Path, configs: &[ConfigNode]) -> Vec<ExternalDep> {
    let mut deps = Vec::new();
    for config in configs.iter().filter(|config| config.value.is_none()) {
        let contents = fs::read_to_string(root.join(&config.path)).unwrap_or_default();
        match config.config_type.as_str() {
            "cargo" => deps.extend(extract_cargo_deps(&contents, &config.path)),
            "npm" => deps.extend(extract_npm_deps(&contents, &config.path)),
            "python" => deps.extend(extract_python_deps(&contents, &config.path)),
            _ => {}
        }
    }
    deps.sort();
    deps.dedup();
    deps
}

fn extract_cargo_deps(contents: &str, source: &str) -> Vec<ExternalDep> {
    let mut deps = Vec::new();
    let mut in_deps_section = false;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_deps_section = trimmed == "[dependencies]"
                || trimmed == "[dev-dependencies]"
                || trimmed == "[build-dependencies]";
            continue;
        }
        if in_deps_section && let Some((key, _)) = trimmed.split_once('=') {
            let name = key.trim();
            if !name.is_empty() && !name.starts_with('#') {
                deps.push(ExternalDep {
                    name: name.to_string(),
                    dep_type: "cargo".to_string(),
                    source_config: source.to_string(),
                });
            }
        }
    }
    deps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_cargo_deps_finds_dependencies() {
        let contents = "[package]\nname = \"demo\"\n\n[dependencies]\nrayon = \"1.10\"\nsha2 = \"0.10\"\n\n[dev-dependencies]\ntempfile = \"3\"\n";
        let deps = extract_cargo_deps(contents, "Cargo.toml");
        assert_eq!(deps.len(), 3);
        assert!(deps.iter().any(|d| d.name == "rayon"));
        assert!(deps.iter().any(|d| d.name == "sha2"));
        assert!(deps.iter().any(|d| d.name == "tempfile"));
    }

    #[test]
    fn extract_npm_deps_finds_dependencies() {
        let contents = r#"{"dependencies":{"react":"^18.0.0","next":"^14.0.0"},"devDependencies":{"jest":"^29.0.0"}}"#;
        let deps = extract_npm_deps(contents, "package.json");
        assert_eq!(deps.len(), 3);
        assert!(deps.iter().any(|d| d.name == "react"));
        assert!(deps.iter().any(|d| d.name == "next"));
        assert!(deps.iter().any(|d| d.name == "jest"));
    }

    #[test]
    fn extract_requirements_txt() {
        let contents = "flask>=2.0\nrequests\n# comment\npandas>=1.0,<2.0\n";
        let deps = extract_python_deps(contents, "requirements.txt");
        assert_eq!(deps.len(), 3);
        assert!(deps.iter().any(|d| d.name == "flask"));
        assert!(deps.iter().any(|d| d.name == "requests"));
        assert!(deps.iter().any(|d| d.name == "pandas"));
    }
}
