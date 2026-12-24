//! Classifying the changes between two trees.

use super::*;

pub(super) fn snapshot_entry(path: &Path) -> Result<Option<TreeEntry>, String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let (bytes, file_mode) = if metadata.file_type().is_symlink() {
        let target = std::fs::read_link(path).map_err(|error| error.to_string())?;
        (path_bytes(&target), "120000".to_string())
    } else if metadata.is_file() {
        (
            std::fs::read(path).map_err(|error| error.to_string())?,
            regular_file_mode(&metadata),
        )
    } else {
        return Ok(None);
    };
    Ok(Some(TreeEntry {
        sha256: sha256(&bytes),
        file_mode,
    }))
}

pub(super) fn classify_tree_changes(
    mode: RepositoryMode,
    paths: &[String],
    before: &BTreeMap<String, Option<TreeEntry>>,
    after: &BTreeMap<String, Option<TreeEntry>>,
    resolution_paths: &BTreeSet<String>,
) -> Vec<RepositoryTreeChange> {
    paths
        .iter()
        .map(|path| {
            let before = before.get(path).and_then(Option::as_ref);
            let after = after.get(path).and_then(Option::as_ref);
            let action = match (before, after) {
                (None, None) => RepositoryTreeAction::Unchanged,
                (Some(before), Some(after)) if before == after => RepositoryTreeAction::Unchanged,
                (None, Some(_)) => RepositoryTreeAction::Create,
                (Some(_), None) => RepositoryTreeAction::Delete,
                (Some(_), Some(_)) => RepositoryTreeAction::Update,
            };
            let ownership = path_ownership(mode, path);
            let requires_resolution = resolution_paths.contains(path)
                || (action != RepositoryTreeAction::Unchanged
                    && ownership == RepositoryPathOwnership::RepositoryOwned
                    && before.is_some());
            RepositoryTreeChange {
                path: path.clone(),
                action,
                before_sha256: before.map(|entry| entry.sha256.clone()),
                after_sha256: after.map(|entry| entry.sha256.clone()),
                file_mode: after.or(before).map(|entry| entry.file_mode.clone()),
                ownership,
                requires_resolution,
            }
        })
        .collect()
}

fn path_ownership(_mode: RepositoryMode, path: &str) -> RepositoryPathOwnership {
    if matches!(
        path,
        ".gitignore" | "AGENTS.md" | "CLAUDE.md" | ".claude/settings.local.json"
    ) {
        RepositoryPathOwnership::ManagedBlock
    } else if matches!(
        path,
        ".aethyme/config.toml" | ".aethyme/gates.toml" | ".aethyme/overrides/agents.md"
    ) {
        RepositoryPathOwnership::RepositoryOwned
    } else {
        RepositoryPathOwnership::AethymeOwned
    }
}
