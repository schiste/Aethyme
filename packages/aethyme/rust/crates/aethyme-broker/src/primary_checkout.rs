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

use crate::Session;
pub(crate) use history_writes::primary_history_writes;
use std::path::{Path, PathBuf};

mod branches;
mod edits;
mod history_writes;
mod ignore_rules;
pub(crate) mod shell_reading;
mod warnings;

pub(crate) use branches::adopted_on;
use branches::current_branch;
use branches::default_branch;
pub(crate) use edits::primary_edits;
pub(crate) use edits::primary_root;
use ignore_rules::ignored;
use ignore_rules::is_aethyme_owned;
use ignore_rules::load_ignore_rules;
pub(crate) use warnings::render_edit_warning;
pub(crate) use warnings::render_history_warning;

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

#[derive(Debug)]
struct IgnoreRule {
    matcher: globset::GlobMatcher,
    negated: bool,
    directory_only: bool,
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

    /// Commands as agents write them: the directory is a variable or a
    /// quoted path with a space, and the message is a here-document.
    #[test]
    fn the_directory_a_command_moves_to_decides() {
        let dir = repo(true);
        let root = root(&dir);
        let spaced = root.join("my wt");
        std::fs::create_dir_all(&spaced).unwrap();
        std::fs::write(spaced.join(".git"), "gitdir: elsewhere\n").unwrap();
        let at = root.display();
        for command in [
            format!("P=\"{at}\"; cd \"$P/my wt\" && git commit -m x"),
            format!("P='{at}'\ncd \"${{P}}/wt\" || exit 1\ngit add a; git commit -m x"),
            format!("cd \"{at}/my wt\" && git commit -m x"),
            format!("cd {at}/my\\ wt && git commit -m x"),
            "git -C 'my wt' commit -m x".to_string(),
            // Not known here, so nothing is claimed.
            "cd ~nobody/x && git commit -m x".to_string(),
            "cd \"$ELSEWHERE\" && git commit -m x".to_string(),
            "D=$(pick); cd \"$D\" && git commit -m x".to_string(),
            "cd ~/other && git commit -m x".to_string(),
            // Text, not commands.
            "echo 'a; git commit -m x'".to_string(),
            "cat > note <<'E'\ngit commit -m x\nE\nls".to_string(),
            "ls # git; git commit -m x".to_string(),
        ] {
            assert_eq!(primary_history_writes(&command, &root), [], "{command}");
        }
        for command in [
            format!("P=\"{at}\"; cd wt; cd \"$P/src\" && git commit -m x"),
            "(cd wt && ls); git commit -m x".to_string(),
            "(cd wt && ls) && (git commit -m x)".to_string(),
            "GIT_AUTHOR_DATE=$(date) git commit -m x".to_string(),
            "git commit -m \"$(cat <<'E'\nfix: it (really)\nE\n)\"".to_string(),
            "cat <<E | git commit -F -\nmessage\nE\n".to_string(),
            "git commit -m \"it's; done\"".to_string(),
            format!("cd \"$ELSEWHERE\"; cd {at}; git commit -m x"),
        ] {
            assert_eq!(
                primary_history_writes(&command, &root).len(),
                1,
                "{command}"
            );
        }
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
