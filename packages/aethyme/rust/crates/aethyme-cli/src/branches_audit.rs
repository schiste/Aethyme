//! `aethyme repo branches audit`: a read-only answer to "which of my local
//! branches still hold work that exists nowhere else?".
//!
//! Comparing tip SHAs alone overstates what is at risk: a branch whose PR
//! was squash-merged, or rebased before merging, has a tip the remote never
//! saw although its content landed. Each branch is therefore classified with
//! the evidence that decided it:
//!
//! - `on-remote`: the tip equals a remote branch tip;
//! - `contained`: the tip is an ancestor of a remote branch tip;
//! - `merged-via-pr`: every commit not reachable from the remote is
//!   patch-equivalent (verbatim patch ids) to a commit on the default branch or on
//!   a merged PR's head, or the branch's whole diff matches the PR's squash
//!   commit or the PR head's tree;
//! - `local-only`: some commits match nothing on the remote; they are listed.
//!
//! Remote tips come from `git ls-remote` (no refs move); when that fails the
//! remote-tracking refs are used and the report says so. A remote tip whose
//! objects are not in the local repository cannot prove containment, so the
//! report counts those refs: a `git fetch` may turn a `local-only` verdict
//! into `contained`. Merged PRs are looked up with `gh` only for GitHub
//! remotes and only for branches the local evidence did not settle.
//!
//! Nothing here writes: no fetch, no deletion, and `git status` runs with
//! optional locks disabled so not even the index is refreshed.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

mod classify;
mod commit_facts;
mod git_plumbing;
mod local_branches;
mod options;
mod remote_state;
mod report;
mod worktrees;
use classify::classify;
use commit_facts::{commit_present, describe_commit, patch_id};
use git_plumbing::{git, git_succeeds, git_with_input};
use local_branches::{local_branches, patch_equivalent, unpushed_commits};
use remote_state::{github_slug, merged_prs, remote_state};
use report::{audit, render};
#[cfg(test)]
use worktrees::broker_managed;
use worktrees::worktrees;

/// The broker's integration branch; deleting it breaks the broker.
const INTEGRATION_BRANCH: &str = "aethyme/integration";
/// Branches with more unpushed commits than this are not compared patch by
/// patch; they are reported `local-only` with the count.
const MAX_COMPARED_COMMITS: usize = 500;
/// How many uncovered commits a `local-only` verdict lists.
const MAX_LISTED_COMMITS: usize = 50;

const USAGE: &str =
    "aethyme repo branches audit [<repo_path>] [--remote <name>] [--no-gh] [--json-output]";

/// Run `repo branches <args>`; returns the process exit code.
pub fn run(args: &[String]) -> u8 {
    let Some(action) = args.first() else {
        eprintln!("Error: missing branches action. Usage: {USAGE}");
        return 2;
    };
    if action != "audit" {
        eprintln!("Error: unsupported branches action: {action}. Usage: {USAGE}");
        return 2;
    }
    let options = match Options::parse(&args[1..]) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("Error: {message}. Usage: {USAGE}");
            return 2;
        }
    };
    match audit(&options) {
        Ok(report) => {
            if options.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
            } else {
                print!("{}", render(&report));
            }
            0
        }
        Err(message) => {
            eprintln!("Error: {message}");
            1
        }
    }
}

struct Options {
    repo: PathBuf,
    remote: String,
    use_gh: bool,
    json: bool,
}

// ── git plumbing ────────────────────────────────────────────────────────────

// ── remote state ────────────────────────────────────────────────────────────

struct RemoteState {
    source: String,
    warning: Option<String>,
    default_branch: Option<String>,
    /// Remote branch name -> tip SHA.
    heads: BTreeMap<String, String>,
    /// Tips whose objects exist locally, so ancestry can be tested.
    present: Vec<String>,
    missing_locally: Vec<String>,
}

struct MergedPr {
    number: u64,
    url: String,
    merged_at: String,
    head: String,
    merge_commit: Option<String>,
}

// ── classification ──────────────────────────────────────────────────────────

struct LocalBranch {
    name: String,
    tip: String,
    committed_at: String,
}

struct Context<'a> {
    repo: &'a Path,
    remote: &'a RemoteState,
    default_tip: Option<String>,
    gh_slug: Option<String>,
    gh_status: String,
}

// ── worktrees ───────────────────────────────────────────────────────────────

// ── report ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broker_managed_recognises_the_default_layout() {
        assert!(broker_managed(Path::new(
            "/Users/x/Library/Application Support/Aethyme/worktrees/repo-1234/fix-thing"
        )));
        assert!(!broker_managed(Path::new(
            "/Users/x/Repositories/sp42-phase3"
        )));
    }

    #[test]
    fn options_parse_defaults_and_flags() {
        let options = Options::parse(&[]).expect("defaults");
        assert_eq!(options.remote, "origin");
        assert!(options.use_gh && !options.json);
        let args: Vec<String> = ["repo", "--remote=upstream", "--no-gh", "--json"]
            .iter()
            .map(|arg| (*arg).to_string())
            .collect();
        let options = Options::parse(&args).expect("flags");
        assert_eq!(options.repo, PathBuf::from("repo"));
        assert_eq!(options.remote, "upstream");
        assert!(!options.use_gh && options.json);
        assert!(Options::parse(&["--bogus".to_string()]).is_err());
    }
}
