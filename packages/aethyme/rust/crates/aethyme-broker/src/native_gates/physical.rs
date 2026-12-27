//! The physical snapshot of a checkout.

use super::*;

#[cfg(unix)]
pub(super) fn physical_snapshot_with_limits(
    root: &Path,
    limits: archive::ReconstructionLimits,
) -> Result<SourceSnapshot, NativeGateError> {
    use std::os::unix::ffi::OsStrExt;
    struct Walk<'a> {
        root: &'a Path,
        limits: archive::ReconstructionLimits,
        entries: Vec<SourceEntry>,
        nodes: usize,
        total: usize,
    }
    impl Walk<'_> {
        fn visit(&mut self, path: &Path, depth: usize) -> Result<(), NativeGateError> {
            for leaf in std::fs::read_dir(path)? {
                let leaf = leaf?;
                let path = leaf.path();
                if path == self.root.join(".git") {
                    continue;
                }
                if depth >= self.limits.max_path_depth {
                    return Err(NativeGateError::Unsupported("source depth bound".into()));
                }
                if self.nodes >= self.limits.max_nodes {
                    return Err(NativeGateError::Unsupported("source node bound".into()));
                }
                self.nodes += 1;
                if leaf.file_name().as_bytes().len() > self.limits.max_component_bytes {
                    return Err(NativeGateError::Unsupported(
                        "source component bound".into(),
                    ));
                }
                let meta = std::fs::symlink_metadata(&path)?;
                if meta.is_dir() {
                    self.visit(&path, depth + 1)?;
                    continue;
                }
                if self.entries.len() >= self.limits.max_entries {
                    return Err(NativeGateError::Unsupported("source path bound".into()));
                }
                let remaining = self.limits.max_output_bytes - self.total;
                let limit = self.limits.max_file_bytes.min(remaining);
                let (kind, bytes) = if meta.file_type().is_symlink() {
                    let bytes = std::fs::read_link(&path)?.as_os_str().as_bytes().to_vec();
                    if bytes.len() > limit {
                        return Err(NativeGateError::Unsupported("source byte bound".into()));
                    }
                    (EntryKind::Symlink, bytes)
                } else if meta.is_file() {
                    read_source_file(&path, limit)?
                } else {
                    return Err(NativeGateError::Mismatch);
                };
                self.total += bytes.len();
                self.entries.push(SourceEntry::from_content(
                    path.strip_prefix(self.root)
                        .map_err(|_| NativeGateError::Mismatch)?
                        .as_os_str()
                        .as_bytes(),
                    kind,
                    &bytes,
                ));
            }
            Ok(())
        }
    }
    let mut walk = Walk {
        root,
        limits,
        entries: vec![],
        nodes: 0,
        total: 0,
    };
    walk.visit(root, 0)?;
    SourceSnapshot::new(walk.entries).map_err(|_| NativeGateError::Mismatch)
}

#[cfg(not(unix))]
pub(super) fn physical_snapshot(_root: &Path) -> Result<SourceSnapshot, NativeGateError> {
    Err(NativeGateError::Unsupported(
        "appointed Unix physical-source profile required".into(),
    ))
}
