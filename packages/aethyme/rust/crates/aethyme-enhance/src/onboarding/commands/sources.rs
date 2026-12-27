//! Commands from GitHub Actions, Procfiles and Compose.

use super::*;

pub(in crate::onboarding) type CommandTuple = (String, String, String, String);

pub(in crate::onboarding) fn commands_from_github_actions(repo_path: &Path) -> Vec<CommandTuple> {
    let workflows_dir = repo_path.join(".github").join("workflows");
    if !workflows_dir.exists() {
        return Vec::new();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut workflows: Vec<PathBuf> = match std::fs::read_dir(&workflows_dir) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| {
                // Python glob `*.y*ml`: ends with "ml" and has ".y"
                // somewhere before it.
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                name.ends_with("ml") && name.len() > 2 && name[..name.len() - 2].contains(".y")
            })
            .collect(),
        Err(_) => return Vec::new(),
    };
    workflows.sort();
    for workflow in workflows {
        let Ok(text) = std::fs::read_to_string(&workflow) else {
            continue;
        };
        lines.extend(py_splitlines(&text).into_iter().map(str::to_string));
    }
    let joined = lines.join("\n");
    let patterns: [(&str, &str); 7] = [
        ("fast_test", "pnpm test"),
        ("fast_test", "npm test"),
        ("fast_test", "cargo test"),
        ("fast_test", "pytest"),
        ("lint", "ruff check ."),
        ("lint", "cargo clippy"),
        ("build", "cargo build"),
    ];
    patterns
        .iter()
        .filter(|(_, command)| joined.contains(command))
        .map(|(kind, command)| {
            (
                kind.to_string(),
                command.to_string(),
                "github-actions".to_string(),
                "medium".to_string(),
            )
        })
        .collect()
}

pub(in crate::onboarding) fn commands_from_procfile(
    repo_path: &Path,
) -> Result<Vec<CommandTuple>, String> {
    let procfile_path = repo_path.join("Procfile");
    if !procfile_path.exists() {
        return Ok(Vec::new());
    }
    let mut commands = Vec::new();
    let text = read_text(&procfile_path)?;
    for line in py_splitlines(&text) {
        let stripped = line.trim();
        if stripped.is_empty() || stripped.starts_with('#') || !stripped.contains(':') {
            continue;
        }
        let (name, command) = stripped.split_once(':').expect("checked contains ':'");
        let role = name.trim().to_lowercase();
        let command = command.trim();
        // Python computes `kind` through role buckets that all resolve to
        // "dev" today; kept literal for parity.
        let kind = "dev";
        commands.push((
            kind.to_string(),
            command.to_string(),
            format!("Procfile:{role}"),
            "medium".to_string(),
        ));
    }
    Ok(commands)
}

pub(in crate::onboarding) const COMPOSE_FILENAMES: [&str; 4] = [
    "docker-compose.yml",
    "docker-compose.yaml",
    "compose.yml",
    "compose.yaml",
];

fn compose_file(repo_path: &Path) -> Option<&'static str> {
    COMPOSE_FILENAMES
        .into_iter()
        .find(|name| repo_path.join(name).exists())
}

pub(in crate::onboarding) fn commands_from_compose(
    repo_path: &Path,
) -> Result<Vec<CommandTuple>, String> {
    let Some(compose_name) = compose_file(repo_path) else {
        return Ok(Vec::new());
    };
    let contents = read_text(&repo_path.join(compose_name))?;
    let mut commands = Vec::new();
    if contents.contains("services:") {
        commands.push((
            "dev".to_string(),
            format!("docker compose -f {compose_name} up"),
            compose_name.to_string(),
            "medium".to_string(),
        ));
    }
    for service_name in ["test", "tests", "app", "web"] {
        if contents.contains(&format!("{service_name}:")) {
            if service_name == "test" || service_name == "tests" {
                commands.push((
                    "fast_test".to_string(),
                    format!("docker compose -f {compose_name} run --rm {service_name}"),
                    format!("{compose_name}:{service_name}"),
                    "low".to_string(),
                ));
            }
            break;
        }
    }
    Ok(commands)
}
