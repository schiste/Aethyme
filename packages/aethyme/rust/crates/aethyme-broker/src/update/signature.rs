//! Verifying the release manifest signature.

use super::*;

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

pub(super) fn cosign_on_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join("cosign"))
        .find(|candidate| candidate.is_file())
}

/// Verify the downloaded manifest against its Sigstore bundle, or say why it
/// was not verified. Any verification failure refuses the update.
pub(super) fn verify_manifest_signature(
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
