//! Strict NUL-separated listings.

use super::*;

pub(super) fn git_listing_invalid(args: &[&str]) -> GitError {
    GitError::UntrustedOutput {
        detail: format!(
            "git {} emitted malformed or non-UTF-8 NUL-separated entries",
            args.join(" ")
        ),
    }
}

pub(in super::super) fn strict_git_listing_records<'a>(
    out: &'a [u8],
    args: &[&str],
) -> Result<Vec<&'a [u8]>, GitError> {
    let invalid = || git_listing_invalid(args);
    if out.is_empty() {
        return Ok(Vec::new());
    }
    if out.last() != Some(&0) {
        return Err(invalid());
    }
    let records = out[..out.len() - 1]
        .split(|byte| *byte == 0)
        .collect::<Vec<_>>();
    if records.iter().any(|record| record.is_empty()) {
        return Err(invalid());
    }
    Ok(records)
}

pub(in super::super) fn nul_terminated_paths<'a>(
    bytes: &'a [u8],
    source: &str,
) -> Result<Vec<&'a [u8]>, GitError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.last() != Some(&0) {
        return Err(GitError::UntrustedOutput {
            detail: format!("git {source} returned a non-NUL-terminated path list"),
        });
    }
    let mut paths = bytes.split(|byte| *byte == 0).collect::<Vec<_>>();
    let Some(trailing) = paths.pop() else {
        return Err(GitError::UntrustedOutput {
            detail: format!("git {source} returned an empty path list record"),
        });
    };
    if !trailing.is_empty() || paths.iter().any(|path| path.is_empty()) {
        return Err(GitError::UntrustedOutput {
            detail: format!("git {source} returned an empty path entry"),
        });
    }
    Ok(paths)
}

pub(in super::super) fn nul_path_list(paths: &[&[u8]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for path in paths {
        bytes.extend_from_slice(path);
        bytes.push(0);
    }
    bytes
}
