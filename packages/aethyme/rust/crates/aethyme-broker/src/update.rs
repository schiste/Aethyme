//! Explicit installation provenance and update planning.
//!
//! The planner is pure once manifest bytes and detected installation state are
//! supplied. Network access and plan persistence live at the CLI boundary.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::update_cache::{self, ManifestFetch};
use crate::{ReleaseArtifact, ReleaseCompatibility, ReleaseManifest};
use aethyme_engine::daemon::{
    RuntimeBundlePaths, RuntimeBundlePin, RuntimeBundlePinAttempt, RuntimeUpdateLock,
    RuntimeValidationBudget, validate_runtime_bundle_pair,
};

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

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Preview => "preview",
        }
    }
}

impl std::str::FromStr for UpdateChannel {
    type Err = UpdateError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "stable" => Ok(Self::Stable),
            "preview" => Ok(Self::Preview),
            _ => Err(UpdateError::InvalidChannel(value.to_string())),
        }
    }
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

impl InstallReceipt {
    pub fn validate(&self) -> Result<(), UpdateError> {
        if self.schema_version != INSTALL_RECEIPT_SCHEMA_VERSION {
            return Err(UpdateError::InvalidReceipt(format!(
                "unsupported schema {}",
                self.schema_version
            )));
        }
        if self.method != "aethyme-installer" {
            return Err(UpdateError::InvalidReceipt("unknown install method".into()));
        }
        for path in [
            &self.install_dir,
            &self.managed_root,
            &self.router_path,
            &self.engine_path,
            &self.current_link,
            &self.previous_link,
            &self.versions_dir,
        ] {
            if !path.is_absolute() {
                return Err(UpdateError::InvalidReceipt(format!(
                    "{} is not absolute",
                    path.display()
                )));
            }
        }
        if self.current_link != self.managed_root.join("current")
            || self.previous_link != self.managed_root.join("previous")
            || self.versions_dir != self.managed_root.join("versions")
            || self.managed_root != self.install_dir.join(".aethyme-managed")
            || self.router_path != self.install_dir.join("aethyme")
            || self.engine_path != self.install_dir.join("aethyme-engine-cli")
        {
            return Err(UpdateError::InvalidReceipt(
                "managed paths do not share the declared installation root".into(),
            ));
        }
        Ok(())
    }
}

/// Serialize updater instances that use this version of the installer-managed
/// update path. Keep this lock file in the persistent managed root (not under
/// `versions`, whose contents are pruned after activation) and never unlink it.
fn acquire_installation_update_lock(receipt: &InstallReceipt) -> Result<RuntimeUpdateLock, String> {
    let deadline = Instant::now() + UPDATE_LOCK_WAIT;
    loop {
        if let Some(lock) = try_acquire_installation_update_lock(receipt)? {
            return Ok(lock);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "another update holds {}; retry after it finishes",
                receipt.managed_root.join(UPDATE_LOCK_FILENAME).display()
            ));
        }
        thread::sleep(UPDATE_LOCK_POLL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

fn try_acquire_installation_update_lock(
    receipt: &InstallReceipt,
) -> Result<Option<RuntimeUpdateLock>, String> {
    receipt.validate().map_err(|error| error.to_string())?;
    RuntimeUpdateLock::try_exclusive(&receipt.managed_root).map_err(|error| {
        format!(
            "acquire update lock {}: {error}",
            receipt.managed_root.join(UPDATE_LOCK_FILENAME).display()
        )
    })
}

fn acquire_shared_runtime_update_lock(managed_root: &Path) -> Result<RuntimeUpdateLock, String> {
    let deadline = Instant::now() + UPDATE_LOCK_WAIT;
    loop {
        if let Some(lock) = RuntimeUpdateLock::try_shared(managed_root)
            .map_err(|error| format!("acquire shared runtime update lock: {error}"))?
        {
            return Ok(lock);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "an installer update still holds {}; retry after it finishes",
                managed_root.join(UPDATE_LOCK_FILENAME).display()
            ));
        }
        thread::sleep(UPDATE_LOCK_POLL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

fn validate_runtime_identity(identity: &str) -> Result<(), String> {
    if identity.is_empty()
        || identity.len() > 512
        || identity.bytes().any(|byte| byte.is_ascii_control())
        || identity.lines().count() != 1
    {
        return Err("router build identity is invalid or unbounded".into());
    }
    Ok(())
}

fn find_managed_install_receipt(
    original_executable: &Path,
    resolved_executable: &Path,
) -> Result<Option<InstallReceipt>, String> {
    use std::os::unix::fs::MetadataExt;

    let mut searched = Vec::new();
    for base in [original_executable, resolved_executable] {
        let Some(base_directory) = base.parent() else {
            continue;
        };
        for ancestor in base_directory.ancestors().take(8) {
            if searched
                .iter()
                .any(|path: &PathBuf| path.as_path() == ancestor)
            {
                continue;
            }
            searched.push(ancestor.to_path_buf());
            let canonical_ancestor = match fs::canonicalize(ancestor) {
                Ok(path) => path,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    continue;
                }
                Err(error) => {
                    return Err(format!(
                        "resolve executable parent directory {}: {error}",
                        ancestor.display()
                    ));
                }
            };
            if !fs::metadata(&canonical_ancestor)
                .map_err(|error| {
                    format!(
                        "inspect executable parent directory {}: {error}",
                        canonical_ancestor.display()
                    )
                })?
                .is_dir()
            {
                continue;
            }
            let receipt_paths = [
                canonical_ancestor.join(INSTALL_RECEIPT_FILENAME),
                canonical_ancestor
                    .join(".aethyme-managed")
                    .join(INSTALL_RECEIPT_FILENAME),
            ];
            for path in receipt_paths {
                let named = match fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => {
                        return Err(format!(
                            "inspect installation receipt {}: {error}",
                            path.display()
                        ));
                    }
                };
                // SAFETY: `geteuid` has no preconditions and only reads this process's effective UID.
                let uid = unsafe { libc::geteuid() };
                if !named.is_file()
                    || named.uid() != uid
                    || named.nlink() != 1
                    || named.mode() & 0o022 != 0
                    || named.len() > MAX_INSTALL_RECEIPT_BYTES
                    || fs::canonicalize(&path).ok().as_deref() != Some(path.as_path())
                {
                    return Err(format!(
                        "installation receipt {} is not a protected bounded file",
                        path.display()
                    ));
                }
                let mut options = OpenOptions::new();
                options
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
                let file = options.open(&path).map_err(|error| {
                    format!("open installation receipt {}: {error}", path.display())
                })?;
                let opened = file.metadata().map_err(|error| {
                    format!("inspect installation receipt {}: {error}", path.display())
                })?;
                if named.dev() != opened.dev() || named.ino() != opened.ino() || opened.nlink() != 1
                {
                    return Err("installation receipt changed while it was opened".into());
                }
                let mut bytes = Vec::new();
                file.take(MAX_INSTALL_RECEIPT_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|error| {
                        format!("read installation receipt {}: {error}", path.display())
                    })?;
                if bytes.len() as u64 > MAX_INSTALL_RECEIPT_BYTES {
                    return Err("installation receipt exceeds its byte limit".into());
                }
                let after = fs::symlink_metadata(&path).map_err(|error| {
                    format!("recheck installation receipt {}: {error}", path.display())
                })?;
                if after.dev() != named.dev()
                    || after.ino() != named.ino()
                    || after.len() != named.len()
                    || after.mtime() != named.mtime()
                    || after.mtime_nsec() != named.mtime_nsec()
                    || after.ctime() != named.ctime()
                    || after.ctime_nsec() != named.ctime_nsec()
                {
                    return Err("installation receipt changed while it was read".into());
                }
                let receipt: InstallReceipt = serde_json::from_slice(&bytes).map_err(|error| {
                    format!("parse installation receipt {}: {error}", path.display())
                })?;
                receipt.validate().map_err(|error| error.to_string())?;
                if path != receipt.managed_root.join(INSTALL_RECEIPT_FILENAME)
                    || fs::canonicalize(&receipt.install_dir).ok().as_deref()
                        != Some(receipt.install_dir.as_path())
                    || fs::canonicalize(&receipt.managed_root).ok().as_deref()
                        != Some(receipt.managed_root.as_path())
                {
                    return Err(
                        "installation receipt is not rooted at its declared install directory"
                            .into(),
                    );
                }
                return Ok(Some(receipt));
            }
        }
    }

    let managed_marker = std::ffi::OsStr::new(".aethyme-managed");
    let mentions_managed_root =
        [original_executable, resolved_executable]
            .into_iter()
            .any(|path| {
                path.components()
                    .any(|component| component.as_os_str() == managed_marker)
                    || path.parent().is_some_and(|parent| {
                        fs::symlink_metadata(parent.join(".aethyme-managed")).is_ok()
                    })
            });
    if mentions_managed_root {
        return Err(
            "executable is inside a managed runtime but its installation receipt is missing".into(),
        );
    }
    Ok(None)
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

impl ManagedRuntimeLaunch {
    pub fn paths(&self) -> &RuntimeBundlePaths {
        &self.paths
    }

    pub fn pin(&self) -> &RuntimeBundlePin {
        &self.pin
    }
}

/// Resolve a full-identity router/engine pair under the installation's shared
/// updater lock, then pin that exact bundle before releasing the lock. `None`
/// means the executable is not installer-managed and may use its usual
/// unmanaged sibling lookup.
pub fn pin_runtime_pair_for_build(
    executable: &Path,
    expected_identity: &str,
) -> Result<Option<ManagedRuntimeLaunch>, String> {
    validate_runtime_identity(expected_identity)?;
    let resolved = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let Some(receipt) = find_managed_install_receipt(executable, &resolved)? else {
        return Ok(None);
    };
    receipt.validate().map_err(|error| error.to_string())?;
    let _update_lock = acquire_shared_runtime_update_lock(&receipt.managed_root)?;
    validate_managed_versions_directory(&receipt.versions_dir)?;
    let expected_version = expected_identity
        .split_whitespace()
        .next()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "router build identity has no version".to_string())?;
    Version::parse(expected_version)
        .map_err(|error| format!("invalid router build version {expected_version:?}: {error}"))?;
    let expected_prefix = format!("v{expected_version}-");
    let mut budget =
        RuntimeValidationBudget::new(MAX_RUNTIME_PAIR_VALIDATION, MAX_RUNTIME_PAIR_HASH_BYTES);
    let mut entries = 0usize;
    let mut candidates = Vec::new();
    for entry in fs::read_dir(&receipt.versions_dir)
        .map_err(|error| format!("read managed versions directory: {error}"))?
    {
        entries += 1;
        if entries > MAX_RUNTIME_VERSION_ENTRIES {
            return Err("managed versions directory exceeds the candidate inventory limit".into());
        }
        let entry = entry.map_err(|error| format!("read managed runtime candidate: {error}"))?;
        let name = entry.file_name();
        let name_text = name
            .to_str()
            .ok_or_else(|| "managed runtime candidate name is not UTF-8".to_string())?;
        if !name_text.starts_with(&expected_prefix) {
            continue;
        }
        let file_type = entry
            .file_type()
            .map_err(|error| format!("inspect managed runtime candidate: {error}"))?;
        if !file_type.is_dir() || file_type.is_symlink() {
            return Err(format!(
                "managed runtime candidate {name_text:?} is not a real version directory"
            ));
        }
        candidates.push(name_text.to_string());
        if candidates.len() > MAX_RUNTIME_VERSION_CANDIDATES {
            return Err("managed runtime candidates exceed the bounded identity scan limit".into());
        }
    }

    let mut matched: Option<RuntimeBundlePaths> = None;
    for candidate in candidates {
        if let Some(pair) = validate_runtime_bundle_pair(
            &receipt.managed_root,
            &candidate,
            expected_identity,
            &mut budget,
        )? {
            if matched.is_some() {
                return Err(
                    "multiple immutable runtime pairs match this router build identity; refusing ambiguous engine selection"
                        .into(),
                );
            }
            matched = Some(pair);
        }
    }
    let pair = matched.ok_or_else(|| {
        "no validated installer-managed router/engine pair matches this build identity; retry after updates finish, or run `aethyme update apply` to restore a paired release and rerun the command".to_string()
    })?;
    let pin = RuntimeBundlePin::acquire_shared(pair.managed_root(), pair.bundle_name())
        .map_err(|error| format!("pin selected managed runtime pair: {error}"))?;
    Ok(Some(ManagedRuntimeLaunch { paths: pair, pin }))
}

