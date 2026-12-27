//! Explicit project enrollment and committed-descriptor binding for the
//! experimental Local identity profile (plan §5.2–5.4; D10–D12).
//!
//! A descriptor printed by `enroll` is only a proposal. It becomes this
//! clone's trusted local mapping only after its exact path is named by the
//! committed config, the operator confirms its RecordId, and its anchor is
//! independently present in this store's retained archive. The canonical
//! `proj-<base32>` key written by `collab enroll` preserves that enrollment's
//! ProjectId; other local keys remain opaque store names.

use super::{Failure, Output};
use crate::collaboration_archive::{self as archive, CommitOid, ObjectDigest};
use crate::collaboration_gc;
use crate::collaboration_identity_store::{self as identity_store, ApprovedProjectBinding};
use crate::collaboration_state::{
    CollaborationRoot, CollaborationStore, ProjectKey, locate_for_repository, open_for_repository,
};
use aethyme_contracts::experimental_v0::project_identity::{
    PROJECT_DESCRIPTOR_PATH, ProjectDescriptor, ProjectId, ProjectIdentityError,
};
use aethyme_contracts::experimental_v0::{
    EntryKind, FileIdentityTransition, RecordId, SourceSnapshot, SourceSnapshotId,
    advance_file_identities,
};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};
use sha2::Digest;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

mod bind;
mod committed;
mod committed_file;
mod descriptor;
mod enroll;
mod persist;

use bind::bind_with_root;
pub(super) use committed::committed_config_toml;
pub(super) use committed::committed_enrollment;
pub(super) use committed::is_ancestor;
use committed::retain_anchor;
pub(super) use committed_file::committed_regular_file;
use descriptor::bind;
use descriptor::write_descriptor;
pub(super) use enroll::command;
#[cfg(test)]
use enroll::enroll;
use persist::BindingPersistRequest;
use persist::persist_binding;

const MAX_POLICY_BYTES: usize = 1024 * 1024;

const DESCRIPTOR_SETTING: &str = "descriptor";

const CONFIG_PATH: &str = ".aethyme/config.toml";

const CONFIRM_NEXT: &str = "commit the descriptor and its exact [collaboration] descriptor pointer, then run `aethyme collab project bind --confirm <record-id>`";

