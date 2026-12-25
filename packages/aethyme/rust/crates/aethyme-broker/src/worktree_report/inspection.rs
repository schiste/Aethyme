//! Inspecting one checkout.

use super::*;

pub(super) fn size_checkout(
    path: &Path,
    record: Option<crate::measurement::SizeRecord>,
    deadline: Option<std::time::Instant>,
) -> Sized {
    match deadline {
        None => Sized {
            usage: tree_usage(path),
            source: SizeSource::Measured,
            measured_at_ms: None,
        },
        Some(deadline) => {
            if let Some(record) = record
                && let Some(inodes) = record.inodes
            {
                return Sized {
                    usage: crate::disk_headroom::DirectoryUsage {
                        bytes: record.bytes,
                        inodes,
                    },
                    source: SizeSource::Recorded,
                    measured_at_ms: Some(record.measured_at_ms),
                };
            }
            match crate::disk_headroom::directory_usage_bounded(path, deadline) {
                Some(usage) => Sized {
                    usage,
                    source: SizeSource::Measured,
                    measured_at_ms: None,
                },
                None => Sized {
                    usage: crate::disk_headroom::DirectoryUsage::default(),
                    source: SizeSource::Unmeasured,
                    measured_at_ms: None,
                },
            }
        }
    }
}

pub(super) fn inspect_checkout(path: &Path, deadline: Option<std::time::Instant>) -> CheckoutState {
    if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
        return not_inspected_checkout();
    }
    let discovered = GitRepo::discover(path);
    if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
        return not_inspected_checkout();
    }
    let Ok(repo) = discovered else {
        return CheckoutState {
            roots: None,
            branch: None,
            idle_days: None,
            work: WorkState::NotACheckout,
        };
    };
    let branch = repo.current_branch().ok();
    if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
        return not_inspected_checkout();
    }
    let repository_root = repo
        .main_root()
        .unwrap_or_else(|_| repo.root().to_path_buf());

    // Untracked build output is not work. Counting it would report every
    // checkout that has ever been built as holding something unique, which is
    // exactly the noise that makes a report like this ignorable.
    let dirty_paths = repo.dirty_paths();
    if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline)
        || dirty_paths.is_err()
    {
        return not_inspected_checkout();
    }
    let dirty = dirty_paths
        .map(|paths| {
            paths
                .iter()
                .filter(|path| {
                    ![
                        "target/",
                        "node_modules/",
                        ".venv/",
                        "dist/",
                        "build/",
                        ".DS_Store",
                    ]
                    .iter()
                    .any(|ignorable| path.contains(ignorable))
                })
                .count()
        })
        .unwrap_or(0);

    let idle_days = repo
        .head_committed_at()
        .ok()
        .filter(|at| *at > 0)
        .map(|at| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs() as i64)
                .unwrap_or(at);
            (now - at).max(0) / 86_400
        });

    if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
        return not_inspected_checkout();
    }
    let work = if dirty > 0 {
        WorkState::Uncommitted { files: dirty }
    } else {
        match repo.commits_not_on_any_remote() {
            Ok(0) => WorkState::Recoverable,
            Ok(commits) => WorkState::Unpushed { commits },
            Err(_) => WorkState::NotInspected,
        }
    };
    CheckoutState {
        roots: Some((repository_root, repo.root().to_path_buf())),
        branch,
        idle_days,
        work,
    }
}

pub(super) fn not_inspected_checkout() -> CheckoutState {
    CheckoutState {
        roots: None,
        branch: None,
        idle_days: None,
        work: WorkState::NotInspected,
    }
}
