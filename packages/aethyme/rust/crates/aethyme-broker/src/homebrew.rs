//! Homebrew formula rendering from the validated release manifest.

use crate::ReleaseManifest;
use crate::intel_mac::LAST_INTEL_MAC_VERSION;

const MACOS_ARM_TARGET: &str = "aarch64-apple-darwin";
const LINUX_INTEL_TARGET: &str = "x86_64-unknown-linux-gnu";
const LINUX_ARM_TARGET: &str = "aarch64-unknown-linux-gnu";

pub fn render_homebrew_formula(
    manifest: &ReleaseManifest,
    repository: &str,
) -> Result<String, String> {
    manifest.validate()?;
    if manifest.release_channel != "stable" {
        return Err("Homebrew formulae may only be rendered for stable releases".into());
    }
    validate_repository(repository)?;

    let macos_arm = artifact(manifest, MACOS_ARM_TARGET)?;
    let linux_intel = artifact(manifest, LINUX_INTEL_TARGET)?;
    let linux_arm = artifact(manifest, LINUX_ARM_TARGET)?;
    let release_url = format!(
        "https://github.com/{repository}/releases/download/v{}",
        manifest.version
    );

    Ok(format!(
        r##"# frozen_string_literal: true

# The paired Aethyme router and engine daemon.
class Aethyme < Formula
  desc "Local-first flight control for concurrent AI coding agents"
  homepage "https://github.com/{repository}"
  license "Apache-2.0"

  # Intel Macs: brew refuses before it downloads anything.
  class IntelMacEnded < Requirement
    fatal true
    satisfy(build_env: false) {{ false }}

    def message
      <<~EOS
        Aethyme {version} has no build for Intel Macs: {last_intel} is the last version with one.
        An installed version keeps working (`brew pin aethyme` stops upgrade attempts).
        To run a newer one, build from source in a clone of https://github.com/{repository}:
          cargo install --locked --path packages/aethyme/rust/crates/aethyme-cli
          cargo install --locked --path packages/aethyme/rust/crates/aethyme-engine
      EOS
    end
  end

  on_macos do
    on_arm do
      url "{release_url}/{macos_arm_archive}"
      sha256 "{macos_arm_sha}"
    end

    # A formula needs a URL on every platform; nothing is fetched from this one.
    on_intel do
      url "{release_url}/{macos_arm_archive}"
      sha256 "{macos_arm_sha}"

      depends_on IntelMacEnded
    end
  end

  on_linux do
    on_arm do
      url "{release_url}/{linux_arm_archive}"
      sha256 "{linux_arm_sha}"
    end

    on_intel do
      url "{release_url}/{linux_intel_archive}"
      sha256 "{linux_intel_sha}"
    end
  end

  def install
    bin.install "aethyme", "aethyme-engine-cli"
  end

  test do
    assert_match version.to_s, shell_output("#{{bin}}/aethyme --version")
    assert_match version.to_s, shell_output("#{{bin}}/aethyme-engine-cli --version")
    system bin/"aethyme", "broker", "quick-test"
  end
end
"##,
        repository = repository,
        version = manifest.version,
        last_intel = LAST_INTEL_MAC_VERSION,
        release_url = release_url,
        macos_arm_archive = macos_arm.archive,
        macos_arm_sha = macos_arm.sha256,
        linux_intel_archive = linux_intel.archive,
        linux_intel_sha = linux_intel.sha256,
        linux_arm_archive = linux_arm.archive,
        linux_arm_sha = linux_arm.sha256,
    ))
}

fn artifact<'a>(
    manifest: &'a ReleaseManifest,
    target: &str,
) -> Result<&'a crate::ReleaseArtifact, String> {
    manifest
        .artifact_for_target(target)
        .ok_or_else(|| format!("release manifest has no Homebrew artifact for {target}"))
}

fn validate_repository(repository: &str) -> Result<(), String> {
    let Some((owner, name)) = repository.split_once('/') else {
        return Err("repository must be owner/name".into());
    };
    if owner.is_empty()
        || name.is_empty()
        || name.contains('/')
        || !owner.bytes().all(repository_byte)
        || !name.bytes().all(repository_byte)
    {
        return Err("repository must be a safe GitHub owner/name".into());
    }
    Ok(())
}

fn repository_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
}

#[cfg(test)]
mod tests {
    use crate::{
        RELEASE_TARGETS, REQUIRED_RELEASE_BINARIES, ReleaseArtifact, ReleaseInstaller,
        ReleaseManifest, release_archive_filename,
    };

    use super::*;

    fn manifest(channel: &str) -> ReleaseManifest {
        ReleaseManifest::new(
            "0.2.0",
            "a".repeat(40),
            channel,
            RELEASE_TARGETS
                .iter()
                .enumerate()
                .map(|(index, target)| ReleaseArtifact {
                    archive: release_archive_filename("0.2.0", target),
                    binaries: REQUIRED_RELEASE_BINARIES
                        .iter()
                        .map(|binary| (*binary).to_string())
                        .collect(),
                    sha256: format!("{}", index + 1).repeat(64),
                    size_bytes: 100 + index as u64,
                    target: (*target).to_string(),
                })
                .collect(),
            ReleaseInstaller {
                filename: "install.sh".into(),
                sha256: "f".repeat(64),
                size_bytes: 42,
            },
        )
    }

    #[test]
    fn formula_installs_the_pair_from_each_platform_archive() {
        let formula = render_homebrew_formula(&manifest("stable"), "schiste/Aethyme").unwrap();

        assert!(formula.contains("bin.install \"aethyme\", \"aethyme-engine-cli\""));
        assert_eq!(formula.matches("url \"").count(), 4);
        assert_eq!(formula.matches("sha256 \"").count(), 4);
        // Intel Macs are refused with a reason instead of given a download.
        assert!(!formula.contains("x86_64-apple-darwin"));
        assert!(formula.contains("depends_on IntelMacEnded"));
        assert!(formula.contains("0.8.288 is the last version"));
        assert!(!formula.contains("  version \""));
        // Homebrew users on Linux are glibc; the musl archive serves the
        // installer on musl distributions only.
        for target in RELEASE_TARGETS {
            let archive = release_archive_filename("0.2.0", target);
            assert_eq!(
                formula.contains(&archive),
                !target.ends_with("-musl"),
                "{archive}"
            );
        }
        let linux = &formula[formula.find("on_linux do").unwrap()..];
        assert!(
            linux.find("on_arm do").unwrap() < linux.find("aarch64-unknown-linux-gnu").unwrap()
        );
        assert!(!formula.contains("depends_on arch:"));
        assert!(formula.contains("broker\", \"quick-test"));
    }

    #[test]
    fn formula_rejects_preview_releases_and_unsafe_repositories() {
        assert!(
            render_homebrew_formula(&manifest("beta"), "schiste/Aethyme")
                .unwrap_err()
                .contains("stable")
        );
        assert!(
            render_homebrew_formula(&manifest("stable"), "schiste/Aethyme\"; system(\"bad\")")
                .unwrap_err()
                .contains("safe GitHub")
        );
    }
}
