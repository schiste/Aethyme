//! Refusing a new session on the main checkout.

use super::*;

/// The operator-only explicit override for registering a new session on the
/// main checkout. Environment variables cannot authorize this exception.
/// #284 proposal 9: a session on the main checkout lands work on the default
/// branch before any gate runs, so a NEW one needs an explicit
/// `--allow-main-checkout`. A session that already lives there may still be
/// re-entered (`--reuse`, `--take-over`), which keeps existing setups working.
/// The checkout is compared by file identity, so a symlink, a trailing slash,
/// `..` or a different letter case cannot disguise the main checkout.
pub(super) fn refuse_new_session_on_main_checkout(
    broker: &mut crate::Broker,
    path: &std::path::Path,
    allow_main_checkout: bool,
) -> Result<(), UsageError> {
    if allow_main_checkout {
        return Ok(());
    }
    let checkout = crate::GitRepo::discover(path)?;
    if !same_file(checkout.root(), &broker.main_root_path()) {
        return Ok(());
    }
    let root = checkout.root().to_string_lossy().into_owned();
    if broker.store().session_for_worktree(&root)?.is_some() {
        return Ok(());
    }
    Err(crate::BrokerOpError::AdoptMainCheckoutRefused { path: root }.into())
}

/// Whether two paths name the same directory, by device and inode where the
/// platform has them; otherwise by canonical path.
pub(super) fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
    }
}
