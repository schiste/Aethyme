//! An optional repository-configured place for session worktrees.
//!
//! ```toml
//! [worktrees]
//! root = "/Volumes/T7/aethyme-worktrees"
//! min_free_bytes = 8589934592
//! sparse_paths = ["packages/aethyme"]
//! ```
//!
//! The default stays the per-user host-state root. A configured root
//! supersedes it only while it is usable on this machine; because the key is
//! committed, a machine without that path simply keeps the default. The file
//! is read under the same rule as `[promote]`: the copy committed on the
//! fetched default branch, else the main checkout's working tree.

use std::path::{Path, PathBuf};

mod availability;
mod location_config;
mod paths;

pub use availability::base_unavailable_reason;
#[cfg(test)]
pub(crate) use availability::base_unavailable_reason_with_volumes;
pub use availability::unavailable_configured_location;
use paths::canonical_prefix;
use paths::validate_sparse_paths;

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorktreeLocationConfig {
    /// Directory holding one subdirectory per repository. It must already
    /// exist: the broker never creates it, so an unmounted drive cannot be
    /// silently replaced by an empty directory on the boot disk.
    pub root: Option<PathBuf>,
    /// Free space the root must keep before a new session is placed there.
    /// Defaults to the headroom a gate needs to start.
    pub min_free_bytes: Option<u64>,
    /// Maximum registered linked checkouts, across all placement roots.
    /// Omission means 32; explicit zero disables this allocation guard.
    pub max_checkouts: Option<u32>,
    /// Tracked repository-relative directories to include in newly created
    /// session worktrees. An empty list keeps the existing full-checkout
    /// behavior; explicit `start --path` leases are added to this cone.
    #[serde(default)]
    pub sparse_paths: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_base_is_unavailable_and_is_not_created() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("drive/worktrees");
        let reason = base_unavailable_reason(&base).unwrap();
        assert!(reason.contains("does not exist"), "{reason}");
        assert!(
            !base.exists(),
            "checking availability must not create the root"
        );
    }

    #[test]
    fn an_existing_base_is_available() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(base_unavailable_reason(tmp.path()), None);
    }

    /// An unplugged drive leaves `/Volumes/<name>` absent, or a stale directory
    /// on the startup disk. Either must read as unavailable.
    #[test]
    fn a_volume_that_is_not_a_separate_mount_is_unavailable() {
        let tmp = tempfile::tempdir().unwrap();
        let volumes = tmp.path().join("Volumes");
        std::fs::create_dir_all(volumes.join("T7/worktrees")).unwrap();
        let reason =
            base_unavailable_reason_with_volumes(&volumes.join("T7/worktrees"), &volumes).unwrap();
        assert!(reason.contains("not a mounted volume"), "{reason}");

        let reason =
            base_unavailable_reason_with_volumes(&volumes.join("Gone/worktrees"), &volumes)
                .unwrap();
        assert!(reason.contains("not mounted"), "{reason}");
    }

    #[test]
    fn the_section_parses_and_defaults_its_free_space_floor() {
        let config = WorktreeLocationConfig::from_config_text(
            "[worktrees]\nroot = \"/Volumes/T7/aethyme-worktrees\"\n",
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            config.root.as_deref(),
            Some(Path::new("/Volumes/T7/aethyme-worktrees"))
        );
        assert_eq!(
            config.min_free_bytes(),
            crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES
        );
        assert_eq!(config.max_checkouts(), 32);
        assert!(config.sparse_paths.is_empty());
        assert_eq!(
            WorktreeLocationConfig::from_config_text("schema = 1\n").unwrap(),
            None
        );
    }

    #[test]
    fn sparse_paths_are_literal_relative_directories_and_normalize_trailing_slashes() {
        let config = WorktreeLocationConfig::from_config_text(
            "[worktrees]\nsparse_paths = [\"packages/aethyme/\", \"docs\"]\n",
        )
        .unwrap()
        .unwrap();
        assert_eq!(config.sparse_paths, vec!["packages/aethyme", "docs"]);

        for invalid in [
            "/absolute",
            "../outside",
            "packages//aethyme",
            "packages/.git/config",
            "packages/*",
            "C:/worktree",
        ] {
            let text = format!("[worktrees]\nsparse_paths = [{invalid:?}]\n");
            assert!(
                WorktreeLocationConfig::from_config_text(&text).is_err(),
                "accepted unsafe sparse path {invalid:?}"
            );
        }
    }

    #[test]
    fn a_relative_or_unknown_key_is_refused() {
        assert!(
            WorktreeLocationConfig::from_config_text("[worktrees]\nroot = \"worktrees\"\n")
                .unwrap_err()
                .contains("absolute")
        );
        assert!(WorktreeLocationConfig::from_config_text("[worktrees]\npath = \"/x\"\n").is_err());
    }
}
