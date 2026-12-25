//! Index entries and commits a snapshot must keep reachable.

use super::*;

/// Index entries Git treats as unchanged without looking (`ls-files -v`:
/// a lowercase tag is assume-unchanged, `S` is skip-worktree).
pub(super) fn flagged_index_entries(listing: &[u8]) -> Vec<String> {
    listing
        .split(|byte| *byte == 0)
        .filter(|entry| entry.len() > 2)
        .filter(|entry| entry[0].is_ascii_lowercase() || entry[0] == b'S')
        .map(|entry| path_from_bytes(&entry[2..]).display().to_string())
        .collect()
}

/// The commits only this checkout names, existing and distinct, without H.
pub(super) fn collect_pins(
    ctx: &Ctx<'_>,
    git_dir: &Path,
    head: &str,
) -> Result<Vec<String>, SnapshotError> {
    let mut candidates = std::collections::BTreeSet::new();
    if let Ok(reflog) = std::fs::read_to_string(git_dir.join("logs/HEAD")) {
        for line in reflog.lines() {
            candidates.extend(line.split_whitespace().take(2).map(str::to_string));
        }
    }
    for name in ["HEAD", "ORIG_HEAD"] {
        if let Some(commit) = ctx.probe(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{name}^{{commit}}"),
        ])? {
            candidates.insert(commit);
        }
    }
    let per_worktree = ctx.text(
        &[
            "for-each-ref",
            "--format=%(objectname)",
            "refs/bisect/",
            "refs/worktree/",
            "refs/rewritten/",
        ],
        None,
    )?;
    candidates.extend(per_worktree.lines().map(|line| line.trim().to_string()));
    for name in ["BISECT_LOG", "BISECT_START"] {
        if let Ok(text) = std::fs::read_to_string(git_dir.join(name)) {
            candidates.extend(text.split_whitespace().map(str::to_string));
        }
    }
    for name in PIN_FILES {
        if let Ok(text) = std::fs::read_to_string(git_dir.join(name)) {
            candidates.extend(text.split_whitespace().take(1).map(str::to_string));
        }
    }
    candidates.retain(|id| is_object_id(id) && id != head);
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let input = candidates.iter().fold(String::new(), |mut text, id| {
        text.push_str(id);
        text.push('\n');
        text
    });
    let typed = ctx.bytes(
        &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
        None,
        Some(input.as_bytes()),
        false,
    )?;
    Ok(String::from_utf8_lossy(&typed)
        .lines()
        .filter_map(|line| line.strip_suffix(" commit"))
        .map(str::to_string)
        .collect())
}

/// Chain `pins` into octopus commits of at most [`PINS_PER_COMMIT`] parents
/// and return the parents E takes besides W.
pub(super) fn pin_parents(ctx: &Ctx<'_>, pins: &[String]) -> Result<Vec<String>, SnapshotError> {
    if pins.len() < PINS_PER_COMMIT {
        return Ok(pins.to_vec());
    }
    let empty = ctx.empty_tree()?;
    let mut chain: Option<String> = None;
    for group in pins.chunks(PINS_PER_COMMIT - 1) {
        let mut parents: Vec<&str> = chain.iter().map(String::as_str).collect();
        parents.extend(group.iter().map(String::as_str));
        chain = Some(ctx.commit(&empty, &parents, "aethyme snapshot pins")?);
    }
    Ok(chain.into_iter().collect())
}
