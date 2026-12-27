//! Whether the CLI the shim reaches serves hooks.

use super::*;

impl ResolvedCli {
    /// What the version string alone would conclude. Reported, not obeyed.
    pub(super) fn meets_floor(&self) -> Option<bool> {
        let found = parse_version(self.version.as_deref()?)?;
        let floor = parse_version(MIN_HOOK_CLI_VERSION)?;
        Some(compare_versions(&found, &floor) != Ordering::Less)
    }
}

/// Ask a CLI whether it serves `hook`, the way the shim finds out: run it.
///
/// A capable CLI exits 0 on an unrecognized event without reaching the
/// broker, so the probe writes nothing anywhere; one that predates the
/// subcommand exits 2 from the unknown-subcommand path. Stdin is closed
/// rather than inherited -- the real shim pipes an event in, and this
/// must not consume the caller's.
pub(super) fn probe_hook(path: &Path) -> Option<bool> {
    let status = Command::new(path)
        .arg("hook")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    Some(status.success())
}
