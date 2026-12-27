//! Merge base, tree ids and changed names.

use super::*;

pub(crate) fn merge_base(root: &Path, a: &str, b: &str) -> Option<String> {
    let output = crate::phase_telemetry::measured_output(
        git_in(root)
            .args(["merge-base", a, b])
            .stderr(Stdio::null()),
    )
    .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Blob ids of `paths` in `commit`'s tree (`git ls-tree -z`, no recursion
/// needed for explicit file paths).
pub(crate) fn tree_oids(
    root: &Path,
    commit: &str,
    paths: &[&str],
) -> Result<Vec<(String, [u8; 20])>, String> {
    let mut found = Vec::with_capacity(paths.len());
    for chunk in paths.chunks(400) {
        let output = crate::phase_telemetry::measured_output(
            git_in(root)
                .args(["ls-tree", "-z", commit, "--"])
                .args(chunk)
                .stderr(Stdio::null()),
        )
        .map_err(|error| format!("cannot run git ls-tree: {error}"))?;
        if !output.status.success() {
            return Err(format!("git ls-tree {commit} failed"));
        }
        for record in output.stdout.split(|byte| *byte == 0) {
            let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                continue;
            };
            let meta = String::from_utf8_lossy(&record[..tab]);
            let fields: Vec<&str> = meta.split_whitespace().collect();
            let [_, "blob", oid] = fields[..] else {
                continue;
            };
            let (Some(oid), Ok(path)) = (parse_oid(oid), std::str::from_utf8(&record[tab + 1..]))
            else {
                continue;
            };
            found.push((path.to_string(), oid));
        }
    }
    Ok(found)
}

/// `git diff-tree -r -M --name-status -z from to`, one entry per changed path.
pub(crate) fn diff_name_status(
    root: &Path,
    from: &str,
    to: &str,
) -> Result<Vec<(String, Change)>, String> {
    let output = crate::phase_telemetry::measured_output(
        git_in(root)
            .args(["diff-tree", "-r", "-M", "--name-status", "-z", from, to])
            .stderr(Stdio::null()),
    )
    .map_err(|error| format!("cannot run git diff-tree: {error}"))?;
    if !output.status.success() {
        return Err(format!("git diff-tree {from} {to} failed"));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut tokens = text.split('\0').filter(|token| !token.is_empty());
    let mut changes = Vec::new();
    while let Some(status) = tokens.next() {
        match status.chars().next() {
            Some('R') => {
                let (Some(old), Some(new)) = (tokens.next(), tokens.next()) else {
                    return Err("git diff-tree returned a malformed rename".into());
                };
                changes.push((
                    new.to_string(),
                    Change::Renamed {
                        from: old.to_string(),
                    },
                ));
            }
            Some('C') => {
                // A copy leaves the source in place; the copy is an addition.
                let (Some(_), Some(new)) = (tokens.next(), tokens.next()) else {
                    return Err("git diff-tree returned a malformed copy".into());
                };
                changes.push((new.to_string(), Change::Added));
            }
            Some(code) => {
                let Some(path) = tokens.next() else {
                    return Err("git diff-tree returned a malformed entry".into());
                };
                let change = match code {
                    'A' => Change::Added,
                    'D' => Change::Deleted,
                    _ => Change::Modified,
                };
                changes.push((path.to_string(), change));
            }
            None => {}
        }
    }
    Ok(changes)
}