fn validate_managed_versions_directory(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        format!(
            "inspect managed versions directory {}: {error}",
            path.display()
        )
    })?;
    // SAFETY: `geteuid` has no preconditions and only reads this process's effective UID.
    let uid = unsafe { libc::geteuid() };
    if !metadata.is_dir()
        || metadata.uid() != uid
        || metadata.mode() & 0o022 != 0
        || fs::canonicalize(path).ok().as_deref() != Some(path)
    {
        return Err(format!(
            "managed versions directory is not a private real directory: {}",
            path.display()
        ));
    }
    Ok(())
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

/// The workflow identity release.yml signs with, bound to the exact tag.
fn release_signing_identity(version: &str) -> String {
    format!("https://github.com/schiste/Aethyme/.github/workflows/release.yml@refs/tags/v{version}")
}

/// The signature bundle published beside `manifest_url`.
fn signature_bundle_url(manifest_url: &str) -> Result<String, String> {
    manifest_url
        .strip_suffix("release-manifest.json")
        .map(|base| format!("{base}release-manifest.sigstore.json"))
        .ok_or_else(|| format!("manifest URL {manifest_url} does not name release-manifest.json"))
}

fn cosign_on_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join("cosign"))
        .find(|candidate| candidate.is_file())
}

/// Verify the downloaded manifest against its Sigstore bundle, or say why it
/// was not verified. Any verification failure refuses the update.
fn verify_manifest_signature(
    manifest_path: &Path,
    manifest_url: &str,
    version: &str,
    mode: SignatureMode,
    temp: &Path,
) -> Result<&'static str, String> {
    if mode == SignatureMode::Off {
        eprintln!(
            "warning: signature verification is disabled; checksums alone do not authenticate a release"
        );
        return Ok("disabled");
    }
    let Some(cosign) = cosign_on_path() else {
        if mode == SignatureMode::Require {
            return Err("--require-signature needs cosign on PATH".into());
        }
        eprintln!(
            "warning: cosign not found; skipping signature verification (checksums alone do not authenticate a release)"
        );
        return Ok("skipped_cosign_missing");
    };
    let bundle = temp.join("release-manifest.sigstore.json");
    download_to(&signature_bundle_url(manifest_url)?, &bundle)
        .map_err(|error| format!("download the release manifest signature bundle: {error}"))?;
    let output = Command::new(cosign)
        .arg("verify-blob")
        .arg("--bundle")
        .arg(&bundle)
        .arg("--certificate-identity")
        .arg(release_signing_identity(version))
        .args([
            "--certificate-oidc-issuer",
            "https://token.actions.githubusercontent.com",
        ])
        .arg(manifest_path)
        .output()
        .map_err(|error| format!("run cosign: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "release manifest signature verification failed (pass --no-verify-signature to skip): {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok("verified")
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

pub fn detect_installation(executable: &Path) -> InstallationProvenance {
    let executable = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    if let Some((receipt_path, receipt)) = find_receipt(&executable)
        && receipt.validate().is_ok()
        && fs::canonicalize(&receipt.router_path).ok().as_ref() == Some(&executable)
    {
        return InstallationProvenance {
            method: InstallationMethod::Installer,
            router_path: receipt.router_path,
            engine_path: Some(receipt.engine_path),
            managed_root: Some(receipt.managed_root),
            receipt_path: Some(receipt_path),
            manager_command: None,
            explanation: "installer receipt owns the paired binary layout".into(),
        };
    }

    let parent = executable.parent().unwrap_or(Path::new(""));
    let engine = parent.join("aethyme-engine-cli");
    if is_homebrew_cellar_path(&executable) {
        return InstallationProvenance {
            method: InstallationMethod::Homebrew,
            router_path: executable,
            engine_path: engine.is_file().then_some(engine),
            managed_root: None,
            receipt_path: None,
            manager_command: Some("brew upgrade aethyme".into()),
            explanation: "executable resolves inside Homebrew's Cellar".into(),
        };
    }
    if is_cargo_bin_path(&executable) {
        return InstallationProvenance {
            method: InstallationMethod::Cargo,
            router_path: executable,
            engine_path: engine.is_file().then_some(engine),
            managed_root: None,
            receipt_path: None,
            manager_command: Some(
                "cargo install --locked --path packages/aethyme/rust/crates/aethyme-cli && cargo install --locked --path packages/aethyme/rust/crates/aethyme-engine".into(),
            ),
            explanation: "executable resolves inside Cargo's bin directory".into(),
        };
    }
    if engine.is_file() {
        return InstallationProvenance {
            method: InstallationMethod::ManualArchive,
            router_path: executable,
            engine_path: Some(engine),
            managed_root: None,
            receipt_path: None,
            manager_command: None,
            explanation: "unmanaged sibling binary found beside the router".into(),
        };
    }
    InstallationProvenance {
        method: InstallationMethod::Unknown,
        router_path: executable,
        engine_path: None,
        managed_root: None,
        receipt_path: None,
        manager_command: None,
        explanation: "no Homebrew, installer, Cargo, or paired-archive provenance found".into(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_update_plan(
    manifest_bytes: &[u8],
    channel: UpdateChannel,
    installation: InstallationProvenance,
    current_version: &str,
    target: &str,
    release_base_url: &str,
    manifest_url: &str,
    created_at_unix_ms: i64,
) -> Result<UpdatePlan, UpdateError> {
    let manifest: ReleaseManifest =
        serde_json::from_slice(manifest_bytes).map_err(UpdateError::ParseManifest)?;
    manifest.validate().map_err(UpdateError::InvalidManifest)?;
    if manifest.release_channel != channel.as_str() {
        return Err(UpdateError::ChannelMismatch {
            requested: channel.as_str().to_string(),
            actual: manifest.release_channel,
        });
    }
    let artifact = manifest
        .artifact_for_target(target)
        .ok_or_else(|| crate::intel_mac::missing_artifact(target, &manifest.version))?;
    let current = Version::parse(current_version)
        .map_err(|_| UpdateError::InvalidCurrentVersion(current_version.to_string()))?;
    let target_version = Version::parse(&manifest.version)
        .map_err(|_| UpdateError::InvalidTargetVersion(manifest.version.clone()))?;
    let (action, recommended_command) = if target_version < current {
        (UpdateAction::RefuseDowngrade, None)
    } else if target_version == current {
        (UpdateAction::UpToDate, None)
    } else {
        action_for_installation(installation.method, installation.manager_command.clone())
    };

    Ok(UpdatePlan {
        schema_version: UPDATE_PLAN_SCHEMA_VERSION,
        created_at_unix_ms,
        channel,
        manifest_sha256: sha256_bytes(manifest_bytes),
        manifest_url: manifest_url.to_string(),
        archive: archive_plan(artifact, release_base_url, &manifest.version),
        current_version: current_version.to_string(),
        target_version: manifest.version,
        source_sha: manifest.source_sha,
        compatibility: manifest.compatibility,
        installation,
        action,
        recommended_command,
    })
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn run_update_cli(args: &[String]) -> u8 {
    match run_update_cli_inner(args) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Error: {error}");
            1
        }
    }
}

fn run_update_cli_inner(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("--help" | "-h") | None => {
            print_update_help();
            Ok(())
        }
        Some("check") => {
            let (json, refresh) = parse_check_options(&args[1..])?;
            let (plan, fetch) = resolve_update_plan(UpdateChannel::Stable, refresh, None)?;
            render_plan(&plan, json, false, None, &fetch)
        }
        Some("plan") => {
            let options = parse_plan_options("update plan", &args[1..], false)?;
            let (plan, fetch) =
                resolve_update_plan(options.channel, options.refresh, options.version.as_deref())?;
            let saved_to = persist_update_plan(&plan)?;
            render_plan(&plan, options.json, true, saved_to.as_deref(), &fetch)
        }
        Some("execute") => {
            let (confirmation, json, signature) = parse_execute_options(&args[1..])?;
            let report = execute_confirmed_update_with(&confirmation, signature)?;
            render_execution(&report, json)
        }
        Some("apply") => run_apply(&args[1..]),
        // Started detached by `auto_update::maybe_start_background`; not in help.
        Some("__auto") => run_auto_apply(),
        Some("bootstrap") => run_bootstrap(&args[1..]),
        Some(other) => Err(format!(
            "unsupported update subcommand {other:?}; use check, plan, execute, or apply"
        )),
    }
}

/// `--require-signature` / `--verify-signature` and `--no-verify-signature`,
/// as `install.sh` spells them. Returns `None` for any other argument.
fn signature_flag(argument: &str) -> Option<SignatureMode> {
    match argument {
        "--require-signature" | "--verify-signature" => Some(SignatureMode::Require),
        "--no-verify-signature" => Some(SignatureMode::Off),
        _ => None,
    }
}

fn set_signature_mode(
    current: &mut Option<SignatureMode>,
    mode: SignatureMode,
    command: &str,
) -> Result<(), String> {
    if current.is_some_and(|existing| existing != mode) {
        return Err(format!(
            "{command}: --no-verify-signature conflicts with --require-signature"
        ));
    }
    *current = Some(mode);
    Ok(())
}

fn parse_execute_options(args: &[String]) -> Result<(String, bool, SignatureMode), String> {
    let mut confirmation = None;
    let mut json = false;
    let mut signature = None;
    let mut index = 0;
    while index < args.len() {
        if let Some(mode) = signature_flag(&args[index]) {
            set_signature_mode(&mut signature, mode, "update execute")?;
            index += 1;
            continue;
        }
        match args[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--confirm" => {
                confirmation = Some(
                    args.get(index + 1)
                        .ok_or("update execute: --confirm requires a value")?
                        .clone(),
                );
                index += 2;
            }
            other => return Err(format!("update execute: unknown option {other}")),
        }
    }
    let confirmation = confirmation.ok_or("update execute requires --confirm <manifest-sha256>")?;
    validate_digest(&confirmation, "confirmation")?;
    Ok((confirmation, json, signature.unwrap_or(SignatureMode::Auto)))
}

/// The detached half of automatic updates: ask the official release feed now
/// (the manifest cache is bypassed; `auto_update` already rate-limited this
/// call), and install through the same path as `update apply` when the
/// installer-managed pair is behind. Unlike a manual apply, nothing here fails
/// open: a release-source override is refused and the manifest signature is
/// required, so an unattended install never runs on checksums alone.
fn run_auto_apply() -> Result<(), String> {
    use crate::auto_update as auto;
    let release_override = std::env::var(auto::RELEASE_SOURCE_OVERRIDE_VARIABLE).ok();
    if let Err(refusal) =
        auto::check_auto_apply(release_override.as_deref(), cosign_on_path().is_some())
    {
        crate::phase_telemetry::add(refusal.counter(), Duration::ZERO);
        return Err(refusal.message().into());
    }
    let (plan, _fetch) = {
        let _span = crate::phase_telemetry::span("self_update_check");
        resolve_update_plan(UpdateChannel::Stable, true, None)?
    };
    if plan.action != UpdateAction::ExecuteInstallerUpdate {
        return Ok(());
    }
    persist_update_plan(&plan)?;
    let _span = crate::phase_telemetry::span("self_update_applied");
    execute_confirmed_update_with(&plan.manifest_sha256, auto::AUTO_SIGNATURE_MODE)
        .map(|_| ())
        .inspect_err(|error| {
            if auto::is_unverified_refusal(error) {
                crate::phase_telemetry::add(auto::Refusal::Unverified.counter(), Duration::ZERO);
            }
        })
}

/// `update apply`: plan and execute in one command, the supported upgrade
/// path (`aethyme self-update`). The plan is printed first and executed with
/// its own manifest digest, so everything `execute` checks still applies.
fn run_apply(args: &[String]) -> Result<(), String> {
    if args
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        print_update_help();
        return Ok(());
    }
    let options = parse_plan_options("update apply", args, true)?;
    let (plan, fetch) =
        resolve_update_plan(options.channel, options.refresh, options.version.as_deref())?;
    match plan.action {
        UpdateAction::ExecuteInstallerUpdate => {}
        UpdateAction::UpToDate => {
            return render_plan(&plan, options.json, false, None, &fetch);
        }
        UpdateAction::RefuseDowngrade => {
            return Err(format!(
                "refusing to downgrade from {} to {}",
                plan.current_version, plan.target_version
            ));
        }
        _ => {
            return Err(match &plan.recommended_command {
                Some(command) => format!(
                    "this installation is managed by {:?}; update it with `{command}`",
                    plan.installation.method
                ),
                None => format!(
                    "this installation ({:?}) cannot be updated in place: {}",
                    plan.installation.method, plan.installation.explanation
                ),
            });
        }
    }
    if !options.json {
        render_plan(&plan, false, false, None, &fetch)?;
    }
    persist_update_plan(&plan)?;
    let report = execute_confirmed_update_with(
        &plan.manifest_sha256,
        options.signature.unwrap_or(SignatureMode::Auto),
    )?;
    render_execution(&report, options.json)
}

fn run_bootstrap(args: &[String]) -> Result<(), String> {
    let mut payload = None;
    let mut install_dir = None;
    let mut manifest_path = None;
    let mut target = None;
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("update bootstrap: {flag} requires a value"))?;
        match flag {
            "--payload" => payload = Some(PathBuf::from(value)),
            "--install-dir" => install_dir = Some(PathBuf::from(value)),
            "--manifest" => manifest_path = Some(PathBuf::from(value)),
            "--target" => target = Some(value.clone()),
            _ => return Err(format!("update bootstrap: unknown option {flag}")),
        }
        index += 2;
    }
    let report = bootstrap_install(
        &payload.ok_or("update bootstrap requires --payload")?,
        &install_dir.ok_or("update bootstrap requires --install-dir")?,
        &manifest_path.ok_or("update bootstrap requires --manifest")?,
        &target.ok_or("update bootstrap requires --target")?,
    )?;
    println!(
        "Installed Aethyme {} ({}) to {}",
        report.installed_version,
        report.installed_target,
        report
            .router_path
            .parent()
            .unwrap_or(Path::new("."))
            .display()
    );
    println!("Next: {}", report.repository_next_action);
    Ok(())
}

