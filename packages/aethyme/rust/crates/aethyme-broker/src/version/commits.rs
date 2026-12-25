//! Resolving the commit a binary was built from.

use super::*;

pub(super) fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(super) fn is_aethyme_source_checkout(root: &Path) -> bool {
    root.join("packages/aethyme/rust/crates/aethyme-broker/Cargo.toml")
        .is_file()
        && root
            .join("packages/aethyme/rust/crates/aethyme-engine/Cargo.toml")
            .is_file()
}

pub(super) fn resolve_binary_commit(repo: &GitRepo, binary: &BinaryBuild) -> Option<String> {
    if let Some(commit) = binary
        .commit
        .as_deref()
        .and_then(|commit| repo.resolve_ref(commit))
    {
        return Some(commit);
    }
    if let Some(revision) = binary.revision.as_deref()
        && let Some(commitish) = commitish_from_label(revision)
        && let Some(commit) = repo.resolve_ref(&commitish)
    {
        return Some(commit);
    }
    let legacy_describe = binary.describe.as_deref()?;
    let commitish = commitish_from_label(legacy_describe)?;
    repo.resolve_ref(&commitish)
}
