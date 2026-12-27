//! The configured virtual-environment markers.

use super::*;

/// `[cleanup]` key: exact file names a repository's own tooling writes at
/// the top of a Python virtual environment, which the strip pass then
/// accepts beside `pyvenv.cfg` (it already accepts what environment tools
/// write: `CACHEDIR.TAG`, `.gitignore`, `.lock`).
pub(crate) const VENV_MARKERS_CONFIG_KEY: &str = "venv_markers";

/// Names [`VENV_MARKERS_CONFIG_KEY`] may declare, at most.
pub(crate) const MAX_VENV_MARKERS: usize = 16;

/// Characters one declared marker name may have, at most.
const MAX_VENV_MARKER_LEN: usize = 128;

/// Parse [`VENV_MARKERS_CONFIG_KEY`]; absent is none. Each entry is one
/// exact file name: no path separator, no glob character, not `.` or `..`,
/// and never a name that holds credentials by convention (`.env`,
/// `.env.<anything>`, `.envrc`, `.netrc`, `.npmrc`, `.pypirc`).
pub(crate) fn parse_venv_markers(value: Option<&toml::Value>) -> Result<Vec<String>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let names = value
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(str::to_string))
                .collect::<Option<Vec<_>>>()
        })
        .ok_or_else(|| {
            format!("[cleanup] {VENV_MARKERS_CONFIG_KEY} must be a list of file names")
        })?;
    if names.len() > MAX_VENV_MARKERS {
        return Err(format!(
            "[cleanup] {VENV_MARKERS_CONFIG_KEY} holds at most {MAX_VENV_MARKERS} names"
        ));
    }
    for name in &names {
        let credential = name == ".env"
            || name.starts_with(".env.")
            || matches!(name.as_str(), ".envrc" | ".netrc" | ".npmrc" | ".pypirc");
        if name.is_empty()
            || name.len() > MAX_VENV_MARKER_LEN
            || name == "."
            || name == ".."
            || name.chars().any(|c| {
                matches!(c, '/' | '\\' | '*' | '?' | '[' | ']' | '{' | '}') || c.is_control()
            })
            || credential
        {
            return Err(format!(
                "[cleanup] {VENV_MARKERS_CONFIG_KEY} entry {name:?} must be one exact file name (no path separator, no glob character, at most {MAX_VENV_MARKER_LEN} characters, not a credentials file such as .env)"
            ));
        }
    }
    Ok(names)
}

/// [`VENV_MARKERS_CONFIG_KEY`] of the primary checkout's config. An
/// unreadable or invalid value declares nothing (the cleanup policy loader
/// reports it), so the strip keeps such environments.
pub(crate) fn venv_markers(main_root: &Path) -> Vec<String> {
    (|| -> Result<Vec<String>, String> {
        let Some((path, text)) = crate::cleanup_config::cleanup_config_toml(main_root)
            .map_err(|error| error.to_string())?
        else {
            return Ok(Vec::new());
        };
        let root: toml::Value = toml::from_str(&text)
            .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
        parse_venv_markers(
            root.get("cleanup")
                .and_then(|cleanup| cleanup.get(VENV_MARKERS_CONFIG_KEY)),
        )
    })()
    .unwrap_or_default()
}

/// The most the integration-tip blob read may take; past it the marker
/// list falls back to the working copy's.
const TIP_VENV_MARKERS_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// [`VENV_MARKERS_CONFIG_KEY`] as declared on the default branch's tip
/// (`origin/HEAD` as last fetched, never fetched here), read as a Git blob.
/// The primary checkout trails that tip by design, so a marker merged there
/// is invisible to [`venv_markers`] until the checkout catches up. A missing
/// ref, blob, parse error, invalid value or Git failure declares nothing.
pub(super) fn tip_venv_markers(main_root: &Path) -> Result<Vec<String>, ()> {
    let _span = crate::phase_telemetry::span("checkout_strip_venv_markers_tip_read");
    crate::git::with_git_deadline(TIP_VENV_MARKERS_BUDGET, || {
        let repo = crate::GitRepo::at_known_root(main_root);
        // `Err` is only a Git failure or timeout: the tip could not be read,
        // which is not the same as the tip declaring nothing.
        let Some((_, commit)) = repo.origin_head_default_checked().map_err(|_| ())? else {
            return Ok(Vec::new());
        };
        let text = match repo.config_at_resolved_commit_checked(&commit, "config") {
            Ok(Some(text)) => text,
            Ok(None) | Err(crate::GitError::Config(_)) => return Ok(Vec::new()),
            Err(_) => return Err(()),
        };
        let Ok(toml_text) = text.toml_text() else {
            return Ok(Vec::new());
        };
        let Ok(root) = toml::from_str::<toml::Value>(&toml_text) else {
            return Ok(Vec::new());
        };
        Ok(parse_venv_markers(
            root.get("cleanup")
                .and_then(|cleanup| cleanup.get(VENV_MARKERS_CONFIG_KEY)),
        )
        .unwrap_or_default())
    })
}
