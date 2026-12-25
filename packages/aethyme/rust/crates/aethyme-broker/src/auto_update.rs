//! Same-day rollout of published releases to installer-managed machines.
//!
//! Measured on 2026-12-08 from Mockup's and Aethyme's own command metrics:
//! a published release reached a managed install 62 to 73 minutes after
//! publication, and only because someone ran `aethyme update apply`. The cached
//! manifest answer lived six hours, and the only automatic behaviour was a
//! notice at session start. This module closes that gap without changing what
//! an update does: the existing, verified `update apply` path runs in a
//! detached child, at most once per interval for the whole host.
//!
//! The policy is deliberately small and pure so each rule is testable:
//!
//! - **Opt out.** `AETHYME_AUTO_UPDATE=off` (also `0`, `false`, `no`) disables
//!   both the check and the apply.
//! - **Installer-managed only.** A binary built from a checkout (`cargo
//!   install`, a worktree `target/` directory), a Homebrew install and an
//!   unmanaged archive all skip: only the installer's receipt proves that the
//!   router and engine pair can be replaced atomically.
//! - **Rate limited.** One claim per interval (default 10 minutes,
//!   `AETHYME_AUTO_UPDATE_INTERVAL_SECONDS`, never below 60) across every
//!   process on the host, taken under an exclusive file lock so concurrent
//!   commands cannot both pass.
//!
//! Callers never wait: [`maybe_start_background`] spawns `aethyme update
//! __auto` in its own process group and returns. The child bypasses the
//! manifest cache, and `update apply` itself never touches a running process:
//! it switches the `current` selector atomically and running processes keep the
//! build they loaded.

use crate::update::{InstallationMethod, SignatureMode};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Stdio};

mod apply_check;
mod reasons;
mod schedule;
mod start;

pub use apply_check::check_auto_apply;
pub use apply_check::is_unverified_refusal;
pub use apply_check::release_source_overridden;
pub use schedule::claim_check;
pub use schedule::interval_seconds;
pub use schedule::opted_out;
#[cfg(test)]
pub use start::decide;
pub use start::maybe_start_background;

/// Set to `off`, `0`, `false` or `no` to disable automatic updates.
pub const OPT_OUT_ENVIRONMENT_VARIABLE: &str = "AETHYME_AUTO_UPDATE";

/// Seconds between host-wide checks. Values below [`MINIMUM_INTERVAL_SECONDS`]
/// are raised to it; unparseable values use the default.
pub const INTERVAL_ENVIRONMENT_VARIABLE: &str = "AETHYME_AUTO_UPDATE_INTERVAL_SECONDS";

pub const DEFAULT_INTERVAL_SECONDS: i64 = 10 * 60;

pub const MINIMUM_INTERVAL_SECONDS: i64 = 60;

/// Any value here points the updater at a non-official release source, which
/// an unattended update must never follow.
pub const RELEASE_SOURCE_OVERRIDE_VARIABLE: &str = "AETHYME_RELEASE_BASE_URL";

/// The automatic path requires a verified manifest signature. `Auto` would
/// install on checksums alone when cosign is missing.
pub const AUTO_SIGNATURE_MODE: SignatureMode = SignatureMode::Require;

const CLAIM_FILENAME: &str = "auto-update.claim";

const CLAIM_SUBDIRECTORY: &str = "update-manifests";

/// Why no check was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    OptedOut,
    /// A release-source override is set; only the official source is trusted.
    ReleaseSourceOverride,
    /// Not installer-managed: a development build, Homebrew, or an unmanaged
    /// archive. The installer's receipt is the only proof an atomic pair swap
    /// is possible.
    NotInstallerManaged,
    /// Another check started within the interval.
    RateLimited,
}

/// What [`maybe_start_background`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Started {
    Spawned,
    Skipped(Skip),
    SpawnFailed,
}

