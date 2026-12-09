//! Warn an agent, at the moment it happens, that it is editing or committing
//! in a repository's primary checkout instead of a broker session worktree.
//!
//! Everything here is classification from the filesystem: no subprocess and no
//! database. The hook calls it on every pre-tool event, so the common answer
//! (a linked worktree, a path outside any repository, a command that is not a
//! history write) costs a handful of `stat` calls. Only a path that really is
//! in an enrolled primary checkout goes on to the one session lookup that
//! tells an adopted session (legitimate) from a stray edit.
//!
//! A primary checkout is a directory whose `.git` is a directory. A linked
//! worktree has a `.git` file, which is why session worktrees (and Claude
//! Code's own) are never reported. Enrolment is the `.aethyme` directory the
//! plugin shim already uses to decide whether the hook speaks at all.

use std::path::{Path, PathBuf};

use crate::Session;

/// A path the agent is about to write inside a primary checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PrimaryEdit {
    pub(crate) root: PathBuf,
    pub(crate) relative: String,
}

/// A history-writing git command about to run in a primary checkout that is on
/// its default branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PrimaryHistoryWrite {
    pub(crate) root: PathBuf,
    pub(crate) verb: &'static str,
    pub(crate) branch: String,
}

/// The root of the enrolled primary checkout containing `path`, if any.
///
/// The nearest ancestor with a `.git` entry decides: a directory means a
/// primary checkout, a file means a linked worktree (or submodule), which is
/// not this module's concern.
pub(crate) fn primary_root(path: &Path) -> Option<PathBuf> {
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        let git = ancestor.join(".git");
        match std::fs::symlink_metadata(&git) {
            Ok(meta) if meta.is_dir() => {
                return ancestor.join(".aethyme").is_dir().then(|| {
                    std::fs::canonicalize(ancestor).unwrap_or_else(|_| ancestor.to_path_buf())
                });
            }
            Ok(_) => return None,
            Err(_) => {}
        }
    }
    None
}

/// Write targets that sit in an enrolled primary checkout and are neither
/// Aethyme's own files nor gitignored scratch.
pub(crate) fn primary_edits(targets: &[PathBuf]) -> Vec<PrimaryEdit> {
    let mut found: Vec<PrimaryEdit> = Vec::new();
    let mut ignore_cache: Vec<(PathBuf, Vec<IgnoreRule>)> = Vec::new();
    for target in targets {
        if !target.is_absolute() {
            continue;
        }
        let Some(root) = primary_root(target) else {
            continue;
        };
        // Compare against the canonical root: the target may name a symlinked
        // spelling of it, or a file that does not exist yet.
        let Some(relative) = relative_to_root(target, &root) else {
            continue;
        };
        if is_aethyme_owned(&relative) {
            continue;
        }
        let index = match ignore_cache.iter().position(|(cached, _)| *cached == root) {
            Some(index) => index,
            None => {
                ignore_cache.push((root.clone(), load_ignore_rules(&root)));
                ignore_cache.len() - 1
            }
        };
        if ignored(&ignore_cache[index].1, &relative) {
            continue;
        }
        let edit = PrimaryEdit { root, relative };
        if !found.contains(&edit) {
            found.push(edit);
        }
    }
    found
}

/// Express `target` relative to the canonical `root`, resolving the deepest
/// existing ancestor first so a symlinked or not-yet-created path still maps.
fn relative_to_root(target: &Path, root: &Path) -> Option<String> {
    let mut missing: Vec<&std::ffi::OsStr> = Vec::new();
    let mut existing = target;
    let canonical = loop {
        if let Ok(canonical) = std::fs::canonicalize(existing) {
            break canonical;
        }
        missing.push(existing.file_name()?);
        existing = existing.parent()?;
    };
    let mut full = canonical;
    full.extend(missing.iter().rev());
    let relative = full.strip_prefix(root).ok()?;
    let text = relative.to_string_lossy().replace('\\', "/");
    (!text.is_empty()).then_some(text)
}

/// Paths Aethyme itself writes into the checkout.
fn is_aethyme_owned(relative: &str) -> bool {
    let first = relative.split('/').next().unwrap_or_default();
    first == ".aethyme" || first == ".git"
}

#[derive(Debug)]
struct IgnoreRule {
    matcher: globset::GlobMatcher,
    negated: bool,
    directory_only: bool,
}

/// `.gitignore` at the root plus `.git/info/exclude`, read in-process.
///
/// A deliberately small reading of gitignore: anchoring, directory-only
/// patterns, negation and last-match-wins, for the two root-level files that
/// cover scratch directories in practice. Nested `.gitignore` files and global
/// excludes are not consulted; the failure is a warning on a file that git
/// would ignore, never silence on one it tracks.
fn load_ignore_rules(root: &Path) -> Vec<IgnoreRule> {
    let mut rules = Vec::new();
    for file in [root.join(".git/info/exclude"), root.join(".gitignore")] {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        rules.extend(text.lines().filter_map(parse_ignore_line));
    }
    rules
}

