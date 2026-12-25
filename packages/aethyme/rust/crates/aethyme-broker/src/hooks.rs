//! Git hook management (`aethyme broker advanced hooks ...`): derived pre-commit
//! gates and the post-commit conflict radar.
//!
//! Hooks are **repo policy**, not broker mechanism — installation is
//! always an explicit `hooks install`, never a side effect of any other
//! command. The installed scripts are thin shims: each is a
//! marker-delimited block embedding the absolute path of the aethyme
//! binary captured at install time, calling back into
//! `aethyme broker hooks pre-commit|post-commit` so the logic stays in
//! this (tested) crate and upgrades with the binary.
//!
//! Placement contract: hooks go in `<git-common-dir>/hooks`, so every
//! linked worktree shares one installation. Ownership contract: a hook
//! file without our marker belongs to the user (or another tool) and is
//! never touched; with our marker, only the marker block is replaced or
//! removed.

use crate::error::BrokerError;
use crate::gates::{GateConfigError, load_gates, select_gates};
use crate::git::{GitError, GitRepo};
use crate::store::BrokerStore;
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

mod hooks_path;
mod install;
mod marker;
mod messages;
mod post_commit;
mod pre_commit;
mod pre_push;
mod protection;
mod shim;
mod snippet;
mod status;

use hooks_path::configured_hooks_dir;
pub use hooks_path::inspect_hooks_path;
pub use install::hooks_dir;
pub use install::install;
pub use install::uninstall;
use marker::only_shebang_left;
use marker::replace_marker_block;
use marker::strip_marker_block;
pub use post_commit::conflict_radar;
pub use post_commit::run_post_commit;
pub use post_commit::session_advisory_notices;
pub use pre_commit::run_pre_commit;
use pre_push::adopt_command;
pub use pre_push::run_pre_push;
use protection::enforce_protected_branch_session;
pub(crate) use protection::protected_branches;
use shim::hook_block;
use shim::hook_invocation;
use shim::hook_parts;
use shim::sh_quote;
use snippet::assigned_binary;
use snippet::contains_hook_invocation;
pub use snippet::snippet;
use status::is_executable;
pub use status::status;

pub const MARKER_BEGIN: &str = "# >>> aethyme hooks >>>";

pub const MARKER_END: &str = "# <<< aethyme hooks <<<";

/// The hooks this module manages, in install/report order.
pub const MANAGED_HOOKS: [&str; 3] = ["pre-commit", "post-commit", "pre-push"];

/// Version of the machine-readable hook snippet contract.
pub const HOOK_SNIPPET_SCHEMA_VERSION: u32 = 1;

/// Only gates this cheap run at commit time: the pre-commit hook must
/// stay in the "instant feedback" budget, and everything heavier belongs
/// to `gates run` / `submit` where caching and cancellation apply.
const PRE_COMMIT_MAX_COST: i64 = 1;

