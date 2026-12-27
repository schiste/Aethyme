//! Finding trusted tools.

use super::*;

/// Variables a coordinated `gh` (and any `git` it starts) may inherit: auth,
/// locale, proxies and certificates. Everything else is dropped, because gh
/// and git turn variables into commands (`GH_BROWSER`, `EDITOR`, `PAGER`,
/// `GIT_SSH_COMMAND`, `GIT_CONFIG_*` ...) or into another target (`GH_HOST`,
/// `GH_CONFIG_DIR`, `GIT_DIR` ...), either of which bypasses the branch guard
/// (#393). `PATH` and `HOME` are set, not inherited. `AETHYME_*` is the
/// broker's own namespace.
pub(super) const GH_INHERITED_ENV: &[&str] = &[
    "USER",
    "LOGNAME",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// The only directories gh, and the git gh starts, are taken from. The
/// caller's `PATH` never chooses either binary (#393).
pub(super) const TRUSTED_TOOL_DIRS: &[&str] =
    &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];

static GH_PROGRAM: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// Where gh is looked up. Release builds use only [`TRUSTED_TOOL_DIRS`].
/// Debug builds, which only the test suite runs, also search `PATH` first,
/// so a fixture can stand in a fake gh; installed binaries are release builds.
pub(super) fn gh_search_dirs(include_path: bool) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if include_path && let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs.extend(TRUSTED_TOOL_DIRS.iter().map(PathBuf::from));
    dirs
}

/// The first `name` in `dirs` that canonicalizes to a regular executable
/// file owned by root or the current user and writable by neither group nor
/// others.
pub(super) fn trusted_tool(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    dirs.iter().find_map(|dir| {
        let resolved = dir.join(name).canonicalize().ok()?;
        let metadata = std::fs::metadata(&resolved).ok()?;
        let mode = metadata.permissions().mode();
        (metadata.is_file()
            && mode & 0o111 != 0
            && mode & 0o022 == 0
            && (metadata.uid() == 0 || metadata.uid() == uid))
            .then_some(resolved)
    })
}

/// The gh binary, resolved once from [`gh_search_dirs`].
pub(super) fn gh_program() -> Option<&'static PathBuf> {
    GH_PROGRAM
        .get_or_init(|| trusted_tool("gh", &gh_search_dirs(cfg!(debug_assertions))))
        .as_ref()
}
