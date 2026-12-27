//! The fixture's bare `origin`: found, or created on first use.

use std::path::{Path, PathBuf};

use super::FIXTURE_ORIGIN_DIR;
use super::git::{git, try_git};

/// The branch the primary checkout has out: the repository's default branch.
fn default_branch(repo: &Path) -> String {
    try_git(repo, &["symbolic-ref", "--short", "HEAD"]).unwrap_or_else(|| "main".to_string())
}

fn common_dir(repo: &Path) -> PathBuf {
    let common = PathBuf::from(git(repo, &["rev-parse", "--git-common-dir"]));
    if common.is_absolute() {
        common
    } else {
        repo.join(common)
    }
}

/// The local directory a remote URL names, if it names one.
fn local_remote_path(repo: &Path, url: &str) -> Option<PathBuf> {
    let path = PathBuf::from(url.strip_prefix("file://").unwrap_or(url));
    let path = if path.is_absolute() {
        path
    } else {
        repo.join(path)
    };
    path.is_dir().then_some(path)
}

/// The bare repository behind `repo`'s `origin`, creating one when there is
/// no `origin`. A created remote receives the current default branch, and the
/// local default branch tracks it, so `refs/remotes/origin/<default>` is a
/// configured, fetched upstream as it is in a clone.
///
/// Call it once the fixture's default branch holds everything it should start
/// from: commits made on the local default branch afterwards are not on the
/// remote, as they would not be after a real clone either.
///
/// Panics when `origin` exists but is not a local directory (a GitHub-shaped
/// URL behind a fake `ssh`): such a fixture merges with [`merge_on_remote`]
/// on its own bare path and fetches with its own environment.
pub fn ensure_origin(repo: &Path) -> PathBuf {
    if let Some(url) = try_git(repo, &["remote", "get-url", "origin"]) {
        return local_remote_path(repo, &url).unwrap_or_else(|| {
            panic!(
                "origin {url} is not a local directory; merge with \
                 aethyme_testkit::merge_on_remote on the fixture's bare path"
            )
        });
    }
    let default = default_branch(repo);
    let remote = common_dir(repo).join(FIXTURE_ORIGIN_DIR);
    std::fs::create_dir_all(&remote)
        .unwrap_or_else(|error| panic!("mkdir {}: {error}", remote.display()));
    git(&remote, &["init", "--bare", "-q", "-b", &default]);
    git(
        repo,
        &[
            "remote",
            "add",
            "origin",
            remote.to_str().expect("UTF-8 path"),
        ],
    );
    git(repo, &["push", "-q", "-u", "origin", &default]);
    remote
}