/// Explicitly requested help, so it goes to stdout with exit 0.
fn print_update_help() {
    println!(
        "aethyme update — paired-binary updates (installer-managed installs also update automatically)"
    );
    println!();
    println!("Usage:");
    println!("  aethyme update check [--json] [--refresh]");
    println!(
        "  aethyme update plan [--channel stable|preview] [--version X.Y.Z] [--json] [--refresh]"
    );
    println!("  aethyme update execute --confirm <manifest-sha256> [--json] [<signature>]");
    println!(
        "  aethyme update apply [--channel stable|preview] [--version X.Y.Z] [--json] [<signature>]"
    );
    println!("  aethyme self-update ...    same as `aethyme update apply ...`");
    println!();
    println!("apply plans and executes in one step: it prints the plan, then installs it");
    println!("with that plan's manifest digest. execute and apply verify the release");
    println!("manifest's Sigstore signature whenever cosign is on PATH; <signature> is");
    println!("--require-signature (fail without cosign) or --no-verify-signature. The");
    println!("archive is checked against the manifest's SHA-256, both binaries must report");
    println!("the release version, and the pair is switched together or not at all.");
    println!();
    println!(
        "The release manifest is cached for {}h; --refresh bypasses the cache, and",
        update_cache::DEFAULT_TTL_SECONDS / 3600
    );
    println!("AETHYME_UPDATE_CACHE_TTL_SECONDS=0 disables it. Only the answer is cached:");
    println!("the plan is recomputed every run, so a reinstall shows up immediately.");
    println!();
    println!("Installer-managed installs update themselves in the background at most once");
    println!("per 10 minutes per host; AETHYME_AUTO_UPDATE=off disables that.");
    println!();
    println!("Homebrew installs are updated with `brew upgrade aethyme`.");
    println!("After either binary update, run `aethyme upgrade plan` in each enrolled repository.");
}

