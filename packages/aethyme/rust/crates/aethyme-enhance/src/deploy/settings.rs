//! The settings file that carries the hook.

use super::*;

fn settings_text(settings: &Value) -> String {
    format!("{}\n", pyjson::dumps_indent2(settings))
}

/// The exact bytes deploy writes to [`SETTINGS_FILE`] when the file did not
/// exist (or was replaced after its backup): only the SessionStart hook.
pub(in crate::deploy) fn generated_settings_text() -> String {
    let mut settings = Value::object();
    add_session_start_hook(&mut settings);
    settings_text(&settings)
}

/// Add the SessionStart hook to `.claude/settings.local.json`
/// (merge-aware, idempotent).
pub(crate) fn ensure_settings_hook(repo: &Path) -> Result<DeployAction, String> {
    let settings_path = repo.join(SETTINGS_FILE);
    create_parent_dirs(repo, &settings_path)?;

    let mut existed = settings_path.exists();
    let mut settings = Value::object();
    if existed {
        let text = read_text(&settings_path)?;
        match pyjson::loads(&text) {
            Ok(parsed) if parsed.is_object() => settings = parsed,
            // Exists but isn't a JSON object (or isn't JSON) — back up
            // and start fresh, exactly like the Python flow.
            _ => {
                let backup = settings_path.with_extension("json.bak");
                ensure_no_symlink_in_path(repo, &backup)?;
                std::fs::rename(&settings_path, &backup)
                    .map_err(|e| format!("{}: {e}", settings_path.display()))?;
                existed = false;
            }
        }
    }

    if !add_session_start_hook(&mut settings) {
        return Ok(DeployAction {
            relative_path: SETTINGS_FILE.to_string(),
            action: "unchanged",
        });
    }
    write_text(repo, &settings_path, &settings_text(&settings))?;
    Ok(DeployAction {
        relative_path: SETTINGS_FILE.to_string(),
        action: if existed { "updated" } else { "created" },
    })
}
