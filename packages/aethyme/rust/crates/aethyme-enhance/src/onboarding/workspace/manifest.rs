//! Recognizing manifests and their lockfiles.

use super::*;

pub(in crate::onboarding) fn manifest_candidate(
    repo_path: &Path,
    path: &str,
    kind: WorkspaceManifestKind,
) -> Result<ManifestCandidate, String> {
    let root = parent_path(path);
    let mut declares_workspace = kind == WorkspaceManifestKind::Pnpm;
    let mut declared_members = Vec::new();
    let mut excluded_member_paths = Vec::new();
    let mut parsed = true;
    if matches!(
        kind,
        WorkspaceManifestKind::Cargo | WorkspaceManifestKind::Python
    ) {
        match read_text(&repo_path.join(path)).and_then(|text| {
            text.parse::<toml::Value>()
                .map_err(|error| error.to_string())
        }) {
            Ok(document) if kind == WorkspaceManifestKind::Cargo => {
                if let Some(workspace) = document.get("workspace") {
                    declares_workspace = true;
                    declared_members = workspace
                        .get("members")
                        .and_then(toml::Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(toml::Value::as_str)
                        .map(|member| join_repo_path(&root, member))
                        .collect();
                    excluded_member_paths = workspace
                        .get("exclude")
                        .and_then(toml::Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(toml::Value::as_str)
                        .map(str::to_owned)
                        .collect();
                }
            }
            Ok(_) => {}
            Err(_) => parsed = false,
        }
    }
    Ok(ManifestCandidate {
        path: path.into(),
        root,
        kind,
        declares_workspace,
        declared_members,
        excluded_member_paths,
        parsed,
    })
}

pub(in crate::onboarding) fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(in crate::onboarding) fn lockfile_matches(kind: WorkspaceManifestKind, name: &str) -> bool {
    match kind {
        WorkspaceManifestKind::Cargo => name == "Cargo.lock",
        WorkspaceManifestKind::Python => matches!(name, "uv.lock" | "poetry.lock" | "Pipfile.lock"),
        WorkspaceManifestKind::Node | WorkspaceManifestKind::Pnpm => {
            matches!(name, "package-lock.json" | "pnpm-lock.yaml" | "yarn.lock")
        }
        WorkspaceManifestKind::Go => name == "go.sum",
        WorkspaceManifestKind::Composer => name == "composer.lock",
    }
}

pub(in crate::onboarding) fn has_manifest(manifests: &[String], name: &str) -> bool {
    manifests.iter().any(|m| m == name)
}
