//! The release target of a machine.

use super::*;

/// The release target this binary was built for, so a self-update replaces a
/// musl build with the musl archive rather than the glibc one for the same
/// OS and architecture.
pub fn current_release_target() -> Result<&'static str, UpdateError> {
    let musl = cfg!(target_env = "musl");
    release_target_for_libc(std::env::consts::OS, std::env::consts::ARCH, musl)
}

/// Map an OS and architecture to a glibc (or macOS) release target.
pub fn release_target_for(os: &str, arch: &str) -> Result<&'static str, UpdateError> {
    release_target_for_libc(os, arch, false)
}

/// Map an OS, architecture and C library to a release target. `musl` only
/// matters on Linux; only x86_64 has a musl release archive.
pub fn release_target_for_libc(
    os: &str,
    arch: &str,
    musl: bool,
) -> Result<&'static str, UpdateError> {
    match (os, arch, musl) {
        ("macos", "aarch64", _) => Ok("aarch64-apple-darwin"),
        // Not published after 0.8.288, but older releases still carry it.
        ("macos", "x86_64", _) => Ok("x86_64-apple-darwin"),
        ("linux", "x86_64", false) => Ok("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64", false) => Ok("aarch64-unknown-linux-gnu"),
        ("linux", "x86_64", true) => Ok("x86_64-unknown-linux-musl"),
        _ => Err(UpdateError::UnsupportedPlatform {
            os: os.to_string(),
            arch: arch.to_string(),
        }),
    }
}
