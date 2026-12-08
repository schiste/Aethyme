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

use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::update::{InstallationMethod, SignatureMode};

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

impl Skip {
    fn counter(self) -> &'static str {
        match self {
            Skip::OptedOut => "self_update_skipped_opt_out",
            Skip::ReleaseSourceOverride => "self_update_skipped_release_override",
            Skip::NotInstallerManaged => "self_update_skipped_not_managed",
            Skip::RateLimited => "self_update_skipped_rate_limited",
        }
    }
}

/// Why the detached apply refused to install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    ReleaseSourceOverride,
    /// The manifest signature could not be verified (cosign missing, no
    /// bundle, or an invalid signature).
    Unverified,
}

impl Refusal {
    pub fn counter(self) -> &'static str {
        match self {
            Refusal::ReleaseSourceOverride => "self_update_refused_release_override",
            Refusal::Unverified => "self_update_refused_unverified",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Refusal::ReleaseSourceOverride => {
                "automatic update ignores a release-source override; run `aethyme update apply` to use it"
            }
            Refusal::Unverified => {
                "automatic update requires a verified release signature (cosign on PATH); nothing was installed"
            }
        }
    }
}

pub fn release_source_overridden(value: Option<&str>) -> bool {
    value.is_some_and(|value| !value.trim().is_empty())
}

/// What the detached apply checks before it touches the network.
pub fn check_auto_apply(
    release_override: Option<&str>,
    cosign_present: bool,
) -> Result<(), Refusal> {
    if release_source_overridden(release_override) {
        return Err(Refusal::ReleaseSourceOverride);
    }
    if !cosign_present {
        return Err(Refusal::Unverified);
    }
    Ok(())
}

/// Whether an apply error is the signature check refusing, as opposed to a
/// download or install failure, so it is counted as a refusal.
pub fn is_unverified_refusal(error: &str) -> bool {
    error.contains("--require-signature needs cosign")
        || error.contains("signature bundle")
        || error.contains("signature verification failed")
        || error.contains("run cosign")
}

pub fn opted_out(value: Option<&str>) -> bool {
    value.is_some_and(|value| matches!(value.trim(), "0" | "off" | "false" | "no"))
}

pub fn interval_seconds(value: Option<&str>) -> i64 {
    value
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .map_or(DEFAULT_INTERVAL_SECONDS, |seconds| {
            seconds.max(MINIMUM_INTERVAL_SECONDS)
        })
}

/// Take the host-wide claim in `directory` when `interval_seconds` have passed
/// since the last one.
///
/// The decision is made while holding an exclusive lock on the claim file, so
/// two processes cannot both pass. An unreadable or unwritable claim file
/// refuses: a check that cannot be throttled must not run at every command.
/// A claim stamped in the future (the clock moved backwards) counts as expired.
pub fn claim_check(directory: &Path, now_unix_ms: i64, interval_seconds: i64) -> bool {
    if std::fs::create_dir_all(directory).is_err() {
        return false;
    }
    let Ok(mut file) = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(CLAIM_FILENAME))
    else {
        return false;
    };
    if file.try_lock().is_err() {
        return false;
    }
    let mut raw = String::new();
    if (&file).take(64).read_to_string(&mut raw).is_err() {
        return false;
    }
    if let Ok(last) = raw.trim().parse::<i64>() {
        let elapsed_ms = now_unix_ms - last;
        if (0..interval_seconds * 1000).contains(&elapsed_ms) {
            return false;
        }
    }
    file.set_len(0).is_ok()
        && file.seek(SeekFrom::Start(0)).is_ok()
        && file.write_all(now_unix_ms.to_string().as_bytes()).is_ok()
}

/// The policy, with the environment, the installation and the claim injected.
pub fn decide(
    opt_out: Option<&str>,
    release_override: Option<&str>,
    method: InstallationMethod,
    claim: impl FnOnce() -> bool,
) -> Result<(), Skip> {
    if opted_out(opt_out) {
        return Err(Skip::OptedOut);
    }
    if release_source_overridden(release_override) {
        return Err(Skip::ReleaseSourceOverride);
    }
    if method != InstallationMethod::Installer {
        return Err(Skip::NotInstallerManaged);
    }
    if !claim() {
        return Err(Skip::RateLimited);
    }
    Ok(())
}

/// Start a background check-and-apply when policy allows, without waiting.
///
/// Called from the session-start hook and from the managed GC service tick, so
/// a machine with agents running or idle both converge. Opening the check as a
/// span records what the decision cost and which way it went.
pub fn maybe_start_background() -> Started {
    let _span = crate::phase_telemetry::span("self_update_decide");
    let Ok(executable) = std::env::current_exe() else {
        return Started::Skipped(Skip::NotInstallerManaged);
    };
    let method = crate::update::detect_installation(&executable).method;
    let now_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        });
    let interval = interval_seconds(std::env::var(INTERVAL_ENVIRONMENT_VARIABLE).ok().as_deref());
    let decision = decide(
        std::env::var(OPT_OUT_ENVIRONMENT_VARIABLE).ok().as_deref(),
        std::env::var(RELEASE_SOURCE_OVERRIDE_VARIABLE)
            .ok()
            .as_deref(),
        method,
        || {
            crate::host_state::default_host_cache_dir().is_some_and(|root| {
                claim_check(&root.join(CLAIM_SUBDIRECTORY), now_unix_ms, interval)
            })
        },
    );
    if let Err(skip) = decision {
        crate::phase_telemetry::add(skip.counter(), std::time::Duration::ZERO);
        return Started::Skipped(skip);
    }
    use std::os::unix::process::CommandExt;
    match Command::new(executable)
        .args(["update", "__auto"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
    {
        Ok(_) => Started::Spawned,
        Err(_) => Started::SpawnFailed,
    }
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
