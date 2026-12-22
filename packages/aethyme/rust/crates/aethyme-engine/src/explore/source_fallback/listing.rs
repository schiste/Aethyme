//! Which files the source search reads, and when it learns about them.
//!
//! Git answers "which files are tracked" from its index in milliseconds. To
//! find untracked files it walks every directory, which on a large repository
//! with cold directory metadata can take longer than the whole search budget.
//! Asked together, the slow answer holds back the fast one, and a late walk
//! left the search with no files at all. They are asked separately here, at
//! the same time: tracked files are searched at once, untracked files when
//! their listing arrives. If it does not arrive within the budget, the search
//! keeps its tracked results and is reported as incomplete.
use std::path::Path;
use std::time::Instant;

use super::{GitListing, git_listing, walk};

/// Which files [`git_listing`] asks Git for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Population {
    /// Tracked files, plus untracked ones Git does not ignore.
    All,
    /// Files in the index, which Git reads without walking the checkout.
    Tracked,
    /// Untracked files Git does not ignore; walks the checkout.
    Untracked,
    /// Prose documents, tracked or not.
    Documents,
    TrackedDocuments,
}

impl Population {
    pub fn arguments(self) -> &'static [&'static str] {
        match self {
            Population::All | Population::Documents => {
                &["--cached", "--others", "--exclude-standard"]
            }
            Population::Tracked | Population::TrackedDocuments => &["--cached"],
            Population::Untracked => &["--others", "--exclude-standard"],
        }
    }
}

/// The outcome of listing and scanning one repository.
pub(super) struct Searched<T> {
    pub scans: Vec<T>,
    pub listed: usize,
    pub source: &'static str,
    pub incomplete_reason: Option<&'static str>,
}

/// List `root` and run `scan` on the files as they become known.
pub(super) fn search<T>(
    root: &Path,
    deadline: Instant,
    scan: impl Fn(&[String]) -> Vec<T>,
) -> Searched<T> {
    search_with(root, deadline, scan, || {
        git_listing(root, deadline, None, Population::Untracked)
    })
}

fn search_with<T>(
    root: &Path,
    deadline: Instant,
    scan: impl Fn(&[String]) -> Vec<T>,
    untracked: impl FnOnce() -> GitListing + Send,
) -> Searched<T> {
    std::thread::scope(|scope| {
        let untracked = scope.spawn(untracked);
        let tracked = {
            let _span = crate::phase_spans::span("explore_list_tracked");
            git_listing(root, deadline, None, Population::Tracked)
        };
        let (paths, reason) = match tracked {
            GitListing::Listed(paths, reason) => (paths, reason),
            GitListing::TimedOut => (Vec::new(), Some("time_budget_exhausted")),
            GitListing::NotARepository => {
                let mut paths = Vec::new();
                let complete = walk(root, root, deadline, &mut paths);
                paths.sort();
                return Searched {
                    scans: scan(&paths),
                    listed: paths.len(),
                    source: "filesystem",
                    incomplete_reason: (!complete).then_some("time_budget_exhausted"),
                };
            }
        };
        let mut searched = Searched {
            scans: scan(&paths),
            listed: paths.len(),
            source: "git",
            incomplete_reason: reason,
        };
        let untracked = {
            let _span = crate::phase_spans::span("explore_wait_untracked");
            untracked.join()
        };
        let late = match untracked {
            Ok(GitListing::Listed(paths, reason)) => {
                searched.scans.extend(scan(&paths));
                searched.listed += paths.len();
                reason
            }
            Ok(GitListing::TimedOut) => Some("time_budget_exhausted"),
            Ok(GitListing::NotARepository) | Err(_) => Some("source_unavailable"),
        };
        searched.incomplete_reason = searched.incomplete_reason.or(late);
        searched
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn repository() -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        for args in [&["init", "-q"][..], &["add", "tracked.rs"]] {
            std::fs::write(repo.path().join("tracked.rs"), "fn a() {}\n").unwrap();
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(repo.path())
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .status();
            assert!(status.unwrap().success());
        }
        std::fs::write(repo.path().join("new.rs"), "fn b() {}\n").unwrap();
        repo
    }

    #[test]
    fn tracked_files_are_searched_when_the_untracked_listing_is_late() {
        let repo = repository();
        let deadline = Instant::now() + Duration::from_secs(30);
        let searched = search_with(repo.path(), deadline, <[_]>::to_vec, || {
            GitListing::TimedOut
        });
        assert_eq!(searched.scans, ["tracked.rs"]);
        assert_eq!(searched.incomplete_reason, Some("time_budget_exhausted"));
    }

    #[test]
    fn untracked_files_are_searched_after_tracked_ones() {
        let repo = repository();
        let deadline = Instant::now() + Duration::from_secs(30);
        let searched = search(repo.path(), deadline, <[_]>::to_vec);
        assert_eq!(searched.scans, ["tracked.rs", "new.rs"]);
        assert_eq!((searched.listed, searched.source), (2, "git"));
        assert_eq!(searched.incomplete_reason, None);
    }
}
