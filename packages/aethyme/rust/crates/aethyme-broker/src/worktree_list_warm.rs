//! Look up every linked worktree's `.git` in parallel before Git lists them.
//!
//! `git worktree list` checks each registration's `.git` entry one after the
//! other. On a busy external volume each check waits for the disk, so a
//! repository with 468 worktrees took 18 to 25 s to list, past the 15 s limit
//! cleanup gives a Git command.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const THREADS: usize = 16;
/// Fewer registrations are listed faster than the threads would pay off.
const MIN_WORKTREES: usize = 32;
const BUDGET: Duration = Duration::from_secs(5);

/// Ask the filesystem about each registered worktree once. Only speed depends
/// on it: Git makes the same checks itself afterwards. Returns how many were
/// looked up within the budget.
pub(crate) fn warm(common_dir: &Path, deadline: Option<Instant>) -> usize {
    let entries = registered_git_entries(common_dir);
    if entries.len() < MIN_WORKTREES {
        return 0;
    }
    let _span = crate::phase_telemetry::span("git_worktree_list_warm");
    let budget = Instant::now() + BUDGET;
    look_up(entries, deadline.map_or(budget, |limit| limit.min(budget)))
}

fn registered_git_entries(common_dir: &Path) -> Vec<PathBuf> {
    let Ok(registrations) = std::fs::read_dir(common_dir.join("worktrees")) else {
        return Vec::new();
    };
    registrations
        .flatten()
        .filter_map(|registration| {
            let admin = registration.path();
            let entry = std::fs::read_to_string(admin.join("gitdir")).ok()?;
            // A relative entry is relative to its registration.
            Some(admin.join(entry.trim_end_matches(['\r', '\n'])))
        })
        .collect()
}

/// The threads are not joined: a check can block for as long as macOS waits
/// for an answer about a volume, and no caller should wait with it.
fn look_up(entries: Vec<PathBuf>, deadline: Instant) -> usize {
    let entries = Arc::new(entries);
    let next = Arc::new(AtomicUsize::new(0));
    let (sender, looked_up) = mpsc::channel();
    for _ in 0..THREADS {
        let (entries, next, sender) = (entries.clone(), next.clone(), sender.clone());
        std::thread::spawn(move || {
            while Instant::now() < deadline
                && let Some(entry) = entries.get(next.fetch_add(1, Ordering::Relaxed))
            {
                let _ = std::fs::symlink_metadata(entry);
                if sender.send(()).is_err() {
                    break;
                }
            }
        });
    }
    drop(sender);
    let mut done = 0;
    while looked_up
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .is_ok()
    {
        done += 1;
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_up_every_registration_and_stops_at_the_deadline() {
        let common = tempfile::tempdir().unwrap();
        assert_eq!(warm(common.path(), None), 0, "no linked worktrees");
        for index in 0..MIN_WORKTREES {
            let admin = common.path().join(format!("worktrees/w{index}"));
            std::fs::create_dir_all(&admin).unwrap();
            // Half of the checkouts are gone, as prunable ones are.
            let checkout = common.path().join(format!("checkout-{index}"));
            if index % 2 == 0 {
                std::fs::create_dir(&checkout).unwrap();
                std::fs::write(checkout.join(".git"), "gitdir: x\n").unwrap();
            }
            std::fs::write(
                admin.join("gitdir"),
                format!("{}\n", checkout.join(".git").display()),
            )
            .unwrap();
        }
        assert_eq!(warm(common.path(), None), MIN_WORKTREES);
        assert_eq!(warm(common.path(), Some(Instant::now())), 0);
        std::fs::remove_dir_all(common.path().join("worktrees/w0")).unwrap();
        assert_eq!(warm(common.path(), None), 0, "a small repository");
    }

    #[test]
    fn a_relative_registration_is_resolved_from_its_own_folder() {
        let common = tempfile::tempdir().unwrap();
        let admin = common.path().join("worktrees/w");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(admin.join("gitdir"), "../../../w/.git\n").unwrap();
        assert_eq!(
            registered_git_entries(common.path()),
            vec![admin.join("../../../w/.git")]
        );
    }
}
