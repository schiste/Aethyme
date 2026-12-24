//! Reading a raw diff.

use super::*;

impl RawChange {
    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    /// What the map must do about it; symbolic links and submodules are not files.
    pub(super) fn tree_change(&self, sizes: &HashMap<[u8; 20], u64>) -> Option<TreeChange> {
        let linked = matches!(self.mode.as_str(), "120000" | "160000");
        if self.status == 'D' || linked {
            return Some(TreeChange::Delete {
                path: self.path.clone(),
            });
        }
        Some(TreeChange::Upsert {
            path: self.path.clone(),
            oid: self.oid,
            size: sizes.get(&self.oid).copied().unwrap_or(u64::MAX),
        })
    }
}

/// `git diff-tree -r --raw -z --no-renames from to`.
pub(crate) fn diff_raw(root: &Path, from: &str, to: &str) -> Result<Vec<RawChange>, String> {
    let output = git_in(root)
        .args(["diff-tree", "-r", "--raw", "-z", "--no-renames", from, to])
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run git diff-tree: {error}"))?;
    if !output.status.success() {
        return Err(format!("git diff-tree {from} {to} failed"));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut tokens = text.split('\0').filter(|token| !token.is_empty());
    let mut changes = Vec::new();
    while let Some(meta) = tokens.next() {
        let Some(path) = tokens.next() else {
            return Err("git diff-tree returned a malformed entry".into());
        };
        // `:<old mode> <new mode> <old oid> <new oid> <status>`
        let fields: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [_, mode, _, oid, status] = fields[..] else {
            return Err("git diff-tree returned a malformed record".into());
        };
        let Some(oid) = parse_oid(oid) else {
            return Err("only SHA-1 repositories are supported".into());
        };
        changes.push(RawChange {
            path: path.to_string(),
            status: status.chars().next().unwrap_or('M'),
            mode: mode.to_string(),
            oid,
        });
    }
    Ok(changes)
}
