//! The commands a workspace offers.

use super::*;

pub(in crate::onboarding) fn workspace_commands(
    repo_path: &Path,
    surface_files: &OnboardingFileSnapshot,
    root: &str,
    manifest_path: &str,
    kind: WorkspaceManifestKind,
    declares_workspace: bool,
    package_manager: &str,
) -> Result<Vec<WorkspaceCommand>, String> {
    let source = manifest_path.to_string();
    let mut commands = Vec::new();
    let scoped = |root_command: &str, nested_command: String| {
        if root == "." {
            root_command.to_string()
        } else {
            nested_command
        }
    };
    let mut add = |kind: &str, command: String, confidence: &str| {
        commands.push(WorkspaceCommand {
            kind: kind.into(),
            command,
            source: source.clone(),
            confidence: confidence.into(),
        });
    };
    match kind {
        WorkspaceManifestKind::Cargo => {
            let workspace = if declares_workspace {
                " --workspace"
            } else {
                ""
            };
            add(
                "fast_test",
                scoped(
                    &format!("cargo test{workspace}"),
                    format!("cargo test --manifest-path {manifest_path}{workspace}"),
                ),
                "high",
            );
            add(
                "build",
                scoped(
                    &format!("cargo build{workspace}"),
                    format!("cargo build --manifest-path {manifest_path}{workspace}"),
                ),
                "high",
            );
        }
        WorkspaceManifestKind::Python => {
            add(
                "fast_test",
                scoped("python -m pytest", format!("python -m pytest {root}")),
                "medium",
            );
            add(
                "install",
                scoped(
                    "python -m pip install -e .",
                    format!("python -m pip install -e {root}"),
                ),
                "medium",
            );
        }
        WorkspaceManifestKind::Node | WorkspaceManifestKind::Pnpm => {
            let package_json = if kind == WorkspaceManifestKind::Pnpm {
                repo_path.join(join_repo_path(root, "package.json"))
            } else {
                repo_path.join(manifest_path)
            };
            let scripts = if package_json.is_file() {
                load_json_file(&package_json)
                    .ok()
                    .and_then(|value| value.get("scripts").cloned())
            } else {
                None
            };
            if let Some(scripts) = scripts {
                for (script, command_kind) in [
                    ("test", "fast_test"),
                    ("lint", "lint"),
                    ("build", "build"),
                    ("dev", "dev"),
                ] {
                    if let Some(script_body) = scripts.get(script).and_then(Value::as_str) {
                        if script_references_missing_tracked_path(
                            script_body,
                            root,
                            &surface_files.paths,
                        ) {
                            continue;
                        }
                        let command = match (package_manager, root) {
                            ("pnpm", ".") => format!("pnpm {script}"),
                            ("pnpm", _) => format!("pnpm --dir {root} {script}"),
                            ("yarn", ".") => format!("yarn {script}"),
                            ("yarn", _) => format!("yarn --cwd {root} {script}"),
                            (_, ".") => format!("npm run {script}"),
                            _ => format!("npm --prefix {root} run {script}"),
                        };
                        add(command_kind, command, "high");
                    }
                }
            }
        }
        WorkspaceManifestKind::Go => {
            add(
                "fast_test",
                scoped("go test ./...", format!("go test ./{root}/...")),
                "high",
            );
            add(
                "build",
                scoped("go build ./...", format!("go build ./{root}/...")),
                "high",
            );
        }
        WorkspaceManifestKind::Composer => {
            add(
                "install",
                scoped(
                    "composer install",
                    format!("composer --working-dir {root} install"),
                ),
                "high",
            );
        }
    }
    Ok(commands)
}

fn script_references_missing_tracked_path(
    script: &str,
    root: &str,
    tracked_paths: &HashSet<String>,
) -> bool {
    const CONVENTIONAL_PATHS: [&str; 10] = [
        "app", "apps", "src", "test", "tests", "spec", "specs", "scripts", "packages", "crates",
    ];

    script.split_whitespace().any(|raw_token| {
        if raw_token.contains("://") || raw_token.starts_with('-') || raw_token.contains('$') {
            return false;
        }
        let token = raw_token
            .trim_matches(['\"', '\'', ',', ';', '(', ')'])
            .trim_start_matches("./")
            .trim_end_matches(['/', ',']);
        if token.is_empty() || token.contains('=') {
            return false;
        }
        let looks_like_path =
            raw_token.ends_with('/') || token.contains('/') || CONVENTIONAL_PATHS.contains(&token);
        if !looks_like_path {
            return false;
        }
        let candidate = join_repo_path(root, token);
        !tracked_paths.contains(&candidate)
            && !tracked_paths
                .iter()
                .any(|tracked| tracked.starts_with(&format!("{candidate}/")))
    })
}

pub(in crate::onboarding) fn tracked_workflow_text(
    repo_path: &Path,
    surface_files: &OnboardingFileSnapshot,
) -> String {
    let mut text = String::new();
    for path in surface_files.sorted_paths().into_iter().filter(|path| {
        path.starts_with(".github/workflows/")
            && matches!(path_extension(path), Some("yml" | "yaml"))
    }) {
        if let Ok(workflow) = read_text(&repo_path.join(path)) {
            text.push_str(&workflow);
            text.push('\n');
        }
    }
    text
}