fn parse_check_options(args: &[String]) -> Result<(bool, bool), String> {
    let mut json = false;
    let mut refresh = false;
    for argument in args {
        match argument.as_str() {
            "--json" => json = true,
            "--refresh" => refresh = true,
            other => {
                return Err(format!(
                    "update check: unknown option {other}; accepts --json and --refresh"
                ));
            }
        }
    }
    Ok((json, refresh))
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

fn parse_plan_options(
    command: &str,
    args: &[String],
    accepts_signature: bool,
) -> Result<PlanOptions, String> {
    let mut options = PlanOptions {
        channel: UpdateChannel::Stable,
        json: false,
        refresh: false,
        version: None,
        signature: None,
    };
    let mut index = 0;
    while index < args.len() {
        if accepts_signature && let Some(mode) = signature_flag(&args[index]) {
            set_signature_mode(&mut options.signature, mode, command)?;
            index += 1;
            continue;
        }
        match args[index].as_str() {
            "--json" => {
                options.json = true;
                index += 1;
            }
            "--refresh" => {
                options.refresh = true;
                index += 1;
            }
            "--channel" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| format!("{command}: --channel requires a value"))?;
                options.channel = value
                    .parse()
                    .map_err(|error: UpdateError| error.to_string())?;
                index += 2;
            }
            "--version" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| format!("{command}: --version requires a value"))?;
                let value = value.strip_prefix('v').unwrap_or(value);
                Version::parse(value)
                    .map_err(|_| format!("{command}: invalid --version {value:?}"))?;
                options.version = Some(value.to_string());
                index += 2;
            }
            other => return Err(format!("{command}: unknown option {other}")),
        }
    }
    Ok(options)
}

/// The manifest URL this machine would ask for on `channel`.
///
/// Shared with read-only callers so they can look up the cached answer under
/// exactly the key a real fetch would have written.
pub fn manifest_discovery_url(channel: UpdateChannel) -> Result<String, String> {
    let base_url = std::env::var("AETHYME_RELEASE_BASE_URL")
        .unwrap_or_else(|_| DEFAULT_RELEASE_BASE_URL.to_string());
    resolve_manifest_discovery_url(&base_url, channel)
}

/// Resolve a plan, and report where its manifest came from.
///
/// The fetch travels back with the plan rather than being folded into it: a
/// plan is a statement about versions and a fetch is a statement about
/// freshness, and a caller that prints the first must be able to qualify it
/// with the second.
fn resolve_update_plan(
    channel: UpdateChannel,
    refresh: bool,
    version: Option<&str>,
) -> Result<(UpdatePlan, ManifestFetch), String> {
    let base_url = std::env::var("AETHYME_RELEASE_BASE_URL")
        .unwrap_or_else(|_| DEFAULT_RELEASE_BASE_URL.to_string());
    // A pinned version reads that release's own manifest; the channel check
    // in `build_update_plan` still applies to it.
    let discovery_url = match version {
        Some(version) => format!(
            "{}/releases/download/v{version}/release-manifest.json",
            base_url.trim_end_matches('/')
        ),
        None => resolve_manifest_discovery_url(&base_url, channel)?,
    };
    let fetch =
        update_cache::fetch_manifest_cached(&discovery_url, now_unix_ms(), refresh, |url| {
            fetch_bounded(url, MAX_MANIFEST_BYTES)
        })?;
    let manifest_bytes = fetch.bytes.clone();
    let manifest = parse_valid_manifest(&manifest_bytes)?;
    if let Some(version) = version
        && manifest.version != version
    {
        return Err(format!(
            "requested {version} but the release manifest describes {}",
            manifest.version
        ));
    }
    let manifest_url = format!(
        "{}/releases/download/v{}/release-manifest.json",
        base_url.trim_end_matches('/'),
        manifest.version
    );
    let executable = std::env::current_exe().map_err(|error| format!("locate aethyme: {error}"))?;
    let installation = detect_installation(&executable);
    let target = current_release_target().map_err(|error| error.to_string())?;
    let plan = build_update_plan(
        &manifest_bytes,
        channel,
        installation,
        env!("CARGO_PKG_VERSION"),
        target,
        &base_url,
        &manifest_url,
        now_unix_ms(),
    )
    .map_err(|error| error.to_string())?;
    preflight_up_to_date_host_resources(plan.action, || {
        crate::HostResourceCoordinator::open_read_only_default().map(|_| ())
    })?;
    Ok((plan, fetch))
}

fn preflight_up_to_date_host_resources(
    action: UpdateAction,
    open_read_only: impl FnOnce() -> Result<(), crate::HostResourceError>,
) -> Result<(), String> {
    if action != UpdateAction::UpToDate {
        return Ok(());
    }

    match open_read_only() {
        Ok(()) | Err(crate::HostResourceError::StateDirectoryUnavailable) => Ok(()),
        Err(error) => Err(format!(
            "cannot report this binary as up to date because its host resource state is not readable: {error}. Check for a compatible release with `aethyme update plan --channel preview` before using broker resource commands; this check is read-only and no migration was attempted."
        )),
    }
}

/// Build a plan from an already-cached manifest, or `None` when none is fresh.
///
/// The read-only counterpart to [`resolve_update_plan`], for callers that must
/// not reach the network: a hook at a turn boundary cannot spend a round trip,
/// and one that failed would either stall the agent or have to swallow the
/// error. This answers from what is already on disk or does not answer.
pub fn cached_update_plan(
    channel: UpdateChannel,
    now_unix_ms: i64,
) -> Option<(UpdatePlan, ManifestFetch)> {
    let base_url = std::env::var("AETHYME_RELEASE_BASE_URL")
        .unwrap_or_else(|_| DEFAULT_RELEASE_BASE_URL.to_string());
    let discovery_url = resolve_manifest_discovery_url(&base_url, channel).ok()?;
    let fetch = update_cache::read_fresh(&discovery_url, now_unix_ms)?;
    let manifest = parse_valid_manifest(&fetch.bytes).ok()?;
    let manifest_url = format!(
        "{}/releases/download/v{}/release-manifest.json",
        base_url.trim_end_matches('/'),
        manifest.version
    );
    let executable = std::env::current_exe().ok()?;
    let installation = detect_installation(&executable);
    let target = current_release_target().ok()?;
    let plan = build_update_plan(
        &fetch.bytes,
        channel,
        installation,
        env!("CARGO_PKG_VERSION"),
        target,
        &base_url,
        &manifest_url,
        now_unix_ms,
    )
    .ok()?;
    Some((plan, fetch))
}

fn resolve_manifest_discovery_url(
    base_url: &str,
    channel: UpdateChannel,
) -> Result<String, String> {
    let base = base_url.trim_end_matches('/');
    match channel {
        UpdateChannel::Stable => Ok(format!(
            "{base}/releases/latest/download/release-manifest.json"
        )),
        UpdateChannel::Preview if base == DEFAULT_RELEASE_BASE_URL => latest_preview_manifest_url(),
        UpdateChannel::Preview => Ok(format!(
            "{base}/releases/download/preview/release-manifest.json"
        )),
    }
}

fn latest_preview_manifest_url() -> Result<String, String> {
    let index = fetch_bounded(
        "https://api.github.com/repos/schiste/Aethyme/releases?per_page=30",
        MAX_RELEASE_INDEX_BYTES,
    )?;
    preview_manifest_url_from_index(&index)
}

fn preview_manifest_url_from_index(index: &[u8]) -> Result<String, String> {
    let releases: serde_json::Value = serde_json::from_slice(index)
        .map_err(|error| format!("parse GitHub release index: {error}"))?;
    let releases = releases
        .as_array()
        .ok_or("GitHub release index is not an array")?;
    for release in releases {
        if release
            .get("prerelease")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
            || release.get("draft").and_then(serde_json::Value::as_bool) == Some(true)
        {
            continue;
        }
        let assets = release
            .get("assets")
            .and_then(serde_json::Value::as_array)
            .ok_or("GitHub prerelease assets are not an array")?;
        if let Some(url) = assets.iter().find_map(|asset| {
            (asset.get("name").and_then(serde_json::Value::as_str) == Some("release-manifest.json"))
                .then(|| {
                    asset
                        .get("browser_download_url")
                        .and_then(serde_json::Value::as_str)
                })
                .flatten()
        }) {
            if !url.starts_with("https://github.com/schiste/Aethyme/") {
                return Err("GitHub preview manifest URL has an unexpected origin".into());
            }
            return Ok(url.to_string());
        }
    }
    Err("no published preview release contains release-manifest.json".into())
}

fn fetch_bounded(url: &str, maximum_bytes: u64) -> Result<Vec<u8>, String> {
    let temp = tempfile::tempdir().map_err(|error| format!("create update temp dir: {error}"))?;
    let destination = temp.path().join("download");
    download_to(url, &destination)?;
    let metadata = fs::metadata(&destination)
        .map_err(|error| format!("stat downloaded update metadata: {error}"))?;
    if metadata.len() > maximum_bytes {
        return Err(format!(
            "downloaded update metadata is {} bytes; limit is {maximum_bytes}",
            metadata.len()
        ));
    }
    fs::read(&destination).map_err(|error| format!("read downloaded update metadata: {error}"))
}

