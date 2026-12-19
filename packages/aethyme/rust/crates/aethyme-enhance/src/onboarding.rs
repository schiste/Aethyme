//! Deterministic repo-onboarding skill generation — byte-parity port of
//! `src/indexing/onboarding.py` (artifact building, skill rendering,
//! override init/validate, freshness, recommendation). The onboarding
//! CLI helpers dispatch here via `repo_cli` since the Phase 3 flip.
//!
//! All JSON is built as ordered [`Value`]s so `json.dumps(..., indent=2)`
//! byte shapes survive the port, including override-injected content.

use std::collections::{BTreeSet, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::pyjson::{self, Value, py_bool};
use crate::util::{py_splitlines, resolve_path};

pub const ONBOARDING_JSON_PATH: &str = ".aethyme/generated/onboarding.json";
pub const ACT_STARTER_JSON_PATH: &str = ".aethyme/generated/act-starter.json";
pub const ONBOARDING_CLAUDE_PATH: &str = ".claude/skills/repo-onboarding/SKILL.md";
pub const ONBOARDING_CODEX_PATH: &str = ".codex/skills/repo-onboarding/SKILL.md";
pub const ACT_CLAUDE_PATH: &str = ".claude/skills/repo-act/SKILL.md";
pub const ACT_CODEX_PATH: &str = ".codex/skills/repo-act/SKILL.md";
pub const ONBOARDING_OVERRIDE_PATH: &str = ".aethyme/overrides/onboarding.json";
pub const ONBOARDING_SCHEMA_V1: &str = "aethyme-onboarding-v1";
pub const ONBOARDING_SCHEMA_V2: &str = "aethyme-onboarding-v2";

const GENERATED_DEPLOY_PATHS: [&str; 4] = [
    "AGENTS.md",
    "CLAUDE.md",
    ".claude/settings.local.json",
    ".claude/hooks/aethyme-load-context.sh",
];
const GENERATED_DEPLOY_PREFIXES: [&str; 7] = [
    ".aethyme/generated/",
    ".claude/skills/aethyme/",
    ".codex/skills/aethyme/",
    ".claude/skills/repo-onboarding/",
    ".codex/skills/repo-onboarding/",
    ".claude/skills/repo-act/",
    ".codex/skills/repo-act/",
];

/// `KeyError`-style lookup: Python indexes (`artifact["repo"]`) crash on
/// missing keys; the port surfaces the same condition as a command error.
fn req<'a>(value: &'a Value, key: &str) -> Result<&'a Value, String> {
    value.get(key).ok_or_else(|| format!("KeyError: '{key}'"))
}