fn parse_ignore_line(line: &str) -> Option<IgnoreRule> {
    let line = line.trim_end();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (negated, line) = match line.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, line),
    };
    let (directory_only, line) = match line.strip_suffix('/') {
        Some(rest) => (true, rest),
        None => (false, line),
    };
    if line.is_empty() {
        return None;
    }
    let anchored = line.starts_with('/') || line.contains('/');
    let line = line.strip_prefix('/').unwrap_or(line);
    let pattern = if anchored {
        line.to_string()
    } else {
        format!("**/{line}")
    };
    let matcher = globset::GlobBuilder::new(&pattern)
        .literal_separator(true)
        .build()
        .ok()?
        .compile_matcher();
    Some(IgnoreRule {
        matcher,
        negated,
        directory_only,
    })
}

/// Whether `relative` (a file) is ignored: the last rule matching the path or
/// any directory above it decides.
fn ignored(rules: &[IgnoreRule], relative: &str) -> bool {
    if rules.is_empty() {
        return false;
    }
    let parts: Vec<&str> = relative.split('/').collect();
    let mut verdict = false;
    for rule in rules {
        let hit = (0..parts.len()).any(|index| {
            let is_file = index + 1 == parts.len();
            if rule.directory_only && is_file {
                return false;
            }
            rule.matcher.is_match(parts[..=index].join("/"))
        });
        if hit {
            verdict = !rule.negated;
        }
    }
    verdict
}

/// Whether a live session was adopted on this checkout. Such a session is
/// legitimate work in the primary checkout, so nothing is said.
pub(crate) fn adopted_on(sessions: &[Session], root: &Path) -> bool {
    sessions.iter().any(|session| {
        if session.status.is_closed() {
            return false;
        }
        let worktree = Path::new(&session.worktree_path);
        let worktree = std::fs::canonicalize(worktree).unwrap_or_else(|_| worktree.to_path_buf());
        worktree == root
    })
}

/// `git commit`, `git merge` and `git rebase` in a command line that would run
/// in a primary checkout currently on its default branch.
///
/// The command is read the way a human would: segments split on `;`, `&&`,
/// `||`, `|` and newlines; `cd <dir>` and `git -C <dir>` move the directory.
/// It does not try to be a shell parser; it errs towards silence on anything
/// it cannot read.
pub(crate) fn primary_history_writes(command: &str, cwd: &Path) -> Vec<PrimaryHistoryWrite> {
    if !command.contains("git") {
        return Vec::new();
    }
    let mut found: Vec<PrimaryHistoryWrite> = Vec::new();
    let mut dir = cwd.to_path_buf();
    for segment in command.split(['\n', ';', '|', '&']) {
        let mut tokens = segment
            .split_whitespace()
            .map(|token| token.trim_matches(|c| c == '"' || c == '\''))
            .skip_while(|token| token.contains('=') && !token.starts_with('-'));
        match tokens.next() {
            Some("cd") => {
                if let Some(next) = tokens.next() {
                    dir = resolve_dir(&dir, next);
                }
            }
            Some("git") => {
                let mut git_dir = dir.clone();
                let mut subcommand = None;
                while let Some(token) = tokens.next() {
                    match token {
                        "-C" => {
                            if let Some(next) = tokens.next() {
                                git_dir = resolve_dir(&git_dir, next);
                            }
                        }
                        "-c" | "--exec-path" | "--namespace" => {
                            tokens.next();
                        }
                        flag if flag.starts_with('-') => {}
                        verb => {
                            subcommand = Some(verb);
                            break;
                        }
                    }
                }
                let verb = match subcommand {
                    Some("commit") => "commit",
                    Some("merge") => "merge",
                    Some("rebase") => "rebase",
                    _ => continue,
                };
                let Some(root) = primary_root(&git_dir) else {
                    continue;
                };
                let Some(branch) = current_branch(&root) else {
                    continue;
                };
                if branch != default_branch(&root) {
                    continue;
                }
                let write = PrimaryHistoryWrite { root, verb, branch };
                if !found.contains(&write) {
                    found.push(write);
                }
            }
            _ => {}
        }
    }
    found
}

fn resolve_dir(base: &Path, next: &str) -> PathBuf {
    let next = Path::new(next);
    if next.is_absolute() {
        next.to_path_buf()
    } else {
        base.join(next)
    }
}

