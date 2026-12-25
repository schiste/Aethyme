//! What Git and the archives say about a branch right now.

use super::*;

/// Whether a checkout has `refs/heads/<name>` checked out right now, read
/// from Git's own registrations: the primary checkout's `HEAD` and every
/// linked worktree's `HEAD` under the common Git directory, including a
/// branch a rebase or bisect in progress will return to. `None` when they cannot be
/// read, which keeps the branch.
pub(super) fn branch_checked_out_now(repo: &crate::GitRepo, name: &str) -> Option<bool> {
    let common = repo.git_common_dir().ok()?;
    let wanted = format!("refs/heads/{name}");
    let names_branch = |path: &Path| -> Option<bool> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let text = text.trim();
                Some(
                    text.strip_prefix("ref:").map(str::trim) == Some(wanted.as_str())
                        || text == wanted,
                )
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(false),
            Err(_) => None,
        }
    };
    let admin_dirs = std::iter::once(Ok(common.clone())).chain(
        match std::fs::read_dir(common.join("worktrees")) {
            Ok(entries) => entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<Vec<_>>(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(_) => return None,
        },
    );
    for admin in admin_dirs {
        let admin = admin.ok()?;
        for file in ["HEAD", "rebase-merge/head-name", "rebase-apply/head-name"] {
            if names_branch(&admin.join(file))? {
                return Some(true);
            }
        }
        // A bisect returns to the branch it started from, which it records
        // by short name (or as a commit when started detached).
        match std::fs::read_to_string(admin.join("BISECT_START")) {
            Ok(text) if text.trim() == name || text.trim() == wanted => return Some(true),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some(false)
}

/// The session id a finished recovery archive's directory name starts with
/// (`<id>-...`); `None` for an unfinished one (`.partial`) and for any other
/// name.
pub(super) fn archive_owner(name: &str) -> Option<&str> {
    if name.ends_with(".partial") {
        return None;
    }
    name.split_once('-').map(|(owner, _)| owner)
}

/// One slice's listing of the recovery archives, read at the first session
/// that needs it. Used to judge without the lifecycle claim only: a branch it
/// lets go is judged again from a fresh reading before the delete.
#[derive(Default)]
pub(super) struct SliceArchives(pub(super) std::cell::OnceCell<Option<BTreeSet<String>>>);

impl SliceArchives {
    /// Whether a finished archive belongs to `owner`; `None` when the
    /// listing failed.
    pub(super) fn holds(&self, broker: &crate::Broker, owner: &str) -> Option<bool> {
        self.0
            .get_or_init(|| {
                let _span = crate::phase_telemetry::span("merged_branches_archive_listing");
                let mut owners = BTreeSet::new();
                broker.any_archive_owner(|owner| {
                    owners.insert(owner.to_string());
                    false
                })?;
                Some(owners)
            })
            .as_ref()
            .map(|owners| owners.contains(owner))
    }
}
