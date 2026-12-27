//! Reading the installed pair by asking both binaries.

use super::*;

/// The first line of `<binary> --version`, when the binary is on PATH.
pub(crate) fn version_banner(binary: &str) -> Option<String> {
    version_banner_at(&resolve_on_path(binary)?)
}

fn version_banner_at(path: &Path) -> Option<String> {
    first_line_of(&path.to_string_lossy(), &["--version"])
}

/// The pair as installed, read by asking both binaries on PATH.
///
/// The router is read from PATH rather than from this process: the shim, the
/// hooks and the next shell command all reach whatever PATH resolves, which on
/// a machine with more than one copy is not necessarily this one.
pub(super) fn resolve_pair_with_router_identity() -> (PairState, Option<String>, Option<PathBuf>) {
    let router_path = resolve_on_path(ROUTER_BINARY);
    let router = router_path
        .as_deref()
        .and_then(version_banner_at)
        .and_then(|banner| build_identity(&banner).map(str::to_owned));
    let engine = version_banner(ENGINE_BINARY);
    let engine = engine.as_deref().and_then(build_identity);
    (pair_state(router.as_deref(), engine), router, router_path)
}

pub fn resolve_pair() -> PairState {
    resolve_pair_with_router_identity().0
}
