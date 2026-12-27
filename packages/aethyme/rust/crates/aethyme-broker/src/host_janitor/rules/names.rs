//! Stable names and views of rule values.

use super::*;

impl RuleId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AgentScratch => "agent_scratch",
            Self::DerivedData => "derived_data",
            Self::UserCaches => "user_caches",
            Self::CargoRegistryCache => "cargo_registry_cache",
            Self::CargoRegistrySrc => "cargo_registry_src",
            Self::CargoGitCheckouts => "cargo_git_checkouts",
            Self::TaskOutput => "task_output",
            Self::RustToolchain => "rust_toolchain",
            Self::NodeImage => "node_image",
        }
    }
}

impl Candidate {
    pub fn view(&self) -> CandidateView {
        CandidateView {
            rule: self.rule,
            path: self.path.clone(),
            bytes: self.bytes,
            files: self.files,
        }
    }
}

impl Discovery {
    pub fn skip(&mut self, rule: RuleId, path: &Path, reason: impl Into<String>) {
        self.skipped.push(Skip {
            rule,
            path: path.to_path_buf(),
            reason: reason.into(),
        });
    }
}

impl WalkStop {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Deadline => "pass_budget_exhausted",
            Self::EntryLimit => "walk_entry_limit",
        }
    }
}
