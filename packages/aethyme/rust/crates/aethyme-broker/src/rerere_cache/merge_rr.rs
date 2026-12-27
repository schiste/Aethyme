//! Reading the entries `MERGE_RR` names.

use super::*;

impl MergeRrError {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Unreadable => "merge_rr_unreadable",
            Self::Incomplete => "merge_rr_scan_incomplete",
        }
    }
}

/// The rr-cache ids in one `MERGE_RR` file: records `<id>[.<variant>]\t<path>`,
/// each NUL-terminated (Git's `read_rr` / `write_rr`). `None` when a record
/// is malformed.
fn parse_merge_rr(bytes: &[u8], ids: &mut BTreeSet<String>) -> Option<()> {
    if bytes.is_empty() {
        return Some(());
    }
    // Every record, the last included, ends with a NUL.
    let body = bytes.strip_suffix(&[0])?;
    for record in body.split(|byte| *byte == 0) {
        let tab = record.iter().position(|byte| *byte == b'\t')?;
        let head = std::str::from_utf8(&record[..tab]).ok()?;
        let id = match head.split_once('.') {
            Some((id, variant))
                if !variant.is_empty() && variant.bytes().all(|b| b.is_ascii_digit()) =>
            {
                id
            }
            Some(_) => return None,
            None => head,
        };
        if !entry_name(id) {
            return None;
        }
        ids.insert(id.to_ascii_lowercase());
    }
    Some(())
}

/// The rr-cache ids every worktree's `MERGE_RR` references: the main git
/// directory's and each `worktrees/<name>/`'s. An entry listed there belongs
/// to a conflicted operation and must stay.
pub(crate) fn merge_rr_ids(
    common: &Path,
    deadline: Instant,
) -> Result<BTreeSet<String>, MergeRrError> {
    let mut directories: Vec<PathBuf> = vec![common.to_path_buf()];
    match std::fs::read_dir(common.join("worktrees")) {
        Ok(entries) => {
            for entry in entries {
                directories.push(entry.map_err(|_| MergeRrError::Unreadable)?.path());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(MergeRrError::Unreadable),
    }
    let mut ids = BTreeSet::new();
    for directory in directories {
        if Instant::now() >= deadline {
            return Err(MergeRrError::Incomplete);
        }
        let file = directory.join("MERGE_RR");
        match std::fs::read(&file) {
            Ok(bytes) => parse_merge_rr(&bytes, &mut ids).ok_or(MergeRrError::Unreadable)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            // A plain file in `worktrees/` or a stray non-directory.
            Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => {}
            Err(_) => return Err(MergeRrError::Unreadable),
        }
    }
    Ok(ids)
}

/// Whether `name` is the object id naming an rr-cache entry.
pub(super) fn entry_name(name: &str) -> bool {
    matches!(name.len(), 40 | 64) && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}
