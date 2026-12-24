//! Collecting commands from every source.

use super::*;

pub(in crate::onboarding) fn collect_commands(
    repo_path: &Path,
    manifests: &[String],
    package_manager: &str,
    inventory: &WorkspaceInventory,
) -> Result<Vec<Value>, String> {
    let mut adder = CommandAdder::new();

    for workspace in inventory.ranked() {
        for command in &workspace.candidate_commands {
            adder.add_workspace(command, workspace);
        }
    }

    if matches!(package_manager, "pnpm" | "npm" | "yarn") && repo_path.join("package.json").exists()
    {
        let package_json = load_json_file(&repo_path.join("package.json"))?;
        let empty = Value::object();
        let scripts = match package_json.get("scripts") {
            Some(v) if v.truthy() => v.clone(),
            _ => empty,
        };
        let install_cmd = match package_manager {
            "pnpm" => {
                if repo_path.join("pnpm-lock.yaml").exists() {
                    "pnpm install --frozen-lockfile"
                } else {
                    "pnpm install"
                }
            }
            "npm" => "npm install",
            _ => {
                if repo_path.join(".yarnrc.yml").exists() {
                    "yarn install --immutable"
                } else {
                    "yarn install"
                }
            }
        };
        adder.add("install", install_cmd, "package.json", "high");
        let prefix = if package_manager == "npm" {
            "npm run".to_string()
        } else {
            package_manager.to_string()
        };
        for script_name in ["test", "lint", "dev", "build", "start"] {
            if scripts.get(script_name).is_some() {
                let mapped_kind = match script_name {
                    "test" => "fast_test",
                    "start" => "dev",
                    other => other,
                };
                adder.add(
                    mapped_kind,
                    &format!("{prefix} {script_name}"),
                    &format!("package.json:scripts.{script_name}"),
                    "high",
                );
            }
        }
        for script_name in ["test:unit", "test:quick", "test:fast"] {
            if scripts.get(script_name).is_some() {
                adder.add(
                    "fast_test",
                    &format!("{prefix} {script_name}"),
                    &format!("package.json:scripts.{script_name}"),
                    "high",
                );
            }
        }
        for script_name in ["test:integration", "test:e2e", "test:ci", "test:full"] {
            if scripts.get(script_name).is_some() {
                adder.add(
                    "full_test",
                    &format!("{prefix} {script_name}"),
                    &format!("package.json:scripts.{script_name}"),
                    "high",
                );
            }
        }
        if scripts.truthy() {
            if let Some(primary) = guess_primary_script(&scripts) {
                adder.add(
                    "primary-script",
                    &format!("{package_manager} {primary}"),
                    &format!("package.json:scripts.{primary}"),
                    "medium",
                );
            }
        }
    }

    if has_manifest(manifests, "pyproject.toml") {
        adder.add("fast_test", "pytest", "pyproject.toml", "medium");
        adder.add("lint", "ruff check .", "pyproject.toml", "medium");
        adder.add(
            "install",
            "python -m pip install -e .",
            "pyproject.toml",
            "medium",
        );
    }

    if has_manifest(manifests, "Cargo.toml") {
        adder.add("build", "cargo build", "Cargo.toml", "high");
        adder.add("fast_test", "cargo test", "Cargo.toml", "high");
        adder.add("dev", "cargo run", "Cargo.toml", "medium");
    }

    if has_manifest(manifests, "composer.json") {
        adder.add("install", "composer install", "composer.json", "high");
        let composer_json = load_json_file(&repo_path.join("composer.json"))?;
        let empty = Value::object();
        let scripts = match composer_json.get("scripts") {
            Some(v) if v.truthy() => v.clone(),
            _ => empty,
        };
        for script_name in ["test", "lint"] {
            if scripts.get(script_name).is_some() {
                let mapped_kind = if script_name == "test" {
                    "fast_test"
                } else {
                    script_name
                };
                adder.add(
                    mapped_kind,
                    &format!("composer {script_name}"),
                    &format!("composer.json:scripts.{script_name}"),
                    "high",
                );
            }
        }
    }

    if has_manifest(manifests, "Makefile") {
        let targets = make_targets(&repo_path.join("Makefile"))?;
        for script_name in ["install", "lint", "dev", "build"] {
            if targets.contains(script_name) {
                adder.add(
                    script_name,
                    &format!("make {script_name}"),
                    &format!("Makefile:{script_name}"),
                    "medium",
                );
            }
        }
        for script_name in ["test", "unit-test", "test-fast", "quick-test"] {
            if targets.contains(script_name) {
                adder.add(
                    "fast_test",
                    &format!("make {script_name}"),
                    &format!("Makefile:{script_name}"),
                    "medium",
                );
            }
        }
        for script_name in ["test-all", "integration-test", "e2e-test", "full-test"] {
            if targets.contains(script_name) {
                adder.add(
                    "full_test",
                    &format!("make {script_name}"),
                    &format!("Makefile:{script_name}"),
                    "medium",
                );
            }
        }
    }

    for justfile_name in ["justfile", "Justfile"] {
        if has_manifest(manifests, justfile_name) {
            let targets = make_targets(&repo_path.join(justfile_name))?;
            for script_name in ["install", "lint", "dev", "build"] {
                if targets.contains(script_name) {
                    adder.add(
                        script_name,
                        &format!("just {script_name}"),
                        &format!("{justfile_name}:{script_name}"),
                        "high",
                    );
                }
            }
            for script_name in ["test", "unit-test", "test-fast", "quick-test"] {
                if targets.contains(script_name) {
                    adder.add(
                        "fast_test",
                        &format!("just {script_name}"),
                        &format!("{justfile_name}:{script_name}"),
                        "high",
                    );
                }
            }
            for script_name in ["test-all", "integration-test", "e2e-test", "full-test"] {
                if targets.contains(script_name) {
                    adder.add(
                        "full_test",
                        &format!("just {script_name}"),
                        &format!("{justfile_name}:{script_name}"),
                        "high",
                    );
                }
            }
        }
    }

    for inferred in commands_from_procfile(repo_path)? {
        adder.add(&inferred.0, &inferred.1, &inferred.2, &inferred.3);
    }
    for inferred in commands_from_compose(repo_path)? {
        adder.add(&inferred.0, &inferred.1, &inferred.2, &inferred.3);
    }
    if inventory.workspaces.is_empty() {
        for inferred in commands_from_github_actions(repo_path) {
            adder.add(&inferred.0, &inferred.1, &inferred.2, &inferred.3);
        }
    }

    let mut ranked = adder.commands;
    ranked.sort_by(|a, b| {
        let key = |c: &Value| {
            (
                kind_priority(&c.get("kind").map(Value::py_str).unwrap_or_default()),
                -confidence_rank(&c.get("confidence").map(Value::py_str).unwrap_or_default()),
                c.get("source").map(Value::py_str).unwrap_or_default(),
                c.get("command").map(Value::py_str).unwrap_or_default(),
            )
        };
        key(a).cmp(&key(b))
    });
    ranked.truncate(16);
    Ok(ranked)
}

fn make_targets(makefile_path: &Path) -> Result<HashSet<String>, String> {
    let mut targets = HashSet::new();
    let text = read_text(makefile_path)?;
    for line in py_splitlines(&text) {
        if !line.contains(':') || line.starts_with('\t') || line.starts_with('#') {
            continue;
        }
        let target = line
            .split_once(':')
            .map(|(head, _)| head)
            .unwrap_or(line)
            .trim();
        if !target.is_empty() && !target.contains(' ') && !target.starts_with('.') {
            targets.insert(target.to_string());
        }
    }
    Ok(targets)
}
