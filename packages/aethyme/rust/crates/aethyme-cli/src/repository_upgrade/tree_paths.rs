//! Listing committed and proposed paths.

use super::*;

pub(super) fn committed_paths(repo: &Path, head: &str) -> Result<Vec<String>, String> {
    let output = git_bytes(repo, &["ls-tree", "-r", "--name-only", "-z", head])?;
    utf8_paths_z(&output)
}

pub(super) fn proposed_changed_paths(repo: &Path) -> Result<Vec<String>, String> {
    let mut paths = BTreeSet::new();
    for args in [
        &["diff", "--name-only", "-z", "HEAD"][..],
        &["diff", "--cached", "--name-only", "-z", "HEAD"][..],
        &["ls-files", "--others", "--exclude-standard", "-z"][..],
    ] {
        paths.extend(utf8_paths_z(&git_bytes(repo, args)?)?);
    }
    Ok(paths.into_iter().collect())
}

fn utf8_paths_z(output: &[u8]) -> Result<Vec<String>, String> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| {
            std::str::from_utf8(path)
                .map(str::to_string)
                .map_err(|_| "repository upgrade paths must be valid UTF-8".to_string())
        })
        .collect()
}

pub(super) fn snapshot_paths(
    repo: &Path,
    paths: &[String],
) -> Result<BTreeMap<String, Option<TreeEntry>>, String> {
    paths
        .iter()
        .map(|relative| {
            snapshot_entry(&repo.join(relative))
                .map(|entry| (relative.clone(), entry))
                .map_err(|error| format!("inspect proposed path {relative}: {error}"))
        })
        .collect()
}
