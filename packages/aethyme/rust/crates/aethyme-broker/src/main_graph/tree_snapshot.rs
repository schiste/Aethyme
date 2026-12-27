//! Listing the tree of a commit.

use super::*;

/// `git ls-tree -r -z -l --full-tree <commit>`: every tracked blob.
pub(crate) fn snapshot(root: &Path, commit: &str) -> Result<Vec<TreeEntry>, String> {
    let output = git_in(root)
        .args(["ls-tree", "-r", "-z", "-l", "--full-tree", commit])
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| format!("cannot run git ls-tree: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git ls-tree {commit} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let mut entries = Vec::new();
    for record in output.stdout.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
            return Err("git ls-tree returned a malformed record".into());
        };
        let meta = String::from_utf8_lossy(&record[..tab]);
        let mut fields = meta.split_whitespace();
        let (Some(mode), Some(kind), Some(oid), Some(size)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err("git ls-tree returned a malformed record".into());
        };
        // Submodules and symbolic links are not files of this repository.
        if kind != "blob" || mode == "120000" {
            continue;
        }
        let Some(oid) = parse_oid(oid) else {
            return Err("only SHA-1 repositories are supported".into());
        };
        let Ok(path) = std::str::from_utf8(&record[tab + 1..]) else {
            continue;
        };
        entries.push(TreeEntry {
            path: path.to_string(),
            oid,
            size: size.parse().unwrap_or(0),
        });
    }
    Ok(entries)
}
