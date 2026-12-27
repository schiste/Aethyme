//! Typed contract for Aethyme release manifests.
//!
//! Release tooling and update consumers share this module so a syntactically
//! valid manifest cannot weaken the paired-binary or compatibility contract.

use crate::{
    BROKER_STORAGE_CURRENT_SCHEMA, BROKER_STORAGE_MINIMUM_SCHEMA, ENGINE_PROTOCOL_VERSION,
    MINIMUM_GIT_VERSION, REPOSITORY_SCHEMA_VERSION,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

mod fields;
mod manifest;
mod validation;

use fields::is_lower_hex;
use fields::required_binaries;
use fields::valid_version;
use fields::validate_digest;

pub const RELEASE_MANIFEST_SCHEMA_VERSION: u32 = 1;

pub const GRAPH_REFRESH_PLAN_SCHEMA_VERSION: u32 = 1;

/// Targets listed in the signed `release-manifest.json`. Every Aethyme binary
/// that can self-update validates that manifest before updating, and binaries
/// up to 0.8.24 require every listed archive to be a `.tar.gz`; a manifest
/// listing a `.zip` would make each of them refuse the release. Keep this set
/// to tarball targets until no supported updater predates zip support.
///
/// Intel Macs are no longer listed (see `intel_mac`). `validate` compares a
/// manifest only with its own `supported_platforms`, never with this list, so
/// updaters accept releases with and without any one target.
pub const RELEASE_TARGETS: &[&str] = &[
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl",
];

/// The native Windows x64 build, shipped as a zip.
pub const WINDOWS_RELEASE_TARGET: &str = "x86_64-pc-windows-msvc";

/// Targets published beside the manifest rather than in it: checksummed in
/// `SHA256SUMS` and signed on their own, but invisible to `aethyme update`.
pub const DETACHED_RELEASE_TARGETS: &[&str] = &[WINDOWS_RELEASE_TARGET];

pub const REQUIRED_RELEASE_BINARIES: &[&str] = &["aethyme", "aethyme-engine-cli"];

/// Return the release archive name for a version and Rust target triple.
/// Windows artifacts are zip files; Unix artifacts remain tarballs.
pub fn release_archive_filename(version: &str, target: &str) -> String {
    let extension = if target == WINDOWS_RELEASE_TARGET {
        "zip"
    } else {
        "tar.gz"
    };
    format!("aethyme-v{version}-{target}.{extension}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseArtifact {
    pub archive: String,
    pub binaries: Vec<String>,
    pub sha256: String,
    pub size_bytes: u64,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseBrokerStorageCompatibility {
    pub current_schema: i64,
    pub minimum_readable_schema: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseCompatibility {
    pub broker_storage: ReleaseBrokerStorageCompatibility,
    pub engine_protocol: u32,
    pub minimum_git_version: String,
    /// Zero means a legacy manifest published before repository schemas were
    /// advertised. New manifests are always generated with the current value.
    #[serde(default)]
    pub repository_schema: u32,
    /// Zero identifies a legacy manifest published before the installed
    /// release unit advertised an embedded graph-refresh capability.
    #[serde(default)]
    pub graph_refresh_plan_schema: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInstaller {
    pub filename: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub artifacts: Vec<ReleaseArtifact>,
    pub compatibility: ReleaseCompatibility,
    pub installer: ReleaseInstaller,
    pub release_channel: String,
    pub required_binaries: Vec<String>,
    pub schema_version: u32,
    pub source_sha: String,
    pub supported_platforms: Vec<String>,
    pub version: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_targets_stay_readable_by_every_released_updater() {
        // Updaters up to 0.8.24 accept only `aethyme-v<version>-<target>.tar.gz`.
        for target in RELEASE_TARGETS {
            assert_eq!(
                release_archive_filename("0.2.0", target),
                format!("aethyme-v0.2.0-{target}.tar.gz"),
                "{target} would make released updaters refuse the manifest"
            );
        }
        assert!(!RELEASE_TARGETS.contains(&WINDOWS_RELEASE_TARGET));
        assert_eq!(
            release_archive_filename("0.2.0", WINDOWS_RELEASE_TARGET),
            "aethyme-v0.2.0-x86_64-pc-windows-msvc.zip"
        );
    }

    fn artifact(target: &str) -> ReleaseArtifact {
        ReleaseArtifact {
            archive: release_archive_filename("0.2.0", target),
            binaries: required_binaries(),
            sha256: "a".repeat(64),
            size_bytes: 42,
            target: target.to_string(),
        }
    }

    fn manifest() -> ReleaseManifest {
        ReleaseManifest::new(
            "0.2.0",
            "b".repeat(40),
            "stable",
            RELEASE_TARGETS
                .iter()
                .map(|target| artifact(target))
                .collect(),
            ReleaseInstaller {
                filename: "install.sh".into(),
                sha256: "c".repeat(64),
                size_bytes: 7,
            },
        )
    }

    #[test]
    fn validates_the_complete_release_contract() {
        let manifest = manifest();
        assert_eq!(
            manifest.compatibility.repository_schema,
            REPOSITORY_SCHEMA_VERSION
        );
        assert_eq!(
            manifest.compatibility.graph_refresh_plan_schema,
            GRAPH_REFRESH_PLAN_SCHEMA_VERSION
        );
        assert_eq!(manifest.validate(), Ok(()));
    }

    #[test]
    fn rejects_an_artifact_that_splits_the_binary_pair() {
        let mut manifest = manifest();
        manifest.artifacts[0].binaries.pop();

        assert!(
            manifest
                .validate()
                .unwrap_err()
                .contains("complete Aethyme binary pair")
        );
    }

    #[test]
    fn rejects_duplicate_missing_or_misnamed_targets() {
        let mut duplicate = manifest();
        duplicate.artifacts[1].target = duplicate.artifacts[0].target.clone();
        assert!(
            duplicate
                .validate()
                .unwrap_err()
                .contains("duplicate artifact target")
        );

        let mut missing = manifest();
        missing.artifacts.pop();
        assert!(
            missing
                .validate()
                .unwrap_err()
                .contains("one artifact per supported")
        );

        let mut misnamed = manifest();
        misnamed.artifacts[0].archive = "router-only.tar.gz".into();
        assert!(misnamed.validate().unwrap_err().contains("expected name"));
    }

    #[test]
    fn rejects_invalid_digests_protocols_and_storage_ranges() {
        let mut invalid = manifest();
        invalid.artifacts[0].sha256 = "NOT-A-DIGEST".into();
        assert!(invalid.validate().unwrap_err().contains("SHA-256"));

        let mut invalid = manifest();
        invalid.compatibility.engine_protocol = 0;
        assert!(invalid.validate().unwrap_err().contains("engine protocol"));

        let mut invalid = manifest();
        invalid.compatibility.broker_storage.minimum_readable_schema =
            invalid.compatibility.broker_storage.current_schema + 1;
        assert!(invalid.validate().unwrap_err().contains("inverted"));
    }

    #[test]
    fn accepts_semantic_preview_versions() {
        let mut preview = manifest();
        preview.version = "0.3.0-preview.1".into();
        preview.release_channel = "preview".into();
        for artifact in &mut preview.artifacts {
            artifact.archive = release_archive_filename(&preview.version, &artifact.target);
        }

        assert_eq!(preview.validate(), Ok(()));
    }
}