fn download_to(url: &str, destination: &Path) -> Result<(), String> {
    if let Some(path) = url.strip_prefix("file://") {
        fs::copy(path, destination)
            .map(|_| ())
            .map_err(|error| format!("copy {url}: {error}"))
    } else {
        if !url.starts_with("https://") {
            return Err(format!("refusing non-HTTPS update URL {url}"));
        }
        let output = Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
                "--output",
            ])
            .arg(destination)
            .arg(url)
            .output()
            .map_err(|error| format!("run curl: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "download {url}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }
}

fn persist_update_plan(plan: &UpdatePlan) -> Result<Option<PathBuf>, String> {
    if plan.action != UpdateAction::ExecuteInstallerUpdate {
        return Ok(None);
    }
    let root = plan
        .installation
        .managed_root
        .as_ref()
        .ok_or("installer update plan has no managed root")?;
    let directory = root.join("update-plans");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("create {}: {error}", directory.display()))?;
    let destination = directory.join(format!("{}.json", plan.manifest_sha256));
    let mut encoded =
        serde_json::to_vec_pretty(plan).map_err(|error| format!("encode update plan: {error}"))?;
    encoded.push(b'\n');
    let mut temporary = tempfile::NamedTempFile::new_in(&directory)
        .map_err(|error| format!("create update plan temp file: {error}"))?;
    temporary
        .write_all(&encoded)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|error| format!("write update plan: {error}"))?;
    temporary
        .persist(&destination)
        .map_err(|error| format!("publish {}: {}", destination.display(), error.error))?;
    Ok(Some(destination))
}

fn render_plan(
    plan: &UpdatePlan,
    json: bool,
    detailed: bool,
    saved_to: Option<&Path>,
    fetch: &ManifestFetch,
) -> Result<(), String> {
    if json {
        let mut document =
            serde_json::to_value(plan).map_err(|error| format!("encode update plan: {error}"))?;
        // Machine callers get the provenance as data, not as a sentence
        // appended to a field they were parsing.
        if let Some(object) = document.as_object_mut() {
            object.insert(
                "manifest_age_seconds".into(),
                serde_json::json!(fetch.age_seconds),
            );
            object.insert(
                "manifest_from_cache".into(),
                serde_json::json!(fetch.source != update_cache::ManifestSource::Network),
            );
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&document)
                .map_err(|error| format!("encode update plan: {error}"))?
        );
        return Ok(());
    }
    if detailed {
        println!("Aethyme update plan");
        println!("  Current:      {}", plan.current_version);
        println!(
            "  Target:       {} ({})",
            plan.target_version,
            plan.channel.as_str()
        );
        println!("  Installation: {:?}", plan.installation.method);
        println!("  Manifest:     {}", plan.manifest_sha256);
        println!("  Archive:      {}", plan.archive.archive);
        println!("  Action:       {:?}", plan.action);
        if let Some(path) = saved_to {
            println!("  Reviewed plan: {}", path.display());
            println!(
                "Next: aethyme update execute --confirm {}",
                plan.manifest_sha256
            );
        } else if let Some(command) = &plan.recommended_command {
            println!("Next: {command}");
        }
    } else {
        println!(
            "Aethyme {} ({:?}); {} {} -> {:?}",
            plan.current_version,
            plan.installation.method,
            plan.channel.as_str(),
            plan.target_version,
            plan.action
        );
        if let Some(command) = &plan.recommended_command {
            println!("Next: {command}");
        }
    }
    // Last line, and only when the answer is not live: a verdict that rests on
    // old bytes must say so where the verdict is still on screen.
    if let Some(note) = fetch.freshness_note() {
        println!("({note}; --refresh to re-ask)");
    }
    Ok(())
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

pub fn bootstrap_install(
    payload: &Path,
    install_dir: &Path,
    manifest_path: &Path,
    target: &str,
) -> Result<UpdateExecutionReport, String> {
    let manifest_bytes = fs::read(manifest_path)
        .map_err(|error| format!("read {}: {error}", manifest_path.display()))?;
    let manifest = parse_valid_manifest(&manifest_bytes)?;
    let artifact = manifest
        .artifact_for_target(target)
        .ok_or_else(|| format!("release manifest has no artifact for {target}"))?;
    let installed_target = artifact.target.clone();
    verify_payload(payload, &manifest.version)?;

    fs::create_dir_all(install_dir)
        .map_err(|error| format!("create {}: {error}", install_dir.display()))?;
    let install_dir = fs::canonicalize(install_dir)
        .map_err(|error| format!("resolve {}: {error}", install_dir.display()))?;
    let managed_root = install_dir.join(".aethyme-managed");
    let receipt = InstallReceipt {
        schema_version: INSTALL_RECEIPT_SCHEMA_VERSION,
        method: "aethyme-installer".into(),
        install_dir: install_dir.clone(),
        managed_root: managed_root.clone(),
        router_path: install_dir.join("aethyme"),
        engine_path: install_dir.join("aethyme-engine-cli"),
        current_link: managed_root.join("current"),
        previous_link: managed_root.join("previous"),
        versions_dir: managed_root.join("versions"),
    };
    receipt.validate().map_err(|error| error.to_string())?;
    fs::create_dir_all(&receipt.managed_root).map_err(|error| {
        format!(
            "create managed installation root {}: {error}",
            receipt.managed_root.display()
        )
    })?;
    let update_lock = acquire_installation_update_lock(&receipt)?;
    let manifest_sha256 = sha256_bytes(&manifest_bytes);
    let (active_bundle, rollback_bundle, gc_service_refresh) = activate_payload_with_completion(
        payload,
        &receipt,
        &manifest.version,
        &manifest_sha256,
        &update_lock,
        || write_receipt(&receipt),
    )?;
    Ok(UpdateExecutionReport {
        manifest_sha256,
        installed_version: manifest.version,
        installed_target,
        router_path: receipt.router_path,
        engine_path: receipt.engine_path,
        active_bundle,
        rollback_bundle,
        quick_test_passed: true,
        repository_next_action: repository_upgrade_next_action(),
        signature_verification: "installer".into(),
        gc_service_refresh,
    })
}

pub fn execute_confirmed_update(confirmation: &str) -> Result<UpdateExecutionReport, String> {
    execute_confirmed_update_with(confirmation, SignatureMode::Auto)
}

/// Install the reviewed plan `confirmation` names, verifying the manifest's
/// signature as `signature` says before anything is downloaded beyond it.
pub fn execute_confirmed_update_with(
    confirmation: &str,
    signature: SignatureMode,
) -> Result<UpdateExecutionReport, String> {
    validate_digest(confirmation, "confirmation")?;
    let executable = std::env::current_exe().map_err(|error| format!("locate aethyme: {error}"))?;
    let installation = detect_installation(&executable);
    if installation.method != InstallationMethod::Installer {
        return Err(format!(
            "self-update is available only for installer-managed binaries; detected {:?}",
            installation.method
        ));
    }
    let receipt_path = installation
        .receipt_path
        .as_ref()
        .ok_or("installer provenance has no receipt")?;
    let receipt = read_receipt(receipt_path)?;
    let update_lock = acquire_installation_update_lock(&receipt)?;
    let plan_path = receipt
        .managed_root
        .join("update-plans")
        .join(format!("{confirmation}.json"));
    let plan_bytes = read_bounded_file(&plan_path, MAX_MANIFEST_BYTES)?;
    let plan: UpdatePlan = serde_json::from_slice(&plan_bytes)
        .map_err(|error| format!("parse {}: {error}", plan_path.display()))?;
    validate_saved_plan(&plan, confirmation, &installation)?;

    let temp = tempfile::tempdir().map_err(|error| format!("create update temp dir: {error}"))?;
    let manifest_path = temp.path().join("release-manifest.json");
    download_to(&plan.manifest_url, &manifest_path)?;
    let manifest_bytes = read_bounded_file(&manifest_path, MAX_MANIFEST_BYTES)?;
    if sha256_bytes(&manifest_bytes) != confirmation {
        return Err(
            "release manifest changed after review; run `aethyme update plan` again".into(),
        );
    }
    let manifest = parse_valid_manifest(&manifest_bytes)?;
    validate_manifest_against_plan(&manifest, &plan)?;
    let signature_verification = verify_manifest_signature(
        &manifest_path,
        &plan.manifest_url,
        &plan.target_version,
        signature,
        temp.path(),
    )?;
    inspect_current_broker_schema(&manifest.compatibility)?;

    let archive_path = temp.path().join(&plan.archive.archive);
    download_to(&plan.archive.url, &archive_path)?;
    let archive_size = fs::metadata(&archive_path)
        .map_err(|error| format!("stat {}: {error}", archive_path.display()))?
        .len();
    if archive_size > MAX_ARCHIVE_BYTES {
        return Err(format!(
            "release archive is {archive_size} bytes; safety limit is {MAX_ARCHIVE_BYTES}"
        ));
    }
    if archive_size != plan.archive.size_bytes {
        return Err(format!(
            "release archive size mismatch: planned {}, downloaded {archive_size}",
            plan.archive.size_bytes
        ));
    }
    let archive_digest = sha256_file(&archive_path)?;
    if archive_digest != plan.archive.sha256 {
        return Err(format!(
            "release archive SHA-256 mismatch: planned {}, downloaded {archive_digest}",
            plan.archive.sha256
        ));
    }
    verify_archive_members(&archive_path)?;
    let payload = temp.path().join(PAYLOAD_DIRECTORY);
    fs::create_dir(&payload).map_err(|error| format!("create payload directory: {error}"))?;
    run_tar(&["-xzf"], &archive_path, Some(&payload))?;
    verify_payload(&payload, &plan.target_version)?;

    let (active_bundle, rollback_bundle, gc_service_refresh) = activate_payload_with_completion(
        &payload,
        &receipt,
        &plan.target_version,
        confirmation,
        &update_lock,
        || {
            fs::remove_file(&plan_path)
                .map_err(|error| format!("remove consumed plan {}: {error}", plan_path.display()))
        },
    )?;
    Ok(UpdateExecutionReport {
        manifest_sha256: confirmation.to_string(),
        installed_version: plan.target_version,
        installed_target: plan.archive.target,
        router_path: receipt.router_path,
        engine_path: receipt.engine_path,
        active_bundle,
        rollback_bundle,
        quick_test_passed: true,
        repository_next_action: repository_upgrade_next_action(),
        signature_verification: signature_verification.into(),
        gc_service_refresh,
    })
}

