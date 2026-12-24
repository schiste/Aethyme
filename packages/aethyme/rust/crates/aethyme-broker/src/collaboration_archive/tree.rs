//! Walking a commit tree.

use super::*;

/// One file in a commit's tree.
pub(super) struct TreeEntry {
    pub(super) mode: String,
    pub(super) oid: String,
    pub(super) path: Vec<u8>,
}

/// The tree of a commit body: its first line, `tree <oid>`.
pub(super) fn commit_tree(
    commit: &str,
    body: &[u8],
    format: ObjectFormat,
) -> Result<String, ArchiveError> {
    let length = match format {
        ObjectFormat::Sha1 => 40,
        ObjectFormat::Sha256 => 64,
    };
    body.strip_prefix(b"tree ")
        .and_then(|rest| rest.get(..length + 1))
        .filter(|line| line[length] == b'\n')
        .and_then(|line| std::str::from_utf8(&line[..length]).ok())
        .filter(|oid| is_lower_hex(oid, &[length]))
        .map(str::to_string)
        .ok_or_else(|| ArchiveError::MalformedSource {
            oid: commit.to_string(),
            kind: "commit",
        })
}

/// The largest commit or tree object read into memory. A tree of 100,000
/// entries is a few megabytes; real repositories stay far below this.
pub(crate) const MAX_METADATA_OBJECT_BYTES: u64 = 64 * 1024 * 1024;

/// List every non-tree entry under `root`, verifying each tree object
/// against its id on the way.
///
/// The walk keeps its own stack rather than recursing, and refuses a path
/// as soon as it passes the v0 snapshot's length limit, so a crafted deeply
/// nested tree costs bounded work and can never overflow the thread stack.
pub(super) fn walk_tree(
    reader: &mut ObjectReader,
    root: &str,
    out: &mut Vec<TreeEntry>,
) -> Result<(), ArchiveError> {
    // Pending work in reverse order, so entries come out in Git's tree
    // order exactly as a recursive pre-order walk would emit them.
    enum Item {
        Tree(String, Vec<u8>),
        File(TreeEntry),
    }
    let mut pending = vec![Item::Tree(root.to_string(), Vec::new())];
    while let Some(item) = pending.pop() {
        let (oid, prefix) = match item {
            Item::File(entry) => {
                out.push(entry);
                continue;
            }
            Item::Tree(oid, prefix) => (oid, prefix),
        };
        let (kind, bytes) = reader.read_whole(&oid)?;
        if kind != "tree" {
            return Err(ArchiveError::SourceMismatch { oid });
        }
        let malformed = || ArchiveError::MalformedSource {
            oid: oid.clone(),
            kind: "tree",
        };
        let id_length = match reader.format {
            ObjectFormat::Sha1 => 20,
            ObjectFormat::Sha256 => 32,
        };
        let mut children = Vec::new();
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            let space = rest.iter().position(|b| *b == b' ').ok_or_else(malformed)?;
            let mode = std::str::from_utf8(&rest[..space]).map_err(|_| malformed())?;
            rest = &rest[space + 1..];
            let nul = rest.iter().position(|b| *b == 0).ok_or_else(malformed)?;
            let name = &rest[..nul];
            rest = &rest[nul + 1..];
            if name.is_empty() || name.contains(&b'/') || rest.len() < id_length {
                return Err(malformed());
            }
            let child = hex(&rest[..id_length]);
            rest = &rest[id_length..];
            let mut path = prefix.clone();
            if !path.is_empty() {
                path.push(b'/');
            }
            path.extend_from_slice(name);
            if path.len() > MAX_PATH_BYTES {
                return Err(ArchiveError::InvalidSnapshot(
                    SourceSnapshotError::InvalidPath {
                        path,
                        reason: PathRejection::TooLong,
                    },
                ));
            }
            children.push(if mode == "40000" {
                Item::Tree(child, path)
            } else {
                Item::File(TreeEntry {
                    mode: mode.to_string(),
                    oid: child,
                    path,
                })
            });
        }
        pending.extend(children.into_iter().rev());
    }
    Ok(())
}
