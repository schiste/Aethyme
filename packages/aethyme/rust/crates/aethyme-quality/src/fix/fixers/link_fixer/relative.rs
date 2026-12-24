//! Turning an internal URL into a relative path.

use super::{INTERNAL_DOMAINS, LinkFixer};
use std::path::{Component, Path, PathBuf};

/// `path` relative to the directory `base`, lexically: the shared
/// component prefix is dropped and each remaining `base` component
/// becomes `..`. Both inputs are joined onto the same repo root.
pub(super) fn relative_path(path: &Path, base: &Path) -> PathBuf {
    let path: Vec<Component> = path.components().collect();
    let base: Vec<Component> = base.components().collect();
    let common = path.iter().zip(&base).take_while(|(a, b)| a == b).count();
    let mut rel: PathBuf = base[common..]
        .iter()
        .map(|_| Component::ParentDir)
        .collect();
    rel.extend(&path[common..]);
    if rel.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        rel
    }
}

impl LinkFixer {
    /// Port of `_convert_to_relative`.
    pub(super) fn convert_to_relative(
        &self,
        current_file: &Path,
        link_url: &str,
    ) -> Option<String> {
        let mut url = link_url.to_string();
        for protocol in ["http://", "https://", "file://"] {
            if let Some(rest) = url.strip_prefix(protocol) {
                url = rest.to_string();
            }
        }

        for domain in INTERNAL_DOMAINS {
            if url.starts_with(domain) {
                // `url.split("/", 1)`: drop the authority, keep the
                // path. A bare domain with no path is left as-is and
                // then rejected by the leading-slash check below.
                if let Some((_, rest)) = url.split_once('/') {
                    url = format!("/{rest}");
                }
                break;
            }
        }

        if !url.starts_with('/') {
            return None;
        }

        // `repo_path / url.lstrip("/")` — ALL leading slashes stripped.
        let target_path = self.repo_path.join(url.trim_start_matches('/'));
        if !target_path.exists() {
            return None;
        }
        let parent = current_file.parent().unwrap_or(Path::new(""));
        Some(relative_path(&target_path, parent).display().to_string())
    }
}
