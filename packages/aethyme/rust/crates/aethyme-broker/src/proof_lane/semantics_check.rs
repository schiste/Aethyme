//! The flight lane's shared semantics must not change during a session.
//!
//! The skill's `semantics/` tree is trusted: later sessions and other
//! projects load its `.lake` build outputs (`.olean`, `.trace`). So the
//! adapter builds it itself before the session, denies the agent every write
//! under it, and reports a digest of `.lake` before and after. The broker
//! does not trust those words: it recomputes the digest after the session
//! and refuses the result when it differs from the "before" digest.
//!
//! The digest has the format of the owner-only files (`owner_digest`):
//! `sha256` over `"<sha256 of file>  <path>\n"` lines of every regular file
//! under `.lake`, paths relative to the semantics directory in byte order,
//! symbolic links not followed. `code-proof-common.sh` reproduces it.

use std::collections::BTreeMap;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::adapter::AdapterClaims;
use super::owner_digest::aggregate;

/// The reason recorded when the build outputs changed.
pub(super) const CHANGED_REASON: &str = "semantics build outputs changed during the session";

/// What the claims say about the semantics, checked against the disk.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Nothing claimed (breeze-like run, cert, or an adapter that did not say).
    Unclaimed,
    /// The session may extend the semantics: its outputs are not pinned.
    Extended,
    /// The recomputed digest equals the one before the session.
    Intact,
    /// The outputs differ from the digest before the session.
    Changed,
}

/// The digest of `semantics/.lake` (see the module documentation).
pub(super) fn digest(semantics: &Path) -> std::io::Result<String> {
    let _span = crate::phase_telemetry::span("proof_semantics_digest");
    let mut files = Vec::new();
    let lake = semantics.join(".lake");
    if lake.is_dir() {
        super::tree_walk::files_under(&lake, &lake, &|_| false, &mut files)?;
    }
    let mut hashes = BTreeMap::new();
    for path in files {
        if !std::fs::symlink_metadata(&path)?.is_file() {
            continue;
        }
        let relative = path
            .strip_prefix(semantics)
            .map_err(std::io::Error::other)?
            .to_string_lossy()
            .into_owned();
        let mut hasher = Sha256::new();
        std::io::copy(&mut std::fs::File::open(&path)?, &mut hasher)?;
        hashes.insert(relative, format!("{:x}", hasher.finalize()));
    }
    Ok(aggregate(&hashes))
}

/// Check `claims` against the disk. A change, an unreadable tree, or an
/// adapter that itself reports `after` different from `before` is `Changed`.
pub(super) fn verify(claims: Option<&AdapterClaims>) -> Verdict {
    let Some(claims) = claims else {
        return Verdict::Unclaimed;
    };
    if claims.semantics_extended == Some(true) {
        return Verdict::Extended;
    }
    let (Some(dir), Some(before)) = (&claims.semantics_dir, &claims.semantics_digest_before) else {
        return Verdict::Unclaimed;
    };
    let after_agrees = claims
        .semantics_digest_after
        .as_ref()
        .is_none_or(|after| after == before);
    match digest(Path::new(dir)) {
        Ok(now) if after_agrees && now == *before => Verdict::Intact,
        _ => Verdict::Changed,
    }
}
