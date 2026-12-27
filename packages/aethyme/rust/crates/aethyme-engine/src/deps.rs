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

    fn names(deps: &[ExternalDep]) -> Vec<&str> {
        deps.iter().map(|dep| dep.name.as_str()).collect()
    }

    #[test]
    fn pyproject_dependencies_stop_at_the_end_of_their_list() {
        let array = "[project]\ndependencies = [\n  \"flask>=2\",\n  'rich[all]',\n  \"\",\n]\nname = \"demo\"\n";
        let deps = extract_python_deps(array, "sub/pyproject.toml");
        assert_eq!(names(&deps), ["flask", "rich"]);
        assert!(deps.iter().all(|dep| dep.dep_type == "pip"));
        assert_eq!(deps[0].source_config, "sub/pyproject.toml");

        let table = "[project.dependencies]\nhttpx~=0.27\n[tool.other]\nnot_a_dep\n";
        assert_eq!(
            names(&extract_python_deps(table, "pyproject.toml")),
            ["httpx"]
        );
        assert!(extract_python_deps(table, "setup.py").is_empty());
    }

    #[test]
    fn requirement_options_and_bare_markers_are_not_packages() {
        let contents = "-r other.txt\n\n>=1\nuvicorn ; python_version > '3'\n";
        assert_eq!(
            names(&extract_python_deps(contents, "requirements.txt")),
            ["uvicorn"]
        );
    }

    #[test]
    fn braces_inside_strings_do_not_close_an_object() {
        let text = r#"{"a": "}\"}", "b": {}} tail"#;
        let end = find_matching_brace(text).unwrap();
        assert_eq!(&text[end + 1..], " tail");
        assert_eq!(find_matching_brace(r#"{"open": 1"#), None);
    }

    #[test]
    fn truncated_json_objects_yield_the_keys_read_so_far() {
        for (inner, keys) in [
            (r#""a": "1", "b": "2""#, vec!["a", "b"]),
            (r#""a": "1", "b"#, vec!["a"]),
            (r#""a""#, vec!["a"]),
            (r#""a": 1"#, vec!["a"]),
            (r#""a": "open"#, vec!["a"]),
            ("", vec![]),
        ] {
            assert_eq!(extract_json_keys(inner), keys, "{inner}");
        }
    }

    #[test]
    fn configs_of_unknown_types_and_unreadable_files_declare_nothing() {
        let config = ConfigNode::new("repo", "file", "absent.yaml", "yaml", None);
        assert!(extract_external_deps(Path::new("/nonexistent"), &[config]).is_empty());
    }
}
