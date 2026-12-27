//! Build the signed-release payload from completed platform archives.
//!
//! Signing remains a workflow concern; this tool creates the deterministic
//! manifest and standalone checksum assets that are reviewed and signed.

use aethyme_broker::{
    DETACHED_RELEASE_TARGETS, RELEASE_TARGETS, REQUIRED_RELEASE_BINARIES, ReleaseArtifact,
    ReleaseInstaller, ReleaseManifest, release_archive_filename,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

#[path = "release_manifest/manifest.rs"]
mod manifest;
#[path = "release_manifest/options.rs"]
mod options;
#[path = "release_manifest/outputs.rs"]
mod outputs;

use manifest::build_manifest;
use manifest::hash_file;
use options::parse_options;
use outputs::write_outputs;

#[derive(Debug, PartialEq)]
struct Options {
    dist: PathBuf,
    tag: String,
    source_sha: String,
    channel: String,
    output: PathBuf,
}

fn main() {
    if let Err(error) = run(std::env::args().skip(1)) {
        eprintln!("release manifest: {error}");
        std::process::exit(2);
    }
}

fn run(args: impl Iterator<Item = String>) -> Result<(), String> {
    let options = parse_options(args)?;
    let manifest = build_manifest(&options)?;
    write_outputs(&options, &manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Options) {
        let temp = tempfile::tempdir().unwrap();
        let tag = format!("v{}", env!("CARGO_PKG_VERSION"));
        for target in RELEASE_TARGETS.iter().chain(DETACHED_RELEASE_TARGETS) {
            fs::write(
                temp.path()
                    .join(release_archive_filename(env!("CARGO_PKG_VERSION"), target)),
                format!("archive for {target}"),
            )
            .unwrap();
        }
        fs::write(temp.path().join("install.sh"), "#!/bin/sh\n").unwrap();
        let options = Options {
            dist: temp.path().to_path_buf(),
            tag,
            source_sha: "a".repeat(40),
            channel: "stable".into(),
            output: temp.path().join("release-manifest.json"),
        };
        (temp, options)
    }

    #[test]
    fn manifest_covers_every_supported_archive_and_compatibility_boundary() {
        let (_temp, options) = fixture();

        let manifest = build_manifest(&options).unwrap();

        assert_eq!(manifest.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(manifest.source_sha, "a".repeat(40));
        assert_eq!(manifest.release_channel, "stable");
        assert_eq!(manifest.artifacts.len(), RELEASE_TARGETS.len());
        // Released updaters (<= 0.8.24) refuse a manifest listing any non-tarball.
        assert!(
            manifest
                .artifacts
                .iter()
                .all(|artifact| artifact.archive.ends_with(".tar.gz")),
            "{:?}",
            manifest.artifacts
        );
        assert_eq!(
            manifest.required_binaries,
            REQUIRED_RELEASE_BINARIES
                .iter()
                .map(|binary| (*binary).to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(manifest.installer.filename, "install.sh");
        assert_eq!(manifest.installer.sha256.len(), 64);
        assert_eq!(
            manifest.compatibility.engine_protocol,
            aethyme_broker::ENGINE_PROTOCOL_VERSION
        );
        assert_eq!(manifest.compatibility.graph_refresh_plan_schema, 1);
        assert_eq!(
            manifest.compatibility.broker_storage.current_schema,
            aethyme_broker::BROKER_STORAGE_CURRENT_SCHEMA
        );
        for artifact in &manifest.artifacts {
            assert_eq!(artifact.sha256.len(), 64);
            assert_eq!(artifact.binaries, manifest.required_binaries);
        }
    }

    #[test]
    fn outputs_include_manifest_and_standalone_checksums() {
        let (_temp, options) = fixture();
        let manifest = build_manifest(&options).unwrap();

        write_outputs(&options, &manifest).unwrap();

        assert!(options.output.is_file());
        let sums = fs::read_to_string(options.dist.join("SHA256SUMS")).unwrap();
        assert_eq!(
            sums.lines().count(),
            RELEASE_TARGETS.len() + DETACHED_RELEASE_TARGETS.len() + 1
        );
        for target in RELEASE_TARGETS.iter().chain(DETACHED_RELEASE_TARGETS) {
            let archive = release_archive_filename(env!("CARGO_PKG_VERSION"), target);
            assert!(sums.contains(&archive));
            assert!(options.dist.join(format!("{archive}.sha256")).is_file());
        }
        assert!(options.dist.join("install.sh.sha256").is_file());
    }

    #[test]
    fn manifest_rejects_tag_sha_channel_and_archive_drift() {
        let (_temp, mut options) = fixture();
        options.tag = "v9.9.9".into();
        assert!(
            build_manifest(&options)
                .unwrap_err()
                .contains("workspace version")
        );

        let (_temp, mut options) = fixture();
        options.source_sha = "short".into();
        assert!(
            build_manifest(&options)
                .unwrap_err()
                .contains("full 40- or 64")
        );

        let (_temp, mut options) = fixture();
        options.channel = "production".into();
        assert!(
            build_manifest(&options)
                .unwrap_err()
                .contains("stable or preview")
        );

        let (temp, options) = fixture();
        fs::remove_file(temp.path().join(release_archive_filename(
            env!("CARGO_PKG_VERSION"),
            "x86_64-unknown-linux-gnu",
        )))
        .unwrap();
        assert!(build_manifest(&options).unwrap_err().contains("read"));
    }
}