fn render_execution(report: &UpdateExecutionReport, json: bool) -> Result<(), String> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(report)
                .map_err(|error| format!("encode update result: {error}"))?
        );
    } else {
        println!(
            "Updated Aethyme to {} ({})",
            report.installed_version, report.installed_target
        );
        println!("  Router: {}", report.router_path.display());
        println!("  Engine: {}", report.engine_path.display());
        if let Some(path) = &report.rollback_bundle {
            println!("  Rollback bundle: {}", path.display());
        }
        println!("  Quick test: passed");
        println!("  Signature: {}", report.signature_verification);
        for outcome in &report.gc_service_refresh {
            let uuid = outcome["repository_uuid"].as_str().unwrap_or("unknown");
            let result = outcome["outcome"].as_str().unwrap_or("unknown");
            match outcome["error"].as_str() {
                Some(error) => println!("  Warning: GC service {uuid}: {result}: {error}"),
                None => println!("  GC service {uuid}: {result}"),
            }
            if let Some(bundle) = outcome["kept_bundle"].as_str() {
                println!(
                    "  Kept runtime bundle {bundle} for GC service {uuid} ({result}): launchd may still run it; the next update or `aethyme broker gc service refresh` releases it"
                );
            }
        }
        println!("Next: {}", report.repository_next_action);
    }
    Ok(())
}

fn repository_upgrade_next_action() -> String {
    "in each enrolled repository, run `aethyme upgrade plan`, review it, then confirm `aethyme upgrade apply` if required".into()
}

fn validate_saved_plan(
    plan: &UpdatePlan,
    confirmation: &str,
    installation: &InstallationProvenance,
) -> Result<(), String> {
    if plan.schema_version != UPDATE_PLAN_SCHEMA_VERSION {
        return Err(format!(
            "unsupported saved update plan schema {}",
            plan.schema_version
        ));
    }
    if plan.manifest_sha256 != confirmation {
        return Err("saved update plan does not match the confirmed manifest digest".into());
    }
    if plan.action != UpdateAction::ExecuteInstallerUpdate {
        return Err(format!(
            "saved update action {:?} is not executable",
            plan.action
        ));
    }
    if plan.current_version != env!("CARGO_PKG_VERSION") {
        return Err(format!(
            "running version moved since planning: planned {}, running {}",
            plan.current_version,
            env!("CARGO_PKG_VERSION")
        ));
    }
    if &plan.installation != installation {
        return Err("installation provenance changed since planning".into());
    }
    Ok(())
}

fn validate_manifest_against_plan(
    manifest: &ReleaseManifest,
    plan: &UpdatePlan,
) -> Result<(), String> {
    if manifest.release_channel != plan.channel.as_str()
        || manifest.version != plan.target_version
        || manifest.source_sha != plan.source_sha
        || manifest.compatibility != plan.compatibility
    {
        return Err("confirmed manifest no longer matches the reviewed update plan".into());
    }
    let artifact = manifest
        .artifact_for_target(&plan.archive.target)
        .ok_or("confirmed manifest no longer supports the planned target")?;
    if artifact.archive != plan.archive.archive
        || artifact.sha256 != plan.archive.sha256
        || artifact.size_bytes != plan.archive.size_bytes
    {
        return Err(
            "confirmed manifest artifact no longer matches the reviewed update plan".into(),
        );
    }
    Ok(())
}

fn parse_valid_manifest(bytes: &[u8]) -> Result<ReleaseManifest, String> {
    let manifest: ReleaseManifest = serde_json::from_slice(bytes)
        .map_err(|error| format!("parse release manifest: {error}"))?;
    manifest
        .validate()
        .map_err(|error| format!("invalid release manifest: {error}"))?;
    Ok(manifest)
}

fn read_receipt(path: &Path) -> Result<InstallReceipt, String> {
    let bytes = read_bounded_file(path, MAX_MANIFEST_BYTES)?;
    let receipt: InstallReceipt = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse {}: {error}", path.display()))?;
    receipt.validate().map_err(|error| error.to_string())?;
    Ok(receipt)
}

fn write_receipt(receipt: &InstallReceipt) -> Result<(), String> {
    fs::create_dir_all(&receipt.managed_root)
        .map_err(|error| format!("create {}: {error}", receipt.managed_root.display()))?;
    let destination = receipt.managed_root.join(INSTALL_RECEIPT_FILENAME);
    let mut bytes = serde_json::to_vec_pretty(receipt)
        .map_err(|error| format!("encode install receipt: {error}"))?;
    bytes.push(b'\n');
    let mut temporary = tempfile::NamedTempFile::new_in(&receipt.managed_root)
        .map_err(|error| format!("create install receipt temp file: {error}"))?;
    temporary
        .write_all(&bytes)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|error| format!("write install receipt: {error}"))?;
    temporary
        .persist(&destination)
        .map_err(|error| format!("publish {}: {}", destination.display(), error.error))?;
    sync_directory(&receipt.managed_root)
}

/// The directory, inside a fresh temporary directory, where `update apply`
/// unpacks and verifies a release payload. The storage check recognises an
/// executable there and never acts from it.
pub(crate) const PAYLOAD_DIRECTORY: &str = "payload";

fn activate_payload_with_completion(
    payload: &Path,
    receipt: &InstallReceipt,
    version: &str,
    manifest_sha256: &str,
    update_lock: &RuntimeUpdateLock,
    completion: impl FnOnce() -> Result<(), String>,
) -> Result<(PathBuf, Option<PathBuf>, Vec<serde_json::Value>), String> {
    receipt.validate().map_err(|error| error.to_string())?;
    validate_digest(manifest_sha256, "manifest")?;
    verify_payload(payload, version)?;
    fs::create_dir_all(&receipt.versions_dir)
        .map_err(|error| format!("create {}: {error}", receipt.versions_dir.display()))?;

    let bundle_name = format!("v{version}-{}", &manifest_sha256[..12]);
    let final_bundle = receipt.versions_dir.join(&bundle_name);
    if final_bundle.exists() {
        verify_existing_bundle(payload, &final_bundle)?;
    } else {
        let staging = receipt
            .versions_dir
            .join(format!(".staging-{bundle_name}-{}", std::process::id()));
        if staging.exists() {
            fs::remove_dir_all(&staging)
                .map_err(|error| format!("clear stale staging {}: {error}", staging.display()))?;
        }
        fs::create_dir(&staging)
            .map_err(|error| format!("create staging {}: {error}", staging.display()))?;
        for binary in ["aethyme", "aethyme-engine-cli"] {
            let destination = staging.join(binary);
            fs::copy(payload.join(binary), &destination)
                .map_err(|error| format!("stage {binary}: {error}"))?;
            fs::set_permissions(&destination, fs::Permissions::from_mode(0o755))
                .map_err(|error| format!("make staged {binary} executable: {error}"))?;
            fs::File::open(&destination)
                .and_then(|file| file.sync_all())
                .map_err(|error| format!("sync staged {binary}: {error}"))?;
        }
        fs::write(
            staging.join("manifest.sha256"),
            format!("{manifest_sha256}\n"),
        )
        .map_err(|error| format!("write staged manifest digest: {error}"))?;
        verify_payload(&staging, version)?;
        fs::rename(&staging, &final_bundle)
            .map_err(|error| format!("publish staged bundle: {error}"))?;
        sync_directory(&receipt.versions_dir)?;
    }

    let relative_target = PathBuf::from("versions").join(&bundle_name);
    let old_selector = read_selector_link(&receipt.current_link)?;
    if let Some(old) = &old_selector
        && old.target != relative_target
    {
        atomic_symlink(&old.target, &receipt.previous_link).map_err(|error| error.to_string())?;
    }
    let published_selector = publish_current_selector(
        receipt,
        update_lock,
        &relative_target,
        old_selector.as_ref(),
        || atomic_symlink(&relative_target, &receipt.current_link),
    )?;

    let mut gc_service_refresh = Vec::new();
    let post_switch = (|| {
        ensure_public_links(receipt)?;
        verify_public_pair(receipt, version)?;
        // Rebind GC services to the new pair before their old bundle can go;
        // a service launchd may still run keeps its bundle this time.
        let (protected, outcomes) = refresh_gc_services(receipt, &final_bundle);
        gc_service_refresh = outcomes;
        cleanup_old_bundles_keeping(receipt, &protected)?;
        completion()
    })();
    if let Err(error) = post_switch {
        let recovery = restore_selector_if_still_owned(
            receipt,
            update_lock,
            &published_selector,
            old_selector.as_ref(),
        );
        return Err(format!(
            "activation failed after selector switch: {error}; {recovery}"
        ));
    }

    let rollback_bundle = fs::read_link(&receipt.previous_link)
        .ok()
        .map(|path| receipt.managed_root.join(path));
    Ok((final_bundle, rollback_bundle, gc_service_refresh))
}