#[cfg(test)]
fn bind_at_root(
    main_root: &Path,
    worktree: &Path,
    rest: &[&str],
    root: &CollaborationRoot,
) -> Result<Output, Failure> {
    bind_with_root(main_root, worktree, rest, Some(root))
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::{CONFIG_PATH, PROJECT_DESCRIPTOR_PATH, bind_at_root, enroll};
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use crate::collaboration_archive::{self as archive, CommitOid};
    use crate::collaboration_capture::{
        self as capture, CaptureOutcome, CapturePolicy, CaptureReceipt, CaptureRequest,
        OperationId, RetentionBoundary,
    };
    use crate::collaboration_identity_store::{self as identity_store, ApprovedProjectBinding};
    use crate::collaboration_state::{CollaborationRoot, CollaborationStore, ProjectKey};
    use aethyme_contracts::experimental_v0::SourceSnapshotId;

    pub(crate) type FixtureError = String;

    /// Enrollment state before its proposed descriptor and pointer are
    /// committed. The fixture exists to drive real bind refusals without
    /// manufacturing an approved row.
    pub(crate) struct PendingProjectFixture {
        pub(crate) repo: tempfile::TempDir,
        _host: tempfile::TempDir,
        pub(crate) store: CollaborationStore,
        pub(crate) root: CollaborationRoot,
        pub(crate) descriptor_record_id: String,
    }

    impl PendingProjectFixture {
        pub(crate) fn new() -> Result<Self, FixtureError> {
            let repo = tempfile::tempdir().map_err(|error| error.to_string())?;
            let host = tempfile::tempdir().map_err(|error| error.to_string())?;
            let key = ProjectKey::parse("pending-project").map_err(|error| error.to_string())?;
            std::fs::create_dir_all(repo.path().join(".aethyme"))
                .map_err(|error| error.to_string())?;
            std::fs::write(
                repo.path().join(CONFIG_PATH),
                format!(
                    "[collaboration]\ncapture = \"required\"\nproject = \"{}\"\n",
                    key.as_str()
                ),
            )
            .map_err(|error| error.to_string())?;
            std::fs::write(repo.path().join("a.txt"), b"anchor\n")
                .map_err(|error| error.to_string())?;
            git(repo.path(), &["init", "-q", "-b", "main"])?;
            git(repo.path(), &["add", "-A"])?;
            git(repo.path(), &["commit", "-q", "-m", "pending anchor"])?;
            let anchor_commit =
                archive::pin_commit(repo.path(), "HEAD").map_err(|error| error.to_string())?;
            let root = CollaborationRoot::under_host_state(host.path());
            let mut store =
                CollaborationStore::open(&root, &key, &[]).map_err(|error| error.to_string())?;
            capture_anchor(&mut store, repo.path(), &anchor_commit, "pending-anchor")?;
            let enrolled = enroll(
                repo.path(),
                &["--commit", anchor_commit.as_str(), "--write"],
            )
            .map_err(|failure| format!("project enroll failed: {}", failure.message))?;
            let descriptor_record_id = enrolled
                .0
                .get("descriptor_record_id")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| "project enroll returned no descriptor RecordId".to_string())?
                .to_string();
            Ok(Self {
                repo,
                _host: host,
                store,
                root,
                descriptor_record_id,
            })
        }

        pub(crate) fn write_working_pointer(&self, pointer: &str) -> Result<(), FixtureError> {
            let config = format!(
                "[collaboration]\ncapture = \"required\"\nproject = \"{}\"\ndescriptor = \"{}\"\n",
                self.store.project().as_str(),
                pointer
            );
            std::fs::write(self.repo.path().join(CONFIG_PATH), config)
                .map_err(|error| error.to_string())
        }

        pub(crate) fn commit_pointer(&self, pointer: &str) -> Result<CommitOid, FixtureError> {
            self.write_working_pointer(pointer)?;
            git(self.repo.path(), &["add", "-A"])?;
            git(
                self.repo.path(),
                &["commit", "-q", "-m", "commit descriptor pointer"],
            )?;
            archive::pin_commit(self.repo.path(), "HEAD").map_err(|error| error.to_string())
        }

        pub(crate) fn bind(&self, record_id: &str) -> Result<(), FixtureFailure> {
            bind_at_root(
                self.repo.path(),
                self.repo.path(),
                &["--confirm", record_id],
                &self.root,
            )
            .map(|_| ())
            .map_err(|failure| FixtureFailure {
                code: failure.code,
                exit: failure.exit,
            })
        }
    }

    pub(crate) struct FixtureFailure {
        pub(crate) code: String,
        pub(crate) exit: u8,
    }

    /// A real local enrollment/binding fixture. It drives the same `enroll`
    /// and `bind` command functions as the public CLI and owns an isolated
    /// repository plus host-state root.
    pub(crate) struct BoundProjectFixture {
        pub(crate) repo: tempfile::TempDir,
        pub(crate) host: tempfile::TempDir,
        pub(crate) store: CollaborationStore,
        pub(crate) binding: ApprovedProjectBinding,
        pub(crate) anchor_commit: CommitOid,
        pub(crate) bootstrap_commit: CommitOid,
        pub(crate) bootstrap_snapshot: SourceSnapshotId,
    }

    impl BoundProjectFixture {
        pub(crate) fn new() -> Result<Self, FixtureError> {
            let repo = tempfile::tempdir().map_err(|error| error.to_string())?;
            let host = tempfile::tempdir().map_err(|error| error.to_string())?;
            let key = ProjectKey::parse("fixture-project").map_err(|error| error.to_string())?;
            std::fs::create_dir_all(repo.path().join(".aethyme"))
                .map_err(|error| error.to_string())?;
            std::fs::write(
                repo.path().join(".aethyme/config.toml"),
                format!(
                    "[collaboration]\ncapture = \"required\"\nproject = \"{}\"\n",
                    key.as_str()
                ),
            )
            .map_err(|error| error.to_string())?;
            std::fs::write(repo.path().join("a.txt"), b"anchor\n")
                .map_err(|error| error.to_string())?;
            git(repo.path(), &["init", "-q", "-b", "main"])?;
            git(repo.path(), &["add", "-A"])?;
            git(repo.path(), &["commit", "-q", "-m", "fixture anchor"])?;
            let anchor_commit =
                archive::pin_commit(repo.path(), "HEAD").map_err(|error| error.to_string())?;

            let root = CollaborationRoot::under_host_state(host.path());
            let mut store =
                CollaborationStore::open(&root, &key, &[]).map_err(|error| error.to_string())?;
            capture_anchor(&mut store, repo.path(), &anchor_commit, "fixture-anchor")?;

            let enroll_args = ["--commit", anchor_commit.as_str(), "--write"];
            let enrolled = enroll(repo.path(), &enroll_args)
                .map_err(|failure| format!("project enroll failed: {}", failure.message))?;
            let descriptor_record_id = enrolled
                .0
                .get("descriptor_record_id")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| "project enroll returned no descriptor RecordId".to_string())?
                .to_string();
            std::fs::write(
                repo.path().join(".aethyme/config.toml"),
                format!(
                    "[collaboration]\ncapture = \"required\"\nproject = \"{}\"\ndescriptor = \"{}\"\n",
                    key.as_str(), PROJECT_DESCRIPTOR_PATH
                ),
            )
            .map_err(|error| error.to_string())?;
            git(repo.path(), &["add", "-A"])?;
            git(
                repo.path(),
                &["commit", "-q", "-m", "fixture project binding"],
            )?;
            let bootstrap_commit =
                archive::pin_commit(repo.path(), "HEAD").map_err(|error| error.to_string())?;
            let bootstrap_snapshot = archive::snapshot_of_commit(repo.path(), &bootstrap_commit)
                .map_err(|error| error.to_string())?
                .id();
            let bind_args = ["--confirm", descriptor_record_id.as_str()];
            bind_at_root(repo.path(), repo.path(), &bind_args, &root)
                .map_err(|failure| format!("project bind failed: {}", failure.message))?;
            let binding = identity_store::resolve_approved_project_binding(&store)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "project bind did not persist an approved binding".to_string())?;
            Ok(Self {
                repo,
                host,
                store,
                binding,
                anchor_commit,
                bootstrap_commit,
                bootstrap_snapshot,
            })
        }

        pub(crate) fn repo_path(&self) -> &Path {
            self.repo.path()
        }

        pub(crate) fn store(&self) -> &CollaborationStore {
            &self.store
        }

        pub(crate) fn commit_file(
            &mut self,
            path: &str,
            bytes: &[u8],
        ) -> Result<CommitOid, FixtureError> {
            let destination = self.repo.path().join(path);
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            std::fs::write(destination, bytes).map_err(|error| error.to_string())?;
            git(self.repo.path(), &["add", "--", path])?;
            git(
                self.repo.path(),
                &["commit", "-q", "-m", "fixture file update"],
            )?;
            archive::pin_commit(self.repo.path(), "HEAD").map_err(|error| error.to_string())
        }

        pub(crate) fn capture_operation(
            &mut self,
            operation_id: &str,
            base: &CommitOid,
            result: &CommitOid,
        ) -> Result<CaptureReceipt, FixtureError> {
            let operation_id =
                OperationId::parse(operation_id).map_err(|error| error.to_string())?;
            let request = CaptureRequest {
                operation_id,
                repository: self.repo.path().to_path_buf(),
                base: base.clone(),
                result: result.clone(),
                policy: CapturePolicy::Required,
                retention: RetentionBoundary::UntilReleased,
            };
            match capture::capture(&mut self.store, &request).map_err(|error| error.to_string())? {
                CaptureOutcome::Acknowledged(receipt) => Ok(receipt),
                CaptureOutcome::Incomplete { code, detail, .. } => {
                    Err(format!("capture was incomplete ({code}): {detail}"))
                }
            }
        }

        pub(crate) fn clone_and_bind(&self) -> Result<Self, FixtureError> {
            let repo = tempfile::tempdir().map_err(|error| error.to_string())?;
            let host = tempfile::tempdir().map_err(|error| error.to_string())?;
            git_clone(self.repo.path(), repo.path())?;
            let root = CollaborationRoot::under_host_state(host.path());
            let key = self.store.project().clone();
            let mut store =
                CollaborationStore::open(&root, &key, &[]).map_err(|error| error.to_string())?;
            capture_anchor(
                &mut store,
                repo.path(),
                &self.anchor_commit,
                "fixture-clone-anchor",
            )?;
            let descriptor_record_id = self.binding.descriptor_record_id().as_str().to_string();
            let bind_args = ["--confirm", descriptor_record_id.as_str()];
            bind_at_root(repo.path(), repo.path(), &bind_args, &root)
                .map_err(|failure| format!("clone project bind failed: {}", failure.message))?;
            let binding = identity_store::resolve_approved_project_binding(&store)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "clone bind did not persist an approved binding".to_string())?;
            let bootstrap_commit =
                archive::pin_commit(repo.path(), "HEAD").map_err(|error| error.to_string())?;
            let bootstrap_snapshot = archive::snapshot_of_commit(repo.path(), &bootstrap_commit)
                .map_err(|error| error.to_string())?
                .id();
            Ok(Self {
                repo,
                host,
                store,
                binding,
                anchor_commit: self.anchor_commit.clone(),
                bootstrap_commit,
                bootstrap_snapshot,
            })
        }

        /// Clones this fixture's repository (same origin URL), returns it to
        /// the pre-descriptor anchor, and enrolls and binds it on its own.
        /// No descriptor is shared, so it is a separate project even though
        /// its source and origin are identical (plan T03: no implicit merge).
        pub(crate) fn clone_and_enroll_independently(&self) -> Result<Self, FixtureError> {
            let repo = tempfile::tempdir().map_err(|error| error.to_string())?;
            let host = tempfile::tempdir().map_err(|error| error.to_string())?;
            git_clone(self.repo.path(), repo.path())?;
            git(
                repo.path(),
                &["checkout", "-q", "-B", "main", self.anchor_commit.as_str()],
            )?;
            let root = CollaborationRoot::under_host_state(host.path());
            let key = self.store.project().clone();
            let mut store =
                CollaborationStore::open(&root, &key, &[]).map_err(|error| error.to_string())?;
            capture_anchor(
                &mut store,
                repo.path(),
                &self.anchor_commit,
                "fixture-independent-anchor",
            )?;
            let enroll_args = ["--commit", self.anchor_commit.as_str(), "--write"];
            let enrolled = enroll(repo.path(), &enroll_args).map_err(|failure| {
                format!("independent project enroll failed: {}", failure.message)
            })?;
            let descriptor_record_id = enrolled
                .0
                .get("descriptor_record_id")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| "project enroll returned no descriptor RecordId".to_string())?
                .to_string();
            std::fs::write(
                repo.path().join(".aethyme/config.toml"),
                format!(
                    "[collaboration]\ncapture = \"required\"\nproject = \"{}\"\ndescriptor = \"{}\"\n",
                    key.as_str(), PROJECT_DESCRIPTOR_PATH
                ),
            )
            .map_err(|error| error.to_string())?;
            git(repo.path(), &["add", "-A"])?;
            git(
                repo.path(),
                &["commit", "-q", "-m", "independent project binding"],
            )?;
            let bootstrap_commit =
                archive::pin_commit(repo.path(), "HEAD").map_err(|error| error.to_string())?;
            let bootstrap_snapshot = archive::snapshot_of_commit(repo.path(), &bootstrap_commit)
                .map_err(|error| error.to_string())?
                .id();
            let bind_args = ["--confirm", descriptor_record_id.as_str()];
            bind_at_root(repo.path(), repo.path(), &bind_args, &root).map_err(|failure| {
                format!("independent project bind failed: {}", failure.message)
            })?;
            let binding = identity_store::resolve_approved_project_binding(&store)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| {
                    "independent bind did not persist an approved binding".to_string()
                })?;
            Ok(Self {
                repo,
                host,
                store,
                binding,
                anchor_commit: self.anchor_commit.clone(),
                bootstrap_commit,
                bootstrap_snapshot,
            })
        }
    }

    fn capture_anchor(
        store: &mut CollaborationStore,
        repo: &Path,
        anchor: &CommitOid,
        operation_id: &str,
    ) -> Result<(), FixtureError> {
        let request = CaptureRequest {
            operation_id: OperationId::parse(operation_id).map_err(|error| error.to_string())?,
            repository: PathBuf::from(repo),
            base: anchor.clone(),
            result: anchor.clone(),
            policy: CapturePolicy::Required,
            retention: RetentionBoundary::UntilReleased,
        };
        match capture::capture(store, &request).map_err(|error| error.to_string())? {
            CaptureOutcome::Acknowledged(_) => Ok(()),
            CaptureOutcome::Incomplete { code, detail, .. } => {
                Err(format!("anchor capture was incomplete ({code}): {detail}"))
            }
        }
    }

    fn git(repo: &Path, args: &[&str]) -> Result<String, FixtureError> {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=Aethyme Fixture",
                "-c",
                "user.email=fixture@aethyme.invalid",
            ])
            .args(args)
            .current_dir(repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    fn git_clone(source: &Path, destination: &Path) -> Result<(), FixtureError> {
        let output = Command::new("git")
            .args([
                "-c",
                "protocol.file.allow=always",
                "clone",
                "--quiet",
                "--no-hardlinks",
            ])
            .arg(source)
            .arg(destination)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "git clone failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod binding_tests {
    use super::test_support::{BoundProjectFixture, PendingProjectFixture};
    use super::{PROJECT_DESCRIPTOR_PATH, bind_at_root, enroll};
    use crate::collaboration_identity_store;
    use crate::collaboration_state::CollaborationRoot;
    use std::process::Command;

    fn git(repo: &std::path::Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=Aethyme Fixture",
                "-c",
                "user.email=fixture@aethyme.invalid",
            ])
            .args(args)
            .current_dir(repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn binding_count(store: &crate::collaboration_state::CollaborationStore) -> i64 {
        store
            .read_connection()
            .query_row("SELECT count(*) FROM local_project_bindings", [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    #[test]
    fn enrollment_refuses_over_profile_file_count_before_writing_descriptor() {
        use aethyme_contracts::experimental_v0::project_identity::MAX_DESCRIPTOR_FILES;

        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
        git(repo.path(), &["init", "-q", "-b", "main"]);
        for index in 0..=MAX_DESCRIPTOR_FILES {
            std::fs::write(
                repo.path().join(format!("file-{index:04}.txt")),
                b"small source file\n",
            )
            .unwrap();
        }
        git(repo.path(), &["add", "--all"]);
        git(
            repo.path(),
            &["commit", "-q", "-m", "oversized descriptor fixture"],
        );
        let commit = git(repo.path(), &["rev-parse", "HEAD"]);
        let error = enroll(repo.path(), &["--commit", &commit, "--write"]).unwrap_err();

        assert_eq!(error.code, "descriptor_too_many_files");
        assert!(
            !repo.path().join(PROJECT_DESCRIPTOR_PATH).exists(),
            "refused enrollment must not write the proposed descriptor"
        );
    }

    #[test]
    fn malformed_confirmation_is_usage_and_never_creates_approval() {
        let fixture = PendingProjectFixture::new().unwrap();
        fixture.commit_pointer(PROJECT_DESCRIPTOR_PATH).unwrap();
        let error = fixture.bind("not-a-record-id").unwrap_err();
        assert_eq!(error.code, "usage");
        assert_eq!(error.exit, crate::exit_status::USAGE);
        assert_eq!(binding_count(&fixture.store), 0);
        assert!(
            collaboration_identity_store::resolve_approved_project_binding(&fixture.store)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn mismatched_descriptor_confirmation_is_refused_without_approval() {
        let fixture = PendingProjectFixture::new().unwrap();
        fixture.commit_pointer(PROJECT_DESCRIPTOR_PATH).unwrap();
        let wrong = format!("sha256:{}", "0".repeat(64));
        let error = fixture.bind(&wrong).unwrap_err();
        assert_eq!(error.code, "descriptor_confirmation_mismatch");
        assert_eq!(binding_count(&fixture.store), 0);
    }

    #[test]
    fn an_uncommitted_descriptor_pointer_does_not_authorize_binding() {
        let fixture = PendingProjectFixture::new().unwrap();
        fixture
            .write_working_pointer(PROJECT_DESCRIPTOR_PATH)
            .unwrap();
        let error = fixture.bind(&fixture.descriptor_record_id).unwrap_err();
        assert_eq!(error.code, "descriptor_pointer_missing");
        assert_eq!(binding_count(&fixture.store), 0);
    }

    #[test]
    fn a_committed_tampered_descriptor_pointer_is_refused() {
        let fixture = PendingProjectFixture::new().unwrap();
        fixture
            .commit_pointer(".aethyme/other-project.json")
            .unwrap();
        let error = fixture.bind(&fixture.descriptor_record_id).unwrap_err();
        assert_eq!(error.code, "descriptor_pointer_mismatch");
        assert_eq!(binding_count(&fixture.store), 0);
    }

    #[test]
    fn exact_binding_confirmation_is_idempotent() {
        let fixture = BoundProjectFixture::new().unwrap();
        let record_id = fixture.binding.descriptor_record_id().as_str().to_string();
        let root = CollaborationRoot::under_host_state(fixture.host.path());
        let output = bind_at_root(
            fixture.repo.path(),
            fixture.repo.path(),
            &["--confirm", &record_id],
            &root,
        )
        .unwrap();
        assert_eq!(output.0["status"], "already_bound");
        assert_eq!(binding_count(&fixture.store), 1);
    }

    #[test]
    fn approved_binding_survives_pointer_removal_and_conflicting_rebind_refuses() {
        let fixture = BoundProjectFixture::new().unwrap();
        let original_id = fixture.binding.descriptor_record_id().as_str().to_string();
        let original_project = fixture.binding.project_id().as_str().to_string();
        std::fs::write(
            fixture.repo.path().join(".aethyme/config.toml"),
            format!(
                "[collaboration]\ncapture = \"required\"\nproject = \"{}\"\n",
                fixture.store.project().as_str()
            ),
        )
        .unwrap();
        git(fixture.repo.path(), &["add", "-A"]);
        git(
            fixture.repo.path(),
            &["commit", "-q", "-m", "remove descriptor pointer"],
        );
        let resolved =
            collaboration_identity_store::resolve_approved_project_binding(&fixture.store)
                .unwrap()
                .expect("approval is anchored to the committed binding, not the current pointer");
        assert_eq!(resolved.descriptor_record_id().as_str(), original_id);
        let removed_pointer = bind_at_root(
            fixture.repo.path(),
            fixture.repo.path(),
            &["--confirm", &original_id],
            &CollaborationRoot::under_host_state(fixture.host.path()),
        )
        .unwrap_err();
        assert_eq!(removed_pointer.code, "descriptor_pointer_missing");

        std::fs::remove_file(fixture.repo.path().join(PROJECT_DESCRIPTOR_PATH)).unwrap();
        std::fs::write(
            fixture.repo.path().join("replacement.txt"),
            b"new descriptor anchor\n",
        )
        .unwrap();
        git(fixture.repo.path(), &["add", "-A"]);
        git(
            fixture.repo.path(),
            &[
                "commit",
                "-q",
                "-m",
                "prepare replacement descriptor anchor",
            ],
        );
        let replacement_anchor = git(fixture.repo.path(), &["rev-parse", "HEAD"]);
        let enrolled = enroll(
            fixture.repo.path(),
            &["--commit", &replacement_anchor, "--write"],
        )
        .unwrap();
        let replacement_id = enrolled.0["descriptor_record_id"].as_str().unwrap();
        assert_ne!(replacement_id, original_id);
        std::fs::write(
            fixture.repo.path().join(".aethyme/config.toml"),
            format!(
                "[collaboration]\ncapture = \"required\"\nproject = \"{}\"\ndescriptor = \"{}\"\n",
                fixture.store.project().as_str(),
                PROJECT_DESCRIPTOR_PATH
            ),
        )
        .unwrap();
        git(fixture.repo.path(), &["add", "-A"]);
        git(
            fixture.repo.path(),
            &["commit", "-q", "-m", "attempt conflicting descriptor"],
        );
        let error = bind_at_root(
            fixture.repo.path(),
            fixture.repo.path(),
            &["--confirm", replacement_id],
            &CollaborationRoot::under_host_state(fixture.host.path()),
        )
        .unwrap_err();
        assert_eq!(error.code, "project_binding_conflict");
        let still_approved =
            collaboration_identity_store::resolve_approved_project_binding(&fixture.store)
                .unwrap()
                .unwrap();
        assert_eq!(still_approved.project_id().as_str(), original_project);
        assert_eq!(still_approved.descriptor_record_id().as_str(), original_id);
    }

    #[test]
    fn a_corrupt_bootstrap_transition_is_a_typed_binding_refusal() {
        let mut fixture = BoundProjectFixture::new().unwrap();
        fixture
            .store
            .connection()
            .execute(
                "UPDATE local_project_bindings SET bootstrap_transition_sha256=?1",
                ["0".repeat(64)],
            )
            .unwrap();
        let record_id = fixture.binding.descriptor_record_id().as_str().to_string();
        let error = bind_at_root(
            fixture.repo.path(),
            fixture.repo.path(),
            &["--confirm", &record_id],
            &CollaborationRoot::under_host_state(fixture.host.path()),
        )
        .unwrap_err();
        assert_eq!(error.code, "corrupt_state");
        assert_eq!(error.exit, crate::exit_status::REFUSED);
    }
}
