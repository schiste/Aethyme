//! Opt-in repository-local deployment behind a tiny committed bridge.

use crate::agents::render_agents_document;
use crate::artifact::{ensure_no_symlink_in_path, TARGETS};
use crate::bridge::upsert_block;
pub use crate::bridge::{BRIDGE_BEGIN, BRIDGE_BLOCK, BRIDGE_END};
use crate::deploy::{ensure_settings_hook, is_executable, settings_has_hook, SETTINGS_FILE};
use crate::onboarding::{
    expected_onboarding_files, ACT_CLAUDE_PATH, ACT_CODEX_PATH, ONBOARDING_CLAUDE_PATH,
    ONBOARDING_CODEX_PATH,
};
use crate::PLACEHOLDER;
use std::path::{Path, PathBuf};
use std::process::Command;

mod deploy_local;
mod exclude;
mod install;
mod verify;
mod write;

pub use deploy_local::deploy;
pub use deploy_local::deploy_supporting_artifacts;
use exclude::ensure_local_excludes;
#[cfg(test)]
use exclude::exclude_entries;
pub use install::bridge_installed;
pub use install::install_bridge;
pub use install::prepare;
use verify::refuse_tracked_local_targets;
#[cfg(test)]
use verify::tracked_targets;
#[cfg(test)]
use verify::unignored_targets;
pub use verify::verify;
use write::read_optional;
use write::write_file;
use write::write_local_target;

pub const LOCAL_MARKER_PATH: &str = ".aethyme/local/enabled";

pub const LOCAL_POLICY_PATH: &str = ".aethyme/local/AGENTS.md";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAction {
    pub path: String,
    pub action: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_targets_preserve_request_order_and_fail_on_git_errors() {
        let dir = std::env::temp_dir().join(format!("tracked-targets-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let paths = vec!["z".to_owned(), "not tracked".to_owned(), "a".to_owned()];
        assert!(tracked_targets(&dir, &paths).is_err());
        assert!(unignored_targets(&dir, &["a"]).is_err());
        assert!(Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status()
            .unwrap()
            .success());
        for path in &paths {
            std::fs::write(dir.join(path), "").unwrap();
        }
        assert!(Command::new("git")
            .args(["add", "--", "a", "z"])
            .current_dir(&dir)
            .status()
            .unwrap()
            .success());
        assert_eq!(tracked_targets(&dir, &paths).unwrap(), ["z", "a"]);
        std::fs::write(dir.join(".gitignore"), "private").unwrap();
        assert_eq!(unignored_targets(&dir, &["private", "z"]).unwrap(), ["z"]);
        assert_eq!(unignored_targets(&dir, &["a"]).unwrap(), ["a"]);
        assert!(unignored_targets(&dir, &[]).unwrap().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unreadable_policy_is_never_replaced() {
        let dir = std::env::temp_dir().join(format!("bridge-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("AGENTS.md");
        std::fs::write(&path, [255]).unwrap();
        assert!(install_bridge(&dir).unwrap_err().contains("AGENTS.md"));
        assert!(write_local_target(&dir, "AGENTS.md", "replacement", true, false).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), [255]);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read_optional(&path).unwrap(), None);
        std::fs::remove_dir(&dir).unwrap();
    }
    use crate::bridge::{bridge_block_is_valid, strip_appended_bridge};

    /// A local-only deployment's whole claim is that the clone is unchanged, so
    /// every file it writes has to be excluded. A target that is not is not a
    /// cosmetic gap: it appears as an untracked file in someone else's
    /// repository, which is the one outcome this mode exists to prevent.
    #[test]
    fn every_local_only_target_is_excluded_from_the_clone() {
        let entries = exclude_entries();
        let written = [
            ONBOARDING_CLAUDE_PATH,
            ONBOARDING_CODEX_PATH,
            ACT_CLAUDE_PATH,
            ACT_CODEX_PATH,
            LOCAL_MARKER_PATH,
            LOCAL_POLICY_PATH,
            SETTINGS_FILE,
        ]
        .into_iter()
        .chain(
            TARGETS
                .iter()
                .map(|(path, _)| *path)
                .filter(|path| *path != "CLAUDE.md"),
        );
        for path in written {
            assert!(
                entries
                    .iter()
                    .any(|entry| path == entry || path.starts_with(entry.as_str())),
                "local-only deployment writes {path} but nothing excludes it: {entries:?}"
            );
        }
    }

    #[test]
    fn bridge_stripping_requires_the_exact_terminal_block() {
        let generated = "Generated policy.\n";
        let with_bridge = upsert_block(generated, BRIDGE_BEGIN, BRIDGE_END, BRIDGE_BLOCK).unwrap();
        assert_eq!(
            strip_appended_bridge(&with_bridge).as_deref(),
            Some(generated)
        );

        let altered = with_bridge.replace("do not run Aethyme", "probe for Aethyme");
        assert!(!bridge_block_is_valid(&altered));
        assert!(strip_appended_bridge(&altered).is_none());

        let trailing_edit = format!("{with_bridge}extra text\n");
        assert!(!bridge_block_is_valid(&trailing_edit));
        assert!(strip_appended_bridge(&trailing_edit).is_none());
    }

    #[test]
    fn bridge_is_inert_when_marker_is_absent() {
        assert!(BRIDGE_BLOCK.contains("If it does not exist, continue normally"));
        assert!(BRIDGE_BLOCK.contains("do not run Aethyme"));
        assert!(!BRIDGE_BLOCK.contains("command -v"));
    }

    #[test]
    fn managed_blocks_preserve_surrounding_content() {
        let existing =
            "Before\n\n<!-- aethyme-local:begin -->\nold\n<!-- aethyme-local:end -->\n\nAfter\n";
        let updated = upsert_block(existing, BRIDGE_BEGIN, BRIDGE_END, BRIDGE_BLOCK).unwrap();
        assert!(updated.starts_with("Before\n\n"));
        assert!(updated.ends_with("\n\nAfter\n"));
        assert!(updated.contains(BRIDGE_BLOCK));
    }
}
