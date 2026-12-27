//! Where an archived or restored transcript goes.

use super::*;

/// `archived_sessions/<name>.zst` for a Codex transcript named `<name>`.
pub(crate) fn codex_destination(archived_root: &Path, source: &Path) -> Option<PathBuf> {
    let name = source.file_name()?.to_str()?;
    name.ends_with(".jsonl")
        .then(|| archived_root.join(format!("{name}{ARCHIVE_SUFFIX}")))
}

/// `<archive root>/<project-dir>/<name>.zst` for a Claude transcript at
/// `<projects>/<project-dir>/<name>`; `None` for anything deeper or shallower.
pub(crate) fn claude_destination(
    archive_root: &Path,
    projects_root: &Path,
    source: &Path,
) -> Option<PathBuf> {
    let relative = source.strip_prefix(projects_root).ok()?;
    let mut components = relative.components();
    let project = components.next()?;
    let file = components.next()?;
    if components.next().is_some() {
        return None;
    }
    let name = file.as_os_str().to_str()?;
    if !name.ends_with(".jsonl") {
        return None;
    }
    Some(
        archive_root
            .join(project.as_os_str())
            .join(format!("{name}{ARCHIVE_SUFFIX}")),
    )
}

/// Where Codex itself would keep a live transcript of this name:
/// `sessions/YYYY/MM/DD/<name>` from the `rollout-YYYY-MM-DD…` prefix.
pub(crate) fn codex_session_path_for(sessions_root: &Path, name: &str) -> Option<PathBuf> {
    let rest = name.strip_prefix("rollout-")?;
    let date = rest.get(..10)?;
    let bytes = date.as_bytes();
    let shaped = bytes.iter().enumerate().all(|(index, byte)| match index {
        4 | 7 => *byte == b'-',
        _ => byte.is_ascii_digit(),
    });
    shaped.then(|| {
        sessions_root
            .join(&date[..4])
            .join(&date[5..7])
            .join(&date[8..10])
            .join(name)
    })
}
