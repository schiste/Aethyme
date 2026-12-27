//! Installing the local bridge and its marker.

use super::*;

pub fn install_bridge(repo: &Path) -> Result<Vec<LocalAction>, String> {
    ["AGENTS.md", "CLAUDE.md"]
        .into_iter()
        .map(|relative| {
            let path = repo.join(relative);
            let existing = read_optional(&path)?.unwrap_or_default();
            let updated = upsert_block(&existing, BRIDGE_BEGIN, BRIDGE_END, BRIDGE_BLOCK)?;
            let action = if existing == updated {
                "unchanged"
            } else if path.exists() {
                "updated"
            } else {
                "created"
            };
            if existing != updated {
                ensure_no_symlink_in_path(repo, &path)?;
                write_file(&path, &updated)?;
            }
            Ok(LocalAction {
                path: relative.to_string(),
                action,
            })
        })
        .collect()
}

pub fn bridge_installed(repo: &Path) -> bool {
    ["AGENTS.md", "CLAUDE.md"].iter().all(|relative| {
        std::fs::read_to_string(repo.join(relative))
            .map(|text| text.contains(BRIDGE_BLOCK))
            .unwrap_or(false)
    })
}

pub fn prepare(repo: &Path) -> Result<(), String> {
    if !bridge_installed(repo) {
        return Err(
            "the inert AGENTS.md/CLAUDE.md bridge is not installed; run `aethyme deploy bridge --repo .`, review it, and commit it before local activation"
                .into(),
        );
    }
    refuse_tracked_local_targets(repo)?;
    ensure_local_excludes(repo)
}
