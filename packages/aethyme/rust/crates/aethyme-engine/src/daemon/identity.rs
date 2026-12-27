//! The client side of the daemon socket.

/// Stable build identity shared by the router and engine binaries, excluding
/// build time. Each binary installs it at startup; daemon endpoints and
/// readiness checks use the same identity as both front ends.
pub fn runtime_build_identity() -> String {
    crate::build_identity::current().to_string()
}

/// Compare a bounded `--version` banner to the complete expected source
/// identity. Build dates are intentionally ignored; version, revision and
/// commit must all match.
pub fn version_banner_matches(banner: &str, program: &str, expected: &str) -> bool {
    let Some(first_line) = banner.lines().next() else {
        return false;
    };
    let Some(identity_and_date) = first_line.strip_prefix(program) else {
        return false;
    };
    let identity_and_date = identity_and_date.trim_start();
    identity_and_date == expected
        || identity_and_date.starts_with(&format!("{expected} build_date="))
}
