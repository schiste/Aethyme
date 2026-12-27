//! Opening the store of an enabled repository.

use super::*;

/// The policy, when collaboration is enabled.
pub(super) struct Enabled {
    pub(super) project: ProjectKey,
}

pub(super) fn require_enabled(main_root: &Path) -> Result<Enabled, Failure> {
    match setting(main_root).0 {
        Setting::Off => Err(Failure::refused(
            "collaboration_disabled",
            "collaboration is disabled for this repository: .aethyme/config.toml has no \
             [collaboration] capture = \"advisory\" or \"required\"",
            "run `aethyme collab enroll` to get the section that enables it, commit it, \
             then run this again",
        )),
        Setting::Unsupported { code, detail } => Err(Failure::refused(
            code,
            detail,
            "fix [collaboration] in .aethyme/config.toml; `aethyme collab status` shows what \
             is read",
        )),
        Setting::On {
            project: Err(problem),
            ..
        } => Err(Failure::refused(
            "not_configured",
            format!("[collaboration] project is not usable: {problem}"),
            "set [collaboration] project from `aethyme collab enroll`",
        )),
        Setting::On {
            project: Ok(project),
            ..
        } => Ok(Enabled { project }),
    }
}

/// Open the existing store. Nothing here creates collaboration state: only
/// `broker submit` does, so a missing store is `not_initialized`.
pub(super) fn open(main_root: &Path) -> Result<CollaborationStore, Failure> {
    let enabled = require_enabled(main_root)?;
    let (_, _, exists) = locate_for_repository(main_root, &enabled.project)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    if !exists {
        return Err(Failure::refused(
            "not_initialized",
            format!(
                "project {} has no collaboration state yet",
                enabled.project.as_str()
            ),
            next_action_for("not_initialized").unwrap_or_default(),
        ));
    }
    open_for_repository(main_root, &enabled.project)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))
}

/// Read at most `limit` bytes of `path`; a larger file is refused before
/// anything parses it.
pub(super) fn read_capped(path: &str, limit: u64, what: &str) -> Result<Vec<u8>, Failure> {
    let file = std::fs::File::open(path)
        .map_err(|error| Failure::domain("io", format!("{path}: {error}")))?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Failure::domain("io", format!("{path}: {error}")))?;
    if bytes.len() as u64 > limit {
        return Err(Failure::refused(
            "file_too_large",
            format!("{path}: a {what} may be at most {limit} bytes"),
            next_action_for("file_too_large").unwrap_or_default(),
        ));
    }
    Ok(bytes)
}