#[derive(Debug, thiserror::Error)]
pub enum HooksError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Store(#[from] BrokerError),
    #[error(transparent)]
    GateConfig(#[from] GateConfigError),
    #[error("hooks i/o at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("unknown hook {hook:?}; expected one of pre-commit, post-commit, or pre-push")]
    InvalidHook { hook: String },
    #[error("failed to replay pre-commit gate {stream}: {source}")]
    ReplayOutput {
        stream: &'static str,
        source: std::io::Error,
    },
    #[error(
        "refusing to install: {path} exists without the aethyme marker — that hook belongs \
         to you (or another tool) and is never clobbered. Move it aside or merge it \
         manually, then re-run `aethyme broker advanced hooks install`."
    )]
    ForeignHook { path: PathBuf },
    #[error(
        "refusing to install: this repository routes hooks through core.hooksPath = \
         {configured:?} (a hook manager like husky?), so scripts written to the default \
         hooks directory would never run. Wire `aethyme broker hooks pre-commit` and \
         `hooks post-commit` into the scripts there yourself, or unset core.hooksPath \
         and re-run `aethyme broker advanced hooks install`."
    )]
    HooksPathOverride { configured: String },
    #[error("commit blocked by Aethyme pre-commit: {0}")]
    GatePolicy(Box<crate::BrokerOpError>),
    #[error(
        "gate {gate} failed (exit {code}) — commit blocked. Fix and retry, or bypass once \
         with `git commit --no-verify`.{unprepared}"
    )]
    GateFailed {
        gate: String,
        code: i32,
        /// Appended when this worktree visibly lacks dependencies the gate
        /// needs. `start` already warns that preparation is not declared, but
        /// that warning arrives before the agent can act on it and is long
        /// forgotten by the time a gate fails at commit time — so the failure
        /// has to carry its own explanation.
        unprepared: String,
    },
    #[error(
        "git commit refused by Aethyme pre-commit:\n\
         broker coordination is active, but protected branch {branch:?} in {worktree:?} is not owned by a live session.\n\
         Your staged changes remain unchanged.\n\
         Inspect: aethyme broker status --json\n\
         Preserve and attribute this work: {adopt_command}"
    )]
    SessionRequired {
        branch: String,
        worktree: String,
        adopt_command: String,
    },
    #[error(
        "git commit refused by Aethyme pre-commit:\n\
         protected branch {branch:?} is {ahead} commit(s) ahead and {behind} commit(s) behind {upstream}; committing on this stale history is unsafe.\n\
         Your staged changes remain unchanged and session {session_id} remains active.\n\
         Inspect: aethyme broker status --json\n\
         Plan recovery: aethyme broker advanced integration reconcile --upstream {upstream} --dry-run"
    )]
    ProtectedBranchDiverged {
        branch: String,
        upstream: String,
        ahead: u64,
        behind: u64,
        session_id: i64,
    },
    #[error("cannot inspect declared worktree preparation safely: {reason}")]
    PreparationInspection { reason: String },
    #[error(
        "git commit refused by Aethyme pre-commit:\n\
         session {session_id} requires declared worktree preparation ({state}): {reason}\n\
         Your staged changes remain unchanged.\n\
         Prepare this exact worktree: aethyme broker submit prepare --session {session_id}"
    )]
    PreparationRequired {
        session_id: i64,
        state: String,
        reason: String,
    },
    #[error(
        "git push refused by Aethyme pre-push:\n\
         enrolled repository is publishing protected ref(s): {refs}.\n\
         Publish your session branch and open a pull request with: aethyme broker push --session <id> --pr\n\
         Or run an explicitly authorized push through: aethyme broker advanced git --session <id> --reason \"<authorization>\" -- push ...\n\
         Emergency break glass (journaled): AETHYME_BROKER_BREAK_GLASS_REASON=\"<reason>\" git push ..."
    )]
    ProtectedPush { refs: String },
}

impl HooksError {
    /// Original non-zero gate exit code when this is a gate failure.
    pub fn exit_code(&self) -> Option<u8> {
        if let Self::GatePolicy(error) = self
            && matches!(**error, crate::BrokerOpError::GatePolicyUntrusted { .. })
        {
            return Some(crate::exit_status::REFUSED);
        }
        let Self::GateFailed { code, .. } = self else {
            return None;
        };
        Some(
            u8::try_from(*code)
                .ok()
                .filter(|code| *code != 0)
                .unwrap_or(1),
        )
    }
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> HooksError + '_ {
    move |source| HooksError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Per-hook outcome state, across install/uninstall/status. Serialized
/// as its lowercase string (the --json contract).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookState {
    /// install: freshly written; status: our marker block is present.
    Installed,
    /// install: existing marker block replaced in place.
    Updated,
    /// status/uninstall: no hook file.
    Absent,
    /// status: a hook file exists without our marker (user-owned).
    Foreign,
    /// status: the Aethyme invocation was found in a hook managed by another
    /// hook manager. The external file is intentionally not owned by us.
    External,
    /// status: an external snippet was found, but its embedded binary path no
    /// longer points at an executable file.
    ExternalStale,
    /// uninstall: marker block removed, user content kept.
    Removed,
    /// uninstall: file deleted — nothing but our block (and a shebang)
    /// remained.
    Deleted,
}

impl HookState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Updated => "updated",
            Self::Absent => "absent",
            Self::Foreign => "foreign",
            Self::External => "external",
            Self::ExternalStale => "external_stale",
            Self::Removed => "removed",
            Self::Deleted => "deleted",
        }
    }
}

impl serde::Serialize for HookState {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// One hook's report line — what install/uninstall/status render.
#[derive(Debug, serde::Serialize)]
pub struct HookReport {
    pub hook: &'static str,
    pub path: String,
    pub state: HookState,
}

/// A copy-pasteable hook-manager fragment and the structured pieces needed by
/// an installer that prefers to compose its own wrapper. `snippet` and the
/// installed marker block share the same invocation renderer below.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HookSnippet {
    pub schema_version: u32,
    pub hook: String,
    pub snippet: String,
    pub binary: String,
    pub subcommand: &'static str,
    pub arguments: Vec<String>,
    pub forwards_hook_arguments: bool,
}

/// Hook names git invokes; an executable file under one of these names is
/// what makes a hooks directory do anything.
const GIT_HOOK_NAMES: [&str; 20] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
];

