//! Which commits of a log touch given paths.

use super::*;

/// Parse `git log --name-only -z --format=%x01%H` output (newest first)
/// into the commits that changed each wanted path, oldest first, keeping at
/// most the `per_path` newest commits per path.
pub(in super::super) fn commits_touching_paths_from_log(
    output: &str,
    wanted: &BTreeSet<&str>,
    per_path: usize,
) -> BTreeMap<String, Vec<String>> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut commit: Option<&str> = None;
    for token in output.split('\0') {
        let token = token.trim_start_matches('\n');
        if let Some(hash) = token.strip_prefix('\u{1}') {
            commit = Some(hash.trim());
            continue;
        }
        let (Some(commit), true) = (commit, wanted.contains(token)) else {
            continue;
        };
        let entry = found.entry(token.to_string()).or_default();
        if entry.len() < per_path && entry.last().map(String::as_str) != Some(commit) {
            entry.push(commit.to_string());
        }
    }
    for commits in found.values_mut() {
        commits.reverse();
    }
    found
}

pub(crate) fn untracked_hash_pathspecs(output: &[u8]) -> Result<Vec<u8>, GitError> {
    const ARGS: &str = "ls-files --others --exclude-standard -z";
    let malformed = || GitError::UntrustedOutput {
        detail: format!("git {ARGS} emitted malformed NUL-separated paths"),
    };
    if output.is_empty() {
        return Ok(Vec::new());
    }
    if output.last() != Some(&0) {
        return Err(malformed());
    }

    let mut pathspecs = Vec::with_capacity(output.len());
    for path in output[..output.len() - 1].split(|byte| *byte == 0) {
        if path.is_empty() {
            return Err(malformed());
        }
        let path_text = String::from_utf8_lossy(path);
        if crate::runtime_paths::is_broker_runtime_path(&path_text) {
            continue;
        }
        pathspecs.extend_from_slice(path);
        pathspecs.push(0);
    }
    Ok(pathspecs)
}
