//! Finding the manifest of a channel.

use super::*;

pub(super) fn resolve_manifest_discovery_url(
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

pub(super) fn preview_manifest_url_from_index(index: &[u8]) -> Result<String, String> {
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
