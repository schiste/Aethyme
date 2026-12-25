//! Classifying what a caller asked to resolve.

use super::*;

/// A revision this module resolves: a full object id or a plain ref name.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Spec<'a> {
    Id(gix::ObjectId),
    Name(&'a str),
}

/// Anything with revision syntax, a possible short object id, a pseudo ref
/// other than `HEAD`, or a per-worktree ref namespace is unsupported.
pub(super) fn classify(spec: &str) -> Result<Spec<'_>, Fallback> {
    let bytes = spec.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_NAME_BYTES {
        return Err(Fallback::UnsupportedSpec);
    }
    if bytes.iter().all(u8::is_ascii_hexdigit) {
        if bytes.len() == 40 && bytes.iter().all(|byte| !byte.is_ascii_uppercase()) {
            return gix::ObjectId::from_hex(bytes)
                .map(Spec::Id)
                .map_err(|_| Fallback::UnsupportedSpec);
        }
        return Err(Fallback::UnsupportedSpec);
    }
    let plain = bytes
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'_' | b'.' | b'-'));
    let well_formed = plain
        && !spec.starts_with('-')
        && !spec.ends_with('.')
        && spec
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
        && !spec.contains("..");
    if !well_formed {
        return Err(Fallback::UnsupportedSpec);
    }
    let pseudo = spec
        .bytes()
        .all(|byte| byte.is_ascii_uppercase() || byte == b'_');
    if pseudo && spec != "HEAD" {
        return Err(Fallback::UnsupportedSpec);
    }
    const PER_WORKTREE: [&str; 8] = [
        "refs/worktree/",
        "refs/bisect/",
        "refs/rewritten/",
        "worktree/",
        "bisect/",
        "rewritten/",
        "main-worktree/",
        "worktrees/",
    ];
    if PER_WORKTREE.iter().any(|prefix| spec.starts_with(prefix)) {
        return Err(Fallback::UnsupportedSpec);
    }
    Ok(Spec::Name(spec))
}

/// A symbolic ref's target, accepted only as a plain, shared `refs/` name.
pub(super) fn symbolic_target_name(target: &[u8]) -> Result<String, Fallback> {
    let target = std::str::from_utf8(target).map_err(|_| Fallback::UnexpectedTarget)?;
    match classify(target) {
        Ok(Spec::Name(name)) if name.starts_with("refs/") => Ok(name.to_string()),
        _ => Err(Fallback::UnexpectedTarget),
    }
}

/// The components of a repository-relative ASCII path, each non-empty and
/// neither `.` nor `..`.
pub(super) fn path_components(path: &str) -> Result<Vec<&str>, Fallback> {
    if path.is_empty() || path.len() > MAX_PATH_BYTES || path.contains(['\\', ':', '\0']) {
        return Err(Fallback::UnsupportedPath);
    }
    if !path.is_ascii() {
        return Err(Fallback::NonAsciiPath);
    }
    let components = path.split('/').collect::<Vec<_>>();
    if components
        .iter()
        .any(|component| component.is_empty() || matches!(*component, "." | ".."))
    {
        return Err(Fallback::UnsupportedPath);
    }
    Ok(components)
}
