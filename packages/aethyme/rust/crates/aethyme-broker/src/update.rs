//! Explicit installation provenance and update planning.
//!
//! The planner is pure once manifest bytes and detected installation state are
//! supplied. Network access and plan persistence live at the CLI boundary.

use crate::update_cache::{self, ManifestFetch};
use crate::{ReleaseArtifact, ReleaseCompatibility, ReleaseManifest};
use aethyme_engine::daemon::{
    RuntimeBundlePaths, RuntimeBundlePin, RuntimeBundlePinAttempt, RuntimeUpdateLock,
    RuntimeValidationBudget, validate_runtime_bundle_pair,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;

mod activation;
mod bundles;
mod channel;
mod cli;
mod cli_apply;
mod cli_options;
mod detection;
mod discovery;
mod download;
mod execution;
mod files;
mod locks;
mod managed_receipt;
mod planning;
mod receipt;
mod render;
mod resolve;
mod runtime_launch;
mod saved_plan;
mod selector;
mod signature;
mod symlinks;
mod targets;
mod tools;
mod verify;

use activation::activate_payload_with_completion;
#[cfg(test)]
#[cfg(test)]
use bundles::cleanup_old_bundles;
use bundles::cleanup_old_bundles_keeping;
#[cfg(test)]
use bundles::selected_bundle_names;
use bundles::verify_existing_bundle;
pub use cli::run_update_cli;
use cli::set_signature_mode;
use cli::signature_flag;
use cli_apply::parse_execute_options;
use cli_apply::run_apply;
use cli_apply::run_auto_apply;
use cli_apply::run_bootstrap;
use cli_options::parse_check_options;
use cli_options::parse_plan_options;
use cli_options::print_update_help;
pub use detection::detect_installation;
use detection::find_receipt;
#[cfg(test)]
use discovery::preview_manifest_url_from_index;
use discovery::resolve_manifest_discovery_url;
use download::download_to;
use download::fetch_bounded;
pub use execution::bootstrap_install;
pub use execution::execute_confirmed_update;
pub use execution::execute_confirmed_update_with;
use files::read_bounded_file;
pub use files::sha256_bytes;
use files::sha256_file;
use files::validate_digest;
use locks::acquire_installation_update_lock;
use locks::acquire_shared_runtime_update_lock;
#[cfg(test)]
use locks::try_acquire_installation_update_lock;
use locks::validate_runtime_identity;
use managed_receipt::find_managed_install_receipt;
pub use planning::build_update_plan;
pub use planning::managed_installed_pair;
use receipt::read_receipt;
use receipt::sync_directory;
use receipt::write_receipt;
use render::now_unix_ms;
use render::render_execution;
use render::render_plan;
use render::repository_upgrade_next_action;
pub use resolve::cached_update_plan;
pub use resolve::manifest_discovery_url;
#[cfg(test)]
use resolve::preflight_up_to_date_host_resources;
use resolve::resolve_update_plan;
pub use runtime_launch::pin_runtime_pair_for_build;
use saved_plan::parse_valid_manifest;
use saved_plan::persist_update_plan;
use saved_plan::validate_manifest_against_plan;
use saved_plan::validate_saved_plan;
use selector::publish_current_selector;
use selector::read_selector_link;
use selector::restore_selector_if_still_owned;
use signature::cosign_on_path;
use signature::verify_manifest_signature;
use symlinks::atomic_symlink;
#[cfg(test)]
use symlinks::atomic_symlink_with_sync;
use symlinks::ensure_public_links;
pub use targets::current_release_target;
pub use targets::release_target_for;
#[cfg(test)]
pub use targets::release_target_for_libc;
#[cfg(test)]
use tools::inspect_broker_schema_at;
use tools::inspect_current_broker_schema;
use tools::run_tar;
use verify::verify_archive_members;
use verify::verify_payload;
use verify::verify_public_pair;

pub const UPDATE_PLAN_SCHEMA_VERSION: u32 = 1;

pub const INSTALL_RECEIPT_SCHEMA_VERSION: u32 = 1;

pub const INSTALL_RECEIPT_FILENAME: &str = "install-receipt.json";

const DEFAULT_RELEASE_BASE_URL: &str = "https://github.com/schiste/Aethyme";

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

const MAX_RELEASE_INDEX_BYTES: u64 = 4 * 1024 * 1024;

const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;

const UPDATE_LOCK_FILENAME: &str = ".update.lock";

const UPDATE_LOCK_WAIT: Duration = Duration::from_secs(10);

const UPDATE_LOCK_POLL: Duration = Duration::from_millis(50);

const MAX_RUNTIME_VERSION_ENTRIES: usize = 128;

const MAX_RUNTIME_VERSION_CANDIDATES: usize = 16;

const MAX_INSTALL_RECEIPT_BYTES: u64 = 64 * 1024;

const MAX_RUNTIME_PAIR_VALIDATION: Duration = Duration::from_secs(12);

const MAX_RUNTIME_PAIR_HASH_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    Stable,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallationMethod {
    Homebrew,
    Installer,
    Cargo,
    ManualArchive,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallReceipt {
    pub schema_version: u32,
    pub method: String,
    pub install_dir: PathBuf,
    pub managed_root: PathBuf,
    pub router_path: PathBuf,
    pub engine_path: PathBuf,
    pub current_link: PathBuf,
    pub previous_link: PathBuf,
    pub versions_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallationProvenance {
    pub method: InstallationMethod,
    pub router_path: PathBuf,
    pub engine_path: Option<PathBuf>,
    pub managed_root: Option<PathBuf>,
    pub receipt_path: Option<PathBuf>,
    pub manager_command: Option<String>,
    pub explanation: String,
}

/// Exact immutable engine pair selected for one running router, with a shared
/// pin held until the daemon child takes ownership of a cloned descriptor.
#[derive(Debug)]
pub struct ManagedRuntimeLaunch {
    paths: RuntimeBundlePaths,
    pin: RuntimeBundlePin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateAction {
    UpToDate,
    ExecuteInstallerUpdate,
    RunHomebrewUpgrade,
    ReinstallFromCargo,
    AdoptInstaller,
    RefuseDowngrade,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateArchive {
    pub archive: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePlan {
    pub schema_version: u32,
    pub created_at_unix_ms: i64,
    pub channel: UpdateChannel,
    pub manifest_sha256: String,
    pub manifest_url: String,
    pub archive: UpdateArchive,
    pub current_version: String,
    pub target_version: String,
    pub source_sha: String,
    pub compatibility: ReleaseCompatibility,
    pub installation: InstallationProvenance,
    pub action: UpdateAction,
    pub recommended_command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateExecutionReport {
    pub manifest_sha256: String,
    pub installed_version: String,
    pub installed_target: String,
    pub router_path: PathBuf,
    pub engine_path: PathBuf,
    pub active_bundle: PathBuf,
    pub rollback_bundle: Option<PathBuf>,
    pub quick_test_passed: bool,
    pub repository_next_action: String,
    /// `verified`, `skipped_cosign_missing`, or `disabled`: what was proven
    /// about the release manifest's signature before anything was installed.
    #[serde(default)]
    pub signature_verification: String,
    /// What the update did to macOS GC sweep services bound to a runtime
    /// bundle it removed: each `aethyme.gc-sweep-service-refresh/v1`
    /// outcome. Empty (and omitted) when no service needed it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gc_service_refresh: Vec<serde_json::Value>,
}

/// How `update execute`/`apply` treat the release manifest's Sigstore
/// signature. Mirrors `install.sh`: verify whenever cosign is on PATH,
/// `--require-signature` fails without it, `--no-verify-signature` skips it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureMode {
    Auto,
    Require,
    Off,
}

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("invalid update channel {0:?}; expected stable or preview")]
    InvalidChannel(String),
    #[error("invalid installation receipt: {0}")]
    InvalidReceipt(String),
    #[error("read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("parse {path}: {source}")]
    ParseReceipt {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("parse release manifest: {0}")]
    ParseManifest(serde_json::Error),
    #[error("invalid release manifest: {0}")]
    InvalidManifest(String),
    #[error("release manifest channel is {actual}, not requested {requested}")]
    ChannelMismatch { requested: String, actual: String },
    #[error("release manifest has no artifact for {0}")]
    UnsupportedTarget(String),
    #[error("{0}")]
    IntelMacEnded(String),
    #[error("invalid current version {0:?}")]
    InvalidCurrentVersion(String),
    #[error("invalid target version {0:?}")]
    InvalidTargetVersion(String),
    #[error("unsupported platform {os} {arch}")]
    UnsupportedPlatform { os: String, arch: String },
}

struct PlanOptions {
    channel: UpdateChannel,
    json: bool,
    refresh: bool,
    /// An exact release to plan for (`X.Y.Z`), instead of the channel's latest.
    version: Option<String>,
    /// Only `update apply` accepts the signature flags.
    signature: Option<SignatureMode>,
}

/// The directory, inside a fresh temporary directory, where `update apply`
/// unpacks and verifies a release payload. The storage check recognises an
/// executable there and never acts from it.
pub(crate) const PAYLOAD_DIRECTORY: &str = "payload";

#[derive(Debug, Clone, PartialEq, Eq)]
struct SelectorLink {
    target: PathBuf,
    device: u64,
    inode: u64,
    ctime_seconds: i64,
    ctime_nanoseconds: i64,
}

#[derive(Debug)]
struct AtomicSymlinkError {
    message: String,
    published: Option<SelectorLink>,
}

#[cfg(test)]
mod tests {
    use crate::{
        RELEASE_TARGETS, REQUIRED_RELEASE_BINARIES, ReleaseInstaller, release_archive_filename,
    };

    use super::*;

    fn manifest(channel: &str, version: &str) -> Vec<u8> {
        let mut manifest = ReleaseManifest::new(
            version,
            "a".repeat(40),
            channel,
            RELEASE_TARGETS
                .iter()
                .map(|target| ReleaseArtifact {
                    archive: release_archive_filename(version, target),
                    binaries: REQUIRED_RELEASE_BINARIES
                        .iter()
                        .map(|binary| (*binary).to_string())
                        .collect(),
                    sha256: "b".repeat(64),
                    size_bytes: 123,
                    target: (*target).to_string(),
                })
                .collect(),
            ReleaseInstaller {
                filename: "install.sh".into(),
                sha256: "c".repeat(64),
                size_bytes: 10,
            },
        );
        // The tests run on Intel Macs too, which no release builds for since
        // 0.8.288; one that still carries their archive installs as before.
        if let Ok(host) = current_release_target()
            && manifest.artifact_for_target(host).is_none()
        {
            let mut artifact = manifest.artifacts[0].clone();
            artifact.archive = release_archive_filename(version, host);
            artifact.target = host.to_string();
            manifest.artifacts.push(artifact);
            manifest.supported_platforms.push(host.to_string());
        }
        serde_json::to_vec_pretty(&manifest).unwrap()
    }

    #[test]
    fn managed_installed_pair_follows_current_link_and_is_absent_outside_a_managed_install() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = fs::canonicalize(temp.path()).unwrap();
        let managed = install_dir.join(".aethyme-managed");
        let versions = managed.join("versions");
        let old = versions.join("v1");
        let new = versions.join("v2");
        for dir in [&old, &new] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("aethyme"), "").unwrap();
            fs::write(dir.join("aethyme-engine-cli"), "").unwrap();
        }
        let receipt = InstallReceipt {
            schema_version: INSTALL_RECEIPT_SCHEMA_VERSION,
            method: "aethyme-installer".into(),
            install_dir: install_dir.clone(),
            managed_root: managed.clone(),
            router_path: install_dir.join("aethyme"),
            engine_path: install_dir.join("aethyme-engine-cli"),
            current_link: managed.join("current"),
            previous_link: managed.join("previous"),
            versions_dir: versions.clone(),
        };
        fs::write(
            managed.join(INSTALL_RECEIPT_FILENAME),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        std::os::unix::fs::symlink(&new, managed.join("current")).unwrap();
        std::os::unix::fs::symlink(
            ".aethyme-managed/current/aethyme",
            install_dir.join("aethyme"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            ".aethyme-managed/current/aethyme-engine-cli",
            install_dir.join("aethyme-engine-cli"),
        )
        .unwrap();

        // A superseded version resolves to the installed one.
        assert_eq!(
            managed_installed_pair(&old.join("aethyme")),
            Some((new.join("aethyme"), new.join("aethyme-engine-cli")))
        );
        // The installed version itself has no successor.
        assert_eq!(managed_installed_pair(&new.join("aethyme")), None);
        // A binary outside any managed install never resolves.
        let other = tempfile::tempdir().unwrap();
        fs::write(other.path().join("aethyme"), "").unwrap();
        assert_eq!(managed_installed_pair(&other.path().join("aethyme")), None);
    }

    fn provenance(method: InstallationMethod) -> InstallationProvenance {
        InstallationProvenance {
            method,
            router_path: "/opt/aethyme".into(),
            engine_path: Some("/opt/aethyme-engine-cli".into()),
            managed_root: None,
            receipt_path: None,
            manager_command: (method == InstallationMethod::Homebrew)
                .then(|| "brew upgrade aethyme".into()),
            explanation: "fixture".into(),
        }
    }

    fn fake_payload(root: &Path, version: &str, quick_test_passes: bool) -> PathBuf {
        let payload = root.join(format!("payload-{version}"));
        fs::create_dir(&payload).unwrap();
        let quick_exit = if quick_test_passes { 0 } else { 1 };
        fs::write(
            payload.join("aethyme"),
            format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'aethyme {version}'; exit 0; fi\nif [ \"$1\" = broker ] && [ \"$2\" = quick-test ]; then exit {quick_exit}; fi\nexit 2\n"
            ),
        )
        .unwrap();
        fs::write(
            payload.join("aethyme-engine-cli"),
            format!("#!/bin/sh\necho 'aethyme-engine-cli {version}'\n"),
        )
        .unwrap();
        for binary in ["aethyme", "aethyme-engine-cli"] {
            fs::set_permissions(payload.join(binary), fs::Permissions::from_mode(0o755)).unwrap();
        }
        payload
    }

    fn manifest_file(root: &Path, version: &str) -> PathBuf {
        let path = root.join(format!("manifest-{version}.json"));
        fs::write(&path, manifest("stable", version)).unwrap();
        path
    }

    fn install_receipt(install_dir: &Path) -> InstallReceipt {
        let install_dir = fs::canonicalize(install_dir).unwrap();
        let managed_root = install_dir.join(".aethyme-managed");
        InstallReceipt {
            schema_version: INSTALL_RECEIPT_SCHEMA_VERSION,
            method: "aethyme-installer".into(),
            router_path: install_dir.join("aethyme"),
            engine_path: install_dir.join("aethyme-engine-cli"),
            current_link: managed_root.join("current"),
            previous_link: managed_root.join("previous"),
            versions_dir: managed_root.join("versions"),
            managed_root,
            install_dir,
        }
    }

    fn write_test_runtime_binary(path: &Path, program: &str, identity: &str) {
        let banner = format!("{program} {identity} build_date=test");
        let quoted = format!("'{}'", banner.replace('\'', "'\\''"));
        fs::write(path, format!("#!/bin/sh\nprintf '%s\\n' {quoted}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn create_test_runtime_bundle(
        receipt: &InstallReceipt,
        bundle_name: &str,
        identity: &str,
    ) -> PathBuf {
        let bundle = receipt.versions_dir.join(bundle_name);
        fs::create_dir(&bundle).unwrap();
        write_test_runtime_binary(&bundle.join("aethyme"), "aethyme", identity);
        write_test_runtime_binary(
            &bundle.join("aethyme-engine-cli"),
            "aethyme-engine-cli",
            identity,
        );
        bundle
    }

    fn create_test_install_receipt(install_dir: &Path) -> InstallReceipt {
        fs::create_dir_all(install_dir).unwrap();
        let receipt = install_receipt(install_dir);
        fs::create_dir_all(&receipt.versions_dir).unwrap();
        fs::write(
            receipt.managed_root.join(INSTALL_RECEIPT_FILENAME),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        receipt
    }

    #[cfg(unix)]
    fn link_test_public_runtime_pair(receipt: &InstallReceipt, bundle_name: &str) {
        use std::os::unix::fs::symlink;

        symlink(
            Path::new("versions").join(bundle_name),
            &receipt.current_link,
        )
        .unwrap();
        symlink(
            Path::new(".aethyme-managed/current/aethyme"),
            &receipt.router_path,
        )
        .unwrap();
        symlink(
            Path::new(".aethyme-managed/current/aethyme-engine-cli"),
            &receipt.engine_path,
        )
        .unwrap();
    }

    #[test]
    fn managed_receipt_lookup_starts_from_an_executable_parent_directory() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        let receipt = create_test_install_receipt(&install_dir);
        let bundle = receipt.versions_dir.join("v0.8.51-0123456789ab");
        fs::create_dir(&bundle).unwrap();
        let executable = bundle.join("aethyme");
        fs::write(&executable, b"runtime executable fixture").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        let resolved = fs::canonicalize(&executable).unwrap();

        let found = find_managed_install_receipt(&executable, &resolved)
            .unwrap()
            .unwrap();

        assert_eq!(found, receipt);
    }

    fn acquire_test_update_lock(receipt: &InstallReceipt) -> RuntimeUpdateLock {
        fs::create_dir_all(&receipt.managed_root).unwrap();
        acquire_installation_update_lock(receipt).unwrap()
    }

    #[test]
    fn runtime_pair_resolver_pins_the_unique_full_identity_match() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        let receipt = create_test_install_receipt(&install_dir);
        let identity = aethyme_engine::daemon::runtime_build_identity();
        let bundle_name = format!("v{}-0123456789ab", env!("CARGO_PKG_VERSION"));
        create_test_runtime_bundle(&receipt, &bundle_name, &identity);
        link_test_public_runtime_pair(&receipt, &bundle_name);
        let executable = install_dir.join("aethyme");

        let launch = pin_runtime_pair_for_build(&executable, &identity)
            .unwrap()
            .unwrap();

        assert_eq!(launch.paths().bundle_name(), bundle_name);
        assert_eq!(
            launch.paths().engine_path(),
            receipt
                .versions_dir
                .join(&bundle_name)
                .join("aethyme-engine-cli")
        );
        assert_eq!(launch.pin().bundle_name(), bundle_name);
        assert!(launch.paths().router_sha256().len() == 64);
    }

    #[test]
    fn runtime_pair_resolver_refuses_multiple_full_identity_matches() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        let receipt = create_test_install_receipt(&install_dir);
        let identity = aethyme_engine::daemon::runtime_build_identity();
        create_test_runtime_bundle(
            &receipt,
            &format!("v{}-111111111111", env!("CARGO_PKG_VERSION")),
            &identity,
        );
        create_test_runtime_bundle(
            &receipt,
            &format!("v{}-222222222222", env!("CARGO_PKG_VERSION")),
            &identity,
        );
        link_test_public_runtime_pair(
            &receipt,
            &format!("v{}-111111111111", env!("CARGO_PKG_VERSION")),
        );

        let error =
            pin_runtime_pair_for_build(&install_dir.join("aethyme"), &identity).unwrap_err();

        assert!(
            error.contains("multiple immutable runtime pairs"),
            "unexpected runtime-pair resolver error: {error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn runtime_pair_resolver_refuses_unmatched_public_managed_selector() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        let receipt = create_test_install_receipt(&install_dir);
        symlink(Path::new("versions/v0.0.0-pruned"), &receipt.current_link).unwrap();
        symlink(
            Path::new(".aethyme-managed/current/aethyme"),
            &receipt.router_path,
        )
        .unwrap();

        let error = pin_runtime_pair_for_build(
            &receipt.router_path,
            &aethyme_engine::daemon::runtime_build_identity(),
        )
        .unwrap_err();

        assert!(error.contains("no validated installer-managed"));
    }

    #[test]
    fn maps_self_update_supported_platforms() {
        assert_eq!(
            release_target_for("macos", "aarch64").unwrap(),
            "aarch64-apple-darwin"
        );
        assert_eq!(
            release_target_for("macos", "x86_64").unwrap(),
            "x86_64-apple-darwin"
        );
        assert_eq!(
            release_target_for("linux", "x86_64").unwrap(),
            "x86_64-unknown-linux-gnu"
        );
        assert_eq!(
            release_target_for("linux", "aarch64").unwrap(),
            "aarch64-unknown-linux-gnu"
        );
        assert_eq!(
            release_target_for_libc("linux", "x86_64", true).unwrap(),
            "x86_64-unknown-linux-musl"
        );
        assert!(release_target_for_libc("linux", "aarch64", true).is_err());
        assert!(release_target_for("linux", "riscv64").is_err());
        assert!(release_target_for("windows", "x86_64").is_err());
        // Windows has a release archive, but self-update remains unavailable
        // there until broker parity is implemented in the later Windows phase.
        for target in RELEASE_TARGETS
            .iter()
            .copied()
            .filter(|target| *target != "x86_64-pc-windows-msvc")
        {
            assert!(
                [false, true].iter().any(|musl| {
                    ["macos", "linux"].iter().any(|os| {
                        ["aarch64", "x86_64"].iter().any(|arch| {
                            release_target_for_libc(os, arch, *musl).ok() == Some(target)
                        })
                    })
                }),
                "{target} is published but unreachable from self-update"
            );
        }
    }

    #[test]
    fn plan_routes_updates_to_the_installation_authority() {
        let cases = [
            (
                InstallationMethod::Homebrew,
                UpdateAction::RunHomebrewUpgrade,
            ),
            (
                InstallationMethod::Installer,
                UpdateAction::ExecuteInstallerUpdate,
            ),
            (InstallationMethod::Cargo, UpdateAction::ReinstallFromCargo),
            (
                InstallationMethod::ManualArchive,
                UpdateAction::AdoptInstaller,
            ),
            (InstallationMethod::Unknown, UpdateAction::AdoptInstaller),
        ];
        for (method, expected) in cases {
            let plan = build_update_plan(
                &manifest("stable", "0.3.0"),
                UpdateChannel::Stable,
                provenance(method),
                "0.2.0",
                RELEASE_TARGETS[0],
                "https://github.com/schiste/Aethyme",
                "https://example.test/manifest.json",
                42,
            )
            .unwrap();
            assert_eq!(plan.action, expected);
            assert_eq!(plan.manifest_sha256.len(), 64);
            assert!(plan.archive.url.contains("/releases/download/v0.3.0/"));
        }
    }

    #[test]
    fn plan_reports_current_and_refuses_downgrades() {
        let current = build_update_plan(
            &manifest("stable", "0.2.0"),
            UpdateChannel::Stable,
            provenance(InstallationMethod::Installer),
            "0.2.0",
            RELEASE_TARGETS[0],
            "https://example.test",
            "https://example.test/manifest.json",
            1,
        )
        .unwrap();
        assert_eq!(current.action, UpdateAction::UpToDate);

        let downgrade = build_update_plan(
            &manifest("stable", "0.1.0"),
            UpdateChannel::Stable,
            provenance(InstallationMethod::Installer),
            "0.2.0",
            RELEASE_TARGETS[0],
            "https://example.test",
            "https://example.test/manifest.json",
            1,
        )
        .unwrap();
        assert_eq!(downgrade.action, UpdateAction::RefuseDowngrade);
    }

    #[test]
    fn host_resource_preflight_reports_unsupported_schema() {
        let mut inspected = false;
        let error = preflight_up_to_date_host_resources(UpdateAction::UpToDate, || {
            inspected = true;
            Err(crate::HostResourceError::InvalidRequest(
                "unsupported host schema 2".into(),
            ))
        })
        .unwrap_err();

        assert!(inspected);
        assert!(error.contains("cannot report this binary as up to date"));
        assert!(error.contains("unsupported host schema 2"));
        assert!(error.contains("aethyme update plan --channel preview"));
        assert!(error.contains("no migration was attempted"));
    }

    #[test]
    fn host_resource_preflight_refuses_future_schema_without_writing() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("host-resources.db");
        drop(crate::HostResourceCoordinator::open(&database).unwrap());
        rusqlite::Connection::open(&database)
            .unwrap()
            .execute("UPDATE meta SET value=3 WHERE key='schema_version'", [])
            .unwrap();

        let read_schema = || {
            rusqlite::Connection::open_with_flags(
                &database,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap()
            .query_row(
                "SELECT value FROM meta WHERE key='schema_version'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
        };
        let before_hash = sha256_bytes(&fs::read(&database).unwrap());
        let before = read_schema();
        let error = preflight_up_to_date_host_resources(UpdateAction::UpToDate, || {
            crate::HostResourceCoordinator::open_read_only(&database).map(drop)
        })
        .unwrap_err();
        let after = read_schema();
        let after_hash = sha256_bytes(&fs::read(&database).unwrap());

        assert!(error.contains("unsupported host schema 3"));
        assert!(error.contains("no migration was attempted"));
        assert_eq!(before, after);
        assert_eq!(after, 3);
        assert_eq!(before_hash, after_hash);
    }

    #[test]
    fn host_resource_preflight_does_not_create_missing_database() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("missing-host-resources.db");

        let result = preflight_up_to_date_host_resources(UpdateAction::UpToDate, || {
            crate::HostResourceCoordinator::open_read_only(&database).map(drop)
        });

        assert!(result.is_ok());
        assert!(!database.exists());
    }

    #[test]
    fn host_resource_preflight_opens_compatible_state_read_only() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("host-resources.db");
        drop(crate::HostResourceCoordinator::open(&database).unwrap());

        let read_schema = || {
            rusqlite::Connection::open_with_flags(
                &database,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap()
            .query_row(
                "SELECT value FROM meta WHERE key='schema_version'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
        };
        let before = read_schema();
        let result = preflight_up_to_date_host_resources(UpdateAction::UpToDate, || {
            crate::HostResourceCoordinator::open_read_only(&database).map(drop)
        });
        let after = read_schema();

        assert!(result.is_ok());
        assert_eq!(before, 2);
        assert_eq!(before, after);
    }

    #[test]
    fn host_resource_preflight_accepts_missing_state_directory() {
        let result = preflight_up_to_date_host_resources(UpdateAction::UpToDate, || {
            Err(crate::HostResourceError::StateDirectoryUnavailable)
        });

        assert!(result.is_ok());
    }

    #[test]
    fn host_resource_preflight_does_not_block_update_available() {
        let mut inspected = false;
        let result =
            preflight_up_to_date_host_resources(UpdateAction::ExecuteInstallerUpdate, || {
                inspected = true;
                Err(crate::HostResourceError::InvalidRequest(
                    "unsupported host schema 2".into(),
                ))
            });

        assert!(result.is_ok());
        assert!(!inspected);
    }

    #[test]
    fn plan_rejects_channel_and_target_mismatch() {
        let bytes = manifest("preview", "0.3.0");
        assert!(matches!(
            build_update_plan(
                &bytes,
                UpdateChannel::Stable,
                provenance(InstallationMethod::Installer),
                "0.2.0",
                RELEASE_TARGETS[0],
                "https://example.test",
                "https://example.test/manifest.json",
                1,
            ),
            Err(UpdateError::ChannelMismatch { .. })
        ));
        assert!(matches!(
            build_update_plan(
                &manifest("stable", "0.3.0"),
                UpdateChannel::Stable,
                provenance(InstallationMethod::Installer),
                "0.2.0",
                "unsupported-target",
                "https://example.test",
                "https://example.test/manifest.json",
                1,
            ),
            Err(UpdateError::UnsupportedTarget(_))
        ));
    }

    #[test]
    fn preview_discovery_selects_the_first_published_prerelease_manifest() {
        let index = serde_json::json!([
            {
                "draft": true,
                "prerelease": true,
                "assets": [{
                    "name": "release-manifest.json",
                    "browser_download_url": "https://github.com/schiste/Aethyme/releases/download/v9.9.9-draft/release-manifest.json"
                }]
            },
            {
                "draft": false,
                "prerelease": true,
                "assets": [
                    {
                        "name": "notes.txt",
                        "browser_download_url": "https://github.com/schiste/Aethyme/releases/download/v0.3.0-preview.1/notes.txt"
                    },
                    {
                        "name": "release-manifest.json",
                        "browser_download_url": "https://github.com/schiste/Aethyme/releases/download/v0.3.0-preview.1/release-manifest.json"
                    }
                ]
            },
            {
                "draft": false,
                "prerelease": true,
                "assets": [{
                    "name": "release-manifest.json",
                    "browser_download_url": "https://github.com/schiste/Aethyme/releases/download/v0.2.0-preview.1/release-manifest.json"
                }]
            }
        ]);

        assert_eq!(
            preview_manifest_url_from_index(&serde_json::to_vec(&index).unwrap()).unwrap(),
            "https://github.com/schiste/Aethyme/releases/download/v0.3.0-preview.1/release-manifest.json"
        );
    }

    #[test]
    fn preview_discovery_rejects_an_unexpected_asset_origin() {
        let index = serde_json::json!([{
            "draft": false,
            "prerelease": true,
            "assets": [{
                "name": "release-manifest.json",
                "browser_download_url": "https://example.test/release-manifest.json"
            }]
        }]);

        assert!(
            preview_manifest_url_from_index(&serde_json::to_vec(&index).unwrap())
                .unwrap_err()
                .contains("unexpected origin")
        );
    }

    #[test]
    fn detects_installer_homebrew_and_manual_layouts() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        let root = install_dir.join(".aethyme-managed");
        let version_dir = root.join("versions/v0.2.0-test");
        fs::create_dir_all(&version_dir).unwrap();
        let router = version_dir.join("aethyme");
        let engine = version_dir.join("aethyme-engine-cli");
        fs::write(&router, b"router").unwrap();
        fs::write(&engine, b"engine").unwrap();
        std::os::unix::fs::symlink("versions/v0.2.0-test", root.join("current")).unwrap();
        std::os::unix::fs::symlink(
            ".aethyme-managed/current/aethyme",
            install_dir.join("aethyme"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            ".aethyme-managed/current/aethyme-engine-cli",
            install_dir.join("aethyme-engine-cli"),
        )
        .unwrap();
        let receipt = InstallReceipt {
            schema_version: INSTALL_RECEIPT_SCHEMA_VERSION,
            method: "aethyme-installer".into(),
            install_dir: install_dir.clone(),
            managed_root: root.clone(),
            router_path: install_dir.join("aethyme"),
            engine_path: install_dir.join("aethyme-engine-cli"),
            current_link: root.join("current"),
            previous_link: root.join("previous"),
            versions_dir: root.join("versions"),
        };
        fs::write(
            root.join(INSTALL_RECEIPT_FILENAME),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        assert_eq!(
            detect_installation(&router).method,
            InstallationMethod::Installer
        );

        let cellar = temp.path().join("Cellar/aethyme/0.2.0/bin");
        fs::create_dir_all(&cellar).unwrap();
        let router = cellar.join("aethyme");
        fs::write(&router, b"router").unwrap();
        fs::write(cellar.join("aethyme-engine-cli"), b"engine").unwrap();
        assert_eq!(
            detect_installation(&router).method,
            InstallationMethod::Homebrew
        );

        let manual = temp.path().join("manual");
        fs::create_dir(&manual).unwrap();
        let router = manual.join("aethyme");
        fs::write(&router, b"router").unwrap();
        fs::write(manual.join("aethyme-engine-cli"), b"engine").unwrap();
        assert_eq!(
            detect_installation(&router).method,
            InstallationMethod::ManualArchive
        );
    }

    #[test]
    fn bootstrap_switches_the_pair_once_and_retains_one_rollback_bundle() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        let target = current_release_target().unwrap();

        let first = bootstrap_install(
            &fake_payload(temp.path(), "0.2.0", true),
            &install_dir,
            &manifest_file(temp.path(), "0.2.0"),
            target,
        )
        .unwrap();
        assert!(first.rollback_bundle.is_none());
        assert_eq!(
            fs::canonicalize(&first.router_path).unwrap().parent(),
            fs::canonicalize(&first.engine_path).unwrap().parent()
        );
        let root = install_dir.join(".aethyme-managed");
        fs::create_dir(root.join("versions/orphan")).unwrap();

        let second = bootstrap_install(
            &fake_payload(temp.path(), "0.3.0", true),
            &install_dir,
            &manifest_file(temp.path(), "0.3.0"),
            target,
        )
        .unwrap();
        assert!(
            second.rollback_bundle.as_ref().unwrap().ends_with(
                fs::read_link(root.join("previous"))
                    .unwrap()
                    .file_name()
                    .unwrap()
            )
        );
        assert!(!root.join("versions/orphan").exists());

        let third = bootstrap_install(
            &fake_payload(temp.path(), "0.4.0", true),
            &install_dir,
            &manifest_file(temp.path(), "0.4.0"),
            target,
        )
        .unwrap();
        let versions = fs::read_dir(root.join("versions"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(versions.len(), 2, "current plus exactly one rollback");
        assert!(
            third.active_bundle.ends_with(
                fs::read_link(root.join("current"))
                    .unwrap()
                    .file_name()
                    .unwrap()
            )
        );
        assert!(third.rollback_bundle.is_some());
    }

    #[test]
    fn cleanup_keeps_active_pinned_bundle_then_prunes_it_after_release() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        let receipt = create_test_install_receipt(&install_dir);
        let current = "v0.8.51-current";
        let previous = "v0.8.50-previous";
        let active = "v0.8.49-daemon-active";
        let orphan = "v0.8.48-orphan";
        for bundle in [current, previous, active, orphan] {
            fs::create_dir(receipt.versions_dir.join(bundle)).unwrap();
        }
        symlink(Path::new("versions").join(current), &receipt.current_link).unwrap();
        symlink(Path::new("versions").join(previous), &receipt.previous_link).unwrap();

        let update_shared = RuntimeUpdateLock::try_shared(&receipt.managed_root)
            .unwrap()
            .unwrap();
        let pin = RuntimeBundlePin::acquire_shared(&receipt.managed_root, active).unwrap();
        drop(update_shared);

        let updater = acquire_test_update_lock(&receipt);
        cleanup_old_bundles(&receipt).unwrap();
        assert!(receipt.versions_dir.join(current).is_dir());
        assert!(receipt.versions_dir.join(previous).is_dir());
        assert!(receipt.versions_dir.join(active).is_dir());
        assert!(!receipt.versions_dir.join(orphan).exists());
        drop(updater);

        drop(pin);
        let updater = acquire_test_update_lock(&receipt);
        cleanup_old_bundles(&receipt).unwrap();
        assert!(!receipt.versions_dir.join(active).exists());
        assert!(
            !receipt
                .managed_root
                .join("runtime-pins")
                .join(format!("{active}.lock"))
                .exists()
        );
        drop(updater);
    }

    #[test]
    fn cleanup_keeps_a_bundle_a_gc_service_may_still_run() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let receipt = create_test_install_receipt(&temp.path().join("bin"));
        let (current, previous, service, orphan) = (
            "v0.8.53-current",
            "v0.8.52-previous",
            "v0.8.51-service",
            "v0.8.50-orphan",
        );
        for bundle in [current, previous, service, orphan] {
            fs::create_dir(receipt.versions_dir.join(bundle)).unwrap();
        }
        symlink(Path::new("versions").join(current), &receipt.current_link).unwrap();
        symlink(Path::new("versions").join(previous), &receipt.previous_link).unwrap();
        assert_eq!(
            selected_bundle_names(&receipt),
            vec![std::ffi::OsString::from(current), previous.into()]
        );
        let updater = acquire_test_update_lock(&receipt);
        cleanup_old_bundles_keeping(&receipt, &[service.into()]).unwrap();
        assert!(receipt.versions_dir.join(service).is_dir());
        assert!(!receipt.versions_dir.join(orphan).exists());
        // The next update without that protection reclaims it.
        cleanup_old_bundles(&receipt).unwrap();
        assert!(!receipt.versions_dir.join(service).exists());
        drop(updater);
    }

    #[test]
    fn update_report_omits_an_empty_gc_service_refresh() {
        let mut report = UpdateExecutionReport {
            manifest_sha256: "0".repeat(64),
            installed_version: "0.8.53".into(),
            installed_target: "target".into(),
            router_path: "/install/aethyme".into(),
            engine_path: "/install/aethyme-engine-cli".into(),
            active_bundle: "/install/.aethyme-managed/versions/v0.8.53".into(),
            rollback_bundle: None,
            quick_test_passed: true,
            repository_next_action: String::new(),
            signature_verification: "verified".into(),
            gc_service_refresh: Vec::new(),
        };
        let value = serde_json::to_value(&report).unwrap();
        assert!(value.get("gc_service_refresh").is_none());
        let decoded: UpdateExecutionReport = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, report);
        report
            .gc_service_refresh
            .push(serde_json::json!({"outcome": "refreshed_and_reloaded"}));
        let value = serde_json::to_value(&report).unwrap();
        assert_eq!(
            value["gc_service_refresh"][0]["outcome"],
            "refreshed_and_reloaded"
        );
    }

    #[test]
    fn bootstrap_reclaims_staging_but_preserves_unknown_directory_names() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = fs::canonicalize(temp.path()).unwrap();
        let install_dir = fixture.join("bin");
        let target = current_release_target().unwrap();
        bootstrap_install(
            &fake_payload(&fixture, "0.2.0", true),
            &install_dir,
            &manifest_file(&fixture, "0.2.0"),
            target,
        )
        .unwrap();
        let versions = install_dir.join(".aethyme-managed/versions");
        let staging = versions.join(".staging-old");
        let unknown = versions.join("unknown directory");
        for path in [&staging, &unknown] {
            fs::create_dir(path).unwrap();
            fs::write(path.join("retained-content"), b"content").unwrap();
        }
        #[cfg(target_os = "linux")]
        let non_utf8 = {
            use std::os::unix::ffi::OsStringExt;

            let path = versions.join(std::ffi::OsString::from_vec(vec![0xff]));
            fs::create_dir(&path).unwrap();
            fs::write(path.join("retained-content"), b"content").unwrap();
            path
        };
        let update = bootstrap_install(
            &fake_payload(&fixture, "0.3.0", true),
            &install_dir,
            &manifest_file(&fixture, "0.3.0"),
            target,
        )
        .unwrap();
        assert!(update.active_bundle.is_dir());
        assert!(!staging.exists());
        assert_eq!(
            fs::read(unknown.join("retained-content")).unwrap(),
            b"content"
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            fs::read(non_utf8.join("retained-content")).unwrap(),
            b"content"
        );
    }

    #[test]
    fn failed_staged_quick_test_never_moves_the_active_pair() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        let target = current_release_target().unwrap();
        bootstrap_install(
            &fake_payload(temp.path(), "0.2.0", true),
            &install_dir,
            &manifest_file(temp.path(), "0.2.0"),
            target,
        )
        .unwrap();
        let current = install_dir.join(".aethyme-managed/current");
        let before = fs::read_link(&current).unwrap();

        let error = bootstrap_install(
            &fake_payload(temp.path(), "0.3.0", false),
            &install_dir,
            &manifest_file(temp.path(), "0.3.0"),
            target,
        )
        .unwrap_err();

        assert!(error.contains("quick-test failed"));
        assert_eq!(fs::read_link(current).unwrap(), before);
    }

    #[test]
    fn post_switch_completion_failure_restores_previous_selector() {
        for fallback in [None, Some("0.1.0")] {
            let temp = tempfile::tempdir().unwrap();
            let install_dir = temp.path().join("bin");
            let target = current_release_target().unwrap();
            if let Some(version) = fallback {
                bootstrap_install(
                    &fake_payload(temp.path(), version, true),
                    &install_dir,
                    &manifest_file(temp.path(), version),
                    target,
                )
                .unwrap();
            }
            bootstrap_install(
                &fake_payload(temp.path(), "0.2.0", true),
                &install_dir,
                &manifest_file(temp.path(), "0.2.0"),
                target,
            )
            .unwrap();

            let receipt = install_receipt(&install_dir);
            let prior = read_selector_link(&receipt.previous_link).unwrap();
            let previous = read_selector_link(&receipt.current_link).unwrap().unwrap();
            let manifest_bytes = manifest("stable", "0.3.0");
            let update_lock = acquire_test_update_lock(&receipt);
            let error = activate_payload_with_completion(
                &fake_payload(temp.path(), "0.3.0", true),
                &receipt,
                "0.3.0",
                &sha256_bytes(&manifest_bytes),
                &update_lock,
                || {
                    assert!(
                        try_acquire_installation_update_lock(&receipt)
                            .unwrap()
                            .is_none(),
                        "a second updater must remain excluded through completion"
                    );
                    Err("injected receipt persistence failure".into())
                },
            )
            .unwrap_err();

            assert!(error.contains("injected receipt persistence failure"));
            assert!(error.contains("restored previous selector"));
            let restored = read_selector_link(&receipt.current_link).unwrap().unwrap();
            assert_eq!(restored.target, previous.target);
            assert_eq!(
                read_selector_link(&receipt.previous_link)
                    .unwrap()
                    .map(|link| link.target),
                prior.map(|link| link.target)
            );
            verify_public_pair(&receipt, "0.2.0").unwrap();
            if let Some(version) = fallback {
                verify_payload(&receipt.previous_link, version).unwrap();
            }
        }
    }

    #[test]
    fn failed_first_activation_keeps_the_only_selector_active_and_reports_it() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        fs::create_dir(&install_dir).unwrap();
        let receipt = install_receipt(&install_dir);
        let manifest_bytes = manifest("stable", "0.2.0");
        let update_lock = acquire_test_update_lock(&receipt);

        let error = activate_payload_with_completion(
            &fake_payload(temp.path(), "0.2.0", true),
            &receipt,
            "0.2.0",
            &sha256_bytes(&manifest_bytes),
            &update_lock,
            || Err("injected receipt persistence failure".into()),
        )
        .unwrap_err();

        assert!(error.contains("no previous selector existed"));
        let current = read_selector_link(&receipt.current_link).unwrap().unwrap();
        assert!(current.target.to_string_lossy().contains("v0.2.0-"));
    }

    #[test]
    fn post_rename_sync_failure_restores_selector_that_is_still_ours() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        let target = current_release_target().unwrap();
        bootstrap_install(
            &fake_payload(temp.path(), "0.2.0", true),
            &install_dir,
            &manifest_file(temp.path(), "0.2.0"),
            target,
        )
        .unwrap();

        let receipt = install_receipt(&install_dir);
        let previous = read_selector_link(&receipt.current_link).unwrap().unwrap();
        let update_lock = acquire_test_update_lock(&receipt);
        let error = publish_current_selector(
            &receipt,
            &update_lock,
            Path::new("versions/v0.3.0-test"),
            Some(&previous),
            || {
                atomic_symlink_with_sync(
                    Path::new("versions/v0.3.0-test"),
                    &receipt.current_link,
                    |_| {
                        assert!(
                            try_acquire_installation_update_lock(&receipt)
                                .unwrap()
                                .is_none(),
                            "a second updater must remain excluded at selector publication"
                        );
                        Err("injected directory sync failure".into())
                    },
                )
            },
        )
        .unwrap_err();

        assert!(error.contains("injected directory sync failure"));
        assert!(error.contains("restored previous selector"));
        let restored = read_selector_link(&receipt.current_link).unwrap().unwrap();
        assert_eq!(restored.target, previous.target);
    }

    #[test]
    fn post_rename_failure_does_not_rollback_a_concurrent_selector() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        let target = current_release_target().unwrap();
        bootstrap_install(
            &fake_payload(temp.path(), "0.2.0", true),
            &install_dir,
            &manifest_file(temp.path(), "0.2.0"),
            target,
        )
        .unwrap();

        let receipt = install_receipt(&install_dir);
        let previous = read_selector_link(&receipt.current_link).unwrap().unwrap();
        let update_lock = acquire_test_update_lock(&receipt);
        let concurrent_target = Path::new("versions/v0.4.0-concurrent");
        let error = publish_current_selector(
            &receipt,
            &update_lock,
            Path::new("versions/v0.3.0-test"),
            Some(&previous),
            || {
                atomic_symlink_with_sync(
                    Path::new("versions/v0.3.0-test"),
                    &receipt.current_link,
                    |_| {
                        assert!(
                            try_acquire_installation_update_lock(&receipt)
                                .unwrap()
                                .is_none(),
                            "a second updater must remain excluded while rollback is pending"
                        );
                        let concurrent_temp = receipt.managed_root.join(format!(
                            ".current.concurrent-{}-{}",
                            std::process::id(),
                            now_unix_ms()
                        ));
                        std::os::unix::fs::symlink(concurrent_target, &concurrent_temp)
                            .map_err(|error| error.to_string())?;
                        fs::rename(&concurrent_temp, &receipt.current_link)
                            .map_err(|error| error.to_string())?;
                        Err("injected directory sync failure".into())
                    },
                )
            },
        )
        .unwrap_err();

        assert!(error.contains("rollback skipped because another writer replaced"));
        let current = read_selector_link(&receipt.current_link).unwrap().unwrap();
        assert_eq!(current.target.as_path(), concurrent_target);
    }

    #[test]
    fn activation_refuses_to_replace_a_selector_changed_since_preflight() {
        let temp = tempfile::tempdir().unwrap();
        let install_dir = temp.path().join("bin");
        let target = current_release_target().unwrap();
        bootstrap_install(
            &fake_payload(temp.path(), "0.2.0", true),
            &install_dir,
            &manifest_file(temp.path(), "0.2.0"),
            target,
        )
        .unwrap();

        let receipt = install_receipt(&install_dir);
        let preflight_selector = read_selector_link(&receipt.current_link).unwrap().unwrap();
        let update_lock = acquire_test_update_lock(&receipt);
        let concurrent_target = Path::new("versions/v0.4.0-concurrent");
        let concurrent_temp = receipt.managed_root.join(format!(
            ".current.concurrent-{}-{}",
            std::process::id(),
            now_unix_ms()
        ));
        std::os::unix::fs::symlink(concurrent_target, &concurrent_temp).unwrap();
        fs::rename(&concurrent_temp, &receipt.current_link).unwrap();

        let error = publish_current_selector(
            &receipt,
            &update_lock,
            Path::new("versions/v0.3.0-test"),
            Some(&preflight_selector),
            || panic!("stale activation must not publish"),
        )
        .unwrap_err();

        assert!(error.contains("changed before activation"));
        let current = read_selector_link(&receipt.current_link).unwrap().unwrap();
        assert_eq!(current.target.as_path(), concurrent_target);
    }

    fn schema_database(rows: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("broker.db");
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch(&format!(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);\n{rows}"
            ))
            .unwrap();
        (temp, database)
    }

    #[test]
    fn newer_but_compatible_broker_schema_is_accepted() {
        let manifest = parse_valid_manifest(&manifest("stable", "0.3.0")).unwrap();
        let current = manifest.compatibility.broker_storage.current_schema;
        let (_temp, database) = schema_database(&format!(
            "INSERT INTO meta VALUES ('schema_version', '{}'), ('min_compatible_schema', '{current}');",
            current + 2
        ));

        inspect_broker_schema_at(&database, &manifest.compatibility).unwrap();
    }

    #[test]
    fn newer_broker_schema_needing_a_newer_binary_is_refused() {
        let manifest = parse_valid_manifest(&manifest("stable", "0.3.0")).unwrap();
        let current = manifest.compatibility.broker_storage.current_schema;
        let (_temp, database) = schema_database(&format!(
            "INSERT INTO meta VALUES ('schema_version', '{}'), ('min_compatible_schema', '{}');",
            current + 2,
            current + 1
        ));

        let error = inspect_broker_schema_at(&database, &manifest.compatibility).unwrap_err();

        assert!(error.contains("min_compatible_schema is missing or above"));
    }

    #[test]
    fn newer_broker_schema_without_a_marker_is_refused() {
        let manifest = parse_valid_manifest(&manifest("stable", "0.3.0")).unwrap();
        let current = manifest.compatibility.broker_storage.current_schema;
        let (_temp, database) = schema_database(&format!(
            "INSERT INTO meta VALUES ('schema_version', '{}');",
            current + 1
        ));

        let error = inspect_broker_schema_at(&database, &manifest.compatibility).unwrap_err();

        assert!(error.contains("is incompatible with target range"));
    }

    #[test]
    fn incompatible_broker_schema_is_refused_without_migration() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("broker.db");
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);\n\
                 INSERT INTO meta (key, value) VALUES ('schema_version', '99');",
            )
            .unwrap();
        drop(connection);
        let manifest = parse_valid_manifest(&manifest("stable", "0.3.0")).unwrap();

        let error = inspect_broker_schema_at(&database, &manifest.compatibility).unwrap_err();

        assert!(error.contains("schema 99 is incompatible"));
    }
}
