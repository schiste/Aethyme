//! Which history-writing Git commands a command line would run in a primary
//! checkout.

use std::path::{Path, PathBuf};

use super::{PrimaryHistoryWrite, current_branch, default_branch, primary_root, shell_reading};

/// `git commit`, `git merge` and `git rebase` in a command line that would run
/// in a primary checkout currently on its default branch.
///
/// `cd <dir>` and `git -C <dir>` move the directory; quotes and variables
/// assigned in the same command are read. It is not a shell: when the
/// directory cannot be told, it says nothing and counts
/// `primary_checkout_commit_unplaced`.
pub(crate) fn primary_history_writes(command: &str, cwd: &Path) -> Vec<PrimaryHistoryWrite> {
    if !command.contains("git") {
        return Vec::new();
    }
    let mut found: Vec<PrimaryHistoryWrite> = Vec::new();
    // One directory per enclosing subshell; `None` when it is not known.
    let mut dirs = vec![Some(cwd.to_path_buf())];
    let home = std::env::var("HOME").ok();
    for segment in shell_reading::segments(command, home.as_deref()) {
        dirs.resize(segment.depth + 1, dirs.last().cloned().flatten());
        let mut words = segment
            .words
            .iter()
            .map(Option::as_deref)
            .skip_while(|word| word.is_some_and(|text| shell_reading::assignment(text).is_some()));
        match words.next().flatten() {
            Some("cd") => {
                let here = dirs.last().cloned().flatten();
                if let Some(last) = dirs.last_mut() {
                    *last = resolve_dir(here.as_deref(), words.next().flatten());
                }
            }
            Some("git") => {
                let here = dirs.last().cloned().flatten();
                let Some((verb, git_dir)) = history_verb(words, here) else {
                    continue;
                };
                let Some(git_dir) = git_dir else {
                    crate::phase_telemetry::add(
                        "primary_checkout_commit_unplaced",
                        std::time::Duration::ZERO,
                    );
                    continue;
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

/// The history-writing subcommand in the words after `git`, and the
/// directory it would run in.
fn history_verb<'a>(
    mut words: impl Iterator<Item = Option<&'a str>>,
    mut dir: Option<PathBuf>,
) -> Option<(&'static str, Option<PathBuf>)> {
    while let Some(word) = words.next() {
        match word? {
            "-C" => dir = resolve_dir(dir.as_deref(), words.next().flatten()),
            "-c" | "--exec-path" | "--namespace" => {
                words.next();
            }
            flag if flag.starts_with('-') => {}
            "commit" => return Some(("commit", dir)),
            "merge" => return Some(("merge", dir)),
            "rebase" => return Some(("rebase", dir)),
            _ => return None,
        }
    }
    None
}

/// `next` seen from `base`. `None` when either is unknown, or `next` is a
/// form only the shell resolves (`~name`, `-`, an option).
fn resolve_dir(base: Option<&Path>, next: Option<&str>) -> Option<PathBuf> {
    let next = next.filter(|next| !next.is_empty() && !next.starts_with(['~', '-']))?;
    if Path::new(next).is_absolute() {
        Some(PathBuf::from(next))
    } else {
        Some(base?.join(next))
    }
}
