//! Entrypoints from package.json, Procfiles and Compose.

use super::*;

pub(in crate::onboarding) fn entrypoints_from_package_json(
    repo_path: &Path,
) -> Result<Vec<EntrypointTuple>, String> {
    let package_json_path = repo_path.join("package.json");
    if !package_json_path.exists() {
        return Ok(Vec::new());
    }
    let package_json = load_json_file(&package_json_path)?;
    let mut candidates = Vec::new();
    for (field, role, reason) in [
        ("main", "app", "package main entrypoint"),
        ("bin", "cli", "package CLI entrypoint"),
    ] {
        match package_json.get(field) {
            Some(Value::Str(value)) => {
                let path = value.trim_start_matches(['.', '/']);
                if repo_path.join(path).exists() {
                    candidates.push((
                        path.to_string(),
                        "file".to_string(),
                        role.to_string(),
                        reason.to_string(),
                        "high".to_string(),
                    ));
                }
            }
            Some(Value::Object(entries)) if field == "bin" => {
                for (_, bin_value) in entries {
                    let Value::Str(bin_path) = bin_value else {
                        continue;
                    };
                    let path = bin_path.trim_start_matches(['.', '/']);
                    if repo_path.join(path).exists() {
                        candidates.push((
                            path.to_string(),
                            "file".to_string(),
                            "cli".to_string(),
                            "package bin entrypoint".to_string(),
                            "high".to_string(),
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    let empty = Value::object();
    let scripts = match package_json.get("scripts") {
        Some(v) if v.truthy() => v,
        _ => &empty,
    };
    for (script_name, role, reason) in [
        ("dev", "app", "package dev script"),
        ("start", "app", "package start script"),
        ("worker", "worker", "package worker script"),
        ("test", "test", "package test script"),
    ] {
        if scripts.get(script_name).is_some() {
            candidates.push((
                format!("package.json:scripts.{script_name}"),
                "script".to_string(),
                role.to_string(),
                reason.to_string(),
                "medium".to_string(),
            ));
        }
    }
    Ok(candidates)
}

pub(in crate::onboarding) fn entrypoints_from_procfile(
    repo_path: &Path,
) -> Result<Vec<EntrypointTuple>, String> {
    let procfile_path = repo_path.join("Procfile");
    if !procfile_path.exists() {
        return Ok(Vec::new());
    }
    let mut candidates = Vec::new();
    let text = read_text(&procfile_path)?;
    for line in py_splitlines(&text) {
        let stripped = line.trim();
        if stripped.is_empty() || stripped.starts_with('#') || !stripped.contains(':') {
            continue;
        }
        let (name, command) = stripped.split_once(':').expect("checked contains ':'");
        let process_name = name.trim().to_lowercase();
        let (role, reason) = match process_name.as_str() {
            "worker" | "job" | "consumer" => ("worker", "Procfile worker process entrypoint"),
            "test" | "tests" => ("test", "Procfile test process entrypoint"),
            "cli" | "console" => ("cli", "Procfile CLI process entrypoint"),
            _ => ("app", "Procfile process entrypoint"),
        };
        candidates.push((
            format!("Procfile:{process_name}"),
            "process".to_string(),
            role.to_string(),
            reason.to_string(),
            "high".to_string(),
        ));
        if let Some(inferred_path) = extract_path_like_token(command.trim(), repo_path) {
            let kind = if repo_path.join(&inferred_path).is_file() {
                "file"
            } else {
                "directory"
            };
            candidates.push((
                inferred_path,
                kind.to_string(),
                role.to_string(),
                format!("{reason} target"),
                "medium".to_string(),
            ));
        }
    }
    Ok(candidates)
}

pub(in crate::onboarding) fn entrypoints_from_compose_file(
    repo_path: &Path,
    compose_name: &str,
) -> Result<Vec<EntrypointTuple>, String> {
    let contents = read_text(&repo_path.join(compose_name))?;
    let mut candidates = Vec::new();
    for service_name in ["app", "web", "server", "worker", "test", "tests"] {
        if !contents.contains(&format!("{service_name}:")) {
            continue;
        }
        let (role, reason) = match service_name {
            "worker" => ("worker", "compose worker entrypoint"),
            "test" | "tests" => ("test", "compose test service entrypoint"),
            _ => ("app", "compose service entrypoint"),
        };
        candidates.push((
            format!("{compose_name}:{service_name}"),
            "service".to_string(),
            role.to_string(),
            reason.to_string(),
            "medium".to_string(),
        ));
    }
    Ok(candidates)
}

fn extract_path_like_token(command: &str, repo_path: &Path) -> Option<String> {
    for token in command.split_whitespace() {
        let normalized = token
            .trim_matches(['"', '\''])
            .trim_start_matches(['.', '/']);
        if normalized.is_empty() || normalized.starts_with('-') {
            continue;
        }
        if repo_path.join(normalized).exists() {
            return Some(normalized.to_string());
        }
    }
    None
}
