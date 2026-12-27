//! Writing every generated artifact into a repository.

use super::*;

/// Deploy all enhancement files into `repo`. Byte-parity with the Python
/// `deploy()` — action list order, file contents, telemetry event.
pub fn deploy(repo: &Path, force: bool) -> Result<Vec<DeployAction>, String> {
    deploy_inner(repo, force, true)
}

/// Converge generated supporting artifacts without reading or writing the
/// repository's root policy files. Repository upgrades use this lane so
/// AGENTS.md and CLAUDE.md can be migrated under an explicit ownership and
/// resolution contract without a temporary force-replacement window.
pub fn deploy_supporting_artifacts(repo: &Path, force: bool) -> Result<Vec<DeployAction>, String> {
    deploy_inner(repo, force, false)
}

fn deploy_inner(
    repo: &Path,
    force: bool,
    manage_root_policy: bool,
) -> Result<Vec<DeployAction>, String> {
    let mut actions: Vec<DeployAction> = Vec::new();
    if manage_root_policy {
        for relative in ["AGENTS.md", "CLAUDE.md"] {
            let path = repo.join(relative);
            if !path.exists() {
                continue;
            }
            let existing = read_text(&path)?;
            if generated_policy_receipt(&existing).is_some_and(|receipt| {
                !policy_receipt_body_is_intact(&receipt)
                    || !crate::bridge::bridge_block_is_valid(&existing)
            }) {
                return Err(format!(
                    "customized generated policy {relative} requires reviewed resolution; run `aethyme broker status readiness plan --repo . --diff`, choose preserve, merge, or replace, then apply the confirmed readiness plan"
                ));
            }
        }
        if let Some(action) = drop_stale_generated_agents_override(repo)? {
            actions.push(action);
        }
        if let Some(action) = migrate_legacy_agents_content(repo)? {
            actions.push(action);
        }
    }

    if manage_root_policy {
        actions.push(crate::readme::ensure_guidance(repo)?);
    }

    for (relative_path, content) in expected_onboarding_files(repo)? {
        let dest = repo.join(&relative_path);
        if dest.exists() && !force && read_text(&dest)? == content {
            actions.push(DeployAction {
                relative_path,
                action: "unchanged",
            });
            continue;
        }
        create_parent_dirs(repo, &dest)?;
        let existed = dest.exists();
        write_text(repo, &dest, &content)?;
        actions.push(DeployAction {
            relative_path,
            action: if existed { "updated" } else { "created" },
        });
    }

    if manage_root_policy {
        actions.insert(0, ensure_agents_document(repo, force)?);
    }
    for (relative_path, template) in TARGETS {
        if !manage_root_policy && *relative_path == "CLAUDE.md" {
            continue;
        }
        let dest = repo.join(relative_path);
        let mut content = render_target(repo, relative_path, template)?;
        if *relative_path == "CLAUDE.md" && dest.exists() {
            let existing = read_text(&dest)?;
            content = crate::bridge::preserve_appended_bridge(&existing, &content)?;
        }
        if dest.exists() && !force && read_text(&dest)? == content {
            // Still ensure the executable bit is right on shell scripts.
            if is_executable(relative_path) {
                ensure_executable(repo, &dest)?;
            }
            actions.push(DeployAction {
                relative_path: relative_path.to_string(),
                action: "unchanged",
            });
            continue;
        }
        create_parent_dirs(repo, &dest)?;
        let existed = dest.exists();
        write_text(repo, &dest, &content)?;
        if is_executable(relative_path) {
            ensure_executable(repo, &dest)?;
        }
        actions.push(DeployAction {
            relative_path: relative_path.to_string(),
            action: if existed { "updated" } else { "created" },
        });
    }

    actions.push(ensure_settings_hook(repo)?);

    if manage_root_policy {
        let mut payload = Value::object();
        payload.set("force", Value::Bool(force));
        payload.set(
            "actions",
            Value::Array(
                actions
                    .iter()
                    .map(|action| {
                        let mut entry = Value::object();
                        entry.set("path", Value::str(action.relative_path.clone()));
                        entry.set("action", Value::str(action.action));
                        entry
                    })
                    .collect(),
            ),
        );
        if let Some(entries) = event_payload_from_generated_artifacts(repo)?.as_object() {
            for (key, value) in entries {
                payload.set(key, value.clone());
            }
        }
        append_event(repo, "enhance.deploy", payload)?;
    }

    Ok(actions)
}
