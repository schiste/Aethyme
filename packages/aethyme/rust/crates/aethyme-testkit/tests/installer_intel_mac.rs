//! `install.sh` on Intel Macs, which have no release build after 0.8.288.
//! `uname` and `sysctl` are stubs, so this runs on every Unix host.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// Run the installer on an x86_64 "Mac" against a release that lists only the
/// Apple Silicon archive, and return what it said. It never gets to install:
/// the fake archive is not a tarball.
fn install_on_x86_64_mac(under_rosetta: bool) -> String {
    let temp = aethyme_testkit::tmp_dir();
    let tools = temp.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    let release = temp.path().join("releases/latest/download");
    std::fs::create_dir_all(&release).unwrap();
    std::fs::write(
        release.join("release-manifest.json"),
        r#"{"version":"0.9.0","release_channel":"stable","artifacts":[{"target":"aarch64-apple-darwin","archive":"aethyme-v0.9.0-aarch64-apple-darwin.tar.gz","sha256":"0000000000000000000000000000000000000000000000000000000000000000"}]}"#,
    )
    .unwrap();
    let archive = temp.path().join("releases/download/v0.9.0");
    std::fs::create_dir_all(&archive).unwrap();
    std::fs::write(
        archive.join("aethyme-v0.9.0-aarch64-apple-darwin.tar.gz"),
        "not an archive",
    )
    .unwrap();
    let translated = if under_rosetta { "echo 1" } else { "exit 1" };
    stub(&tools, "sysctl", translated);
    stub(
        &tools,
        "uname",
        "case \"$1\" in -s) echo Darwin ;; -m) echo x86_64 ;; esac",
    );
    let output = Command::new("sh")
        .arg(aethyme_testkit::paths::repo_root().join("install.sh"))
        .arg("--no-verify-signature")
        .env(
            "PATH",
            format!("{}:{}", tools.display(), std::env::var("PATH").unwrap()),
        )
        .env(
            "AETHYME_RELEASE_BASE_URL",
            format!("file://{}", temp.path().display()),
        )
        .env("AETHYME_INSTALL_DIR", temp.path().join("bin"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!temp.path().join("bin").exists());
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stub(directory: &Path, name: &str, body: &str) {
    let path = directory.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn an_intel_mac_is_told_why_and_what_to_do() {
    let said = install_on_x86_64_mac(false);
    for expected in [
        "0.9.0 has no build for Intel Macs",
        "0.8.288 is the last version",
        "keeps working",
        "sh -s -- --version 0.8.288",
        "cargo install --locked --path packages/aethyme/rust/crates/aethyme-cli",
        "cargo install --locked --path packages/aethyme/rust/crates/aethyme-engine",
    ] {
        assert!(said.contains(expected), "missing {expected:?} in {said}");
    }
    // Apple Silicon under Rosetta 2 gets past platform selection to the
    // arm64 archive, which this fixture's checksum then refuses.
    let translated = install_on_x86_64_mac(true);
    assert!(!translated.contains("Intel Macs"), "{translated}");
    assert!(
        translated.contains("SHA-256 mismatch for aethyme-v0.9.0-aarch64-apple-darwin"),
        "{translated}"
    );
}
