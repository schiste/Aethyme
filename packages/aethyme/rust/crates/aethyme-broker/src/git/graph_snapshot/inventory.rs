//! The files of a committed snapshot.

use super::*;

pub(in super::super) fn parse_graph_snapshot_inventory(
    bytes: &[u8],
) -> Result<(u64, u64), GitError> {
    if !bytes.is_empty() && !bytes.ends_with(&[0]) {
        return Err(graph_snapshot_error("incomplete graph snapshot inventory"));
    }
    let mut logical_bytes = 0u64;
    let mut allocated_bytes = 0u64;
    let mut inodes = 1u64;
    for record in bytes
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        let tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(|| graph_snapshot_error("invalid graph snapshot inventory row"))?;
        if tab + 1 == record.len() {
            return Err(graph_snapshot_error(
                "graph snapshot inventory has an empty path",
            ));
        }
        let header = std::str::from_utf8(&record[..tab])
            .map_err(|_| graph_snapshot_error("invalid graph snapshot inventory header"))?;
        let fields = header.split_ascii_whitespace().collect::<Vec<_>>();
        if fields.len() != 4
            || !matches!(fields[2].len(), 40 | 64)
            || !fields[2].bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(graph_snapshot_error("invalid graph snapshot object header"));
        }
        let size = match (fields[0], fields[1], fields[3]) {
            ("040000", "tree", "-") => 0,
            ("100644" | "100755" | "120000", "blob", size) => size
                .parse::<u64>()
                .map_err(|_| graph_snapshot_error("unknown graph snapshot blob size"))?,
            _ => {
                return Err(graph_snapshot_error(
                    "unsupported graph snapshot tree entry",
                ));
            }
        };
        logical_bytes = logical_bytes
            .checked_add(size)
            .ok_or_else(|| graph_snapshot_error("graph snapshot size overflow"))?;
        if logical_bytes > 2 * 1024 * 1024 * 1024 || inodes >= 100_000 {
            return Err(graph_snapshot_error(
                "graph snapshot exceeds the 2 GiB or 100000 entry limit",
            ));
        }
        let allocation = size
            .div_ceil(4096)
            .max(1)
            .checked_mul(4096)
            .ok_or_else(|| graph_snapshot_error("graph snapshot allocation overflow"))?;
        allocated_bytes = allocated_bytes
            .checked_add(allocation)
            .ok_or_else(|| graph_snapshot_error("graph snapshot allocation overflow"))?;
        inodes += 1;
    }
    Ok((allocated_bytes, inodes))
}

impl GitRepo {
    pub(crate) fn graph_blob_bytes(&self, object: &str, limit: usize) -> Result<Vec<u8>, GitError> {
        if !valid_git_object_id(object.as_bytes()) {
            return Err(graph_snapshot_error("invalid exact blob object ID"));
        }
        self.run_git_output_limited(&["cat-file", "blob", object], limit)
            .map(|output| output.stdout)
    }

    /// Inventory one exact tree before allocating an independent checkout.
    /// Output, entries and source bytes are bounded; incomplete inventories
    /// never authorize a copy. Gitlinks are unsupported in this local lane.
    pub(crate) fn graph_snapshot_inventory(&self, commit: &str) -> Result<(u64, u64), GitError> {
        graph_snapshot_object_format(commit)?;
        let bytes =
            run_isolated_graph_git(&self.root, &["ls-tree", "-r", "-t", "-l", "-z", commit])?;
        parse_graph_snapshot_inventory(&bytes)
    }
}
