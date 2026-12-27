//! Strict cooperative generator claims, using the existing supervised host runner.

use crate::collaboration_archive::ObjectDigest;
use crate::{Broker, HostResourceKind, HostResourceRequest, HostResourceRequirement};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use unicode_normalization::UnicodeNormalization;

mod claim_request;
mod paths;

use claim_request::invalid;
pub(crate) use claim_request::request;
#[cfg(test)]
use claim_request::resource_request;
use paths::normalized_path;
use paths::reject_aliases;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error(transparent)]
    Broker(#[from] crate::BrokerOpError),
    #[error(transparent)]
    Git(#[from] crate::GitError),
    #[error(transparent)]
    Store(#[from] crate::BrokerError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("invalid generated-artifact claim: {0}")]
    Invalid(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalized_keys_collide_for_portable_aliases_and_refuse_ambiguous_paths() {
        assert_eq!(
            normalized_path("Generated/Cafe\u{301}.JSON").unwrap(),
            normalized_path("generated/caf\u{e9}.json. ").unwrap()
        );
        for path in [
            "",
            "/absolute",
            "../x",
            "a/../x",
            "a//x",
            "./a",
            "a/",
            "a\\b",
            "C:foo",
            ".git/config",
            ".GIT/config",
            "a/...",
        ] {
            assert!(normalized_path(path).is_err(), "{path:?}");
        }
    }
    #[test]
    fn sessions_share_one_exclusive_key_and_release_requires_ownership() {
        let temp = tempfile::tempdir().unwrap();
        let mut coordinator =
            crate::HostResourceCoordinator::open(&temp.path().join("resources.db")).unwrap();
        let first = resource_request(
            "repository",
            1,
            "/first-worktree",
            "generated/file.json",
            "first",
        );
        let second = resource_request(
            "repository",
            2,
            "/second-worktree",
            "generated/file.json",
            "second",
        );
        assert_ne!(first.worktree_fingerprint, second.worktree_fingerprint);
        assert_eq!(first.resources, second.resources);
        let grant = coordinator.acquire(&first).unwrap();
        assert!(matches!(
            coordinator.acquire(&second),
            Err(crate::HostResourceError::Conflict { .. })
        ));
        assert!(
            coordinator
                .release(&grant.lease.lease_id, grant.lease.generation, "wrong token")
                .is_err()
        );
        assert!(coordinator.acquire(&second).is_err());
        coordinator
            .release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            )
            .unwrap();
        assert!(coordinator.acquire(&second).is_ok());
        let other_repo = resource_request(
            "another-repository",
            3,
            "/third",
            "generated/file.json",
            "third",
        );
        assert!(coordinator.acquire(&other_repo).is_ok());
        let wire = serde_json::to_string(&first).unwrap();
        assert!(!wire.contains("/first-worktree"));
        assert!(first.run_id.starts_with("artifact-session:1:"));
    }

    #[test]
    fn existing_directory_and_symlink_aliases_are_refused() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("directory")).unwrap();
        assert!(reject_aliases(root.path(), "directory").is_err());
        assert!(reject_aliases(root.path(), "new/file.json").is_ok());
        #[cfg(unix)]
        {
            std::fs::write(root.path().join("actual.json"), "{}").unwrap();
            std::os::unix::fs::symlink("actual.json", root.path().join("alias.json")).unwrap();
            assert!(reject_aliases(root.path(), "alias.json").is_err());
            std::fs::hard_link(
                root.path().join("actual.json"),
                root.path().join("hard.json"),
            )
            .unwrap();
            assert!(reject_aliases(root.path(), "actual.json").is_err());
            assert!(reject_aliases(root.path(), "hard.json").is_err());
        }
    }
}
