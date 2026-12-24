//! The places that name paths: preparation, onboarding, agents and links.

use super::*;

/// `steps[].inputs`: preparation hashes each one before any step runs, so
/// each must be a tracked regular file. Outputs are produced by the steps and
/// are not checked.
pub(in crate::path_references) fn preparation_references(
    repo: &Path,
    tree: &Tree<'_>,
    found: &mut Vec<UnresolvedPathReference>,
) {
    let file = PREPARATION_CONFIG_PATH;
    let Ok(text) = std::fs::read_to_string(repo.join(file)) else {
        return;
    };
    let config = match text.parse::<toml::Table>() {
        Ok(config) => config,
        Err(error) => {
            found.push(unreadable(
                file,
                format!("invalid TOML: {}", error.message()),
            ));
            return;
        }
    };
    let Some(steps) = config.get("steps").and_then(toml::Value::as_array) else {
        return;
    };
    for (step_index, step) in steps.iter().enumerate() {
        let Some(inputs) = step.get("inputs").and_then(toml::Value::as_array) else {
            continue;
        };
        for (input_index, input) in inputs.iter().enumerate() {
            let Some(input) = input.as_str() else {
                continue;
            };
            let key = format!("steps[{step_index}].inputs[{input_index}]");
            let input = input.trim_start_matches("./");
            if tree.is_file(input) {
                continue;
            }
            let kind = if tree.exists(input) {
                UnresolvedKind::NotAFile
            } else {
                UnresolvedKind::Missing
            };
            found.push(UnresolvedPathReference {
                file,
                key,
                path: input.to_string(),
                kind,
            });
        }
    }
}

/// The onboarding override fields that name repository paths.
pub(in crate::path_references) fn onboarding_references(
    repo: &Path,
    tree: &Tree<'_>,
    found: &mut Vec<UnresolvedPathReference>,
) {
    let file = ONBOARDING_OVERRIDE_PATH;
    let Some(payload) = read_json(repo, file, found) else {
        return;
    };
    if let Some(repo_section) = payload.get("repo") {
        if let Some(Value::Str(root)) = repo_section.get("root") {
            check(tree, file, "$.repo.root".into(), root, found);
        }
        for (index, manifest) in strings(repo_section.get("manifests")) {
            check(
                tree,
                file,
                format!("$.repo.manifests[{index}]"),
                manifest,
                found,
            );
        }
    }
    let workspace = |prefix: String, workspace: &Value, found: &mut Vec<_>| {
        if let Some(Value::Str(root)) = workspace.get("root") {
            check(tree, file, format!("{prefix}.root"), root, found);
        }
        if let Some(Value::Str(path)) = workspace.get("manifest").and_then(|m| m.get("path")) {
            check(tree, file, format!("{prefix}.manifest.path"), path, found);
        }
        for (index, member) in strings(workspace.get("members")) {
            check(
                tree,
                file,
                format!("{prefix}.members[{index}]"),
                member,
                found,
            );
        }
    };
    if let Some(Value::Array(workspaces)) = payload.get("workspaces") {
        for (index, item) in workspaces.iter().enumerate() {
            workspace(format!("$.workspaces[{index}]"), item, found);
        }
    }
    if let Some(primary) = payload.get("primary_workspace") {
        workspace("$.primary_workspace".into(), primary, found);
    }
    for key in [
        "areas",
        "entrypoints",
        "caution_zones",
        "generated_paths",
        "dangerous_paths",
    ] {
        let Some(Value::Array(items)) = payload.get(key) else {
            continue;
        };
        let item_is_generated = key == "generated_paths";
        for (index, item) in items.iter().enumerate() {
            let (key, path) = match item {
                Value::Str(path) => (format!("$.{key}[{index}]"), path),
                _ => match item.get("path") {
                    Some(Value::Str(path)) => (format!("$.{key}[{index}].path"), path),
                    _ => continue,
                },
            };
            let start = found.len();
            check(tree, file, key, path, found);
            // Generated output is normally gitignored, so a generated path
            // absent from the tracked tree is fine when it is on disk, and
            // only worth a warning when it is not there yet either.
            if item_is_generated && found.len() > start {
                let finding = found.pop().expect("check pushed one");
                if finding.kind == UnresolvedKind::Missing && !repo.join(&finding.path).exists() {
                    found.push(UnresolvedPathReference {
                        kind: UnresolvedKind::GeneratedNotPresent,
                        ..finding
                    });
                } else if finding.kind != UnresolvedKind::Missing {
                    found.push(finding);
                }
            }
        }
    }
}

/// Relative link targets in `maintainer_markdown`, which is rendered into the
/// root `CLAUDE.md` and so resolves from the repository root.
pub(in crate::path_references) fn agents_references(
    repo: &Path,
    tree: &Tree<'_>,
    found: &mut Vec<UnresolvedPathReference>,
) {
    let file = AGENTS_OVERRIDE_PATH;
    let Some(payload) = read_json(repo, file, found) else {
        return;
    };
    let Some(Value::Str(markdown)) = payload.get("maintainer_markdown") else {
        return;
    };
    for (index, target) in markdown_link_targets(markdown).into_iter().enumerate() {
        check(
            tree,
            file,
            format!("$.maintainer_markdown link {}", index + 1),
            &target,
            found,
        );
    }
}

/// `](target)` destinations that point into the repository: no scheme, no
/// in-page anchor, fragment and title stripped.
pub(in crate::path_references) fn markdown_link_targets(markdown: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut rest = markdown;
    while let Some(start) = rest.find("](") {
        rest = &rest[start + 2..];
        let Some(end) = rest.find(')') else {
            break;
        };
        let target = rest[..end].split_whitespace().next().unwrap_or("");
        rest = &rest[end + 1..];
        let target = target.trim_matches(['<', '>']);
        if target.is_empty()
            || target.starts_with('#')
            || target.contains("://")
            || target.starts_with("mailto:")
        {
            continue;
        }
        let target = target.split('#').next().unwrap_or(target);
        if !target.is_empty() {
            targets.push(target.to_string());
        }
    }
    targets
}