/// Refresh the macOS GC sweep services and the host janitor service bound to
/// this installation; never fails the update. Returns the bundles cleanup
/// must keep and each outcome.
#[cfg(target_os = "macos")]
fn refresh_gc_services(
    receipt: &InstallReceipt,
    bundle: &Path,
) -> (Vec<std::ffi::OsString>, Vec<serde_json::Value>) {
    let refresh =
        crate::gc_sweep_service::refresh_for_update(&receipt.managed_root, &bundle.join("aethyme"));
    let mut outcomes: Vec<serde_json::Value> = refresh
        .outcomes
        .iter()
        .filter_map(|outcome| serde_json::to_value(outcome).ok())
        .collect();
    let mut protected = refresh.protected_bundles;
    // The machine-wide host janitor service is pinned the same way.
    let (janitor_protected, janitor_outcome) = crate::host_janitor::service::refresh_for_update(
        &receipt.managed_root,
        &bundle.join("aethyme"),
    );
    protected.extend(janitor_protected);
    outcomes.extend(janitor_outcome);
    (protected, outcomes)
}

#[cfg(not(target_os = "macos"))]
fn refresh_gc_services(
    _receipt: &InstallReceipt,
    _bundle: &Path,
) -> (Vec<std::ffi::OsString>, Vec<serde_json::Value>) {
    (Vec::new(), Vec::new())
}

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

impl std::fmt::Display for AtomicSymlinkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

fn read_selector_link(path: &Path) -> Result<Option<SelectorLink>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("inspect selector {}: {error}", path.display())),
    };
    if !metadata.file_type().is_symlink() {
        return Err(format!(
            "selector {} is not a symlink; refusing to replace it",
            path.display()
        ));
    }
    let target = fs::read_link(path)
        .map_err(|error| format!("read selector {}: {error}", path.display()))?;
    let after = fs::symlink_metadata(path)
        .map_err(|error| format!("recheck selector {}: {error}", path.display()))?;
    if after.dev() != metadata.dev()
        || after.ino() != metadata.ino()
        || after.ctime() != metadata.ctime()
        || after.ctime_nsec() != metadata.ctime_nsec()
        || !after.file_type().is_symlink()
    {
        return Err(format!(
            "selector {} changed while it was being inspected",
            path.display()
        ));
    }
    Ok(Some(SelectorLink {
        target,
        device: metadata.dev(),
        inode: metadata.ino(),
        ctime_seconds: metadata.ctime(),
        ctime_nanoseconds: metadata.ctime_nsec(),
    }))
}

fn publish_current_selector(
    receipt: &InstallReceipt,
    update_lock: &RuntimeUpdateLock,
    target: &Path,
    old_selector: Option<&SelectorLink>,
    publish: impl FnOnce() -> Result<SelectorLink, AtomicSymlinkError>,
) -> Result<SelectorLink, String> {
    let current = read_selector_link(&receipt.current_link)?;
    if current.as_ref() != old_selector {
        return Err(format!(
            "current selector {} changed before activation; refusing to replace it",
            receipt.current_link.display()
        ));
    }
    match publish() {
        Ok(published) => Ok(published),
        Err(error) => {
            let Some(published) = error.published.as_ref() else {
                return Err(error.to_string());
            };
            let recovery =
                restore_selector_if_still_owned(receipt, update_lock, published, old_selector);
            Err(format!(
                "activate selector {} to {}: {}; {recovery}",
                receipt.current_link.display(),
                target.display(),
                error
            ))
        }
    }
}

fn restore_selector_if_still_owned(
    receipt: &InstallReceipt,
    _update_lock: &RuntimeUpdateLock,
    published: &SelectorLink,
    old_selector: Option<&SelectorLink>,
) -> String {
    match read_selector_link(&receipt.current_link) {
        Ok(Some(current)) if &current == published => {}
        Ok(Some(_)) => {
            return "rollback skipped because another writer replaced the current selector".into();
        }
        Ok(None) => {
            return "rollback skipped because the current selector is already absent".into();
        }
        Err(error) => {
            return format!(
                "rollback skipped because the current selector cannot be checked: {error}"
            );
        }
    }

    if let Some(previous) = old_selector {
        match atomic_symlink(&previous.target, &receipt.current_link) {
            Ok(_) => format!("restored previous selector {}", previous.target.display()),
            Err(error) => match read_selector_link(&receipt.current_link) {
                Ok(Some(current)) if current.target == previous.target => format!(
                    "selector points to previous target {}, but rollback durability is uncertain: {error}",
                    previous.target.display()
                ),
                _ => format!("rollback to previous selector failed: {error}"),
            },
        }
    } else {
        "rollback skipped because no previous selector existed; the newly published selector remains active".into()
    }
}

