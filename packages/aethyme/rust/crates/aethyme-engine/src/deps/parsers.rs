//! Scanning manifest text.

use super::*;

pub(super) fn extract_npm_deps(contents: &str, source: &str) -> Vec<ExternalDep> {
    let mut deps = Vec::new();
    let dep_sections = ["\"dependencies\"", "\"devDependencies\""];
    for section in dep_sections {
        if let Some(start) = contents.find(section) {
            let after = &contents[start + section.len()..];
            if let Some(brace_start) = after.find('{') {
                let obj = &after[brace_start..];
                if let Some(brace_end) = find_matching_brace(obj) {
                    let inner = &obj[1..brace_end];
                    for key in extract_json_keys(inner) {
                        deps.push(ExternalDep {
                            name: key,
                            dep_type: "npm".to_string(),
                            source_config: source.to_string(),
                        });
                    }
                }
            }
        }
    }
    deps
}

pub(super) fn extract_python_deps(contents: &str, source: &str) -> Vec<ExternalDep> {
    let mut deps = Vec::new();
    if source.ends_with("requirements.txt") {
        for line in contents.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
                continue;
            }
            let name = trimmed
                .split(&['>', '<', '=', '!', '~', '[', ';'][..])
                .next()
                .unwrap_or("")
                .trim();
            if !name.is_empty() {
                deps.push(ExternalDep {
                    name: name.to_string(),
                    dep_type: "pip".to_string(),
                    source_config: source.to_string(),
                });
            }
        }
    } else if source.ends_with("pyproject.toml") {
        let mut in_deps = false;
        for line in contents.lines() {
            let trimmed = line.trim();
            if trimmed == "dependencies = [" || trimmed.starts_with("[project.dependencies]") {
                in_deps = true;
                continue;
            }
            if in_deps {
                if trimmed == "]" || (trimmed.starts_with('[') && trimmed.ends_with(']')) {
                    in_deps = false;
                    continue;
                }
                let cleaned = trimmed.trim_matches(|c| c == '"' || c == '\'' || c == ',');
                let name = cleaned
                    .split(&['>', '<', '=', '!', '~', '[', ';'][..])
                    .next()
                    .unwrap_or("")
                    .trim();
                if !name.is_empty() {
                    deps.push(ExternalDep {
                        name: name.to_string(),
                        dep_type: "pip".to_string(),
                        source_config: source.to_string(),
                    });
                }
            }
        }
    }
    deps
}
