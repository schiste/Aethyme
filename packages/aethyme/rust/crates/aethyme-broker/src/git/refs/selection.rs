//! One bounded Git config observation per remote choice, with the original
//! individual reads for unsupported configurations and constrained deadlines.
use super::*;

impl GitRepo {
    pub(crate) fn push_selection_config(&self, branch: &str) -> Option<[Option<String>; 3]> {
        if active_git_deadline().is_some() || branch.is_empty() {
            return None;
        }
        let settings = capture_bounded_git_config(&self.root).ok()?;
        // Git canonicalizes section and variable names, preserving subsection
        // case. Never lowercase the branch. Last definition wins, even empty.
        let get = |key: &str| {
            settings
                .iter()
                .rev()
                .find(|e| e.key == key)
                .map(|e| e.value.trim_end().to_owned())
                .filter(|v| !v.is_empty())
        };
        Some([
            get(&format!("branch.{branch}.pushremote")),
            get("remote.pushdefault"),
            get(&format!("branch.{branch}.remote")),
        ])
    }
}
