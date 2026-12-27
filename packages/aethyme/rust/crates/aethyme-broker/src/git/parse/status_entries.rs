//! NUL-separated porcelain status entries.

use super::*;

/// Parse `git status --porcelain=v1 -z` without interpreting quoted paths.
/// Git emits rename/copy destinations first and their source as the next NUL
/// field. Preserve the established destination-path contract and consume both
/// fields. Malformed output and non-UTF-8 paths refuse an ownership decision.
/// Whether a porcelain status names a file no commit or staged content holds:
/// untracked, or marked intent-to-add. JJ marks every new file that way in a
/// colocated checkout's index, so the mark says nothing was staged.
pub(in super::super) fn is_untracked_status(status: [u8; 2]) -> bool {
    matches!(status, [b'?', b'?'] | [b' ', b'A'])
}

pub(in super::super) fn parse_porcelain_entries_z(
    out: &[u8],
) -> Result<Vec<([u8; 2], String)>, GitError> {
    parse_porcelain_entries_z_with_path_limit(out, usize::MAX)
}

pub(in super::super) fn parse_porcelain_entries_z_with_path_limit(
    out: &[u8],
    max_path_fields: usize,
) -> Result<Vec<([u8; 2], String)>, GitError> {
    const CODES: &[u8] = b" MTADRCU?!";
    let invalid = || GitError::UntrustedOutput {
        detail: "malformed or non-UTF-8 NUL-separated porcelain status".into(),
    };
    let over_limit = || GitError::UntrustedOutput {
        detail: format!("git status returned more than {max_path_fields} path fields"),
    };
    if out.is_empty() {
        return Ok(Vec::new());
    }
    if out.last() != Some(&0) {
        return Err(invalid());
    }
    let mut fields = out[..out.len() - 1].split(|byte| *byte == 0);
    let mut entries = Vec::new();
    let mut path_fields = 0usize;
    while let Some(record) = fields.next() {
        if record.len() < 4
            || record[2] != b' '
            || !CODES.contains(&record[0])
            || !CODES.contains(&record[1])
            || record[..2] == *b"  "
        {
            return Err(invalid());
        }
        let path = std::str::from_utf8(&record[3..]).map_err(|_| invalid())?;
        if path_fields >= max_path_fields {
            return Err(over_limit());
        }
        path_fields += 1;
        let xy = [record[0], record[1]];
        if xy.iter().any(|code| matches!(code, b'R' | b'C')) {
            let source = fields
                .next()
                .filter(|source| !source.is_empty())
                .ok_or_else(invalid)?;
            std::str::from_utf8(source).map_err(|_| invalid())?;
            if path_fields >= max_path_fields {
                return Err(over_limit());
            }
            path_fields += 1;
        }
        entries.push((xy, path.to_owned()));
    }
    Ok(entries)
}

pub(in super::super) fn only_unstaged_tracked_deletions(
    entries: &[([u8; 2], String)],
    safe_ignored: impl Fn(&str) -> bool,
) -> bool {
    let has_deletion = entries.iter().any(|(xy, _)| *xy == [b' ', b'D']);
    has_deletion
        && entries
            .iter()
            .all(|(xy, path)| *xy == [b' ', b'D'] || (*xy == [b'!', b'!'] && safe_ignored(path)))
}
