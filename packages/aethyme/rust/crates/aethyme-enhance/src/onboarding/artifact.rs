//! Building the onboarding artifact.

use super::*;

/// Build a deterministic onboarding artifact for a repository.
pub fn build_onboarding_artifact(repo_path: &Path) -> Result<Value, String> {
    build_onboarding_artifact_with_optional_overrides(repo_path, None)
}

pub(in crate::onboarding) fn build_onboarding_artifact_with_overrides(
    repo_path: &Path,
    overrides: Value,
) -> Result<Value, String> {
    build_onboarding_artifact_with_optional_overrides(repo_path, Some(overrides))
}

fn build_onboarding_artifact_with_optional_overrides(
    repo_path: &Path,
    overrides: Option<Value>,
) -> Result<Value, String> {
    let repo_path = resolve_path(repo_path);
    let snapshot = snapshot_metadata(&repo_path)?;
    let surface_files = OnboardingFileSnapshot::discover(&repo_path)?;
    let inventory = WorkspaceInventory::discover(&repo_path, &surface_files)?;

    let manifests = inventory.manifests.clone();
    let primary_workspace = inventory.primary();
    let package_manager = primary_workspace
        .map(|workspace| workspace.package_manager.as_str())
        .unwrap_or("unknown");
    let commands = collect_commands(&repo_path, &manifests, package_manager, &inventory)?;
    let primary_commands = primary_commands_map(
        &commands,
        primary_workspace.map(|workspace| workspace.root.as_str()),
    );
    let areas = collect_areas(&surface_files);
    let entrypoints = collect_entrypoints(
        &repo_path,
        &manifests,
        &surface_files,
        &inventory,
        &snapshot.repo_name,
    )?;
    let primary_entrypoints = primary_entrypoints_map(&entrypoints);
    let caution_zones = collect_caution_zones(&surface_files);
    let (generated_paths, dangerous_paths) = collect_path_controls(&surface_files);
    let repo_kind = infer_repo_kind(&repo_path, &manifests, &areas);
    let languages = inventory.languages_primary_first();
    let overrides = overrides.unwrap_or_else(|| load_overrides(&repo_path));
    let mut artifact = obj(vec![
        ("schema_version", Value::str(ONBOARDING_SCHEMA_V2)),
        (
            "repo",
            obj(vec![
                ("name", Value::str(snapshot.repo_name.clone())),
                // The artifact is repository policy that is expected to be
                // committed and consumed from other clones. Never persist the
                // machine-specific checkout path.
                ("root", Value::str(".")),
                ("kind", Value::str(repo_kind)),
                (
                    "languages",
                    Value::Array(languages.iter().map(Value::str).collect()),
                ),
                (
                    "primary_language",
                    languages.first().map(Value::str).unwrap_or(Value::Null),
                ),
                ("package_manager", Value::str(package_manager)),
                (
                    "manifests",
                    Value::Array(manifests.iter().map(|m| Value::str(m.clone())).collect()),
                ),
            ]),
        ),
        (
            "workspaces",
            Value::Array(
                inventory
                    .ranked()
                    .into_iter()
                    .map(|workspace| {
                        workspace_value(workspace, primary_workspace == Some(workspace))
                    })
                    .collect(),
            ),
        ),
        (
            "primary_workspace",
            primary_workspace
                .map(|workspace| workspace_value(workspace, true))
                .unwrap_or(Value::Null),
        ),
        ("commands", Value::Array(commands)),
        ("primary_commands", primary_commands),
        ("areas", Value::Array(areas)),
        ("entrypoints", Value::Array(entrypoints)),
        ("primary_entrypoints", primary_entrypoints),
        ("caution_zones", Value::Array(caution_zones)),
        ("generated_paths", Value::Array(generated_paths)),
        ("dangerous_paths", Value::Array(dangerous_paths)),
        ("navigation_recipes", navigation_recipes()),
        ("summon", summon_policy()),
        (
            "freshness",
            obj(vec![
                ("source_digest", Value::str(snapshot.source_digest)),
                // Commit identity is optional informational provenance, not
                // part of the canonical artifact. Leaving the slot null keeps
                // a commit or rebase from changing generated policy bytes.
                ("source_commit", Value::Null),
                (
                    "source_file_count",
                    Value::Int(snapshot.source_file_count as i128),
                ),
                ("generator", Value::str("deterministic")),
            ]),
        ),
    ]);
    apply_overrides(&mut artifact, &overrides)?;
    let telemetry = generation_telemetry(&artifact, &overrides);
    artifact.set("telemetry", telemetry);
    Ok(artifact)
}