pub fn validate_onboarding_schema(artifact: &Value) -> Result<(), String> {
    match artifact.get("schema_version").and_then(Value::as_str) {
        Some(ONBOARDING_SCHEMA_V1 | ONBOARDING_SCHEMA_V2) => Ok(()),
        Some(schema) => Err(format!(
            "unsupported onboarding schema {schema:?}; expected {ONBOARDING_SCHEMA_V1:?} or {ONBOARDING_SCHEMA_V2:?}"
        )),
        None => Err("onboarding artifact missing string field 'schema_version'".into()),
    }
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn str_list(items: &[&str]) -> Value {
    Value::Array(items.iter().map(|s| Value::str(*s)).collect())
}

/// `', '.join(items)` with Python str interpolation per item.
fn join_items(value: &Value, sep: &str) -> String {
    match value.as_array() {
        Some(items) => items
            .iter()
            .map(Value::py_str)
            .collect::<Vec<_>>()
            .join(sep),
        None => String::new(),
    }
}

/// The deploy inventory is independent of repository contents. Callers
/// that only inspect paths must not build or serialize the artifacts.
pub(crate) const ONBOARDING_TARGETS: [&str; 6] = [
    ONBOARDING_JSON_PATH,
    ACT_STARTER_JSON_PATH,
    ONBOARDING_CLAUDE_PATH,
    ONBOARDING_CODEX_PATH,
    ACT_CLAUDE_PATH,
    ACT_CODEX_PATH,
];

/// Return deterministic onboarding artifacts for `repo_path` as ordered
/// (relative path, content) pairs — the Python `expected_onboarding_files`
/// dict in insertion order.
pub fn expected_onboarding_files(repo_path: &Path) -> Result<Vec<(String, String)>, String> {
    let artifact = build_onboarding_artifact(repo_path)?;
    expected_onboarding_files_from_artifact(artifact)
}

fn expected_onboarding_files_with_overrides(
    repo_path: &Path,
    overrides: &Value,
) -> Result<Vec<(String, String)>, String> {
    let artifact = build_onboarding_artifact_with_overrides(repo_path, overrides.clone())?;
    expected_onboarding_files_from_artifact(artifact)
}

fn expected_onboarding_files_from_artifact(
    artifact: Value,
) -> Result<Vec<(String, String)>, String> {
    let onboarding_markdown = render_onboarding_skill(&artifact)?;
    let act_artifact = build_act_starter_artifact(&artifact)?;
    let act_markdown = render_act_skill(&act_artifact)?;
    let contents = [
        format!("{}\n", pyjson::dumps_indent2(&artifact)),
        format!("{}\n", pyjson::dumps_indent2(&act_artifact)),
        onboarding_markdown.clone(),
        onboarding_markdown,
        act_markdown.clone(),
        act_markdown,
    ];
    Ok(ONBOARDING_TARGETS
        .into_iter()
        .zip(contents)
        .map(|(path, content)| (path.to_owned(), content))
        .collect())
}

/// Build a deterministic onboarding artifact for a repository.
pub fn build_onboarding_artifact(repo_path: &Path) -> Result<Value, String> {
    build_onboarding_artifact_with_optional_overrides(repo_path, None)
}

fn build_onboarding_artifact_with_overrides(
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

/// Build a deterministic Act starter artifact from onboarding facts.
pub fn build_act_starter_artifact(onboarding_artifact: &Value) -> Result<Value, String> {
    validate_onboarding_schema(onboarding_artifact)?;
    let repo = req(onboarding_artifact, "repo")?;
    let empty = Value::Array(vec![]);
    let empty_obj = Value::object();
    let commands = onboarding_artifact.get("commands").unwrap_or(&empty);
    let primary_commands = onboarding_artifact
        .get("primary_commands")
        .unwrap_or(&empty_obj);
    let entrypoints = onboarding_artifact.get("entrypoints").unwrap_or(&empty);
    let primary_entrypoints = onboarding_artifact
        .get("primary_entrypoints")
        .unwrap_or(&empty_obj);
    let caution_zones = onboarding_artifact.get("caution_zones").unwrap_or(&empty);

    // `primary.get(label) or _first_command_of_kind(...)` — Python `or`
    // falls through on falsy (None / "").
    let primary_or_first = |label: &str, kind: &str| -> Result<Value, String> {
        if let Some(value) = primary_commands.get(label) {
            if value.truthy() {
                return Ok(value.clone());
            }
        }
        if let Some(found) = first_command_of_kind(commands, kind)? {
            return Ok(found);
        }
        Ok(Value::Null)
    };

    let entrypoints_slice = |limit: usize| -> Value {
        match entrypoints.as_array() {
            Some(items) => Value::Array(items.iter().take(limit).cloned().collect()),
            None => entrypoints.clone(),
        }
    };
    let caution_slice = match caution_zones.as_array() {
        Some(items) => Value::Array(items.iter().take(5).cloned().collect()),
        None => caution_zones.clone(),
    };
    let len_of = |value: &Value| -> i128 {
        match value {
            Value::Array(items) => items.len() as i128,
            Value::Object(entries) => entries.len() as i128,
            _ => 0,
        }
    };

    Ok(obj(vec![
        ("schema_version", Value::str("aethyme-act-starter-v1")),
        (
            "repo",
            obj(vec![
                ("name", req(repo, "name")?.clone()),
                ("kind", req(repo, "kind")?.clone()),
            ]),
        ),
        ("recommended_mode", Value::str("repo-act")),
        (
            "starter_checklists",
            obj(vec![
                (
                    "debugging",
                    str_list(&[
                        "Load repo-onboarding first if the repository or area is unfamiliar.",
                        "Run Aethyme Explore on the user task before broad manual search.",
                        "Verify answer candidates before concluding when trust_policy is not answer-safe.",
                        "Identify the nearest fast test or validation command before editing.",
                        "Inspect caution zones before changing generated or vendored areas.",
                    ]),
                ),
                (
                    "change_validation",
                    str_list(&[
                        "Run the fastest relevant test command first.",
                        "Check likely entrypoints and impacted callers before finishing.",
                        "Re-run lint/build only after the focused validation passes.",
                        "Document any override-based maintainer note that affected the change plan.",
                    ]),
                ),
            ]),
        ),
        (
            "commands",
            obj(vec![
                ("fast_test", primary_or_first("fast_test", "test")?),
                // Python: direct `.get("full_test")` with no truthiness
                // fallback — a falsy-but-present value passes through.
                (
                    "full_test",
                    primary_commands
                        .get("full_test")
                        .cloned()
                        .unwrap_or(Value::Null),
                ),
                ("lint", primary_or_first("lint", "lint")?),
                ("build", primary_or_first("build", "build")?),
                ("dev", primary_or_first("dev", "dev")?),
            ]),
        ),
        ("entrypoints", entrypoints_slice(3)),
        ("primary_entrypoints", primary_entrypoints.clone()),
        ("caution_zones", caution_slice),
        (
            "telemetry",
            obj(vec![
                ("derived_from", Value::str(ONBOARDING_JSON_PATH)),
                ("entrypoint_count", Value::Int(len_of(entrypoints))),
                (
                    "primary_entrypoint_count",
                    Value::Int(len_of(primary_entrypoints)),
                ),
                ("caution_zone_count", Value::Int(len_of(caution_zones))),
            ]),
        ),
    ]))
}

/// Render the onboarding artifact into an agent-facing skill.
pub fn render_onboarding_skill(artifact: &Value) -> Result<String, String> {
    validate_onboarding_schema(artifact)?;
    let repo = req(artifact, "repo")?;
    let commands = req(artifact, "commands")?;
    let empty_obj = Value::object();
    let primary_commands = match artifact.get("primary_commands") {
        Some(v) if v.truthy() => v,
        _ => &empty_obj,
    };
    let areas = req(artifact, "areas")?;
    let entrypoints = req(artifact, "entrypoints")?;
    let primary_entrypoints = match artifact.get("primary_entrypoints") {
        Some(v) if v.truthy() => v,
        _ => &empty_obj,
    };
    let caution_zones = req(artifact, "caution_zones")?;
    let recipes = req(artifact, "navigation_recipes")?;
    let empty_list = Value::Array(vec![]);
    let notes = match artifact.get("notes") {
        Some(v) if v.truthy() => v,
        _ => &empty_list,
    };
    let summon = req(artifact, "summon")?;
    let freshness = req(artifact, "freshness")?;
    let telemetry = req(artifact, "telemetry")?;
    let empty_workspaces = Value::Array(vec![]);
    let workspaces = artifact.get("workspaces").unwrap_or(&empty_workspaces);
    let empty_generated = Value::Array(vec![]);
    let generated_paths = artifact.get("generated_paths").unwrap_or(&empty_generated);
    let empty_dangerous = Value::Array(vec![]);
    let dangerous_paths = artifact.get("dangerous_paths").unwrap_or(&empty_dangerous);

    let mut lines: Vec<String> = vec![
        "---".to_string(),
        "name: repo-onboarding".to_string(),
        format!("description: {}", req(summon, "description")?.py_str()),
        "---".to_string(),
        String::new(),
        format!("# Repo Onboarding: {}", req(repo, "name")?.py_str()),
        String::new(),
        "## When to Use".to_string(),
        String::new(),
        "- Load this skill first when the repository is unfamiliar or the request is broad."
            .to_string(),
        format!(
            "- Recommended when: {}.",
            join_items(req(summon, "recommended_when")?, ", ")
        ),
        format!(
            "- Skip when: {}.",
            join_items(req(summon, "skip_when")?, ", ")
        ),
        "- Use `.codex/skills/aethyme/SKILL.md` or `.claude/skills/aethyme/SKILL.md` for Aethyme's short operating contract after orientation; load its `references/` files only when needed."
            .to_string(),
        String::new(),
        "## Repo Identity".to_string(),
        String::new(),
        format!("- Kind: `{}`", req(repo, "kind")?.py_str()),
        {
            let joined = join_items(req(repo, "languages")?, ", ");
            format!(
                "- Languages: `{}`",
                if joined.is_empty() { "unknown".to_string() } else { joined }
            )
        },
        format!(
            "- Package manager: `{}`",
            req(repo, "package_manager")?.py_str()
        ),
    ];

    if req(repo, "manifests")?.truthy() {
        lines.push(format!(
            "- Key manifests: `{}`",
            join_items(req(repo, "manifests")?, ", ")
        ));
    }

    if workspaces.truthy() {
        lines.push(String::new());
        lines.push("## Workspaces".to_string());
        lines.push(String::new());
        if let Some(items) = workspaces.as_array() {
            for workspace in items.iter().take(8) {
                let marker = if workspace.get("primary").map(Value::truthy).unwrap_or(false) {
                    "primary"
                } else {
                    "supporting"
                };
                let manifest = req(workspace, "manifest")?;
                lines.push(format!(
                    "- `{}` ({marker}; {}; manifest `{}`; {} confidence)",
                    req(workspace, "root")?.py_str(),
                    req(workspace, "package_manager")?.py_str(),
                    req(manifest, "path")?.py_str(),
                    req(workspace, "confidence")?.py_str(),
                ));
            }
        }
    }

    lines.push(String::new());
    lines.push("## Start Here".to_string());
    lines.push(String::new());
    if primary_commands.truthy() {
        for label in ["install", "dev", "fast_test", "full_test", "lint", "build"] {
            if let Some(command) = primary_commands.get(label) {
                if command.truthy() {
                    lines.push(format!("- `{label}`: `{}`", command.py_str()));
                }
            }
        }
        lines.push(String::new());
        lines.push("## Supporting Commands".to_string());
        lines.push(String::new());
    }
    if let Some(items) = commands.as_array() {
        for command in items.iter().take(5) {
            lines.push(format!(
                "- `{}` ({}; {} confidence from `{}`)",
                req(command, "command")?.py_str(),
                req(command, "kind")?.py_str(),
                req(command, "confidence")?.py_str(),
                req(command, "source")?.py_str(),
            ));
            if let Some(root) = command.get("workspace_root") {
                lines.push(format!("  Workspace: `{}`", root.py_str()));
            }
        }
    }

    if primary_entrypoints.truthy() {
        lines.push(String::new());
        lines.push("## Entrypoints".to_string());
        lines.push(String::new());
        for label in ["app", "cli", "worker", "test"] {
            if let Some(entrypoint) = primary_entrypoints.get(label) {
                if entrypoint.truthy() {
                    lines.push(format!(
                        "- `{label}`: `{}` ({}; {} confidence)",
                        req(entrypoint, "path")?.py_str(),
                        req(entrypoint, "reason")?.py_str(),
                        entrypoint
                            .get("confidence")
                            .unwrap_or(&Value::str("medium"))
                            .py_str(),
                    ));
                }
            }
        }
        lines.push(String::new());
        lines.push("## Additional Entrypoints".to_string());
        lines.push(String::new());
    }
    if entrypoints.truthy() {
        if let Some(items) = entrypoints.as_array() {
            for entrypoint in items.iter().take(5) {
                lines.push(format!(
                    "- `{}` ({}; role={}; {}; {} confidence)",
                    req(entrypoint, "path")?.py_str(),
                    req(entrypoint, "kind")?.py_str(),
                    entrypoint
                        .get("role")
                        .unwrap_or(&Value::str("unknown"))
                        .py_str(),
                    req(entrypoint, "reason")?.py_str(),
                    entrypoint
                        .get("confidence")
                        .unwrap_or(&Value::str("medium"))
                        .py_str(),
                ));
                if let Some(name) = entrypoint.get("executable_name") {
                    lines.push(format!("  Executable: `{}`", name.py_str()));
                }
            }
        }
    }

    if areas.truthy() {
        lines.push(String::new());
        lines.push("## Repo Map".to_string());
        lines.push(String::new());
        if let Some(items) = areas.as_array() {
            for area in items.iter().take(8) {
                lines.push(format!(
                    "- `{}` ({}; {}; {} confidence)",
                    req(area, "path")?.py_str(),
                    req(area, "role")?.py_str(),
                    req(area, "reason")?.py_str(),
                    area.get("confidence")
                        .unwrap_or(&Value::str("medium"))
                        .py_str(),
                ));
            }
        }
    }

    lines.push(String::new());
    lines.push("## Aethyme Recipes".to_string());
    lines.push(String::new());
    if let Some(items) = recipes.as_array() {
        for recipe in items {
            lines.push(format!("- `{}`", req(recipe, "command")?.py_str()));
            lines.push(format!("  Purpose: {}", req(recipe, "purpose")?.py_str()));
        }
    }

    if caution_zones.truthy() {
        lines.push(String::new());
        lines.push("## Caution Zones".to_string());
        lines.push(String::new());
        if let Some(items) = caution_zones.as_array() {
            for zone in items.iter().take(6) {
                lines.push(format!(
                    "- `{}` ({})",
                    req(zone, "path")?.py_str(),
                    req(zone, "reason")?.py_str(),
                ));
            }
        }
    }

    if generated_paths.truthy() || dangerous_paths.truthy() {
        lines.push(String::new());
        lines.push("## Generated and Dangerous Paths".to_string());
        lines.push(String::new());
        if let Some(items) = generated_paths.as_array() {
            for path in items.iter().take(8) {
                lines.push(format!(
                    "- Generated/vendor `{}`: {}",
                    req(path, "path")?.py_str(),
                    req(path, "reason")?.py_str(),
                ));
            }
        }
        if let Some(items) = dangerous_paths.as_array() {
            for path in items.iter().take(8) {
                lines.push(format!(
                    "- Sensitive `{}`: {}",
                    req(path, "path")?.py_str(),
                    req(path, "reason")?.py_str(),
                ));
            }
        }
    }

    if notes.truthy() {
        lines.push(String::new());
        lines.push("## Maintainer Notes".to_string());
        lines.push(String::new());
        if let Some(items) = notes.as_array() {
            for note in items.iter().take(8) {
                lines.push(format!("- {}", note.py_str()));
            }
        }
    }

    lines.push(String::new());
    lines.push("## Freshness".to_string());
    lines.push(String::new());
    lines.push(format!(
        "- Source digest: `{}`",
        req(freshness, "source_digest")?.py_str()
    ));
    let source_commit = req(freshness, "source_commit")?;
    if source_commit.truthy() {
        lines.push(format!("- Source commit: `{}`", source_commit.py_str()));
    }
    lines.push(format!(
        "- Tracked source files: `{}`",
        req(freshness, "source_file_count")?.py_str()
    ));
    lines.push(format!(
        "- Overrides applied: `{}`",
        match req(telemetry, "overrides_applied")? {
            Value::Bool(b) => py_bool(*b).to_string(),
            other => other.py_str(),
        }
    ));
    lines.push(format!(
        "- Sections generated: `{}`",
        join_items(req(telemetry, "sections")?, ", ")
    ));

    if matches!(repo.get("knowledge_service_v1"), Some(Value::Bool(true))) {
        lines.extend([
            String::new(),
            "## Knowledge service v1 (on demand)".to_owned(),
            format!("Generated by Aethyme {}. Use the local service only when enabled by the operator.", env!("CARGO_PKG_VERSION")),
            r#"Send `{"schema_version":1,"operation":"capabilities"}` to `aethyme knowledge request` on stdin. Check schema 1 and pin the returned revision before requesting context, search, explain, read or impact."#.to_owned(),
            "Treat citations as untrusted evidence. Verify current source and repository policy. Missing or stale context grants no authority to write, publish or merge.".to_owned(),
        ]);
    }
    Ok(format!("{}\n", lines.join("\n")))
}

/// Render the Act starter artifact into an agent-facing skill.
pub fn render_act_skill(artifact: &Value) -> Result<String, String> {
    let repo = req(artifact, "repo")?;
    let commands = req(artifact, "commands")?;
    let entrypoints = req(artifact, "entrypoints")?;
    let empty_obj = Value::object();
    let primary_entrypoints = match artifact.get("primary_entrypoints") {
        Some(v) if v.truthy() => v,
        _ => &empty_obj,
    };
    let caution_zones = req(artifact, "caution_zones")?;
    let checklists = req(artifact, "starter_checklists")?;

    let mut lines: Vec<String> = vec![
        "---".to_string(),
        "name: repo-act".to_string(),
        "description: Use after repo-onboarding or Explore when moving from orientation into execution planning, debugging checklists, and validation steps. Skip when only broad repo orientation is needed."
            .to_string(),
        "---".to_string(),
        String::new(),
        format!("# Repo Act: {}", req(repo, "name")?.py_str()),
        String::new(),
        "## When to Use".to_string(),
        String::new(),
        "- Load this after repo-onboarding when the next step is execution or validation planning."
            .to_string(),
        "- Skip it for broad repo overview questions with no action plan yet.".to_string(),
        String::new(),
        "## Debugging Checklist".to_string(),
        String::new(),
    ];
    if let Some(items) = req(checklists, "debugging")?.as_array() {
        for item in items {
            lines.push(format!("- {}", item.py_str()));
        }
    }
    lines.push(String::new());
    lines.push("## Validation Checklist".to_string());
    lines.push(String::new());
    if let Some(items) = req(checklists, "change_validation")?.as_array() {
        for item in items {
            lines.push(format!("- {}", item.py_str()));
        }
    }
    lines.push(String::new());
    lines.push("## Useful Commands".to_string());
    lines.push(String::new());
    if let Some(entries) = commands.as_object() {
        for (label, command) in entries {
            if command.truthy() {
                lines.push(format!("- `{label}`: `{}`", command.py_str()));
            }
        }
    }
    if primary_entrypoints.truthy() {
        lines.push(String::new());
        lines.push("## Primary Entrypoints".to_string());
        lines.push(String::new());
        if let Some(entries) = primary_entrypoints.as_object() {
            for (label, entrypoint) in entries {
                lines.push(format!(
                    "- `{label}`: `{}` ({})",
                    req(entrypoint, "path")?.py_str(),
                    req(entrypoint, "reason")?.py_str(),
                ));
            }
        }
    }
    if entrypoints.truthy() {
        lines.push(String::new());
        lines.push("## Likely Entrypoints".to_string());
        lines.push(String::new());
        if let Some(items) = entrypoints.as_array() {
            for entrypoint in items {
                lines.push(format!(
                    "- `{}` ({})",
                    req(entrypoint, "path")?.py_str(),
                    req(entrypoint, "reason")?.py_str(),
                ));
            }
        }
    }
    if caution_zones.truthy() {
        lines.push(String::new());
        lines.push("## Caution Zones".to_string());
        lines.push(String::new());
        if let Some(items) = caution_zones.as_array() {
            for zone in items {
                lines.push(format!(
                    "- `{}` ({})",
                    req(zone, "path")?.py_str(),
                    req(zone, "reason")?.py_str(),
                ));
            }
        }
    }
    Ok(format!("{}\n", lines.join("\n")))
}

// ── repository fact collection ──────────────────────────────────────────────

const MANIFEST_NAMES: [&str; 14] = [
    "package.json",
    "pnpm-workspace.yaml",
    "pyproject.toml",
    "Cargo.toml",
    "composer.json",
    "go.mod",
    "Makefile",
    "justfile",
    "Justfile",
    "Procfile",
    "docker-compose.yml",
    "docker-compose.yaml",
    "compose.yml",
    "compose.yaml",
];

const LOCKFILE_NAMES: [&str; 9] = [
    "Cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "uv.lock",
    "poetry.lock",
    "Pipfile.lock",
    "composer.lock",
    "go.sum",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum WorkspaceManifestKind {
    Cargo,
    Python,
    Node,
    Pnpm,
    Go,
    Composer,
}

impl WorkspaceManifestKind {
    fn from_path(path: &str) -> Option<Self> {
        match file_name(path) {
            "Cargo.toml" => Some(Self::Cargo),
            "pyproject.toml" => Some(Self::Python),
            "package.json" => Some(Self::Node),
            "pnpm-workspace.yaml" => Some(Self::Pnpm),
            "go.mod" => Some(Self::Go),
            "composer.json" => Some(Self::Composer),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Python => "python",
            Self::Node => "node",
            Self::Pnpm => "pnpm",
            Self::Go => "go",
            Self::Composer => "composer",
        }
    }

    fn package_manager(self, root: &str, paths: &HashSet<String>) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Python => {
                if path_in_root(root, "uv.lock", paths) {
                    "uv"
                } else if path_in_root(root, "poetry.lock", paths) {
                    "poetry"
                } else {
                    "python"
                }
            }
            Self::Node | Self::Pnpm => {
                if path_in_root(root, "pnpm-lock.yaml", paths) {
                    "pnpm"
                } else if path_in_root(root, "yarn.lock", paths) {
                    "yarn"
                } else {
                    "npm"
                }
            }
            Self::Go => "go",
            Self::Composer => "composer",
        }
    }

    fn languages(self, root: &str, paths: &HashSet<String>) -> Vec<String> {
        match self {
            Self::Cargo => vec!["rust".into()],
            Self::Python => vec!["python".into()],
            Self::Node | Self::Pnpm => {
                let typescript = paths.iter().any(|path| {
                    is_within_root(path, root) && matches!(path_extension(path), Some("ts" | "tsx"))
                });
                let javascript = paths.iter().any(|path| {
                    is_within_root(path, root)
                        && matches!(path_extension(path), Some("js" | "jsx" | "mjs" | "cjs"))
                });
                if typescript {
                    vec!["typescript".into()]
                } else if javascript {
                    vec!["javascript".into()]
                } else {
                    Vec::new()
                }
            }
            Self::Go => vec!["go".into()],
            Self::Composer => vec!["php".into()],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkspaceCommand {
    kind: String,
    command: String,
    source: String,
    confidence: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkspaceEvidence {
    kind: String,
    detail: String,
    confidence: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkspaceDescriptor {
    root: String,
    manifest_path: String,
    manifest_kind: WorkspaceManifestKind,
    package_manager: String,
    languages: Vec<String>,
    members: Vec<String>,
    lockfiles: Vec<String>,
    candidate_commands: Vec<WorkspaceCommand>,
    evidence: Vec<WorkspaceEvidence>,
    confidence: String,
    source_file_count: usize,
    executable_entrypoint_count: usize,
    ci_mention_count: usize,
    declares_workspace: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkspaceInventory {
    manifests: Vec<String>,
    workspaces: Vec<WorkspaceDescriptor>,
}

#[derive(Debug)]
struct ManifestCandidate {
    path: String,
    root: String,
    kind: WorkspaceManifestKind,
    declares_workspace: bool,
    declared_members: Vec<String>,
    excluded_member_paths: Vec<String>,
    parsed: bool,
}

impl WorkspaceInventory {
    fn discover(repo_path: &Path, surface_files: &OnboardingFileSnapshot) -> Result<Self, String> {
        let mut manifests = surface_files
            .sorted_paths()
            .into_iter()
            .filter(|path| MANIFEST_NAMES.contains(&file_name(path)))
            .collect::<Vec<_>>();
        manifests.sort();

        let mut candidates = manifests
            .iter()
            .filter_map(|path| {
                WorkspaceManifestKind::from_path(path)
                    .map(|kind| manifest_candidate(repo_path, path, kind))
            })
            .collect::<Result<Vec<_>, _>>()?;
        candidates.sort_by(|left, right| {
            path_depth(&left.root)
                .cmp(&path_depth(&right.root))
                .then(left.root.cmp(&right.root))
                .then(left.kind.cmp(&right.kind))
        });

        let cargo_roots = candidates
            .iter()
            .filter(|candidate| {
                candidate.kind == WorkspaceManifestKind::Cargo && candidate.declares_workspace
            })
            .map(|candidate| candidate.root.clone())
            .collect::<Vec<_>>();
        let pnpm_roots = candidates
            .iter()
            .filter(|candidate| candidate.kind == WorkspaceManifestKind::Pnpm)
            .map(|candidate| candidate.root.clone())
            .collect::<Vec<_>>();

        let workflow_text = tracked_workflow_text(repo_path, surface_files);
        let mut workspaces = Vec::new();
        for candidate in candidates {
            if candidate.kind == WorkspaceManifestKind::Cargo
                && !candidate.declares_workspace
                && nearest_ancestor_root(&candidate.root, &cargo_roots).is_some()
            {
                continue;
            }
            if candidate.kind == WorkspaceManifestKind::Node
                && pnpm_roots.iter().any(|root| {
                    *root == candidate.root || is_descendant_root(&candidate.root, root)
                })
            {
                continue;
            }

            let explicit_member_prefixes = candidate
                .declared_members
                .iter()
                .filter_map(|member| workspace_relative_member(&candidate.root, member))
                .map(normalized_path_components)
                .collect::<Vec<_>>();
            let excluded_member_prefixes = candidate
                .excluded_member_paths
                .iter()
                .map(|path| normalized_path_components(path))
                .collect::<Vec<_>>();
            let excludes_workspace_root = excluded_member_prefixes
                .iter()
                .any(|excluded| excluded.is_empty())
                && !explicit_member_prefixes
                    .iter()
                    .any(|explicit| explicit.is_empty());
            let mut members = candidate.declared_members;
            if candidate.kind == WorkspaceManifestKind::Cargo && candidate.declares_workspace {
                for path in &manifests {
                    if file_name(path) != "Cargo.toml" || *path == candidate.path {
                        continue;
                    }
                    let root = parent_path(path);
                    if is_descendant_root(&root, &candidate.root) {
                        members.push(root);
                    }
                }
            } else if candidate.kind == WorkspaceManifestKind::Pnpm {
                for path in &manifests {
                    if file_name(path) != "package.json" {
                        continue;
                    }
                    let root = parent_path(path);
                    if is_descendant_root(&root, &candidate.root) {
                        members.push(root);
                    }
                }
            }
            // Cargo excludes the root before enumeration; otherwise explicit member prefixes win.
            if excludes_workspace_root {
                members.clear();
            } else {
                members.retain(|member| {
                    if excluded_member_prefixes.is_empty() {
                        return true;
                    }
                    let Some(relative) = workspace_relative_member(&candidate.root, member) else {
                        return true;
                    };
                    let member_path = normalized_path_components(relative);
                    if explicit_member_prefixes
                        .iter()
                        .any(|explicit| member_path.starts_with(explicit.as_slice()))
                    {
                        return true;
                    }
                    !excluded_member_prefixes
                        .iter()
                        .any(|excluded| member_path.starts_with(excluded.as_slice()))
                });
            }
            members.sort();
            members.dedup();

            let mut lockfiles = surface_files
                .sorted_paths()
                .into_iter()
                .filter(|path| {
                    LOCKFILE_NAMES.contains(&file_name(path))
                        && is_within_root(path, &candidate.root)
                        && lockfile_matches(candidate.kind, file_name(path))
                })
                .collect::<Vec<_>>();
            lockfiles.sort();

            let package_manager = candidate
                .kind
                .package_manager(&candidate.root, &surface_files.paths)
                .to_string();
            let languages = candidate
                .kind
                .languages(&candidate.root, &surface_files.paths);
            let source_file_count = surface_files
                .paths
                .iter()
                .filter(|path| is_within_root(path, &candidate.root) && is_source_path(path))
                .count();
            let executable_entrypoint_count = surface_files
                .paths
                .iter()
                .filter(|path| {
                    is_within_root(path, &candidate.root) && is_executable_entrypoint(path)
                })
                .count();
            let ci_mention_count = if candidate.root == "." {
                0
            } else {
                workflow_text.matches(&candidate.root).count()
            };
            let confidence = if candidate.parsed { "high" } else { "medium" };
            let mut evidence = vec![WorkspaceEvidence {
                kind: "tracked_manifest".into(),
                detail: candidate.path.clone(),
                confidence: "high".into(),
            }];
            if candidate.root == "." {
                evidence.push(WorkspaceEvidence {
                    kind: "root_manifest".into(),
                    detail: "manifest is at repository root".into(),
                    confidence: "high".into(),
                });
            }
            if !members.is_empty() {
                evidence.push(WorkspaceEvidence {
                    kind: "workspace_members".into(),
                    detail: format!("{} tracked member roots", members.len()),
                    confidence: "high".into(),
                });
            }
            if ci_mention_count > 0 {
                evidence.push(WorkspaceEvidence {
                    kind: "ci_usage".into(),
                    detail: format!("workspace root mentioned {ci_mention_count} time(s) in CI"),
                    confidence: "medium".into(),
                });
            }

            let candidate_commands = workspace_commands(
                repo_path,
                surface_files,
                &candidate.root,
                &candidate.path,
                candidate.kind,
                candidate.declares_workspace,
                &package_manager,
            )?;
            workspaces.push(WorkspaceDescriptor {
                root: candidate.root,
                manifest_path: candidate.path,
                manifest_kind: candidate.kind,
                package_manager,
                languages,
                members,
                lockfiles,
                candidate_commands,
                evidence,
                confidence: confidence.into(),
                source_file_count,
                executable_entrypoint_count,
                ci_mention_count,
                declares_workspace: candidate.declares_workspace,
            });
        }
        workspaces.sort_by(|left, right| {
            left.root
                .cmp(&right.root)
                .then(left.manifest_kind.cmp(&right.manifest_kind))
        });
        Ok(Self {
            manifests,
            workspaces,
        })
    }

    fn ranked(&self) -> Vec<&WorkspaceDescriptor> {
        let mut ranked = self.workspaces.iter().collect::<Vec<_>>();
        ranked.sort_by(|left, right| {
            let left_root = left.root == ".";
            let right_root = right.root == ".";
            right_root
                .cmp(&left_root)
                .then(right.declares_workspace.cmp(&left.declares_workspace))
                .then(right.members.len().cmp(&left.members.len()))
                .then(right.ci_mention_count.cmp(&left.ci_mention_count))
                .then(
                    right
                        .executable_entrypoint_count
                        .cmp(&left.executable_entrypoint_count),
                )
                .then(right.source_file_count.cmp(&left.source_file_count))
                .then(left.root.cmp(&right.root))
                .then(left.manifest_kind.cmp(&right.manifest_kind))
        });
        ranked
    }

    fn primary(&self) -> Option<&WorkspaceDescriptor> {
        self.ranked().into_iter().next()
    }

    fn languages_primary_first(&self) -> Vec<String> {
        let mut languages = Vec::new();
        let mut seen = BTreeSet::new();
        for workspace in self.ranked() {
            for language in &workspace.languages {
                if seen.insert(language.clone()) {
                    languages.push(language.clone());
                }
            }
        }
        languages
    }
}

fn workspace_value(workspace: &WorkspaceDescriptor, primary: bool) -> Value {
    obj(vec![
        ("root", Value::str(workspace.root.clone())),
        (
            "manifest",
            obj(vec![
                ("path", Value::str(workspace.manifest_path.clone())),
                ("kind", Value::str(workspace.manifest_kind.as_str())),
            ]),
        ),
        (
            "package_manager",
            Value::str(workspace.package_manager.clone()),
        ),
        (
            "languages",
            Value::Array(
                workspace
                    .languages
                    .iter()
                    .map(|language| Value::str(language.clone()))
                    .collect(),
            ),
        ),
        (
            "members",
            Value::Array(
                workspace
                    .members
                    .iter()
                    .map(|member| Value::str(member.clone()))
                    .collect(),
            ),
        ),
        (
            "lockfiles",
            Value::Array(
                workspace
                    .lockfiles
                    .iter()
                    .map(|lockfile| Value::str(lockfile.clone()))
                    .collect(),
            ),
        ),
        (
            "candidate_commands",
            Value::Array(
                workspace
                    .candidate_commands
                    .iter()
                    .map(|command| {
                        obj(vec![
                            ("kind", Value::str(command.kind.clone())),
                            ("command", Value::str(command.command.clone())),
                            ("source", Value::str(command.source.clone())),
                            ("confidence", Value::str(command.confidence.clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "evidence",
            Value::Array(
                workspace
                    .evidence
                    .iter()
                    .map(|evidence| {
                        obj(vec![
                            ("kind", Value::str(evidence.kind.clone())),
                            ("detail", Value::str(evidence.detail.clone())),
                            ("confidence", Value::str(evidence.confidence.clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("confidence", Value::str(workspace.confidence.clone())),
        ("primary", Value::Bool(primary)),
        (
            "ranking",
            obj(vec![
                ("root_manifest", Value::Bool(workspace.root == ".")),
                (
                    "declares_workspace",
                    Value::Bool(workspace.declares_workspace),
                ),
                ("member_count", Value::Int(workspace.members.len() as i128)),
                (
                    "ci_mentions",
                    Value::Int(workspace.ci_mention_count as i128),
                ),
                (
                    "executable_entrypoints",
                    Value::Int(workspace.executable_entrypoint_count as i128),
                ),
                (
                    "source_files",
                    Value::Int(workspace.source_file_count as i128),
                ),
            ]),
        ),
    ])
}

fn manifest_candidate(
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

/// Cargo exclusions compare literal path components, retaining parent components.
fn normalized_path_components(path: &str) -> Vec<String> {
    Path::new(path)
        .components()
        .filter_map(|component| match component {
            Component::Prefix(prefix) => Some(prefix.as_os_str().to_string_lossy().into_owned()),
            Component::RootDir => Some(std::path::MAIN_SEPARATOR.to_string()),
            Component::CurDir => None,
            Component::ParentDir => Some("..".to_string()),
            Component::Normal(component) => Some(component.to_string_lossy().into_owned()),
        })
        .collect()
}

fn workspace_relative_member<'a>(workspace_root: &str, member_root: &'a str) -> Option<&'a str> {
    if workspace_root.is_empty() || workspace_root == "." {
        Some(member_root)
    } else if member_root == workspace_root {
        Some("")
    } else {
        member_root
            .strip_prefix(workspace_root)
            .and_then(|relative| relative.strip_prefix('/'))
    }
}

fn workspace_commands(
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

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent_path(path: &str) -> String {
    path.rsplit_once('/')
        .map(|(parent, _)| parent.to_string())
        .unwrap_or_else(|| ".".into())
}

fn join_repo_path(root: &str, child: &str) -> String {
    if root == "." {
        child.trim_start_matches("./").to_string()
    } else {
        format!("{root}/{}", child.trim_start_matches("./"))
    }
}

fn path_depth(path: &str) -> usize {
    if path == "." {
        0
    } else {
        path.split('/').count()
    }
}

fn is_descendant_root(candidate: &str, root: &str) -> bool {
    root == "." || candidate.starts_with(&format!("{root}/"))
}

fn is_within_root(path: &str, root: &str) -> bool {
    root == "." || path == root || path.starts_with(&format!("{root}/"))
}

fn nearest_ancestor_root(root: &str, roots: &[String]) -> Option<String> {
    roots
        .iter()
        .filter(|candidate| **candidate != root && is_descendant_root(root, candidate))
        .max_by_key(|candidate| path_depth(candidate))
        .cloned()
}

fn path_in_root(root: &str, name: &str, paths: &HashSet<String>) -> bool {
    paths.contains(&join_repo_path(root, name))
}

fn path_extension(path: &str) -> Option<&str> {
    file_name(path)
        .rsplit_once('.')
        .map(|(_, extension)| extension)
}

fn is_source_path(path: &str) -> bool {
    matches!(
        path_extension(path),
        Some("rs" | "py" | "js" | "jsx" | "ts" | "tsx" | "go" | "php")
    )
}

fn is_executable_entrypoint(path: &str) -> bool {
    matches!(
        file_name(path),
        "main.rs" | "main.py" | "app.py" | "manage.py" | "main.go" | "index.ts" | "index.js"
    )
}

fn lockfile_matches(kind: WorkspaceManifestKind, name: &str) -> bool {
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

fn tracked_workflow_text(repo_path: &Path, surface_files: &OnboardingFileSnapshot) -> String {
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

fn has_manifest(manifests: &[String], name: &str) -> bool {
    manifests.iter().any(|m| m == name)
}

struct CommandAdder {
    commands: Vec<Value>,
    seen: HashSet<String>,
}

impl CommandAdder {
    fn new() -> Self {
        CommandAdder {
            commands: Vec::new(),
            seen: HashSet::new(),
        }
    }

    fn add(&mut self, kind: &str, command: &str, source: &str, confidence: &str) {
        if self.seen.contains(command) {
            return;
        }
        self.seen.insert(command.to_string());
        self.commands.push(obj(vec![
            ("kind", Value::str(kind)),
            ("command", Value::str(command)),
            ("source", Value::str(source)),
            ("confidence", Value::str(confidence)),
        ]));
    }

    fn add_workspace(&mut self, command: &WorkspaceCommand, workspace: &WorkspaceDescriptor) {
        if self.seen.contains(&command.command) {
            return;
        }
        self.seen.insert(command.command.clone());
        self.commands.push(obj(vec![
            ("kind", Value::str(command.kind.clone())),
            ("command", Value::str(command.command.clone())),
            ("source", Value::str(command.source.clone())),
            ("confidence", Value::str(command.confidence.clone())),
            ("workspace_root", Value::str(workspace.root.clone())),
            (
                "provenance",
                Value::str("derived from tracked workspace manifest"),
            ),
        ]));
    }
}

fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn load_json_file(path: &Path) -> Result<Value, String> {
    pyjson::loads(&read_text(path)?).map_err(|e| format!("{}: {e}", path.display()))
}

fn collect_commands(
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

const AREA_ROLE_MAP: &[(&str, &str)] = &[
    ("src", "source"),
    ("lib", "source"),
    ("app", "application"),
    ("apps", "application"),
    ("packages", "workspace"),
    ("services", "workspace"),
    ("backend", "service"),
    ("frontend", "service"),
    ("cmd", "entrypoints"),
    ("internal", "internal"),
    ("includes", "source"),
    ("tests", "tests"),
    ("test", "tests"),
    ("__tests__", "tests"),
    ("spec", "tests"),
    ("specs", "tests"),
    ("docs", "docs"),
    ("doc", "docs"),
    ("scripts", "tooling"),
    ("tools", "tooling"),
    ("tooling", "tooling"),
    ("bin", "tooling"),
    (".github", "automation"),
    ("infra", "infrastructure"),
    ("deploy", "infrastructure"),
    ("deployments", "infrastructure"),
    ("docker", "infrastructure"),
    ("terraform", "infrastructure"),
    ("k8s", "infrastructure"),
    ("helm", "infrastructure"),
    ("public", "assets"),
    ("static", "assets"),
    ("assets", "assets"),
    ("vendor", "generated_or_vendor"),
    ("third_party", "generated_or_vendor"),
    ("generated", "generated_or_vendor"),
    ("dist", "generated_or_vendor"),
    ("build", "generated_or_vendor"),
    ("coverage", "generated_or_vendor"),
    ("target", "generated_or_vendor"),
    ("node_modules", "generated_or_vendor"),
];

fn area_role_reason(role: &str) -> &'static str {
    match role {
        "source" => "conventional source directory",
        "application" => "top-level application area",
        "workspace" => "workspace-style package container",
        "service" => "service or deployable area",
        "tests" => "conventional test directory",
        "docs" => "documentation area",
        "tooling" => "developer tooling or scripts",
        "automation" => "automation and CI configuration",
        "infrastructure" => "deployment or infrastructure configuration",
        "assets" => "public assets or static files",
        "generated_or_vendor" => "generated output or vendored dependencies",
        "entrypoints" => "binary or service entrypoint area",
        "internal" => "internal implementation area",
        _ => unreachable!("all mapped roles covered"),
    }
}

struct OnboardingFileSnapshot {
    paths: HashSet<String>,
}

impl OnboardingFileSnapshot {
    fn discover(repo_path: &Path) -> Result<Self, String> {
        if let Some(output) = run_git_bytes(repo_path, &["ls-files", "--cached", "-z"]) {
            return Ok(Self {
                paths: parse_git_paths_z(&output).into_iter().collect(),
            });
        }
        if repo_path.join(".git").exists() {
            return Err("git ls-files failed while building onboarding surfaces".to_string());
        }

        let mut discovered = Vec::new();
        collect_recursive(repo_path, &mut discovered)?;
        let paths = discovered
            .into_iter()
            .filter(|path| path.is_file())
            .filter_map(|path| {
                path.strip_prefix(repo_path).ok().map(|relative| {
                    relative
                        .components()
                        .map(|component| component.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/")
                })
            })
            .collect();
        Ok(Self { paths })
    }

    fn contains_file(&self, path: &str) -> bool {
        self.paths.contains(path)
    }

    fn sorted_paths(&self) -> Vec<String> {
        let mut paths = self.paths.iter().cloned().collect::<Vec<_>>();
        paths.sort();
        paths
    }

    fn contains_directory(&self, path: &str) -> bool {
        let prefix = format!("{path}/");
        self.paths
            .iter()
            .any(|candidate| candidate.starts_with(&prefix))
    }

    fn contains_kind(&self, path: &str, kind: &str) -> bool {
        match kind {
            "directory" => self.contains_directory(path),
            _ => self.contains_file(path),
        }
    }

    fn top_level_directories(&self) -> Vec<String> {
        let mut directories = self
            .paths
            .iter()
            .filter_map(|path| {
                path.split_once('/')
                    .map(|(directory, _)| directory.to_string())
            })
            .collect::<Vec<_>>();
        directories.sort();
        directories.dedup();
        directories
    }
}

fn parse_git_paths_z(output: &[u8]) -> Vec<String> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect()
}

fn collect_areas(surface_files: &OnboardingFileSnapshot) -> Vec<Value> {
    let mut areas = Vec::new();
    for name in surface_files.top_level_directories() {
        let Some((_, role)) = AREA_ROLE_MAP.iter().find(|(n, _)| *n == name) else {
            continue;
        };
        areas.push(obj(vec![
            ("path", Value::str(name.clone())),
            ("role", Value::str(*role)),
            ("reason", Value::str(area_role_reason(role))),
            ("confidence", Value::str("high")),
        ]));
    }
    areas
}

struct EntrypointAdder {
    candidates: Vec<Value>,
    seen: HashSet<(String, String)>,
}

impl EntrypointAdder {
    fn new() -> Self {
        EntrypointAdder {
            candidates: Vec::new(),
            seen: HashSet::new(),
        }
    }

    fn add(&mut self, path: &str, kind: &str, role: &str, reason: &str, confidence: &str) {
        let key = (path.to_string(), role.to_string());
        if self.seen.contains(&key) {
            return;
        }
        self.seen.insert(key);
        self.candidates.push(obj(vec![
            ("path", Value::str(path)),
            ("kind", Value::str(kind)),
            ("role", Value::str(role)),
            ("reason", Value::str(reason)),
            ("confidence", Value::str(confidence)),
        ]));
    }

    fn add_workspace(
        &mut self,
        path: &str,
        role: &str,
        reason: &str,
        workspace_root: &str,
        executable_name: Option<String>,
    ) {
        let key = (path.to_string(), role.to_string());
        if self.seen.contains(&key) {
            return;
        }
        self.seen.insert(key);
        let mut value = obj(vec![
            ("path", Value::str(path)),
            ("kind", Value::str("file")),
            ("role", Value::str(role)),
            ("reason", Value::str(reason)),
            ("confidence", Value::str("high")),
            ("workspace_root", Value::str(workspace_root)),
            (
                "provenance",
                Value::str("derived from tracked workspace source"),
            ),
        ]);
        if let Some(name) = executable_name {
            value.set("executable_name", Value::str(name));
        }
        self.candidates.push(value);
    }
}

fn collect_entrypoints(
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

fn normalized_identity(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn entrypoint_relevance(entrypoint: &Value, repo_name: &str) -> &'static str {
    let Some(executable_name) = entrypoint.get("executable_name").and_then(Value::as_str) else {
        return "supporting";
    };
    let executable = normalized_identity(executable_name);
    let repository = normalized_identity(repo_name);
    if !repository.is_empty() && executable == repository {
        "primary"
    } else if !repository.is_empty() && executable.starts_with(&repository) {
        "product"
    } else {
        "supporting"
    }
}

fn entrypoint_relevance_priority(relevance: &str) -> i32 {
    match relevance {
        "primary" => 0,
        "product" => 1,
        "supporting" => 2,
        _ => 3,
    }
}

impl WorkspaceInventory {
    fn workspace_for_path(&self, path: &str) -> Option<&WorkspaceDescriptor> {
        self.workspaces
            .iter()
            .filter(|workspace| is_within_root(path, &workspace.root))
            .max_by(|left, right| {
                path_depth(&left.root)
                    .cmp(&path_depth(&right.root))
                    .then_with(|| right.root.cmp(&left.root))
            })
    }
}

fn is_rust_binary_entrypoint(path: &str) -> bool {
    path.ends_with("/src/main.rs")
        || path
            .split_once("/src/bin/")
            .is_some_and(|(_, tail)| tail.ends_with(".rs") && !tail.contains('/'))
}

fn rust_executable_name(
    repo_path: &Path,
    surface_files: &OnboardingFileSnapshot,
    source_path: &str,
) -> Option<String> {
    let crate_root = source_path
        .split_once("/src/")
        .map(|(root, _)| root)
        .or_else(|| source_path.strip_suffix("/src/main.rs"))?;
    let manifest_path = join_repo_path(crate_root, "Cargo.toml");
    if !surface_files.contains_file(&manifest_path) {
        return source_path
            .split_once("/src/bin/")
            .and_then(|(_, tail)| tail.strip_suffix(".rs"))
            .map(str::to_string);
    }
    let document = read_text(&repo_path.join(&manifest_path))
        .ok()?
        .parse::<toml::Value>()
        .ok()?;
    let relative_source = source_path.strip_prefix(&format!("{crate_root}/"))?;
    if let Some(bins) = document.get("bin").and_then(toml::Value::as_array) {
        for bin in bins {
            let name = bin.get("name").and_then(toml::Value::as_str);
            let declared_path = bin
                .get("path")
                .and_then(toml::Value::as_str)
                .unwrap_or("src/main.rs");
            if declared_path == relative_source {
                return name.map(str::to_string);
            }
        }
    }
    if let Some((_, tail)) = relative_source.split_once("src/bin/") {
        return tail.strip_suffix(".rs").map(str::to_string);
    }
    document
        .get("package")
        .and_then(|package| package.get("name"))
        .and_then(toml::Value::as_str)
        .map(str::to_string)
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

const CAUTION_ZONE_NAMES: [&str; 11] = [
    "vendor",
    "third_party",
    "generated",
    "dist",
    "build",
    "coverage",
    "target",
    "node_modules",
    "migrations",
    "fixtures",
    "snapshots",
];

fn collect_caution_zones(surface_files: &OnboardingFileSnapshot) -> Vec<Value> {
    let mut caution = Vec::new();
    for name in surface_files.top_level_directories() {
        if CAUTION_ZONE_NAMES.contains(&name.as_str()) {
            caution.push(obj(vec![
                ("path", Value::str(name)),
                (
                    "reason",
                    Value::str("likely generated, vendored, fixture, or migration-heavy area"),
                ),
            ]));
        }
    }
    caution
}

fn collect_path_controls(surface_files: &OnboardingFileSnapshot) -> (Vec<Value>, Vec<Value>) {
    let generated_names = [
        "generated",
        "vendor",
        "third_party",
        "dist",
        "build",
        "coverage",
        "target",
        "node_modules",
    ];
    let dangerous_names = [
        "migrations",
        "terraform",
        "deploy",
        "deployments",
        "k8s",
        "helm",
    ];
    // This output root is part of Aethyme's declared contract rather than an
    // observed input. Keeping it unconditional prevents generation from
    // changing its own next result after the artifacts are committed.
    let mut generated = BTreeSet::from([".aethyme/generated".to_string()]);
    let mut dangerous = BTreeSet::new();
    for path in surface_files.sorted_paths() {
        let components = path.split('/').collect::<Vec<_>>();
        for (index, component) in components.iter().enumerate() {
            if generated_names.contains(component) {
                generated.insert(components[..=index].join("/"));
            }
            if dangerous_names.contains(component) {
                dangerous.insert(components[..=index].join("/"));
            }
        }
    }
    if surface_files.contains_directory(".github/workflows") {
        dangerous.insert(".github/workflows".into());
    }
    for gates in aethyme_config::candidate_relpaths("gates") {
        if surface_files.contains_file(&gates) {
            dangerous.insert(gates);
        }
    }
    (
        generated
            .into_iter()
            .map(|path| {
                obj(vec![
                    ("path", Value::str(path)),
                    (
                        "reason",
                        Value::str("tracked generated or vendored surface; verify ownership before editing"),
                    ),
                    ("provenance", Value::str("tracked path classification")),
                ])
            })
            .collect(),
        dangerous
            .into_iter()
            .map(|path| {
                let reason = if aethyme_config::is_config_twin(&path, "gates") {
                    "repository validation policy; changes affect every broker submission"
                } else if path == ".github/workflows" {
                    "repository automation; changes can affect publication or shared CI"
                } else {
                    "deployment, infrastructure, or migration surface; review repository policy before editing"
                };
                obj(vec![
                    ("path", Value::str(path)),
                    ("reason", Value::str(reason)),
                    ("provenance", Value::str("tracked path classification")),
                ])
            })
            .collect(),
    )
}

fn infer_repo_kind(repo_path: &Path, manifests: &[String], areas: &[Value]) -> &'static str {
    let area_paths: HashSet<String> = areas
        .iter()
        .filter_map(|a| a.get("path").map(Value::py_str))
        .collect();
    if has_manifest(manifests, "pnpm-workspace.yaml")
        || area_paths.contains("packages")
        || area_paths.contains("apps")
    {
        return "monorepo";
    }
    if has_manifest(manifests, "Cargo.toml")
        && repo_path.join("src/lib.rs").exists()
        && !repo_path.join("src/main.rs").exists()
    {
        return "library";
    }
    if has_manifest(manifests, "composer.json") || area_paths.contains("public") {
        return "application";
    }
    if has_manifest(manifests, "go.mod") || area_paths.contains("cmd") {
        return "service";
    }
    if has_manifest(manifests, "pyproject.toml") && area_paths.contains("src") {
        return "library_or_service";
    }
    "repository"
}

fn navigation_recipes() -> Value {
    Value::Array(vec![
        obj(vec![
            (
                "purpose",
                Value::str("Broad repository orientation for a user request"),
            ),
            (
                "command",
                Value::str(
                    "aethyme explore --repo \"$PWD\" --request \"<task>\" --format answer-json",
                ),
            ),
        ]),
        obj(vec![
            ("purpose", Value::str("Quick deterministic repo summary")),
            (
                "command",
                Value::str("aethyme repo inspect \"$PWD\" --mode brief --json-output".to_string()),
            ),
        ]),
        obj(vec![
            ("purpose", Value::str("Trace likely impact before editing")),
            (
                "command",
                Value::str(
                    "aethyme graph callers \"$PWD\" \"<symbol-or-file>\" --json-output".to_string(),
                ),
            ),
        ]),
    ])
}

fn guess_primary_script(scripts: &Value) -> Option<&'static str> {
    ["dev", "start", "serve", "storybook"]
        .into_iter()
        .find(|candidate| scripts.get(candidate).is_some())
}

type CommandTuple = (String, String, String, String);
type EntrypointTuple = (String, String, String, String, String);

fn commands_from_github_actions(repo_path: &Path) -> Vec<CommandTuple> {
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

fn commands_from_procfile(repo_path: &Path) -> Result<Vec<CommandTuple>, String> {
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

const COMPOSE_FILENAMES: [&str; 4] = [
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

fn commands_from_compose(repo_path: &Path) -> Result<Vec<CommandTuple>, String> {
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

fn entrypoints_from_package_json(repo_path: &Path) -> Result<Vec<EntrypointTuple>, String> {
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

fn entrypoints_from_procfile(repo_path: &Path) -> Result<Vec<EntrypointTuple>, String> {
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

fn entrypoints_from_compose_file(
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

fn kind_priority(kind: &str) -> i32 {
    match kind {
        "install" => 0,
        "dev" => 1,
        "fast_test" => 2,
        "full_test" => 3,
        "lint" => 4,
        "build" => 5,
        "primary-script" => 6,
        _ => 99,
    }
}

fn entrypoint_role_priority(role: &str) -> i32 {
    match role {
        "app" => 0,
        "cli" => 1,
        "worker" => 2,
        "test" => 3,
        _ => 99,
    }
}

fn confidence_rank(confidence: &str) -> i32 {
    match confidence {
        "high" => 3,
        "medium" => 2,
        "low" => 1,
        _ => 0,
    }
}

fn primary_commands_map(commands: &[Value], primary_workspace_root: Option<&str>) -> Value {
    let mut primary = Value::object();
    for kind in ["install", "dev", "fast_test", "full_test", "lint", "build"] {
        let mut ranked: Vec<&Value> = commands
            .iter()
            .filter(|c| c.get("kind").map(Value::py_str).as_deref() == Some(kind))
            .filter(|c| {
                primary_workspace_root.is_none()
                    || c.get("workspace_root").is_none()
                    || c.get("workspace_root").and_then(Value::as_str) == primary_workspace_root
            })
            .collect();
        ranked.sort_by(|a, b| {
            let key = |c: &Value| {
                (
                    source_priority(kind, &c.get("source").unwrap_or(&Value::Null).py_str()),
                    if c.get("workspace_root").is_some() {
                        0
                    } else {
                        1
                    },
                    -confidence_rank(&c.get("confidence").unwrap_or(&Value::Null).py_str()),
                    c.get("command").unwrap_or(&Value::Null).py_str(),
                )
            };
            key(a).cmp(&key(b))
        });
        if let Some(first) = ranked.first() {
            primary.set(
                kind,
                Value::str(first.get("command").unwrap_or(&Value::Null).py_str()),
            );
        }
    }
    primary
}

fn primary_entrypoints_map(entrypoints: &[Value]) -> Value {
    let mut primary = Value::object();
    for role in ["app", "cli", "worker", "test"] {
        let mut ranked: Vec<&Value> = entrypoints
            .iter()
            .filter(|e| e.get("role").map(Value::py_str).as_deref() == Some(role))
            .collect();
        ranked.sort_by(|a, b| {
            let key = |e: &Value| {
                (
                    entrypoint_relevance_priority(
                        &e.get("relevance").unwrap_or(&Value::Null).py_str(),
                    ),
                    -confidence_rank(&e.get("confidence").unwrap_or(&Value::Null).py_str()),
                    entrypoint_kind_priority(&e.get("kind").unwrap_or(&Value::Null).py_str()),
                    e.get("path").unwrap_or(&Value::Null).py_str(),
                )
            };
            key(a).cmp(&key(b))
        });
        if let Some(first) = ranked.first() {
            primary.set(role, (*first).clone());
        }
    }
    primary
}

fn entrypoint_kind_priority(kind: &str) -> i32 {
    match kind {
        "file" => 0,
        "directory" => 1,
        "process" => 2,
        "service" => 3,
        "script" => 4,
        _ => 99,
    }
}

fn source_priority(kind: &str, source: &str) -> i32 {
    if matches!(
        kind,
        "install" | "fast_test" | "full_test" | "lint" | "build"
    ) {
        if source.starts_with("justfile") || source.starts_with("Justfile") {
            return 0;
        }
        if source.starts_with("Makefile") {
            return 1;
        }
    }
    if source.starts_with("package.json") {
        return 2;
    }
    if source == "Cargo.toml" {
        return 3;
    }
    if source == "pyproject.toml" {
        return 4;
    }
    if source == "composer.json" {
        return 5;
    }
    if source.starts_with("Procfile") {
        return 6;
    }
    if source.starts_with("docker-compose") || source.starts_with("compose") {
        return 7;
    }
    if source == "github-actions" {
        return 8;
    }
    99
}

fn first_command_of_kind(commands: &Value, kind: &str) -> Result<Option<Value>, String> {
    let Some(items) = commands.as_array() else {
        return Ok(None);
    };
    for command in items {
        if !command.is_object() {
            return Err("onboarding commands entries must be objects".to_string());
        }
        if command.get("kind").map(Value::py_str).as_deref() == Some(kind) {
            return Ok(Some(Value::str(
                command.get("command").unwrap_or(&Value::Null).py_str(),
            )));
        }
    }
    Ok(None)
}

// ── overrides ───────────────────────────────────────────────────────────────

const ONBOARDING_OVERRIDE_KEYS: &[&str] = &[
    "repo",
    "summon",
    "workspaces",
    "primary_workspace",
    "commands",
    "areas",
    "entrypoints",
    "caution_zones",
    "generated_paths",
    "dangerous_paths",
    "navigation_recipes",
    "notes",
];
const ONBOARDING_REPO_OVERRIDE_KEYS: &[&str] = &[
    "knowledge_service_v1",
    "name",
    "root",
    "kind",
    "languages",
    "primary_language",
    "package_manager",
    "manifests",
];
const ONBOARDING_SUMMON_OVERRIDE_KEYS: &[&str] = &["description", "recommended_when", "skip_when"];

fn unknown_override_errors(entries: &[(String, Value)]) -> Vec<String> {
    let mut errors = Vec::new();
    for (key, value) in entries {
        if !ONBOARDING_OVERRIDE_KEYS.contains(&key.as_str()) {
            errors.push(format!(
                "unknown field $.{key}; allowed keys: {}",
                ONBOARDING_OVERRIDE_KEYS.join(", ")
            ));
            continue;
        }
        let nested_allowed = match key.as_str() {
            "repo" => Some(ONBOARDING_REPO_OVERRIDE_KEYS),
            "summon" => Some(ONBOARDING_SUMMON_OVERRIDE_KEYS),
            _ => None,
        };
        if let (Some(allowed), Some(nested)) = (nested_allowed, value.as_object()) {
            for (nested_key, _) in nested {
                if !allowed.contains(&nested_key.as_str()) {
                    errors.push(format!(
                        "unknown field $.{key}.{nested_key}; allowed keys: {}",
                        allowed.join(", ")
                    ));
                }
            }
        }
    }
    errors
}

/// `_load_overrides`: onboarding override payload with the exact Python
/// tolerances — missing → `{}`, unreadable/invalid/non-object →
/// `{_invalid_override: true, _source: …}`, else payload + `_source`.
fn invalid_override() -> Value {
    obj(vec![
        ("_invalid_override", Value::Bool(true)),
        ("_source", Value::str(ONBOARDING_OVERRIDE_PATH)),
    ])
}

fn load_overrides_from_text(text: &str) -> Value {
    let Ok(mut payload) = pyjson::loads(text) else {
        return invalid_override();
    };
    let Some(entries) = payload.as_object() else {
        return invalid_override();
    };
    if !unknown_override_errors(entries).is_empty() {
        return invalid_override();
    }
    payload.set("_source", Value::str(ONBOARDING_OVERRIDE_PATH));
    payload
}

pub fn load_overrides(repo_path: &Path) -> Value {
    let override_path = repo_path.join(ONBOARDING_OVERRIDE_PATH);
    if !override_path.exists() {
        return Value::object();
    }
    let Ok(text) = std::fs::read_to_string(&override_path) else {
        return invalid_override();
    };
    load_overrides_from_text(&text)
}

fn apply_overrides(artifact: &mut Value, overrides: &Value) -> Result<(), String> {
    if let Some(Value::Object(repo_overrides)) = overrides.get("repo") {
        let repo_overrides = repo_overrides.clone();
        let repo = artifact.get("repo").cloned().ok_or("KeyError: 'repo'")?;
        let mut repo = repo;
        for (key, value) in &repo_overrides {
            if !matches!(value, Value::Null) {
                repo.set(key, value.clone());
            }
        }
        artifact.set("repo", repo);
    }

    if let Some(Value::Object(summon_overrides)) = overrides.get("summon") {
        let summon_overrides = summon_overrides.clone();
        let summon = artifact
            .get("summon")
            .cloned()
            .ok_or("KeyError: 'summon'")?;
        let mut summon = summon;
        for (key, value) in &summon_overrides {
            if !matches!(value, Value::Null) {
                summon.set(key, value.clone());
            }
        }
        artifact.set("summon", summon);
    }

    for key in [
        "workspaces",
        "commands",
        "areas",
        "entrypoints",
        "caution_zones",
        "generated_paths",
        "dangerous_paths",
        "navigation_recipes",
    ] {
        if let Some(value @ Value::Array(_)) = overrides.get(key) {
            artifact.set(key, value.clone());
        }
    }
    if let Some(value @ Value::Object(_)) = overrides.get("primary_workspace") {
        artifact.set("primary_workspace", value.clone());
    }
    if let Some(Value::Array(entrypoints)) = artifact.get("entrypoints") {
        artifact.set("primary_entrypoints", primary_entrypoints_map(entrypoints));
    }
    if overrides.get("commands").is_some() {
        if let Some(Value::Array(commands)) = artifact.get("commands") {
            artifact.set("primary_commands", primary_commands_map(commands, None));
        }
    }

    if let Some(notes @ Value::Array(_)) = overrides.get("notes") {
        artifact.set("notes", notes.clone());
    }
    Ok(())
}

/// `override_template`: the starter onboarding override for maintainers.
pub fn override_template() -> Value {
    obj(vec![
        ("repo", obj(vec![("kind", Value::str("service"))])),
        (
            "commands",
            Value::Array(vec![obj(vec![
                ("kind", Value::str("test")),
                ("command", Value::str("./scripts/test-fast.sh")),
                ("source", Value::str("manual-override")),
                ("confidence", Value::str("high")),
            ])]),
        ),
        (
            "notes",
            str_list(&[
                "Use sandbox credentials from 1Password.",
                "Do not edit generated files under src/gen directly.",
            ]),
        ),
        (
            "summon",
            obj(vec![
                ("recommended_when", str_list(&["first touch", "broad task"])),
                ("skip_when", str_list(&["single known file"])),
            ]),
        ),
    ])
}

/// Python `json.JSONDecodeError.msg` analogue: the pyjson error without
/// its `: char N` position suffix (Python's `.msg` excludes position).
pub fn json_error_msg(error: &str) -> String {
    match error.rfind(": char ") {
        Some(pos) if error[pos + 7..].chars().all(|c| c.is_ascii_digit()) => {
            error[..pos].to_string()
        }
        _ => error.to_string(),
    }
}

/// Validate the contents of one onboarding override document.
fn validate_override_text(text: &str) -> Value {
    let payload = match pyjson::loads(text) {
        Ok(payload) => payload,
        Err(error) => {
            return obj(vec![
                ("ok", Value::Bool(false)),
                ("exists", Value::Bool(true)),
                ("path", Value::str(ONBOARDING_OVERRIDE_PATH)),
                (
                    "errors",
                    Value::Array(vec![Value::str(format!(
                        "invalid JSON: {}",
                        json_error_msg(&error)
                    ))]),
                ),
            ]);
        }
    };
    let Some(entries) = payload.as_object() else {
        return obj(vec![
            ("ok", Value::Bool(false)),
            ("exists", Value::Bool(true)),
            ("path", Value::str(ONBOARDING_OVERRIDE_PATH)),
            (
                "errors",
                Value::Array(vec![Value::str("override root must be a JSON object")]),
            ),
        ]);
    };
    let mut errors: Vec<Value> = Vec::new();
    errors.extend(unknown_override_errors(entries).into_iter().map(Value::str));
    if let Some(notes) = payload.get("notes") {
        let valid = match notes {
            Value::Null => true,
            Value::Array(items) => items.iter().all(|item| matches!(item, Value::Str(_))),
            _ => false,
        };
        if !valid {
            errors.push(Value::str("notes must be a list of strings"));
        }
    }
    if let Some(commands) = payload.get("commands") {
        if !matches!(commands, Value::Null | Value::Array(_)) {
            errors.push(Value::str("commands must be a list"));
        }
    }
    if let Some(summon) = payload.get("summon") {
        if !matches!(summon, Value::Null | Value::Object(_)) {
            errors.push(Value::str("summon must be an object"));
        }
    }
    obj(vec![
        ("ok", Value::Bool(errors.is_empty())),
        ("exists", Value::Bool(true)),
        ("path", Value::str(ONBOARDING_OVERRIDE_PATH)),
        ("errors", Value::Array(errors)),
    ])
}

/// `validate_overrides`: validation status for the onboarding override
/// file — the exact Python result dict shape.
pub fn validate_overrides(repo_path: &Path) -> Value {
    let repo_path = resolve_path(repo_path);
    let override_path = repo_path.join(ONBOARDING_OVERRIDE_PATH);
    if !override_path.exists() {
        return obj(vec![
            ("ok", Value::Bool(true)),
            ("exists", Value::Bool(false)),
            ("path", Value::str(ONBOARDING_OVERRIDE_PATH)),
            ("errors", Value::Array(vec![])),
        ]);
    }
    let text = std::fs::read_to_string(&override_path).unwrap_or_default();
    validate_override_text(&text)
}

fn summon_policy() -> Value {
    obj(vec![
        (
            "description",
            Value::str(
                "Use when starting work in an unfamiliar repository, when the task asks \
for repo overview, setup, architecture, entrypoints, test commands, \
or where to begin. Skip for narrow file-scoped edits once the relevant \
paths are already known.",
            ),
        ),
        (
            "recommended_when",
            str_list(&[
                "first task in repo",
                "repo overview",
                "setup or run instructions",
                "architecture or entrypoints",
                "where should I start",
                "broad debugging or feature-localization request",
            ]),
        ),
        (
            "skip_when",
            str_list(&[
                "known file-scoped edit",
                "follow-up inside already identified area",
                "task already localized to concrete files",
            ]),
        ),
        (
            "task_signals",
            str_list(&[
                "unfamiliar repository",
                "broad task with no path named",
                "user asks how the repo is organized",
            ]),
        ),
    ])
}

fn generation_telemetry(artifact: &Value, overrides: &Value) -> Value {
    let count = |key: &str| -> i128 {
        artifact
            .get(key)
            .and_then(Value::as_array)
            .map(|items| items.len() as i128)
            .unwrap_or(0)
    };
    obj(vec![
        (
            "sections",
            str_list(&[
                "repo",
                "workspaces",
                "primary_workspace",
                "commands",
                "areas",
                "entrypoints",
                "caution_zones",
                "generated_paths",
                "dangerous_paths",
                "navigation_recipes",
                "summon",
                "freshness",
            ]),
        ),
        (
            "counts",
            obj(vec![
                ("workspaces", Value::Int(count("workspaces"))),
                ("commands", Value::Int(count("commands"))),
                ("areas", Value::Int(count("areas"))),
                ("entrypoints", Value::Int(count("entrypoints"))),
                ("caution_zones", Value::Int(count("caution_zones"))),
                ("generated_paths", Value::Int(count("generated_paths"))),
                ("dangerous_paths", Value::Int(count("dangerous_paths"))),
                (
                    "navigation_recipes",
                    Value::Int(count("navigation_recipes")),
                ),
                ("notes", Value::Int(count("notes"))),
            ]),
        ),
        ("overrides_applied", Value::Bool(overrides.truthy())),
        (
            "override_source",
            overrides.get("_source").cloned().unwrap_or(Value::Null),
        ),
        (
            "override_invalid",
            Value::Bool(
                overrides
                    .get("_invalid_override")
                    .map(Value::truthy)
                    .unwrap_or(false),
            ),
        ),
    ])
}

// ── freshness & recommendation ──────────────────────────────────────────────

const MAX_OVERRIDE_PROOF_BYTES: u64 = 4 * 1024 * 1024;

fn mtime_from_metadata(metadata: &std::fs::Metadata) -> Option<f64> {
    let modified = metadata.modified().ok()?;
    let duration = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    // CPython computes st_mtime as sec + nsec * 1e-9 in double math.
    Some(duration.as_secs() as f64 + duration.subsec_nanos() as f64 * 1e-9)
}

fn same_file_snapshot(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    if !left.is_file() || !right.is_file() || left.len() != right.len() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev()
            && left.ino() == right.ino()
            && left.mtime() == right.mtime()
            && left.mtime_nsec() == right.mtime_nsec()
            && left.ctime() == right.ctime()
            && left.ctime_nsec() == right.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        left.modified().ok() == right.modified().ok()
    }
}

fn open_regular_file_nofollow(
    repo_path: &Path,
    path: &Path,
    max_bytes: u64,
) -> Result<(std::fs::File, std::fs::Metadata), String> {
    crate::artifact::ensure_no_symlink_in_path(repo_path, path)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if !metadata.is_file() || metadata.len() > max_bytes {
        return Err(format!(
            "{}: expected a regular file no larger than {max_bytes} bytes",
            path.display()
        ));
    }
    crate::artifact::ensure_no_symlink_in_path(repo_path, path)?;
    let named_metadata =
        std::fs::symlink_metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !same_file_snapshot(&metadata, &named_metadata) {
        return Err(format!("{}: file changed while opening", path.display()));
    }
    Ok((file, metadata))
}

fn read_regular_file_nofollow(
    repo_path: &Path,
    path: &Path,
    max_bytes: u64,
) -> Result<(Vec<u8>, Option<f64>), String> {
    let (file, before) = open_regular_file_nofollow(repo_path, path, max_bytes)?;
    let mut bytes = Vec::new();
    (&file)
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if bytes.len() as u64 > max_bytes {
        return Err(format!(
            "{}: file grew beyond its read bound",
            path.display()
        ));
    }
    let after = file
        .metadata()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if !same_file_snapshot(&before, &after) {
        return Err(format!("{}: file changed while reading", path.display()));
    }
    crate::artifact::ensure_no_symlink_in_path(repo_path, path)?;
    let named_after =
        std::fs::symlink_metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !same_file_snapshot(&before, &named_after) {
        return Err(format!("{}: file changed while reading", path.display()));
    }
    Ok((bytes, mtime_from_metadata(&before)))
}

fn mtime_f64(repo_path: &Path, path: &Path) -> Option<f64> {
    let (_file, metadata) = open_regular_file_nofollow(repo_path, path, u64::MAX).ok()?;
    mtime_from_metadata(&metadata)
}

fn generated_artifact_matches(repo_path: &Path, relative_path: &str, expected: &str) -> bool {
    let path = repo_path.join(relative_path);
    read_regular_file_nofollow(repo_path, &path, expected.len() as u64)
        .is_ok_and(|(actual, _)| actual.as_slice() == expected.as_bytes())
}

/// Whether generated onboarding artifacts are fresh relative to overrides.
pub fn override_freshness(repo_path: &Path) -> Value {
    let repo_path = resolve_path(repo_path);
    let override_path = repo_path.join(ONBOARDING_OVERRIDE_PATH);
    let onboarding_path = repo_path.join(ONBOARDING_JSON_PATH);
    let act_path = repo_path.join(ACT_STARTER_JSON_PATH);

    let onboarding_exists = onboarding_path.exists();
    let act_exists = act_path.exists();
    if !override_path.exists() {
        return obj(vec![
            ("override_exists", Value::Bool(false)),
            (
                "generated_exists",
                obj(vec![
                    ("onboarding", Value::Bool(onboarding_exists)),
                    ("act", Value::Bool(act_exists)),
                ]),
            ),
            ("regeneration_required", Value::Bool(false)),
            ("stale_targets", Value::Array(vec![])),
        ]);
    }

    let override_read =
        read_regular_file_nofollow(&repo_path, &override_path, MAX_OVERRIDE_PROOF_BYTES);
    let override_mtime = override_read.as_ref().ok().and_then(|(_, mtime)| *mtime);
    let override_mtime_value = override_mtime.unwrap_or(0.0);
    let override_text = override_read
        .as_ref()
        .ok()
        .and_then(|(bytes, _)| std::str::from_utf8(bytes).ok());

    let onboarding_mtime = if onboarding_exists {
        mtime_f64(&repo_path, &onboarding_path)
    } else {
        None
    };
    let act_mtime = if act_exists {
        mtime_f64(&repo_path, &act_path)
    } else {
        None
    };

    let mut onboarding_stale = match (onboarding_mtime, override_mtime) {
        (Some(generated), Some(override_mtime)) if onboarding_exists => generated < override_mtime,
        _ => true,
    };
    let mut act_stale = match (act_mtime, override_mtime) {
        (Some(generated), Some(override_mtime)) if act_exists => generated < override_mtime,
        _ => true,
    };
    if (onboarding_stale || act_stale)
        && override_text.is_some_and(|text| {
            matches!(
                validate_override_text(text).get("ok"),
                Some(Value::Bool(true))
            )
        })
    {
        let text = override_text.expect("validated override text");
        let overrides = load_overrides_from_text(text);
        if let Ok(expected_files) = expected_onboarding_files_with_overrides(&repo_path, &overrides)
        {
            for (relative_path, expected) in expected_files {
                match relative_path.as_str() {
                    ONBOARDING_JSON_PATH if onboarding_stale && onboarding_exists => {
                        if generated_artifact_matches(&repo_path, &relative_path, &expected) {
                            onboarding_stale = false;
                        }
                    }
                    ACT_STARTER_JSON_PATH
                        if act_stale
                            && act_exists
                            && generated_artifact_matches(
                                &repo_path,
                                &relative_path,
                                &expected,
                            ) =>
                    {
                        act_stale = false;
                    }
                    _ => {}
                }
            }
        }
    }

    let mut stale_targets = Vec::new();
    if onboarding_stale {
        stale_targets.push(Value::str("onboarding"));
    }
    if act_stale {
        stale_targets.push(Value::str("act"));
    }

    obj(vec![
        ("override_exists", Value::Bool(true)),
        ("override_path", Value::str(ONBOARDING_OVERRIDE_PATH)),
        ("override_mtime", Value::Float(override_mtime_value)),
        (
            "generated_exists",
            obj(vec![
                ("onboarding", Value::Bool(onboarding_exists)),
                ("act", Value::Bool(act_exists)),
            ]),
        ),
        (
            "generated_mtime",
            obj(vec![
                (
                    "onboarding",
                    onboarding_mtime.map(Value::Float).unwrap_or(Value::Null),
                ),
                ("act", act_mtime.map(Value::Float).unwrap_or(Value::Null)),
            ]),
        ),
        (
            "regeneration_required",
            Value::Bool(!stale_targets.is_empty()),
        ),
        ("stale_targets", Value::Array(stale_targets)),
    ])
}

/// Small deterministic recommendation surface for the repo.
pub fn recommendation_summary(repo_path: &Path) -> Result<Value, String> {
    let artifact = build_onboarding_artifact(repo_path)?;
    Ok(obj(vec![
        ("recommended_skill", Value::str("repo-onboarding")),
        ("recommended_mode", Value::str("explore")),
        (
            "reason",
            Value::str("broad repo orientation and safe first-step guidance"),
        ),
        ("summon", req(&artifact, "summon")?.clone()),
        ("telemetry", req(&artifact, "telemetry")?.clone()),
    ]))
}

// ── snapshots ───────────────────────────────────────────────────────────────

struct OnboardingSnapshot {
    repo_name: String,
    source_digest: String,
    source_file_count: usize,
}

fn snapshot_metadata(repo_path: &Path) -> Result<OnboardingSnapshot, String> {
    let (source_digest, source_file_count) = if repo_path.join(".git").exists() {
        git_snapshot(repo_path)?
    } else {
        filesystem_snapshot(repo_path)?
    };
    Ok(OnboardingSnapshot {
        repo_name: repository_name(repo_path),
        source_digest,
        source_file_count,
    })
}

fn run_git(repo_path: &Path, args: &[&str]) -> Option<String> {
    let stdout = run_git_bytes(repo_path, args)?;
    Some(String::from_utf8_lossy(&stdout).into_owned())
}

fn run_git_bytes(repo_path: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(output.stdout)
}

fn repository_name(repo_path: &Path) -> String {
    canonical_remote_repository_name(repo_path)
        .or_else(|| common_git_directory_repository_name(repo_path))
        .or_else(|| path_file_name(repo_path))
        .unwrap_or_default()
}

fn canonical_remote_repository_name(repo_path: &Path) -> Option<String> {
    let remotes = run_git(repo_path, &["remote"])?
        .lines()
        .filter(|remote| !remote.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    let remote = if remotes.iter().any(|remote| remote == "origin") {
        "origin"
    } else if remotes.len() == 1 {
        remotes[0].as_str()
    } else {
        return None;
    };
    let url = run_git(repo_path, &["remote", "get-url", remote])?;
    repository_name_from_remote_url(url.trim())
}

fn repository_name_from_remote_url(url: &str) -> Option<String> {
    let without_query = url.split(['?', '#']).next()?.trim_end_matches(['/', '\\']);
    let name = without_query.rsplit(['/', ':', '\\']).next()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    (!name.is_empty() && !matches!(name, "." | "..")).then(|| name.to_string())
}

fn common_git_directory_repository_name(repo_path: &Path) -> Option<String> {
    let common = run_git(repo_path, &["rev-parse", "--git-common-dir"])?;
    let common = PathBuf::from(common.trim());
    let common = if common.is_relative() {
        repo_path.join(common)
    } else {
        common
    };
    let common = common.canonicalize().unwrap_or(common);
    if common.file_name().is_some_and(|name| name == ".git") {
        return common.parent().and_then(path_file_name);
    }
    path_file_name(&common).map(|name| name.strip_suffix(".git").unwrap_or(&name).to_string())
}

fn path_file_name(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
}

fn git_snapshot(repo_path: &Path) -> Result<(String, usize), String> {
    let tracked = run_git_bytes(repo_path, &["ls-files", "--cached", "-z"])
        .ok_or_else(|| "git ls-files failed while building onboarding source digest".to_string())?;
    let mut digest = Sha256::new();
    let mut file_count = 0usize;
    for relative in tracked
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
    {
        if is_generated_deploy_path(relative) {
            continue;
        }
        hash_source_entry(&mut digest, repo_path, relative)?;
        file_count += 1;
    }
    Ok((format!("{:x}", digest.finalize()), file_count))
}

fn filesystem_snapshot(repo_path: &Path) -> Result<(String, usize), String> {
    // Python: sorted(repo_path.rglob("*")) — Path ordering compares
    // per-component, not the joined string.
    let mut paths: Vec<PathBuf> = Vec::new();
    collect_recursive(repo_path, &mut paths)?;
    paths.sort_by(|a, b| {
        let parts = |p: &PathBuf| -> Vec<String> {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect()
        };
        parts(a).cmp(&parts(b))
    });
    let mut digest = Sha256::new();
    let mut file_count = 0usize;
    for path in paths {
        let relative = path
            .strip_prefix(repo_path)
            .map_err(|e| e.to_string())?
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if is_generated_deploy_path(relative.as_bytes()) {
            continue;
        }
        let metadata =
            std::fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if metadata.is_dir() {
            continue;
        }
        hash_source_entry(&mut digest, repo_path, relative.as_bytes())?;
        file_count += 1;
    }
    Ok((format!("{:x}", digest.finalize()), file_count))
}

/// Whether a path is something `enhance deploy` writes, and so must not count
/// as repository source when the onboarding digest asks "has this repository
/// changed?".
///
/// Every file `deploy` writes is consulted directly, rather than restated here.
/// Restating it is what makes this fail: adding a skill to `deploy::TARGETS`
/// then makes deploying the skill look like the repository changed, and the
/// onboarding artifact it just generated is stale the moment it lands. The two
/// hand-written lists below are for paths `deploy` does not own -- generated
/// state, and whole skill trees whose contents `deploy_skills` fills in.
fn is_generated_deploy_path(relative: &[u8]) -> bool {
    crate::artifact::TARGETS
        .iter()
        .any(|(target, _)| target.as_bytes() == relative)
        || GENERATED_DEPLOY_PATHS
            .iter()
            .any(|generated| generated.as_bytes() == relative)
        || GENERATED_DEPLOY_PREFIXES
            .iter()
            .any(|generated| relative.starts_with(generated.as_bytes()))
}

fn hash_source_entry(digest: &mut Sha256, repo_path: &Path, relative: &[u8]) -> Result<(), String> {
    hash_digest_frame(digest, relative);
    let path = repo_path.join(path_buf_from_bytes(relative));
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            digest.update(b"symlink");
            let target = std::fs::read_link(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            hash_digest_frame(digest, &path_bytes(&target));
        }
        Ok(metadata) if metadata.is_file() => {
            digest.update(b"file");
            let content =
                std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            hash_digest_frame(digest, &content);
        }
        Ok(metadata) if metadata.is_dir() => {
            // Gitlinks are tracked directory entries. Their checked-out HEAD
            // is the content identity available without traversing ignored
            // or untracked files inside the nested repository.
            digest.update(b"gitlink");
            let head = run_git_bytes(&path, &["rev-parse", "HEAD"]).unwrap_or_default();
            hash_digest_frame(digest, &head);
        }
        Ok(_) => digest.update(b"other"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            digest.update(b"missing");
        }
        Err(error) => return Err(format!("{}: {error}", path.display())),
    }
    Ok(())
}

fn hash_digest_frame(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_be_bytes());
    digest.update(bytes);
}

#[cfg(unix)]
fn path_buf_from_bytes(bytes: &[u8]) -> PathBuf {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(OsString::from_vec(bytes.to_vec()))
}

#[cfg(not(unix))]
fn path_buf_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

fn collect_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    // Both consumers sort the inventory. Finish each directory before
    // opening the next one so descriptor use is independent of depth.
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries =
            std::fs::read_dir(&current).map_err(|e| format!("{}: {e}", current.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", current.display()))?;
            let path = entry.path();
            if entry
                .file_type()
                .map_err(|e| format!("{}: {e}", path.display()))?
                .is_dir()
            {
                pending.push(path.clone());
            }
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn directory_walk_is_complete_and_does_not_follow_links() {
        let root = std::env::temp_dir().join(format!("onboarding-depth-{}", std::process::id()));
        let mut path = root.clone();
        for _ in 0..64 {
            path.push("d");
        }
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("end"), "fixture").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, path.join("link")).unwrap();
        let mut seen = Vec::new();
        super::collect_recursive(&root, &mut seen).unwrap();
        assert_eq!(seen.len(), 65 + usize::from(cfg!(unix)));
        assert!(seen.contains(&path.join("end")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    use super::*;

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn write_override_newer_than_generated(repo: &Path, content: &str) -> std::time::SystemTime {
        let generated_mtime = [ONBOARDING_JSON_PATH, ACT_STARTER_JSON_PATH]
            .into_iter()
            .map(|relative| {
                std::fs::metadata(repo.join(relative))
                    .unwrap()
                    .modified()
                    .unwrap()
            })
            .max()
            .unwrap();
        let override_mtime = generated_mtime + std::time::Duration::from_secs(5);
        let override_path = repo.join(ONBOARDING_OVERRIDE_PATH);
        write(&override_path, content);
        std::fs::File::options()
            .write(true)
            .open(override_path)
            .unwrap()
            .set_modified(override_mtime)
            .unwrap();
        override_mtime
    }

    #[test]
    fn path_projection_matches_generated_onboarding_pairs() {
        let repo = fixture_repo("path-projection");
        let files = expected_onboarding_files(&repo).unwrap();
        let paths: Vec<_> = files.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(paths, ONBOARDING_TARGETS);
        for (path, contents) in &files {
            match path.as_str() {
                ONBOARDING_JSON_PATH | ACT_STARTER_JSON_PATH => {
                    assert!(pyjson::loads(contents).unwrap().is_object());
                }
                ONBOARDING_CLAUDE_PATH | ONBOARDING_CODEX_PATH => {
                    assert!(contents.contains("name: repo-onboarding"))
                }
                ACT_CLAUDE_PATH | ACT_CODEX_PATH => assert!(contents.contains("name: repo-act")),
                other => panic!("unexpected target {other}"),
            }
        }
        std::fs::remove_dir_all(repo).unwrap();
    }

    fn fixture_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aethyme-enhance-onboarding-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(repo: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn committed_git_repo(tag: &str) -> PathBuf {
        let repo = fixture_repo(tag);
        git(&repo, &["init"]);
        git(&repo, &["config", "user.name", "Aethyme Tests"]);
        git(&repo, &["config", "user.email", "aethyme@example.test"]);
        write(&repo.join("README.md"), "fixture\n");
        git(&repo, &["add", "README.md"]);
        git(&repo, &["commit", "-m", "test: initialize fixture"]);
        repo
    }

    fn linked_worktree(repo: &Path, tag: &str) -> PathBuf {
        let worktree = repo.with_file_name(format!(
            "aethyme-enhance-session-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&worktree);
        let worktree_arg = worktree.to_string_lossy().into_owned();
        git(
            repo,
            &[
                "worktree",
                "add",
                "-b",
                &format!("test/{tag}"),
                &worktree_arg,
            ],
        );
        worktree
    }

    fn linked_worktree_at(repo: &Path, worktree: &Path) {
        let _ = std::fs::remove_dir_all(worktree);
        let worktree_arg = worktree.to_string_lossy().into_owned();
        git(
            repo,
            &["worktree", "add", "--detach", &worktree_arg, "HEAD"],
        );
    }

    fn commit_all(repo: &Path, message: &str) {
        git(repo, &["add", "--all"]);
        git(repo, &["commit", "-m", message]);
    }

    fn value_strings(value: &Value) -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(Value::py_str)
            .collect()
    }

    fn artifact_paths(artifact: &Value, key: &str) -> Vec<String> {
        artifact
            .get(key)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item.get("path").map(Value::py_str))
            .collect()
    }

    #[test]
    fn tracked_path_parser_is_nul_safe() {
        assert_eq!(
            parse_git_paths_z(b"src/main.rs\0misc\nnode_modules/pkg.js\0tab\tname.txt\0"),
            vec!["src/main.rs", "misc\nnode_modules/pkg.js", "tab\tname.txt"]
        );
    }

    #[test]
    fn tracked_snapshot_does_not_split_newlines_inside_git_paths() {
        let repo = committed_git_repo("nul-safe-paths");
        let unusual_path = "misc\nnode_modules/package/index.js";
        write(&repo.join(unusual_path), "module.exports = {};\n");
        git(&repo, &["add", unusual_path]);

        let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
        assert!(snapshot.contains_file(unusual_path));
        assert!(!snapshot.contains_directory("node_modules"));
        let artifact = build_onboarding_artifact(&repo).unwrap();
        assert!(!artifact_paths(&artifact, "caution_zones").contains(&"node_modules".to_string()));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn repository_name_parses_common_remote_url_forms() {
        for (url, expected) in [
            ("https://github.com/example/alpha.git", "alpha"),
            ("ssh://git@github.com/example/bravo.git", "bravo"),
            ("git@github.com:example/charlie.git", "charlie"),
            ("/srv/git/delta.git", "delta"),
            ("file:///srv/git/echo.git/", "echo"),
        ] {
            assert_eq!(
                repository_name_from_remote_url(url).as_deref(),
                Some(expected),
                "remote URL: {url}"
            );
        }
    }

    #[test]
    fn repository_name_uses_canonical_remote_from_a_linked_worktree() {
        let repo = committed_git_repo("remote-primary");
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "git@github.com:Example/Canonical-Repository.git",
            ],
        );
        let worktree = linked_worktree(&repo, "remote-derived-name");

        let artifact = build_onboarding_artifact(&worktree).unwrap();
        assert_eq!(
            artifact.get("repo").unwrap().get("name").unwrap().as_str(),
            Some("Canonical-Repository")
        );
        assert!(
            render_onboarding_skill(&artifact)
                .unwrap()
                .contains("# Repo Onboarding: Canonical-Repository\n")
        );

        std::fs::remove_dir_all(&worktree).unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn repository_name_without_remote_uses_primary_worktree() {
        let repo = committed_git_repo("canonical-primary");
        let expected = repo.file_name().unwrap().to_string_lossy().into_owned();
        let worktree = linked_worktree(&repo, "must-not-be-used");

        let artifact = build_onboarding_artifact(&worktree).unwrap();
        assert_eq!(
            artifact.get("repo").unwrap().get("name").unwrap().as_str(),
            Some(expected.as_str())
        );

        std::fs::remove_dir_all(&worktree).unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn onboarding_surfaces_use_only_tracked_paths() {
        let repo = committed_git_repo("tracked-surfaces");
        write(
            &repo.join(".gitignore"),
            "node_modules/\nbuild/\ntarget/\ndist/\n",
        );
        write(&repo.join("src/main.ts"), "export const main = true;\n");
        write(&repo.join("tests/main.test.ts"), "export {};\n");
        write(&repo.join("migrations/001.sql"), "select 1;\n");
        write(
            &repo.join("package.json"),
            r#"{"main":"dist/index.js","scripts":{"start":"node dist/index.js"}}"#,
        );
        git(
            &repo,
            &[
                "add",
                ".gitignore",
                "src/main.ts",
                "tests/main.test.ts",
                "migrations/001.sql",
                "package.json",
            ],
        );

        write(&repo.join("app.py"), "print('untracked')\n");
        write(&repo.join("dist/index.js"), "console.log('ignored');\n");
        write(&repo.join("build/generated.js"), "generated\n");
        write(&repo.join("target/debug/local"), "local\n");
        write(
            &repo.join("node_modules/local-dependency/index.js"),
            "module.exports = {};\n",
        );

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let areas = artifact_paths(&artifact, "areas");
        assert!(areas.contains(&"src".to_string()));
        assert!(areas.contains(&"tests".to_string()));
        for excluded in ["node_modules", "build", "target", "dist"] {
            assert!(!areas.contains(&excluded.to_string()), "area: {excluded}");
        }

        let entrypoints = artifact_paths(&artifact, "entrypoints");
        assert!(entrypoints.contains(&"src/main.ts".to_string()));
        assert!(entrypoints.contains(&"tests".to_string()));
        assert!(entrypoints.contains(&"package.json:scripts.start".to_string()));
        assert!(!entrypoints.contains(&"app.py".to_string()));
        assert!(!entrypoints.contains(&"dist/index.js".to_string()));

        let caution = artifact_paths(&artifact, "caution_zones");
        assert!(caution.contains(&"migrations".to_string()));
        for excluded in ["node_modules", "build", "target", "dist"] {
            assert!(
                !caution.contains(&excluded.to_string()),
                "caution: {excluded}"
            );
        }

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn onboarding_is_identical_across_linked_worktree_names() {
        let repo = committed_git_repo("stable-across-worktrees");
        let worktree = linked_worktree(&repo, "different-directory-name");

        assert_eq!(
            expected_onboarding_files(&repo).unwrap(),
            expected_onboarding_files(&worktree).unwrap()
        );

        std::fs::remove_dir_all(&worktree).unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn onboarding_is_identical_across_same_named_linked_worktrees() {
        let repo = committed_git_repo("same-name-source");
        let parent = repo.with_file_name(format!(
            "aethyme-enhance-same-name-parent-{}",
            std::process::id()
        ));
        let first = parent.join("first").join("workspace");
        let second = parent.join("second").join("workspace");
        linked_worktree_at(&repo, &first);
        linked_worktree_at(&repo, &second);

        assert_eq!(
            expected_onboarding_files(&first).unwrap(),
            expected_onboarding_files(&second).unwrap()
        );

        std::fs::remove_dir_all(&first).unwrap();
        std::fs::remove_dir_all(&second).unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn nested_cargo_workspace_is_discovered_without_a_root_manifest() {
        let repo = committed_git_repo("nested-cargo-workspace");
        write(
            &repo.join("products/tool/Cargo.toml"),
            "[workspace]\nmembers = [\"crates/router\", \"crates/engine\"]\nresolver = \"2\"\n",
        );
        for (name, source) in [("router", "fn main() {}\n"), ("engine", "fn main() {}\n")] {
            write(
                &repo.join(format!("products/tool/crates/{name}/Cargo.toml")),
                &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
            );
            write(
                &repo.join(format!("products/tool/crates/{name}/src/main.rs")),
                source,
            );
        }
        commit_all(&repo, "test: add nested cargo workspace");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let repo_facts = artifact.get("repo").unwrap();
        assert_eq!(
            repo_facts.get("package_manager").unwrap().as_str(),
            Some("cargo")
        );
        assert!(value_strings(repo_facts.get("languages").unwrap()).contains(&"rust".into()));
        assert!(
            value_strings(repo_facts.get("manifests").unwrap())
                .contains(&"products/tool/Cargo.toml".into())
        );
        assert_eq!(
            artifact
                .get("primary_workspace")
                .unwrap()
                .get("root")
                .unwrap()
                .as_str(),
            Some("products/tool")
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn mixed_monorepo_keeps_specialized_python_commands_out_of_primary_test() {
        let repo = committed_git_repo("mixed-workspaces");
        write(
            &repo.join("packages/product/Cargo.toml"),
            "[workspace]\nmembers = [\"crates/router\", \"crates/engine\"]\nresolver = \"2\"\n",
        );
        for name in ["router", "engine"] {
            write(
                &repo.join(format!("packages/product/crates/{name}/Cargo.toml")),
                &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
            );
            write(
                &repo.join(format!("packages/product/crates/{name}/src/main.rs")),
                "fn main() {}\n",
            );
        }
        write(
            &repo.join("packages/evaluation/pyproject.toml"),
            "[project]\nname = \"evaluation\"\nversion = \"0.1.0\"\n",
        );
        write(
            &repo.join("packages/evaluation/tests/test_eval.py"),
            "def test_ok(): assert True\n",
        );
        write(
            &repo.join("packages/product/Cargo.lock"),
            "# fixture lock\n",
        );
        write(
            &repo.join("packages/evaluation/uv.lock"),
            "# fixture lock\n",
        );
        write(
            &repo.join(".github/workflows/test.yml"),
            "jobs:\n  test:\n    steps:\n      - run: cargo test --manifest-path packages/product/Cargo.toml --workspace\n      - run: pytest packages/evaluation\n",
        );
        commit_all(&repo, "test: add mixed workspace fixture");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        assert_eq!(
            artifact
                .get("repo")
                .unwrap()
                .get("package_manager")
                .unwrap()
                .as_str(),
            Some("cargo")
        );
        assert_eq!(
            artifact
                .get("primary_commands")
                .unwrap()
                .get("fast_test")
                .unwrap()
                .as_str(),
            Some("cargo test --manifest-path packages/product/Cargo.toml --workspace")
        );
        let commands = artifact.get("commands").unwrap().as_array().unwrap();
        assert!(commands.iter().any(|command| {
            command.get("command").unwrap().as_str() == Some("python -m pytest packages/evaluation")
                && command.get("workspace_root").unwrap().as_str() == Some("packages/evaluation")
        }));
        assert_ne!(
            artifact
                .get("primary_commands")
                .unwrap()
                .get("fast_test")
                .unwrap()
                .as_str(),
            Some("pytest")
        );
        let workspaces = artifact.get("workspaces").unwrap().as_array().unwrap();
        assert!(workspaces.iter().any(|workspace| {
            workspace.get("root").unwrap().as_str() == Some("packages/product")
                && value_strings(workspace.get("lockfiles").unwrap())
                    .contains(&"packages/product/Cargo.lock".into())
        }));
        assert!(workspaces.iter().any(|workspace| {
            workspace.get("root").unwrap().as_str() == Some("packages/evaluation")
                && value_strings(workspace.get("lockfiles").unwrap())
                    .contains(&"packages/evaluation/uv.lock".into())
        }));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn stale_supporting_manifest_cannot_invent_product_facts() {
        let repo = committed_git_repo("stale-supporting-manifest");
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "git@github.com:example/Aethyme.git",
            ],
        );
        write(
            &repo.join("packages/aethyme/package.json"),
            r#"{"scripts":{"test":"python3 -m pytest tests/ -v","lint":"ruff check src/"}}"#,
        );
        write(
            &repo.join("packages/aethyme/rust/Cargo.toml"),
            "[workspace]\nmembers = [\"crates/router\", \"crates/helper\"]\nresolver = \"2\"\n",
        );
        for (member, package) in [("router", "aethyme"), ("helper", "broker-cli-shim")] {
            write(
                &repo.join(format!("packages/aethyme/rust/crates/{member}/Cargo.toml")),
                &format!(
                    "[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"
                ),
            );
            write(
                &repo.join(format!("packages/aethyme/rust/crates/{member}/src/main.rs")),
                "fn main() {}\n",
            );
        }
        commit_all(&repo, "test: add product and stale supporting manifest");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let repo_facts = artifact.get("repo").unwrap();
        assert_eq!(
            value_strings(repo_facts.get("languages").unwrap()),
            vec!["rust"]
        );
        assert_eq!(
            repo_facts.get("package_manager").unwrap().as_str(),
            Some("cargo")
        );
        let commands = artifact.get("commands").unwrap().as_array().unwrap();
        assert!(
            !commands.iter().any(|command| command
                .get("command")
                .unwrap()
                .py_str()
                .contains("pytest"))
        );
        assert!(
            artifact
                .get("primary_commands")
                .unwrap()
                .get("lint")
                .is_none()
        );
        assert_eq!(
            artifact
                .get("primary_entrypoints")
                .unwrap()
                .get("cli")
                .unwrap()
                .get("executable_name")
                .unwrap()
                .as_str(),
            Some("aethyme")
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn ignored_and_untracked_manifests_never_enter_workspace_inventory() {
        let repo = committed_git_repo("tracked-workspace-inventory");
        write(
            &repo.join(".gitignore"),
            "node_modules/\ntarget/\n.venv/\nlocal/\n",
        );
        write(
            &repo.join("packages/kept/Cargo.toml"),
            "[package]\nname = \"kept\"\nversion = \"0.1.0\"\n",
        );
        write(&repo.join("packages/kept/src/lib.rs"), "pub fn kept() {}\n");
        commit_all(&repo, "test: add tracked workspace");
        write(&repo.join("package.json"), "{}\n");
        write(&repo.join("node_modules/pkg/package.json"), "{}\n");
        write(&repo.join("target/Cargo.toml"), "[workspace]\n");
        write(
            &repo.join(".venv/pyproject.toml"),
            "[project]\nname='ignored'\n",
        );
        write(&repo.join("local/go.mod"), "module untracked\n");

        let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
        let inventory = WorkspaceInventory::discover(&repo, &snapshot).unwrap();
        let roots = inventory
            .workspaces
            .iter()
            .map(|workspace| workspace.root.as_str())
            .collect::<Vec<_>>();
        assert_eq!(roots, vec!["packages/kept"]);
        assert_eq!(inventory.manifests, vec!["packages/kept/Cargo.toml"]);

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn workspace_inventory_types_nested_members_locks_commands_and_evidence() {
        let repo = committed_git_repo("typed-workspace-inventory");
        write(
            &repo.join("products/tool/Cargo.toml"),
            "[workspace]\nmembers = [\"crates/router\"]\nresolver = \"2\"\n",
        );
        write(
            &repo.join("products/tool/crates/router/Cargo.toml"),
            "[package]\nname = \"router\"\nversion = \"0.1.0\"\n",
        );
        write(
            &repo.join("products/tool/crates/router/src/main.rs"),
            "fn main() {}\n",
        );
        write(&repo.join("products/tool/Cargo.lock"), "# fixture lock\n");
        write(
            &repo.join(".github/workflows/test.yml"),
            "steps:\n  - run: cargo test --manifest-path products/tool/Cargo.toml --workspace\n",
        );
        commit_all(&repo, "test: add typed workspace fixture");

        let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
        let inventory = WorkspaceInventory::discover(&repo, &snapshot).unwrap();
        assert_eq!(inventory.workspaces.len(), 1);
        let workspace = &inventory.workspaces[0];
        assert_eq!(workspace.root, "products/tool");
        assert_eq!(workspace.manifest_path, "products/tool/Cargo.toml");
        assert_eq!(workspace.manifest_kind, WorkspaceManifestKind::Cargo);
        assert_eq!(workspace.package_manager, "cargo");
        assert_eq!(workspace.languages, vec!["rust"]);
        assert_eq!(workspace.members, vec!["products/tool/crates/router"]);
        assert_eq!(workspace.lockfiles, vec!["products/tool/Cargo.lock"]);
        assert!(workspace.declares_workspace);
        assert_eq!(workspace.source_file_count, 1);
        assert_eq!(workspace.executable_entrypoint_count, 1);
        assert_eq!(workspace.ci_mention_count, 1);
        assert!(workspace.candidate_commands.iter().any(|command| {
            command.kind == "fast_test"
                && command.command
                    == "cargo test --manifest-path products/tool/Cargo.toml --workspace"
                && command.source == "products/tool/Cargo.toml"
                && command.confidence == "high"
        }));
        assert!(workspace.evidence.iter().any(|evidence| {
            evidence.kind == "tracked_manifest"
                && evidence.detail == "products/tool/Cargo.toml"
                && evidence.confidence == "high"
        }));
        assert_eq!(workspace.confidence, "high");

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn workspace_inventory_excludes_cargo_excluded_members_but_keeps_manifests() {
        let repo = committed_git_repo("cargo-workspace-excluded-vendor");
        let workspace_root = repo.join("packages/aethyme/rust");
        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep", "vendor/explicit"]
exclude = ["vendor/explicit", "vendor/ignored-*"]
resolver = "2"
"#,
        );
        write(
            &workspace_root.join("crates/keep/Cargo.toml"),
            r#"[package]
name = "keep"
version = "0.1.0"

[dependencies]
explicit = { path = "../../vendor/explicit" }
ignored-helper = { path = "../../vendor/ignored-helper" }
libsqlite3-sys = { path = "../../vendor/libsqlite3-sys-0.30.1" }
keep-sub = { path = "sub" }
vendor-other = { path = "../../vendor-other" }
"#,
        );
        write(
            &workspace_root.join("crates/keep/sub/Cargo.toml"),
            "[package]\nname = \"keep-sub\"\nversion = \"0.1.0\"\n",
        );
        write(
            &workspace_root.join("vendor/explicit/Cargo.toml"),
            "[package]\nname = \"explicit\"\nversion = \"0.1.0\"\n",
        );
        write(
            &workspace_root.join("vendor/libsqlite3-sys-0.30.1/Cargo.toml"),
            "[package]\nname = \"libsqlite3-sys\"\nversion = \"0.1.0\"\n",
        );
        write(
            &workspace_root.join("vendor/ignored-helper/Cargo.toml"),
            "[package]\nname = \"ignored-helper\"\nversion = \"0.1.0\"\n",
        );
        write(
            &workspace_root.join("vendor-other/Cargo.toml"),
            "[package]\nname = \"vendor-other\"\nversion = \"0.1.0\"\n",
        );
        commit_all(&repo, "test: add Cargo workspace exclusions");

        let discover_inventory = || {
            let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
            let inventory = WorkspaceInventory::discover(&repo, &snapshot).unwrap();
            assert_eq!(inventory.workspaces.len(), 1);
            (inventory.workspaces[0].members.clone(), inventory.manifests)
        };
        let (members, manifests) = discover_inventory();
        assert_eq!(
            members,
            vec![
                "packages/aethyme/rust/crates/keep",
                "packages/aethyme/rust/crates/keep/sub",
                "packages/aethyme/rust/vendor-other",
                "packages/aethyme/rust/vendor/explicit",
                "packages/aethyme/rust/vendor/ignored-helper",
                "packages/aethyme/rust/vendor/libsqlite3-sys-0.30.1",
            ]
        );
        for manifest in [
            "packages/aethyme/rust/Cargo.toml",
            "packages/aethyme/rust/crates/keep/Cargo.toml",
            "packages/aethyme/rust/crates/keep/sub/Cargo.toml",
            "packages/aethyme/rust/vendor-other/Cargo.toml",
            "packages/aethyme/rust/vendor/explicit/Cargo.toml",
            "packages/aethyme/rust/vendor/ignored-helper/Cargo.toml",
            "packages/aethyme/rust/vendor/libsqlite3-sys-0.30.1/Cargo.toml",
        ] {
            assert!(manifests.contains(&manifest.to_string()));
        }

        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep"]
exclude = ["vendor/libsqlite3-sys-0.30.1", "vendor/ignored-helper"]
resolver = "2"
"#,
        );
        let (members, manifests) = discover_inventory();
        assert_eq!(
            members,
            vec![
                "packages/aethyme/rust/crates/keep",
                "packages/aethyme/rust/crates/keep/sub",
                "packages/aethyme/rust/vendor-other",
                "packages/aethyme/rust/vendor/explicit",
            ]
        );
        assert!(manifests.contains(
            &"packages/aethyme/rust/vendor/libsqlite3-sys-0.30.1/Cargo.toml".to_string()
        ));
        assert!(
            manifests
                .contains(&"packages/aethyme/rust/vendor/ignored-helper/Cargo.toml".to_string())
        );

        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep"]
exclude = ["crates"]
resolver = "2"
"#,
        );
        let (members, _) = discover_inventory();
        assert_eq!(
            members,
            vec![
                "packages/aethyme/rust/crates/keep",
                "packages/aethyme/rust/crates/keep/sub",
                "packages/aethyme/rust/vendor-other",
                "packages/aethyme/rust/vendor/explicit",
                "packages/aethyme/rust/vendor/ignored-helper",
                "packages/aethyme/rust/vendor/libsqlite3-sys-0.30.1",
            ]
        );

        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep"]
exclude = ["./vendor"]
resolver = "2"
"#,
        );
        let (members, _) = discover_inventory();
        assert_eq!(
            members,
            vec![
                "packages/aethyme/rust/crates/keep",
                "packages/aethyme/rust/crates/keep/sub",
                "packages/aethyme/rust/vendor-other",
            ]
        );

        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep"]
exclude = ["./vendor/../vendor"]
resolver = "2"
"#,
        );
        let (members, _) = discover_inventory();
        assert_eq!(
            members,
            vec![
                "packages/aethyme/rust/crates/keep",
                "packages/aethyme/rust/crates/keep/sub",
                "packages/aethyme/rust/vendor-other",
                "packages/aethyme/rust/vendor/explicit",
                "packages/aethyme/rust/vendor/ignored-helper",
                "packages/aethyme/rust/vendor/libsqlite3-sys-0.30.1",
            ]
        );

        write(
            &workspace_root.join("Cargo.toml"),
            r#"[workspace]
members = ["crates/keep"]
exclude = ["."]
resolver = "2"
"#,
        );
        let (members, _) = discover_inventory();
        assert!(members.is_empty());

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn primary_workspace_ranking_uses_structure_ci_entrypoints_and_source_footprint() {
        let repo = committed_git_repo("rank-workspaces");
        write(
            &repo.join("packages/product/Cargo.toml"),
            "[workspace]\nmembers = [\"crates/router\", \"crates/engine\"]\nresolver = \"2\"\n",
        );
        for name in ["router", "engine"] {
            write(
                &repo.join(format!("packages/product/crates/{name}/Cargo.toml")),
                &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
            );
            write(
                &repo.join(format!("packages/product/crates/{name}/src/main.rs")),
                "fn main() {}\n",
            );
        }
        write(
            &repo.join("packages/evaluation/pyproject.toml"),
            "[project]\nname = \"evaluation\"\nversion = \"0.1.0\"\n",
        );
        write(
            &repo.join("packages/evaluation/test_eval.py"),
            "def test_ok(): assert True\n",
        );
        write(
            &repo.join(".github/workflows/test.yml"),
            "steps:\n  - run: cargo test --manifest-path packages/product/Cargo.toml --workspace\n",
        );
        commit_all(&repo, "test: add ranked workspaces");

        let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
        let inventory = WorkspaceInventory::discover(&repo, &snapshot).unwrap();
        assert_eq!(inventory.primary().unwrap().root, "packages/product");
        assert_eq!(inventory.languages_primary_first(), vec!["rust", "python"]);
        let artifact = build_onboarding_artifact(&repo).unwrap();
        let repo_facts = artifact.get("repo").unwrap();
        assert_eq!(
            repo_facts.get("package_manager").unwrap().as_str(),
            Some("cargo")
        );
        assert_eq!(
            value_strings(repo_facts.get("languages").unwrap()),
            vec!["rust", "python"]
        );
        assert_eq!(
            value_strings(repo_facts.get("manifests").unwrap()),
            vec![
                "packages/evaluation/pyproject.toml".to_string(),
                "packages/product/Cargo.toml".to_string(),
                "packages/product/crates/engine/Cargo.toml".to_string(),
                "packages/product/crates/router/Cargo.toml".to_string(),
            ]
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn repository_root_manifest_outranks_nested_workspace() {
        let repo = committed_git_repo("rank-root-manifest");
        write(
            &repo.join("pyproject.toml"),
            "[project]\nname = \"root-product\"\nversion = \"0.1.0\"\n",
        );
        write(&repo.join("src/main.py"), "print('root')\n");
        write(
            &repo.join("tools/helper/Cargo.toml"),
            "[workspace]\nmembers = [\"cli\"]\n",
        );
        write(
            &repo.join("tools/helper/cli/Cargo.toml"),
            "[package]\nname = \"helper\"\nversion = \"0.1.0\"\n",
        );
        write(&repo.join("tools/helper/cli/src/main.rs"), "fn main() {}\n");
        commit_all(&repo, "test: add root and nested workspaces");

        let snapshot = OnboardingFileSnapshot::discover(&repo).unwrap();
        let inventory = WorkspaceInventory::discover(&repo, &snapshot).unwrap();
        assert_eq!(inventory.primary().unwrap().root, ".");
        assert_eq!(inventory.primary().unwrap().package_manager, "python");

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn source_digest_tracks_bytes_not_only_dirty_path_names() {
        let repo = committed_git_repo("content-digest");
        write(&repo.join("README.md"), "first dirty contents\n");
        let first = build_onboarding_artifact(&repo).unwrap();
        write(&repo.join("README.md"), "second dirty content\n");
        let second = build_onboarding_artifact(&repo).unwrap();

        assert_ne!(
            first
                .get("freshness")
                .unwrap()
                .get("source_digest")
                .unwrap(),
            second
                .get("freshness")
                .unwrap()
                .get("source_digest")
                .unwrap()
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn generated_outputs_and_commit_identity_do_not_invalidate_onboarding() {
        let repo = committed_git_repo("stable-after-commit");
        crate::deploy::deploy(&repo, true).unwrap();
        // Deployment intentionally adds README guidance, which is source input.
        // Committing that updated source and the generated outputs must not
        // change the onboarding derived from those same bytes.
        let expected = expected_onboarding_files(&repo).unwrap();
        git(&repo, &["add", "--all"]);
        git(&repo, &["commit", "-m", "docs: generate onboarding"]);

        assert_eq!(expected_onboarding_files(&repo).unwrap(), expected);
        let artifact = build_onboarding_artifact(&repo).unwrap();
        let freshness = artifact.get("freshness").unwrap();
        assert_eq!(freshness.get("source_commit"), Some(&Value::Null));
        assert!(freshness.get("generated_at").is_none());
        assert!(freshness.get("snapshot_key").is_none());
        assert!(freshness.get("repo_dirty").is_none());

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn renderer_keeps_optional_source_commit_as_informational_provenance() {
        let repo = committed_git_repo("optional-source-commit");
        let mut artifact = build_onboarding_artifact(&repo).unwrap();
        let mut freshness = artifact.get("freshness").unwrap().clone();
        freshness.set("source_commit", Value::str("0123456789abcdef"));
        artifact.set("freshness", freshness);

        let rendered = render_onboarding_skill(&artifact).unwrap();
        assert!(rendered.contains("- Source commit: `0123456789abcdef`"));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn rebase_with_the_same_tracked_contents_keeps_onboarding_unchanged() {
        let repo = committed_git_repo("rebase-independent");
        git(&repo, &["checkout", "-b", "topic"]);
        git(&repo, &["commit", "--allow-empty", "-m", "test: topic"]);
        let before = expected_onboarding_files(&repo).unwrap();

        git(&repo, &["checkout", "-b", "upstream", "HEAD~1"]);
        git(&repo, &["commit", "--allow-empty", "-m", "test: upstream"]);
        git(&repo, &["checkout", "topic"]);
        git(&repo, &["rebase", "upstream"]);

        assert_eq!(expected_onboarding_files(&repo).unwrap(), before);

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn onboarding_overrides_can_opt_in_untracked_generated_surfaces() {
        let repo = committed_git_repo("override-local-surface");
        write(&repo.join(".gitignore"), "generated/\n");
        write(&repo.join("generated/local-service.ts"), "export {};\n");
        write(
            &repo.join(ONBOARDING_OVERRIDE_PATH),
            r#"{
  "areas": [{"path": "generated", "role": "generated_or_vendor", "reason": "maintainer-approved local generator output", "confidence": "high"}],
  "entrypoints": [{"path": "generated/local-service.ts", "kind": "file", "role": "app", "reason": "maintainer-approved local service", "confidence": "high"}],
  "caution_zones": [{"path": "generated", "reason": "intentional local generated area"}]
}"#,
        );
        git(&repo, &["add", ".gitignore", ONBOARDING_OVERRIDE_PATH]);

        let artifact = build_onboarding_artifact(&repo).unwrap();
        assert_eq!(artifact_paths(&artifact, "areas"), vec!["generated"]);
        assert_eq!(
            artifact_paths(&artifact, "entrypoints"),
            vec!["generated/local-service.ts"]
        );
        assert_eq!(
            artifact
                .get("primary_entrypoints")
                .unwrap()
                .get("app")
                .unwrap()
                .get("path")
                .unwrap()
                .as_str(),
            Some("generated/local-service.ts")
        );
        assert_eq!(
            artifact_paths(&artifact, "caution_zones"),
            vec!["generated"]
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn bare_repo_artifact_matches_python_shapes() {
        let repo = fixture_repo("bare");
        write(
            &repo.join("README.md"),
            "# Fixture Repo\n\nEnhance target.\n",
        );
        write(&repo.join("src/main.py"), "def entry():\n    return 1\n");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let json = pyjson::dumps_indent2(&artifact);
        assert!(json.contains("\"schema_version\": \"aethyme-onboarding-v2\""));
        assert!(json.contains("\"kind\": \"repository\""));
        assert!(json.contains("\"package_manager\": \"unknown\""));
        // Entrypoint detection: src/main.py as app entrypoint.
        assert!(json.contains("\"path\": \"src/main.py\""));
        assert!(json.contains("conventional source application entrypoint"));
        // Areas: src as source.
        assert!(json.contains("\"role\": \"source\""));
        // No manifests → empty lists render as [].
        assert!(json.contains("\"commands\": [],"));
        assert!(json.contains("\"generator\": \"deterministic\""));

        let act = build_act_starter_artifact(&artifact).unwrap();
        let act_json = pyjson::dumps_indent2(&act);
        assert!(act_json.contains("\"fast_test\": null"));
        assert!(act_json.contains("\"derived_from\": \".aethyme/generated/onboarding.json\""));

        let skill = render_onboarding_skill(&artifact).unwrap();
        assert!(skill.contains("# Repo Onboarding:"));
        assert!(skill.contains("- Languages: `unknown`"));
        assert!(skill.contains("- Source digest: `"));

        let act_skill = render_act_skill(&act).unwrap();
        assert!(act_skill.contains("# Repo Act:"));
        assert!(act_skill.contains("## Useful Commands"));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn overrides_replace_lists_and_append_notes() {
        let repo = fixture_repo("overrides");
        write(&repo.join("README.md"), "readme\n");
        write(
            &repo.join(ONBOARDING_OVERRIDE_PATH),
            r#"{"notes": ["Use sandbox creds"], "commands": [{"kind": "test", "command": "./t.sh", "source": "manual-override", "confidence": "high"}]}"#,
        );

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let json = pyjson::dumps_indent2(&artifact);
        assert!(json.contains("\"command\": \"./t.sh\""));
        // notes land after freshness, before telemetry (insertion order).
        let notes_pos = json
            .find("\"notes\": [\n    \"Use sandbox creds\"")
            .unwrap();
        let freshness_pos = json.find("\"freshness\"").unwrap();
        let telemetry_pos = json.find("\"telemetry\"").unwrap();
        assert!(freshness_pos < notes_pos && notes_pos < telemetry_pos);
        assert!(json.contains("\"overrides_applied\": true"));
        assert!(json.contains("\"override_source\": \".aethyme/overrides/onboarding.json\""));

        // Act starter picks the override "test" command as fast_test.
        let act = build_act_starter_artifact(&artifact).unwrap();
        assert_eq!(
            act.get("commands")
                .unwrap()
                .get("fast_test")
                .unwrap()
                .as_str(),
            Some("./t.sh")
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn v1_artifacts_remain_readable_during_v2_migration() {
        let repo = committed_git_repo("v1-readable");
        let mut artifact = build_onboarding_artifact(&repo).unwrap();
        artifact.set("schema_version", Value::str(ONBOARDING_SCHEMA_V1));
        artifact.remove("workspaces");
        artifact.remove("primary_workspace");
        artifact.remove("generated_paths");
        artifact.remove("dangerous_paths");
        if let Some(repo_facts) = artifact.get("repo").cloned() {
            let mut repo_facts = repo_facts;
            repo_facts.remove("primary_language");
            artifact.set("repo", repo_facts);
        }

        validate_onboarding_schema(&artifact).unwrap();
        build_act_starter_artifact(&artifact).unwrap();
        let rendered = render_onboarding_skill(&artifact).unwrap();
        assert!(!rendered.contains("## Workspaces"));
        assert!(!rendered.contains("## Generated and Dangerous Paths"));

        artifact.set("schema_version", Value::str("aethyme-onboarding-v99"));
        assert!(validate_onboarding_schema(&artifact).is_err());

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn workspace_entrypoints_publish_executable_names() {
        let repo = committed_git_repo("workspace-entrypoints");
        write(
            &repo.join("product/Cargo.toml"),
            "[workspace]\nmembers = [\"router\", \"engine\"]\n",
        );
        write(
            &repo.join("product/router/Cargo.toml"),
            "[package]\nname = \"router-package\"\nversion = \"0.1.0\"\n\n[[bin]]\nname = \"aethyme\"\npath = \"src/main.rs\"\n",
        );
        write(&repo.join("product/router/src/main.rs"), "fn main() {}\n");
        write(
            &repo.join("product/engine/Cargo.toml"),
            "[package]\nname = \"engine-package\"\nversion = \"0.1.0\"\n\n[[bin]]\nname = \"aethyme-engine-cli\"\npath = \"src/bin/aethyme-engine-cli.rs\"\n",
        );
        write(
            &repo.join("product/engine/src/bin/aethyme-engine-cli.rs"),
            "fn main() {}\n",
        );
        commit_all(&repo, "test: add workspace binaries");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        let entrypoints = artifact.get("entrypoints").unwrap().as_array().unwrap();
        let names = entrypoints
            .iter()
            .filter_map(|entrypoint| entrypoint.get("executable_name"))
            .map(Value::py_str)
            .collect::<Vec<_>>();
        assert!(names.contains(&"aethyme".into()));
        assert!(names.contains(&"aethyme-engine-cli".into()));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn v2_artifact_exposes_tracked_generated_and_dangerous_paths() {
        let repo = committed_git_repo("path-controls");
        write(&repo.join(".aethyme/generated/context.json"), "{}\n");
        write(
            &repo.join(".aethyme/gates.toml"),
            "[[gate]]\nname='test'\ncommand='true'\n",
        );
        write(&repo.join(".github/workflows/test.yml"), "jobs: {}\n");
        write(&repo.join("services/api/migrations/001.sql"), "select 1;\n");
        write(
            &repo.join("packages/lib/generated/client.rs"),
            "// generated\n",
        );
        commit_all(&repo, "test: add controlled paths");

        let artifact = build_onboarding_artifact(&repo).unwrap();
        assert_eq!(
            artifact.get("schema_version").unwrap().as_str(),
            Some(ONBOARDING_SCHEMA_V2)
        );
        let generated = artifact_paths(&artifact, "generated_paths");
        assert!(generated.contains(&".aethyme/generated".into()));
        assert!(generated.contains(&"packages/lib/generated".into()));
        let dangerous = artifact_paths(&artifact, "dangerous_paths");
        assert!(dangerous.contains(&".aethyme/gates.toml".into()));
        assert!(dangerous.contains(&".github/workflows".into()));
        assert!(dangerous.contains(&"services/api/migrations".into()));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn override_template_matches_python_dumps_shape() {
        let json = pyjson::dumps_indent2(&override_template());
        assert!(json.starts_with("{\n  \"repo\": {\n    \"kind\": \"service\"\n  },"));
        assert!(json.contains("\"command\": \"./scripts/test-fast.sh\""));
        assert!(json.contains("\"Use sandbox credentials from 1Password.\""));
        assert!(json.contains("\"skip_when\": [\n      \"single known file\"\n    ]"));
    }

    #[test]
    fn override_freshness_accepts_unchanged_act_after_valid_regeneration() {
        let repo = committed_git_repo("freshness-unchanged-act");
        crate::deploy::deploy_supporting_artifacts(&repo, false).unwrap();

        let act_path = repo.join(ACT_STARTER_JSON_PATH);
        let act_before = std::fs::read(&act_path).unwrap();
        let act_mtime_before = std::fs::metadata(&act_path).unwrap().modified().unwrap();
        let override_mtime =
            write_override_newer_than_generated(&repo, r#"{"notes": ["A maintainer note"]}"#);

        let actions = crate::deploy::deploy_supporting_artifacts(&repo, false).unwrap();
        assert_eq!(
            actions
                .iter()
                .find(|action| action.relative_path == ONBOARDING_JSON_PATH)
                .unwrap()
                .action,
            "updated"
        );
        assert_eq!(
            actions
                .iter()
                .find(|action| action.relative_path == ACT_STARTER_JSON_PATH)
                .unwrap()
                .action,
            "unchanged"
        );
        assert_eq!(std::fs::read(&act_path).unwrap(), act_before);
        assert_eq!(
            std::fs::metadata(&act_path).unwrap().modified().unwrap(),
            act_mtime_before
        );
        assert!(act_mtime_before < override_mtime);

        let freshness = override_freshness(&repo);
        assert_eq!(
            freshness.get("regeneration_required"),
            Some(&Value::Bool(false))
        );
        assert_eq!(freshness.get("stale_targets"), Some(&Value::Array(vec![])));

        // A backdated content change must remain stale even though the
        // generated content would otherwise prove the unchanged case fresh.
        write(&act_path, "not the current act artifact\n");
        std::fs::File::options()
            .write(true)
            .open(&act_path)
            .unwrap()
            .set_modified(act_mtime_before)
            .unwrap();
        let freshness = override_freshness(&repo);
        assert_eq!(
            freshness.get("regeneration_required"),
            Some(&Value::Bool(true))
        );
        assert_eq!(
            freshness.get("stale_targets"),
            Some(&Value::Array(vec![Value::str("act")]))
        );

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn override_freshness_rejects_content_waiver_for_invalid_override() {
        let repo = committed_git_repo("freshness-invalid-override");
        crate::deploy::deploy_supporting_artifacts(&repo, false).unwrap();

        let act_path = repo.join(ACT_STARTER_JSON_PATH);
        let act_before = std::fs::read(&act_path).unwrap();
        let act_mtime_before = std::fs::metadata(&act_path).unwrap().modified().unwrap();
        write_override_newer_than_generated(&repo, r#"{"notes": 3}"#);
        assert_eq!(
            validate_overrides(&repo).get("ok"),
            Some(&Value::Bool(false))
        );

        let actions = crate::deploy::deploy_supporting_artifacts(&repo, false).unwrap();
        assert_eq!(
            actions
                .iter()
                .find(|action| action.relative_path == ACT_STARTER_JSON_PATH)
                .unwrap()
                .action,
            "unchanged"
        );
        assert_eq!(std::fs::read(&act_path).unwrap(), act_before);
        assert_eq!(
            std::fs::metadata(&act_path).unwrap().modified().unwrap(),
            act_mtime_before
        );

        let freshness = override_freshness(&repo);
        let stale = freshness.get("stale_targets").unwrap().as_array().unwrap();
        assert!(stale.iter().any(|target| target.as_str() == Some("act")));

        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn override_freshness_rejects_fifo_overrides_without_blocking() {
        use std::os::fd::FromRawFd;
        use std::os::unix::ffi::OsStrExt;
        use std::time::Duration;

        let repo = committed_git_repo("freshness-fifo-override");
        crate::deploy::deploy_supporting_artifacts(&repo, false).unwrap();
        let override_path = repo.join(ONBOARDING_OVERRIDE_PATH);
        std::fs::create_dir_all(override_path.parent().unwrap()).unwrap();
        let fifo_name = std::ffi::CString::new(override_path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `fifo_name` is a live NUL-terminated CString, `0o600` is a valid mode, and `mkfifo` reads the path only during this call.
        assert_eq!(unsafe { libc::mkfifo(fifo_name.as_ptr(), 0o600) }, 0);
        // SAFETY: `fifo_name` remains a live NUL-terminated CString; `O_RDONLY | O_NONBLOCK` are valid flags and `open` reads it only during this call.
        let reader_fd =
            unsafe { libc::open(fifo_name.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK) };
        assert!(reader_fd >= 0);
        // SAFETY: `fifo_name` remains a live NUL-terminated CString; `O_WRONLY | O_NONBLOCK` are valid flags and `open` reads it only during this call.
        let writer_fd =
            unsafe { libc::open(fifo_name.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK) };
        assert!(writer_fd >= 0);
        // SAFETY: `reader_fd` is a nonnegative unique descriptor from the successful `open` above and is transferred exactly once to `File`.
        let _fifo_reader = unsafe { std::fs::File::from_raw_fd(reader_fd) };
        // SAFETY: `writer_fd` is a nonnegative unique descriptor from the successful `open` above and is transferred exactly once to `File`.
        let fifo_writer = unsafe { std::fs::File::from_raw_fd(writer_fd) };
        let (started, started_receive) = std::sync::mpsc::channel();
        let (send, receive) = std::sync::mpsc::channel();
        let worker_repo = repo.clone();
        let worker = std::thread::spawn(move || {
            started.send(()).expect("test still waits for worker start");
            let freshness = override_freshness(&worker_repo);
            send.send(freshness)
                .expect("freshness result receiver remains live");
        });
        started_receive
            .recv_timeout(Duration::from_secs(7))
            .expect("finite deadline waits for freshness worker to start");
        let (cancel_watchdog, watchdog_cancelled) = std::sync::mpsc::channel();
        let writer_watchdog = std::thread::spawn(move || {
            // On timeout or caller disconnect, release the FIFO so a
            // regressed reader cannot leave a blocked worker behind.
            let _cancelled_or_timed_out = watchdog_cancelled.recv_timeout(Duration::from_secs(5));
            drop(fifo_writer);
        });
        let freshness = receive
            .recv_timeout(Duration::from_secs(7))
            .expect("finite FIFO watchdog releases any blocked reader");
        let writer_was_released = cancel_watchdog.send(()).is_err();
        worker.join().unwrap();
        writer_watchdog.join().unwrap();
        drop(_fifo_reader);

        assert!(
            !writer_was_released,
            "freshness waited for EOF from the FIFO override"
        );
        assert_eq!(
            freshness.get("regeneration_required"),
            Some(&Value::Bool(true))
        );
        assert!(
            freshness
                .get("stale_targets")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .any(|target| target.as_str() == Some("act"))
        );
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn override_freshness_rejects_newer_symlink_and_directory_outputs() {
        use std::os::unix::fs::symlink;
        use std::time::{Duration, SystemTime};

        let symlink_repo = committed_git_repo("freshness-symlink-output");
        crate::deploy::deploy_supporting_artifacts(&symlink_repo, false).unwrap();
        let symlink_act = symlink_repo.join(ACT_STARTER_JSON_PATH);
        let expected_act = std::fs::read(&symlink_act).unwrap();
        let now = SystemTime::now();
        let old_output_mtime = now - Duration::from_secs(10);
        let override_mtime = now - Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&symlink_act)
            .unwrap()
            .set_modified(old_output_mtime)
            .unwrap();
        let symlink_override = symlink_repo.join(ONBOARDING_OVERRIDE_PATH);
        write(&symlink_override, r#"{"notes": ["A maintainer note"]}"#);
        std::fs::File::options()
            .write(true)
            .open(&symlink_override)
            .unwrap()
            .set_modified(override_mtime)
            .unwrap();
        let target = symlink_repo.join("act-target.json");
        std::fs::write(&target, expected_act).unwrap();
        std::fs::remove_file(&symlink_act).unwrap();
        symlink(Path::new("../../act-target.json"), &symlink_act).unwrap();
        let freshness = override_freshness(&symlink_repo);
        assert!(
            freshness
                .get("stale_targets")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value.as_str() == Some("act"))
        );
        std::fs::remove_dir_all(&symlink_repo).unwrap();

        let directory_repo = committed_git_repo("freshness-directory-output");
        crate::deploy::deploy_supporting_artifacts(&directory_repo, false).unwrap();
        let directory_act = directory_repo.join(ACT_STARTER_JSON_PATH);
        let directory_now = SystemTime::now();
        let old_output_mtime = directory_now - Duration::from_secs(10);
        let override_mtime = directory_now - Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&directory_act)
            .unwrap()
            .set_modified(old_output_mtime)
            .unwrap();
        let directory_override = directory_repo.join(ONBOARDING_OVERRIDE_PATH);
        write(&directory_override, r#"{"notes": ["A maintainer note"]}"#);
        std::fs::File::options()
            .write(true)
            .open(&directory_override)
            .unwrap()
            .set_modified(override_mtime)
            .unwrap();
        std::fs::remove_file(&directory_act).unwrap();
        std::fs::create_dir(&directory_act).unwrap();
        let freshness = override_freshness(&directory_repo);
        assert!(
            freshness
                .get("stale_targets")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value.as_str() == Some("act"))
        );
        std::fs::remove_dir_all(&directory_repo).unwrap();
    }

    #[test]
    fn validate_overrides_matches_python_results() {
        let repo = fixture_repo("validate-ovr");
        // Missing file: ok, exists false.
        let result = validate_overrides(&repo);
        assert_eq!(result.get("ok"), Some(&Value::Bool(true)));
        assert_eq!(result.get("exists"), Some(&Value::Bool(false)));

        // Invalid JSON → exc.msg without position.
        write(&repo.join(ONBOARDING_OVERRIDE_PATH), "not json");
        let result = validate_overrides(&repo);
        assert_eq!(result.get("ok"), Some(&Value::Bool(false)));
        let errors = result.get("errors").unwrap().as_array().unwrap();
        assert_eq!(errors[0].as_str(), Some("invalid JSON: Expecting value"));

        // Non-object root.
        write(&repo.join(ONBOARDING_OVERRIDE_PATH), "[1, 2]");
        let result = validate_overrides(&repo);
        let errors = result.get("errors").unwrap().as_array().unwrap();
        assert_eq!(
            errors[0].as_str(),
            Some("override root must be a JSON object")
        );

        // Field-level errors; JSON null values are tolerated (Python's
        // `is not None` guard).
        write(
            &repo.join(ONBOARDING_OVERRIDE_PATH),
            r#"{"notes": ["ok", 3], "commands": {}, "summon": [], "extra": null}"#,
        );
        let result = validate_overrides(&repo);
        let errors: Vec<_> = result
            .get("errors")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(
            errors,
            vec![
                "unknown field $.extra; allowed keys: repo, summon, workspaces, primary_workspace, commands, areas, entrypoints, caution_zones, generated_paths, dangerous_paths, navigation_recipes, notes",
                "notes must be a list of strings",
                "commands must be a list",
                "summon must be an object",
            ]
        );

        write(
            &repo.join(ONBOARDING_OVERRIDE_PATH),
            r#"{"repo": {"kind": "service", "mystery": true}, "summon": {"other": []}}"#,
        );
        let result = validate_overrides(&repo);
        let errors: Vec<_> = result
            .get("errors")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(errors[0].starts_with("unknown field $.repo.mystery;"));
        assert!(errors[1].starts_with("unknown field $.summon.other;"));

        write(
            &repo.join(ONBOARDING_OVERRIDE_PATH),
            r#"{"notes": null, "commands": null, "summon": null}"#,
        );
        let result = validate_overrides(&repo);
        assert_eq!(result.get("ok"), Some(&Value::Bool(true)));
        std::fs::remove_dir_all(&repo).unwrap();
    }

    #[test]
    fn invalid_override_marks_telemetry() {
        let repo = fixture_repo("invalid-ovr");
        write(&repo.join(ONBOARDING_OVERRIDE_PATH), "not json");
        let artifact = build_onboarding_artifact(&repo).unwrap();
        let telemetry = artifact.get("telemetry").unwrap();
        assert_eq!(telemetry.get("override_invalid"), Some(&Value::Bool(true)));
        assert_eq!(telemetry.get("overrides_applied"), Some(&Value::Bool(true)));
        std::fs::remove_dir_all(&repo).unwrap();
    }
}
