//! Submodule entries of a tree or an index.

use super::*;

pub(in super::super) fn parse_tree_gitlinks(
    out: &[u8],
    args: &[&str],
) -> Result<Vec<String>, GitError> {
    let invalid = || git_listing_invalid(args);
    let mut paths = Vec::new();
    for record in strict_git_listing_records(out, args)? {
        let tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(invalid)?;
        let mut fields = record[..tab].split(|byte| *byte == b' ');
        let mode = fields.next().ok_or_else(invalid)?;
        let object_type = fields.next().ok_or_else(invalid)?;
        let object_id = fields.next().ok_or_else(invalid)?;
        if fields.next().is_some()
            || !valid_tree_entry_mode_type(mode, object_type)
            || !valid_git_object_id(object_id)
        {
            return Err(invalid());
        }
        let path = std::str::from_utf8(&record[tab + 1..]).map_err(|_| invalid())?;
        if path.is_empty() {
            return Err(invalid());
        }
        if mode == b"160000" {
            paths.push(path.to_owned());
        }
    }
    Ok(paths)
}

pub(in super::super) fn parse_index_gitlinks(
    out: &[u8],
    args: &[&str],
) -> Result<Vec<String>, GitError> {
    let invalid = || git_listing_invalid(args);
    let mut paths = Vec::new();
    for record in strict_git_listing_records(out, args)? {
        let tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(invalid)?;
        let mut fields = record[..tab].split(|byte| *byte == b' ');
        let mode = fields.next().ok_or_else(invalid)?;
        let object_id = fields.next().ok_or_else(invalid)?;
        let stage = fields.next().ok_or_else(invalid)?;
        if fields.next().is_some()
            || !valid_index_entry_mode(mode)
            || !valid_git_object_id(object_id)
            || !matches!(stage, b"0" | b"1" | b"2" | b"3")
        {
            return Err(invalid());
        }
        let path = std::str::from_utf8(&record[tab + 1..]).map_err(|_| invalid())?;
        if path.is_empty() {
            return Err(invalid());
        }
        if mode == b"160000" {
            paths.push(path.to_owned());
        }
    }
    Ok(paths)
}
