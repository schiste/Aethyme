//! Small hook state files in the main checkout.

/// `<main checkout>/.git/aethyme/<stem>-<session>.json`, when the main
/// checkout has a `.git` directory.
pub(crate) fn hook_state_path(
    main_root: &std::path::Path,
    stem: &str,
    session_id: i64,
) -> Option<std::path::PathBuf> {
    let git_dir = main_root.join(".git");
    git_dir.is_dir().then(|| {
        git_dir
            .join("aethyme")
            .join(format!("{stem}-{session_id}.json"))
    })
}

/// The file whose modification time says when the session's agent last
/// called a tool (`PreToolUse`), for the abandonment window: an agent that
/// only reads changes no file and runs no broker command.
const HOOK_ACTIVITY_STEM: &str = "hook-activity";
/// The signal is rewritten at most this often.
const HOOK_ACTIVITY_REFRESH: std::time::Duration = std::time::Duration::from_secs(60);

/// Record that `session_id`'s agent is calling tools now. Best effort: the
/// hook is read-only on the broker, so this is a small file, and losing it
/// only makes a reading agent look idler than it is.
pub(crate) fn record_hook_activity(main_root: &std::path::Path, session_id: i64) {
    let Some(path) = hook_state_path(main_root, HOOK_ACTIVITY_STEM, session_id) else {
        return;
    };
    let fresh = std::fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < HOOK_ACTIVITY_REFRESH);
    if !fresh {
        save_hook_state(Some(&path), &crate::clock::epoch_ms());
    }
}

/// When `session_id`'s agent last called a tool, in milliseconds since the
/// epoch; `0` when never recorded.
pub(crate) fn hook_activity_ms(main_root: &std::path::Path, session_id: i64) -> i64 {
    hook_state_path(main_root, HOOK_ACTIVITY_STEM, session_id)
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

pub(crate) fn save_hook_state(path: Option<&std::path::Path>, value: &impl serde::Serialize) {
    let Some(path) = path else {
        return;
    };
    if let Some(parent) = path.parent() {
        crate::warn_unrecorded(
            "create the hook state directory",
            std::fs::create_dir_all(parent),
        );
    }
    if let Ok(bytes) = serde_json::to_vec(value) {
        crate::warn_unrecorded(
            "record the agent hook's coordination state",
            crate::atomic_file::with_synced_temporary(path, &bytes, |temporary| {
                std::fs::rename(temporary, path)
            }),
        );
    }
}
