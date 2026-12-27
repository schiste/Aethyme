//! Bookkeeping beside `CURRENT`.

use super::*;

pub(super) fn load_state(root: &Path) -> MainGraphState {
    std::fs::read(root.join(STATE_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(super) fn save_state(root: &Path, state: &MainGraphState) {
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(root)?;
        let temporary = root.join(format!("{STATE_FILE}.tmp-{}", std::process::id()));
        std::fs::write(
            &temporary,
            serde_json::to_vec_pretty(state).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(temporary, root.join(STATE_FILE))
    };
    crate::warn_unrecorded("record the main graph state", write());
}