/// Hook directories a repository may ship for `core.hooksPath` to name.
const SHIPPED_HOOK_DIRS: [&str; 3] = [".husky", ".githooks", ".hooks"];

/// Install scripts a repository may ship to wire its hooks up.
const HOOK_INSTALL_SCRIPTS: [&str; 3] = [
    "scripts/install-git-hooks.sh",
    "scripts/install-hooks.sh",
    "scripts/setup-git-hooks.sh",
];

/// Why a configured `core.hooksPath` runs no hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HooksPathProblem {
    /// The configured path does not exist.
    Missing,
    /// The configured path exists but is not a directory.
    NotADirectory,
    /// The directory holds no executable hook while the repository ships one.
    NoExecutableHooks,
}

/// A `core.hooksPath` that makes git silently skip every hook.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HooksPathFinding {
    /// The value as configured (after git's `~/` expansion).
    pub configured: String,
    /// Config scope that set it: `local`, `global`, `worktree`, `system`.
    pub scope: String,
    /// Where it is set, as git reports it (`file:<path>`).
    pub origin: String,
    /// The path git resolves it to for this checkout.
    pub resolved: String,
    pub problem: HooksPathProblem,
    /// Hook directory this repository ships, when it ships one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shipped_hooks_dir: Option<String>,
    /// Suggested command; never run automatically.
    pub fix: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_block_strip_and_replace_preserve_user_content() {
        let block = hook_block("pre-commit", Path::new("/usr/bin/aethyme")).unwrap();
        let user = format!("#!/bin/sh\necho before\n{block}echo after\n");

        let stripped = strip_marker_block(&user).unwrap();
        assert_eq!(stripped, "#!/bin/sh\necho before\necho after\n");
        assert!(strip_marker_block("#!/bin/sh\necho mine\n").is_none());

        let newer = hook_block("pre-commit", Path::new("/opt/aethyme")).unwrap();
        let replaced = replace_marker_block(&user, &newer);
        assert!(replaced.contains("/opt/aethyme"));
        assert!(!replaced.contains("/usr/bin/aethyme"));
        assert!(replaced.starts_with("#!/bin/sh\necho before\n"));
        assert!(replaced.ends_with("echo after\n"));
        assert_eq!(replaced.matches(MARKER_BEGIN).count(), 1);
    }

    #[test]
    fn binary_path_is_inert_in_the_generated_shim() {
        // The path is embedded in a shell script: `$`, backticks, quotes
        // and backslashes in an install location must never be expanded
        // or executed when the hook runs. Round-trip through a real sh.
        let hostile = r#"/tmp/$(touch pwned)/it's "aethyme" `id` \x"#;
        let quoted = sh_quote(hostile);
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("printf %s {quoted}"))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), hostile);

        let block = hook_block("pre-commit", Path::new(hostile)).unwrap();
        assert!(
            block.contains(&format!("AETHYME={quoted}")),
            "shim embeds the sh-quoted path: {block}"
        );
    }

    #[test]
    fn only_shebang_left_gates_file_deletion() {
        assert!(only_shebang_left("#!/bin/sh\n\n"));
        assert!(only_shebang_left(""));
        assert!(!only_shebang_left("#!/bin/sh\necho user\n"));
    }

    #[test]
    fn snippets_and_managed_shims_share_the_same_invocation() {
        for hook in MANAGED_HOOKS {
            let snippet = snippet(hook, Path::new("/usr/bin/aethyme")).unwrap();
            let block = hook_block(hook, Path::new("/usr/bin/aethyme")).unwrap();
            let invocation = hook_invocation(hook).unwrap();
            assert!(snippet.snippet.contains(&invocation));
            assert!(block.contains(&invocation));
            assert_eq!(snippet.hook, hook);
            assert_eq!(snippet.subcommand, "broker hooks");
            assert_eq!(snippet.arguments, vec![hook.to_string()]);
        }
    }

    #[test]
    fn unknown_snippet_hook_is_rejected() {
        let Err(HooksError::InvalidHook { hook }) = snippet("commit-msg", Path::new("aethyme"))
        else {
            panic!("unknown hooks must not receive a plausible command");
        };
        assert_eq!(hook, "commit-msg");
    }

    #[test]
    fn external_detection_ignores_comments_and_reads_embedded_binary() {
        assert!(!contains_hook_invocation(
            "# aethyme broker hooks pre-commit\necho no\n",
            "pre-commit"
        ));
        let text = "AETHYME='/missing/aethyme'\n    \"$AETHYME\" broker hooks pre-commit\n";
        assert!(contains_hook_invocation(text, "pre-commit"));
        assert_eq!(
            assigned_binary(text),
            Some(PathBuf::from("/missing/aethyme"))
        );
    }
}