fn ensure_public_links(receipt: &InstallReceipt) -> Result<(), String> {
    atomic_symlink(
        Path::new(".aethyme-managed/current/aethyme"),
        &receipt.router_path,
    )
    .map_err(|error| error.to_string())?;
    atomic_symlink(
        Path::new(".aethyme-managed/current/aethyme-engine-cli"),
        &receipt.engine_path,
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

fn atomic_symlink(target: &Path, destination: &Path) -> Result<SelectorLink, AtomicSymlinkError> {
    atomic_symlink_with_sync(target, destination, sync_directory)
}

fn atomic_symlink_with_sync(
    target: &Path,
    destination: &Path,
    sync: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<SelectorLink, AtomicSymlinkError> {
    let parent = destination.parent().ok_or_else(|| AtomicSymlinkError {
        message: format!("{} has no parent", destination.display()),
        published: None,
    })?;
    fs::create_dir_all(parent).map_err(|error| AtomicSymlinkError {
        message: format!("create {}: {error}", parent.display()),
        published: None,
    })?;
    let name = destination
        .file_name()
        .ok_or_else(|| AtomicSymlinkError {
            message: format!("{} has no filename", destination.display()),
            published: None,
        })?
        .to_string_lossy();
    let temporary = parent.join(format!(
        ".{name}.new-{}-{}",
        std::process::id(),
        now_unix_ms()
    ));
    std::os::unix::fs::symlink(target, &temporary).map_err(|error| AtomicSymlinkError {
        message: format!("create symlink {}: {error}", temporary.display()),
        published: None,
    })?;
    let metadata = match fs::symlink_metadata(&temporary) {
        Ok(metadata) => metadata,
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            return Err(AtomicSymlinkError {
                message: format!("inspect staged symlink {}: {error}", temporary.display()),
                published: None,
            });
        }
    };
    let staged_device = metadata.dev();
    let staged_inode = metadata.ino();
    if let Err(error) = fs::rename(&temporary, destination) {
        let _ = fs::remove_file(&temporary);
        return Err(AtomicSymlinkError {
            message: format!("activate symlink {}: {error}", destination.display()),
            published: None,
        });
    }
    let published = match read_selector_link(destination) {
        Ok(Some(published))
            if published.device == staged_device
                && published.inode == staged_inode
                && published.target.as_path() == target =>
        {
            published
        }
        Ok(_) => {
            return Err(AtomicSymlinkError {
                message: format!(
                    "selector {} changed before its published identity could be confirmed",
                    destination.display()
                ),
                published: None,
            });
        }
        Err(error) => {
            return Err(AtomicSymlinkError {
                message: format!(
                    "symlink was renamed to {}, but its published identity could not be confirmed; no rollback was attempted: {error}",
                    destination.display()
                ),
                published: None,
            });
        }
    };
    sync(parent).map_err(|error| AtomicSymlinkError {
        message: format!("sync activated symlink {}: {error}", destination.display()),
        published: Some(published.clone()),
    })?;
    Ok(published)
}

fn verify_existing_bundle(payload: &Path, bundle: &Path) -> Result<(), String> {
    for binary in ["aethyme", "aethyme-engine-cli"] {
        if sha256_file(&payload.join(binary))? != sha256_file(&bundle.join(binary))? {
            return Err(format!(
                "existing bundle {} differs from reviewed payload",
                bundle.display()
            ));
        }
    }
    Ok(())
}

/// The bundle names `current` and `previous` select.
fn selected_bundle_names(receipt: &InstallReceipt) -> Vec<std::ffi::OsString> {
    let mut selected = Vec::new();
    for link in [&receipt.current_link, &receipt.previous_link] {
        if let Ok(target) = fs::read_link(link)
            && let Some(name) = target.file_name()
        {
            selected.push(name.to_os_string());
        }
    }
    selected
}

#[cfg(test)]
fn cleanup_old_bundles(receipt: &InstallReceipt) -> Result<(), String> {
    cleanup_old_bundles_keeping(receipt, &[])
}

/// Remove every unpinned bundle neither selector names, except `protected`
/// (bundles a scheduled service may still run).
fn cleanup_old_bundles_keeping(
    receipt: &InstallReceipt,
    protected: &[std::ffi::OsString],
) -> Result<(), String> {
    let mut keep = selected_bundle_names(receipt);
    keep.extend(protected.iter().cloned());
    for entry in fs::read_dir(&receipt.versions_dir)
        .map_err(|error| format!("read {}: {error}", receipt.versions_dir.display()))?
    {
        let entry = entry.map_err(|error| format!("read version bundle: {error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("inspect {}: {error}", entry.path().display()))?;
        if file_type.is_dir() && !file_type.is_symlink() && !keep.contains(&entry.file_name()) {
            let Ok(bundle_name) = entry.file_name().into_string() else {
                // Unknown entries are preserved, not treated as an update failure.
                continue;
            };
            match RuntimeBundlePin::try_acquire_exclusive_for_cleanup(
                &receipt.managed_root,
                &bundle_name,
            )
            .map_err(|error| format!("check runtime pin for {bundle_name}: {error}"))?
            {
                None | Some(RuntimeBundlePinAttempt::Busy) => {
                    continue;
                }
                Some(RuntimeBundlePinAttempt::Missing) => {}
                Some(RuntimeBundlePinAttempt::Acquired(pin)) => {
                    // The updater holds the exclusive installation lock here,
                    // so no resolver can create a new shared pin after this
                    // exclusive bundle claim is acquired.
                    pin.remove_pin_file().map_err(|error| {
                        format!(
                            "remove released runtime pin {}: {error}",
                            pin.pin_path().display()
                        )
                    })?;
                    fs::remove_dir_all(entry.path()).map_err(|error| {
                        format!("remove old bundle {}: {error}", entry.path().display())
                    })?;
                    drop(pin);
                    continue;
                }
            }
            fs::remove_dir_all(entry.path()).map_err(|error| {
                format!("remove old bundle {}: {error}", entry.path().display())
            })?;
        }
    }
    sync_directory(&receipt.versions_dir)
}

fn verify_payload(payload: &Path, version: &str) -> Result<(), String> {
    verify_binary_version(&payload.join("aethyme"), "aethyme", version)?;
    verify_binary_version(
        &payload.join("aethyme-engine-cli"),
        "aethyme-engine-cli",
        version,
    )?;
    // A staged payload is verified, never put to work: no storage worker
    // and no inline eviction from this temporary copy.
    let output = Command::new(payload.join("aethyme"))
        .args(["broker", "quick-test"])
        .env(crate::storage_ledger::check::ENABLE_ENV, "0")
        .output()
        .map_err(|error| format!("run staged aethyme broker quick-test: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "staged aethyme broker quick-test failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(())
}

fn verify_public_pair(receipt: &InstallReceipt, version: &str) -> Result<(), String> {
    verify_binary_version(&receipt.router_path, "aethyme", version)?;
    verify_binary_version(&receipt.engine_path, "aethyme-engine-cli", version)
}

fn verify_binary_version(path: &Path, name: &str, version: &str) -> Result<(), String> {
    let output = Command::new(path)
        .arg("--version")
        .env(crate::storage_ledger::check::ENABLE_ENV, "0")
        .output()
        .map_err(|error| format!("run {} --version: {error}", path.display()))?;
    if !output.status.success() {
        return Err(format!("{name} --version failed"));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.split_whitespace().nth(1) != Some(version) {
        return Err(format!(
            "{name} version does not match manifest {version}: {}",
            stdout.trim()
        ));
    }
    Ok(())
}

fn verify_archive_members(archive: &Path) -> Result<(), String> {
    let output = run_tar(&["-tzf"], archive, None)?;
    let members = output
        .lines()
        .map(|line| line.strip_prefix("./").unwrap_or(line))
        .collect::<Vec<_>>();
    if members != ["aethyme", "aethyme-engine-cli"] {
        return Err(format!(
            "release archive contains unexpected paths: {members:?}"
        ));
    }
    Ok(())
}

fn run_tar(args: &[&str], archive: &Path, destination: Option<&Path>) -> Result<String, String> {
    let mut command = Command::new("tar");
    command.args(args).arg(archive);
    if let Some(destination) = destination {
        command.arg("-C").arg(destination);
    }
    let output = command
        .output()
        .map_err(|error| format!("run tar: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "tar failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn inspect_current_broker_schema(compatibility: &ReleaseCompatibility) -> Result<(), String> {
    let cwd =
        std::env::current_dir().map_err(|error| format!("resolve current directory: {error}"))?;
    let database = cwd.join(".aethyme/broker.db");
    if !database.is_file() {
        return Ok(());
    }
    inspect_broker_schema_at(&database, compatibility)
}

fn inspect_broker_schema_at(
    database: &Path,
    compatibility: &ReleaseCompatibility,
) -> Result<(), String> {
    let connection = rusqlite::Connection::open_with_flags(
        database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| format!("inspect broker schema {}: {error}", database.display()))?;
    let schema: i64 = connection
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("read broker schema {}: {error}", database.display()))?;
    let supported = &compatibility.broker_storage;
    if schema < supported.minimum_readable_schema {
        return Err(format!(
            "broker schema {schema} is older than the oldest schema {} the target release reads; run the update outside this repository or choose a compatible release",
            supported.minimum_readable_schema
        ));
    }
    if schema > supported.current_schema {
        // The store's own rule: a newer database opens when its recorded
        // `min_compatible_schema` is within reach of the binary's schema.
        let compatible =
            crate::schema::schema_is_compatible_with(&connection, schema, supported.current_schema)
                .map_err(|error| format!("read broker schema {}: {error}", database.display()))?;
        if !compatible {
            return Err(format!(
                "broker schema {schema} is incompatible with target range {}..={}: its min_compatible_schema is missing or above the target's schema; run the update outside this repository or choose a newer release",
                supported.minimum_readable_schema, supported.current_schema
            ));
        }
    }
    Ok(())
}

fn read_bounded_file(path: &Path, maximum_bytes: u64) -> Result<Vec<u8>, String> {
    let metadata =
        fs::metadata(path).map_err(|error| format!("stat {}: {error}", path.display()))?;
    if metadata.len() > maximum_bytes {
        return Err(format!(
            "{} is {} bytes; limit is {maximum_bytes}",
            path.display(),
            metadata.len()
        ));
    }
    fs::read(path).map_err(|error| format!("read {}: {error}", path.display()))
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|error| format!("read {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| format!("read {}: {error}", path.display()))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn validate_digest(value: &str, label: &str) -> Result<(), String> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(format!("{label} must be a full lowercase SHA-256"));
    }
    Ok(())
}

fn sync_directory(path: &Path) -> Result<(), String> {
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("sync directory {}: {error}", path.display()))
}

fn action_for_installation(
    method: InstallationMethod,
    manager_command: Option<String>,
) -> (UpdateAction, Option<String>) {
    match method {
        InstallationMethod::Homebrew => (
            UpdateAction::RunHomebrewUpgrade,
            Some(manager_command.unwrap_or_else(|| "brew upgrade aethyme".into())),
        ),
        InstallationMethod::Installer => (UpdateAction::ExecuteInstallerUpdate, None),
        InstallationMethod::Cargo => (UpdateAction::ReinstallFromCargo, manager_command),
        InstallationMethod::ManualArchive | InstallationMethod::Unknown => (
            UpdateAction::AdoptInstaller,
            Some(
                "curl -fsSL https://github.com/schiste/Aethyme/releases/latest/download/install.sh | sh"
                    .into(),
            ),
        ),
    }
}

fn archive_plan(
    artifact: &ReleaseArtifact,
    release_base_url: &str,
    version: &str,
) -> UpdateArchive {
    UpdateArchive {
        archive: artifact.archive.clone(),
        url: format!(
            "{}/releases/download/v{version}/{}",
            release_base_url.trim_end_matches('/'),
            artifact.archive
        ),
        sha256: artifact.sha256.clone(),
        size_bytes: artifact.size_bytes,
        target: artifact.target.clone(),
    }
}

/// The router and engine the installer-managed `current` link selects now,
/// as canonical paths inside the managed versions directory, for a running
/// executable that belongs to that managed install. `None` when the
/// executable is not installer-managed (Cargo, Homebrew, archives, tests), the
/// receipt is invalid, or the link resolves to the running executable itself.
/// The caller decides whether the answer is newer than the running build.
pub fn managed_installed_pair(executable: &Path) -> Option<(PathBuf, PathBuf)> {
    let executable = fs::canonicalize(executable).ok()?;
    let (_, receipt) = find_receipt(&executable)?;
    receipt.validate().ok()?;
    let versions = fs::canonicalize(&receipt.versions_dir).ok()?;
    if !executable.starts_with(&versions) {
        return None;
    }
    let router = fs::canonicalize(&receipt.router_path).ok()?;
    let engine = fs::canonicalize(&receipt.engine_path).ok()?;
    if router == executable
        || !router.starts_with(&versions)
        || !router.is_file()
        || !engine.is_file()
        || router.parent() != engine.parent()
    {
        return None;
    }
    Some((router, engine))
}

fn find_receipt(executable: &Path) -> Option<(PathBuf, InstallReceipt)> {
    for ancestor in executable.ancestors().take(6) {
        let path = ancestor.join(INSTALL_RECEIPT_FILENAME);
        if !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path).ok()?;
        let receipt = serde_json::from_slice(&bytes).ok()?;
        return Some((path, receipt));
    }
    None
}

fn is_homebrew_cellar_path(path: &Path) -> bool {
    let components = path
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>();
    components
        .windows(2)
        .any(|pair| pair[0].eq_ignore_ascii_case("cellar") && pair[1] == "aethyme")
}

fn is_cargo_bin_path(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if let Some(cargo_home) = std::env::var_os("CARGO_HOME")
        && parent == PathBuf::from(cargo_home).join("bin")
    {
        return true;
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .is_some_and(|home| parent == home.join(".cargo/bin"))
}

#[cfg(test)]
mod tests {
    use crate::{
        RELEASE_TARGETS, REQUIRED_RELEASE_BINARIES, ReleaseInstaller, release_archive_filename,
    };

    use super::*;

    fn manifest(channel: &str, version: &str) -> Vec<u8> {
        let manifest = ReleaseManifest::new(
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
