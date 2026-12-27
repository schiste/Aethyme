//! Bounded downloads.

use super::*;

pub(super) fn fetch_bounded(url: &str, maximum_bytes: u64) -> Result<Vec<u8>, String> {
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

pub(super) fn download_to(url: &str, destination: &Path) -> Result<(), String> {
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