/// The branch `HEAD` names, read from `.git/HEAD`. `None` when detached.
fn current_branch(root: &Path) -> Option<String> {
    let head = std::fs::read_to_string(root.join(".git/HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_string)
}

/// The default branch from `origin/HEAD` when a clone recorded it, else
/// whichever of `main` and `master` exists.
fn default_branch(root: &Path) -> String {
    if let Ok(head) = std::fs::read_to_string(root.join(".git/refs/remotes/origin/HEAD"))
        && let Some(name) = head.trim().strip_prefix("ref: refs/remotes/origin/")
    {
        return name.to_string();
    }
    for candidate in ["main", "master"] {
        if root.join(".git/refs/heads").join(candidate).is_file() {
            return candidate.to_string();
        }
    }
    "main".to_string()
}

/// The warning for an edit in a primary checkout.
pub(crate) fn render_edit_warning(edits: &[PrimaryEdit]) -> String {
    let files = edits
        .iter()
        .take(3)
        .map(|edit| format!("`{}`", edit.relative))
        .collect::<Vec<_>>()
        .join(", ");
    let more = edits.len().saturating_sub(3);
    let files = if more > 0 {
        format!("{files} and {more} more")
    } else {
        files
    };
    format!(
        "Aethyme warning: {files} is in this repository's PRIMARY checkout ({}), not in a \
broker session worktree. Edits here are invisible to other sessions and, once committed or \
left dirty, hold the main-checkout sync and strand the work.\n\
Next: aethyme broker start --task \"<task>\" --short-name \"<short name>\" (or `--reuse` to \
continue an existing session), then make this edit under the worktree it reports. If you \
mean to work in this checkout, register that with `aethyme broker start --adopt --task \
\"<task>\" --short-name \"<short name>\"`.",
        edits[0].root.display()
    )
}

/// The stronger warning for a history write on the primary checkout's default
/// branch.
pub(crate) fn render_history_warning(writes: &[PrimaryHistoryWrite]) -> String {
    let first = &writes[0];
    let verbs = writes
        .iter()
        .map(|write| format!("git {}", write.verb))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Aethyme WARNING: `{verbs}` is about to run in this repository's PRIMARY checkout ({}) \
on its default branch `{}`. A commit made here leaves the main-checkout sync holding with \
`local_commits` indefinitely and is not on any session branch or pull request.\n\
Do this instead: aethyme broker start --task \"<task>\" --short-name \"<short name>\" (or \
`--reuse`), apply the change in the worktree it reports, and commit there. If the commit \
already exists here, cherry-pick it into a session branch, say so in your report, and leave \
restoring the primary checkout to its owner. If this checkout is meant to be a session, \
register it with `aethyme broker start --adopt --task \"<task>\" --short-name \"<short name>\"`.",
        first.root.display(),
        first.branch
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository root: `.git` directory, `.aethyme` directory, a
    /// `.gitignore`, and a linked-worktree-shaped subdirectory.
    fn repo(enrolled: bool) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join(".git/refs/heads")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(root.join(".git/refs/heads/main"), "0\n").unwrap();
        if enrolled {
            std::fs::create_dir(root.join(".aethyme")).unwrap();
        }
        std::fs::write(root.join(".gitignore"), "/scratch/\n*.log\n!keep.log\n").unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("wt/src")).unwrap();
        std::fs::write(root.join("wt/.git"), "gitdir: elsewhere\n").unwrap();
        dir
    }

    fn root(dir: &tempfile::TempDir) -> PathBuf {
        std::fs::canonicalize(dir.path()).unwrap()
    }

    #[test]
    fn a_file_in_the_primary_checkout_is_classified_with_its_relative_path() {
        let dir = repo(true);
        let target = root(&dir).join("src/lib.rs");
        let edits = primary_edits(std::slice::from_ref(&target));
        assert_eq!(
            edits,
            vec![PrimaryEdit {
                root: root(&dir),
                relative: "src/lib.rs".into()
            }]
        );
    }

    #[test]
    fn a_linked_worktree_is_never_the_primary_checkout() {
        let dir = repo(true);
        let target = root(&dir).join("wt/src/lib.rs");
        assert!(primary_edits(&[target]).is_empty());
    }

    #[test]
    fn a_repository_that_is_not_enrolled_is_not_reported() {
        let dir = repo(false);
        assert!(primary_edits(&[root(&dir).join("src/lib.rs")]).is_empty());
    }

    #[test]
    fn a_path_outside_every_repository_is_not_reported() {
        let dir = tempfile::tempdir().unwrap();
        let target = std::fs::canonicalize(dir.path()).unwrap().join("note.txt");
        assert!(primary_edits(&[target]).is_empty());
    }

    #[test]
    fn aethyme_owned_and_gitignored_paths_are_not_reported() {
        let dir = repo(true);
        let root = root(&dir);
        for relative in [
            ".aethyme/run/state.json",
            ".git/config",
            "scratch/build/out.txt",
            "debug.log",
            "src/deep/trace.log",
        ] {
            assert!(
                primary_edits(&[root.join(relative)]).is_empty(),
                "{relative} should be exempt"
            );
        }
        // Negation re-includes a file, and a directory-only rule does not
        // swallow a file that merely shares its name.
        assert_eq!(primary_edits(&[root.join("keep.log")]).len(), 1);
        assert_eq!(primary_edits(&[root.join("src/scratch")]).len(), 1);
    }

    #[test]
    fn a_new_file_in_a_new_directory_still_maps_to_the_checkout() {
        let dir = repo(true);
        let edits = primary_edits(&[root(&dir).join("docs/new/page.md")]);
        assert_eq!(edits[0].relative, "docs/new/page.md");
    }

    fn session(worktree: &Path, status: crate::SessionStatus) -> Session {
        Session {
            id: 1,
            worktree_path: worktree.to_string_lossy().into_owned(),
            branch: "agent/x".into(),
            origin: crate::SessionOrigin::Adopted,
            status,
            cleanup_state: crate::SessionCleanupState::Open,
            closed_at: None,
            cleanup_completed_at: None,
            task: None,
            diff_base: None,
            adoption_base: None,
            adopted_head: None,
            accepted_session_head: None,
            accepted_integration_commit: None,
            accepted_integration_tree: None,
            accepted_queue_entry_id: None,
            accepted_at: None,
            repository_contract: None,
            pid: None,
            command: None,
            log_path: None,
            exit_code: None,
            created_at: 0,
            updated_at: 0,
            last_activity_at: 0,
            agent_identity: None,
            repository_name: None,
            tab_name: None,
            ai_provider: None,
            short_name: None,
        }
    }

    #[test]
    fn a_live_session_adopted_on_the_checkout_is_legitimate() {
        let dir = repo(true);
        let root = root(&dir);
        let adopted = session(&root, crate::SessionStatus::Active);
        assert!(adopted_on(&[adopted], &root));
        let other = session(&root.join("wt"), crate::SessionStatus::Active);
        assert!(!adopted_on(&[other], &root));
        let closed = session(&root, crate::SessionStatus::Closed);
        assert!(!adopted_on(&[closed], &root));
    }

    #[test]
    fn commit_merge_and_rebase_on_the_default_branch_are_found() {
        let dir = repo(true);
        let root = root(&dir);
        for (command, verb) in [
            ("git commit -m x", "commit"),
            ("git add -A && git commit -am x", "commit"),
            ("FOO=1 git merge feature", "merge"),
            ("git -c core.x=1 rebase main", "rebase"),
            ("git -C src commit --amend", "commit"),
        ] {
            let found = primary_history_writes(command, &root);
            assert_eq!(found.len(), 1, "{command}");
            assert_eq!(found[0].verb, verb, "{command}");
            assert_eq!(found[0].branch, "main");
        }
        assert_eq!(
            primary_history_writes("cd src && git commit -m x", &root).len(),
            1
        );
    }

    #[test]
    fn other_commands_other_branches_and_worktrees_are_not_found() {
        let dir = repo(true);
        let root = root(&dir);
        for command in [
            "git status",
            "git log --oneline",
            "echo git commit",
            "git push origin main",
            "ls",
        ] {
            assert!(
                primary_history_writes(command, &root).is_empty(),
                "{command}"
            );
        }
        assert!(primary_history_writes("git commit -m x", &root.join("wt")).is_empty());
        assert!(primary_history_writes("git -C wt commit -m x", &root).is_empty());
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/feature\n").unwrap();
        assert!(primary_history_writes("git commit -m x", &root).is_empty());
        std::fs::write(root.join(".git/HEAD"), "0123abc\n").unwrap();
        assert!(primary_history_writes("git commit -m x", &root).is_empty());
    }

    #[test]
    fn the_default_branch_follows_origin_head_when_recorded() {
        let dir = repo(true);
        let root = root(&dir);
        std::fs::create_dir_all(root.join(".git/refs/remotes/origin")).unwrap();
        std::fs::write(
            root.join(".git/refs/remotes/origin/HEAD"),
            "ref: refs/remotes/origin/trunk\n",
        )
        .unwrap();
        // HEAD is `main`, the default is `trunk`: not the default branch.
        assert!(primary_history_writes("git commit -m x", &root).is_empty());
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/trunk\n").unwrap();
        assert_eq!(primary_history_writes("git commit -m x", &root).len(), 1);
    }
}