/// Why the detached apply refused to install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    ReleaseSourceOverride,
    /// The manifest signature could not be verified (cosign missing, no
    /// bundle, or an invalid signature).
    Unverified,
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE_MS: i64 = 60_000;

    #[test]
    fn rate_limiter_allows_one_claim_per_interval_across_processes() {
        let directory = tempfile::tempdir().unwrap();
        let base = 1_800_000_000_000;
        let interval = 600;
        assert!(claim_check(directory.path(), base, interval));
        assert!(!claim_check(directory.path(), base + MINUTE_MS, interval));
        assert!(!claim_check(
            directory.path(),
            base + 10 * MINUTE_MS - 1,
            interval
        ));
        assert!(claim_check(
            directory.path(),
            base + 10 * MINUTE_MS,
            interval
        ));
        assert!(!claim_check(
            directory.path(),
            base + 11 * MINUTE_MS,
            interval
        ));
    }

    #[test]
    fn rate_limiter_treats_a_future_stamp_as_expired_and_refuses_when_locked() {
        let directory = tempfile::tempdir().unwrap();
        let base = 1_800_000_000_000;
        assert!(claim_check(directory.path(), base + 5 * MINUTE_MS, 600));
        assert!(claim_check(directory.path(), base, 600), "clock moved back");

        let held = OpenOptions::new()
            .read(true)
            .write(true)
            .open(directory.path().join(CLAIM_FILENAME))
            .unwrap();
        held.lock().unwrap();
        assert!(!claim_check(directory.path(), base + 60 * MINUTE_MS, 600));
    }

    #[test]
    fn interval_is_defaulted_and_floored() {
        assert_eq!(interval_seconds(None), DEFAULT_INTERVAL_SECONDS);
        assert_eq!(interval_seconds(Some("junk")), DEFAULT_INTERVAL_SECONDS);
        assert_eq!(interval_seconds(Some("900")), 900);
        assert_eq!(interval_seconds(Some("1")), MINIMUM_INTERVAL_SECONDS);
        assert_eq!(interval_seconds(Some("-5")), MINIMUM_INTERVAL_SECONDS);
    }

    #[test]
    fn opt_out_values_disable_and_everything_else_does_not() {
        for value in ["off", "0", "false", "no", " off "] {
            assert!(opted_out(Some(value)), "{value:?}");
        }
        assert!(!opted_out(None));
        assert!(!opted_out(Some("on")));
        assert!(!opted_out(Some("")));
        let mut claimed = false;
        let result = decide(Some("off"), None, InstallationMethod::Installer, || {
            claimed = true;
            true
        });
        assert_eq!(result, Err(Skip::OptedOut));
        assert!(!claimed, "an opted-out machine must not even take a claim");
    }

    #[test]
    fn development_and_unmanaged_builds_skip_without_taking_a_claim() {
        for method in [
            InstallationMethod::Cargo,
            InstallationMethod::Unknown,
            InstallationMethod::ManualArchive,
            InstallationMethod::Homebrew,
        ] {
            let mut claimed = false;
            let result = decide(None, None, method, || {
                claimed = true;
                true
            });
            assert_eq!(result, Err(Skip::NotInstallerManaged), "{method:?}");
            assert!(!claimed);
        }
    }

    #[test]
    fn managed_install_proceeds_only_with_a_claim() {
        assert_eq!(
            decide(None, None, InstallationMethod::Installer, || true),
            Ok(())
        );
        assert_eq!(
            decide(None, None, InstallationMethod::Installer, || false),
            Err(Skip::RateLimited)
        );
    }

    #[test]
    fn the_automatic_path_requires_a_verified_signature() {
        assert_eq!(AUTO_SIGNATURE_MODE, SignatureMode::Require);
        assert_eq!(check_auto_apply(None, false), Err(Refusal::Unverified));
        assert_eq!(check_auto_apply(None, true), Ok(()));
        assert_eq!(
            Refusal::Unverified.counter(),
            "self_update_refused_unverified"
        );
        for error in [
            "--require-signature needs cosign on PATH",
            "download the release manifest signature bundle: 404",
            "release manifest signature verification failed (pass --no-verify-signature to skip): x",
        ] {
            assert!(is_unverified_refusal(error), "{error}");
        }
        assert!(!is_unverified_refusal(
            "download the release archive: timeout"
        ));
    }

    #[test]
    fn a_release_source_override_is_refused_and_skipped() {
        let source = Some("http://127.0.0.1:9/fake");
        assert_eq!(
            check_auto_apply(source, true),
            Err(Refusal::ReleaseSourceOverride)
        );
        assert_eq!(check_auto_apply(Some("  "), true), Ok(()));
        let mut claimed = false;
        let result = decide(None, source, InstallationMethod::Installer, || {
            claimed = true;
            true
        });
        assert_eq!(result, Err(Skip::ReleaseSourceOverride));
        assert!(!claimed, "an override must not even take a claim");
    }
}
