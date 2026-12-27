use super::*;
use crate::update::{InstallationMethod, InstallationProvenance, build_update_plan};
use crate::{
    RELEASE_TARGETS, REQUIRED_RELEASE_BINARIES, ReleaseArtifact, ReleaseInstaller,
    release_archive_filename,
};

/// A manifest as published: `with_intel` is the layout up to 0.8.288.
fn manifest(version: &str, with_intel: bool) -> ReleaseManifest {
    let mut manifest = ReleaseManifest::new(
        version,
        "a".repeat(40),
        "stable",
        Vec::new(),
        ReleaseInstaller {
            filename: "install.sh".into(),
            sha256: "c".repeat(64),
            size_bytes: 10,
        },
    );
    if with_intel {
        manifest.supported_platforms.push(INTEL_MAC_TARGET.into());
    }
    manifest.artifacts = manifest
        .supported_platforms
        .iter()
        .map(|target| ReleaseArtifact {
            archive: release_archive_filename(version, target),
            binaries: REQUIRED_RELEASE_BINARIES
                .iter()
                .map(ToString::to_string)
                .collect(),
            sha256: "b".repeat(64),
            size_bytes: 123,
            target: target.clone(),
        })
        .collect();
    manifest
}

/// `validate` and the planner are what released updaters run: both must take
/// a release without Intel, and one with it (pinned older version).
#[test]
fn every_platform_plans_with_or_without_an_intel_artifact() {
    assert!(!RELEASE_TARGETS.contains(&INTEL_MAC_TARGET));
    for with_intel in [false, true] {
        let manifest = manifest("0.9.0", with_intel);
        manifest.validate().unwrap();
        let bytes = serde_json::to_vec(&manifest).unwrap();
        for target in RELEASE_TARGETS.iter().copied().chain([INTEL_MAC_TARGET]) {
            let installation = InstallationProvenance {
                method: InstallationMethod::Installer,
                router_path: "aethyme".into(),
                engine_path: None,
                managed_root: None,
                receipt_path: None,
                manager_command: None,
                explanation: "test".into(),
            };
            let plan = build_update_plan(
                &bytes,
                UpdateChannel::Stable,
                installation,
                "0.8.288",
                target,
                "https://example.test",
                "https://example.test/release-manifest.json",
                0,
            );
            if target == INTEL_MAC_TARGET && !with_intel {
                let message = plan.unwrap_err().to_string();
                assert!(message.contains("0.8.288 is the last version"), "{message}");
                assert!(message.contains("keeps working"), "{message}");
                assert!(message.contains("cargo install --locked"), "{message}");
            } else {
                assert_eq!(plan.unwrap().archive.target, target);
            }
        }
    }
}

#[test]
fn the_notice_is_given_once_and_only_to_an_intel_mac_that_is_behind() {
    let state = tempfile::tempdir().unwrap();
    let ended = manifest("0.9.0", false);
    let notice = |manifest: &ReleaseManifest, target, current| {
        notice_once(manifest, target, current, state.path())
    };

    assert_eq!(notice(&ended, "aarch64-apple-darwin", "0.8.288"), None);
    assert_eq!(notice(&ended, INTEL_MAC_TARGET, "0.9.0"), None);
    assert_eq!(
        notice(&manifest("0.9.0", true), INTEL_MAC_TARGET, "0.8.288"),
        None
    );
    let first = notice(&ended, INTEL_MAC_TARGET, "0.8.288").unwrap();
    assert!(first.contains("no build for Intel Macs"), "{first}");
    assert_eq!(notice(&ended, INTEL_MAC_TARGET, "0.8.288"), None);
}
