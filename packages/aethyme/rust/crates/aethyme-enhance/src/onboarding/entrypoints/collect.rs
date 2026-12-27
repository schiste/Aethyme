//! Collecting entrypoints from every source.

use super::*;

pub(in crate::onboarding) fn collect_entrypoints(
    repo_path: &Path,
    manifests: &[String],
    surface_files: &OnboardingFileSnapshot,
    inventory: &WorkspaceInventory,
    repo_name: &str,
) -> Result<Vec<Value>, String> {
    let mut adder = EntrypointAdder::new();

    let conventional_roots: &[(&str, &str, &str, &str, &str)] = &[
        (
            "main.py",
            "file",
            "app",
            "conventional Python application entrypoint",
            "medium",
        ),
        (
            "app.py",
            "file",
            "app",
            "common Python application entrypoint",
            "medium",
        ),
        (
            "manage.py",
            "file",
            "cli",
            "common framework management entrypoint",
            "high",
        ),
        (
            "main.go",
            "file",
            "app",
            "conventional Go application entrypoint",
            "medium",
        ),
        (
            "cmd",
            "directory",
            "cli",
            "conventional Go or CLI command root",
            "medium",
        ),
        (
            "src/main.py",
            "file",
            "app",
            "conventional source application entrypoint",
            "medium",
        ),
        (
            "src/index.ts",
            "file",
            "app",
            "conventional TypeScript application entrypoint",
            "medium",
        ),
        (
            "src/index.js",
            "file",
            "app",
            "conventional JavaScript application entrypoint",
            "medium",
        ),
        (
            "src/main.ts",
            "file",
            "app",
            "conventional TypeScript application entrypoint",
            "medium",
        ),
        (
            "src/main.rs",
            "file",
            "app",
            "conventional Rust binary entrypoint",
            "high",
        ),
        (
            "public/index.php",
            "file",
            "app",
            "common PHP public entrypoint",
            "high",
        ),
        (
            "index.php",
            "file",
            "app",
            "common PHP entrypoint",
            "medium",
        ),
        (
            "tests",
            "directory",
            "test",
            "conventional test root",
            "medium",
        ),
        (
            "test",
            "directory",
            "test",
            "conventional test root",
            "medium",
        ),
    ];
    for (relative, kind, role, reason, confidence) in conventional_roots.iter().copied() {
        if surface_files.contains_kind(relative, kind) {
            adder.add(relative, kind, role, reason, confidence);
        }
    }

    if surface_files.contains_file("package.json") && repo_path.join("package.json").is_file() {
        add_tracked_entrypoint_candidates(
            &mut adder,
            entrypoints_from_package_json(repo_path)?,
            surface_files,
        );
    }
    if surface_files.contains_file("Procfile") && repo_path.join("Procfile").is_file() {
        add_tracked_entrypoint_candidates(
            &mut adder,
            entrypoints_from_procfile(repo_path)?,
            surface_files,
        );
    }
    if let Some(compose_name) = COMPOSE_FILENAMES
        .into_iter()
        .find(|name| surface_files.contains_file(name) && repo_path.join(name).is_file())
    {
        add_tracked_entrypoint_candidates(
            &mut adder,
            entrypoints_from_compose_file(repo_path, compose_name)?,
            surface_files,
        );
    }

    if has_manifest(manifests, "Cargo.toml")
        && surface_files.contains_file("Cargo.toml")
        && surface_files.contains_file("src/lib.rs")
    {
        adder.add(
            "src/lib.rs",
            "file",
            "cli",
            "library root for Rust crate",
            "medium",
        );
    }

    for path in surface_files.sorted_paths() {
        let Some(workspace) = inventory.workspace_for_path(&path) else {
            continue;
        };
        let (role, reason, executable_name) = match workspace.manifest_kind {
            WorkspaceManifestKind::Cargo if is_rust_binary_entrypoint(&path) => (
                "cli",
                format!("tracked Rust binary entrypoint in `{}`", workspace.root),
                rust_executable_name(repo_path, surface_files, &path),
            ),
            WorkspaceManifestKind::Python
                if matches!(file_name(&path), "main.py" | "app.py" | "manage.py") =>
            {
                let role = if file_name(&path) == "manage.py" {
                    "cli"
                } else {
                    "app"
                };
                (
                    role,
                    format!("tracked Python entrypoint in `{}`", workspace.root),
                    path.strip_suffix(".py")
                        .and_then(|stem| stem.rsplit('/').next())
                        .map(str::to_string),
                )
            }
            WorkspaceManifestKind::Go if file_name(&path) == "main.go" => (
                "app",
                format!("tracked Go entrypoint in `{}`", workspace.root),
                path.rsplit_once('/')
                    .map(|(parent, _)| file_name(parent).to_string()),
            ),
            _ => continue,
        };
        adder.add_workspace(&path, role, &reason, &workspace.root, executable_name);
    }

    let mut candidates = adder.candidates;
    for candidate in &mut candidates {
        candidate.set(
            "relevance",
            Value::str(entrypoint_relevance(candidate, repo_name)),
        );
    }
    candidates.sort_by(|a, b| {
        let key = |c: &Value| {
            (
                entrypoint_role_priority(&c.get("role").map(Value::py_str).unwrap_or_default()),
                entrypoint_relevance_priority(
                    &c.get("relevance").map(Value::py_str).unwrap_or_default(),
                ),
                -confidence_rank(&c.get("confidence").map(Value::py_str).unwrap_or_default()),
                c.get("path").map(Value::py_str).unwrap_or_default(),
            )
        };
        key(a).cmp(&key(b))
    });
    candidates.truncate(8);
    Ok(candidates)
}

fn add_tracked_entrypoint_candidates(
    adder: &mut EntrypointAdder,
    candidates: Vec<EntrypointTuple>,
    surface_files: &OnboardingFileSnapshot,
) {
    for candidate in candidates {
        let source_backed = matches!(candidate.1.as_str(), "script" | "process" | "service");
        if source_backed || surface_files.contains_kind(&candidate.0, &candidate.1) {
            adder.add(
                &candidate.0,
                &candidate.1,
                &candidate.2,
                &candidate.3,
                &candidate.4,
            );
        }
    }
}

pub(in crate::onboarding) type EntrypointTuple = (String, String, String, String, String);
