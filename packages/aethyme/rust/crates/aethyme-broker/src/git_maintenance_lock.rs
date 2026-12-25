//! Reviewed recovery for one Git objects/maintenance.lock proven to predate
//! the current operating-system boot. This never invokes Git maintenance.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

mod apply_removal;
mod boot_proof;
mod boot_time;
mod digest;
mod evidence;
mod file_identity;
mod lock_checks;
mod lock_removal;
mod planning;
mod recovery;
mod repository_context;

pub(crate) use apply_removal::apply;
#[cfg(test)]
use apply_removal::apply_with_boot;
pub(crate) use boot_proof::os_boot_time_ms;
#[cfg(not(test))]
pub(crate) use boot_proof::os_boot_unix_seconds;
use boot_proof::read_boot_proof;
use boot_time::read_os_boot_time;
use digest::{binding_digest, hex, valid_digest};
use evidence::collect_plan;
use file_identity::effective_uid;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use file_identity::{file_identity, stat_matches_identity};
use lock_checks::{inspect_lock_file, lock_entry_absent};
use lock_removal::unlink_reviewed_lock;
pub(crate) use planning::plan;
#[cfg(test)]
use planning::plan_with_boot;
use planning::{empty_plan, refusal};
use recovery::{RecoveryRecord, ensure_recovery_directory};
use repository_context::{
    canonical_directory_identity, capture_repository_context, open_objects_directory,
};

const PLAN_SCHEMA_VERSION: u32 = 1;

const SAFETY_MARGIN_SECONDS: i64 = 60;

const LOCK_FILE_NAME: &str = "maintenance.lock";

const RECOVERY_DIRECTORY: &str = "git-maintenance-recovery";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PlanStatus {
    Eligible,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Refusal {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct GitMaintenanceLockPlan {
    pub schema_version: u32,
    pub action: &'static str,
    pub status: PlanStatus,
    pub eligible: bool,
    pub repository_root: Option<String>,
    pub git_common_dir: Option<String>,
    pub objects_dir: Option<String>,
    pub target: Option<String>,
    pub boot_proof: Option<BootProof>,
    pub file: Option<FileIdentity>,
    pub confirmation_sha256: Option<String>,
    pub refusals: Vec<Refusal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ApplyStatus {
    Refused,
    Removed,
    RemovedReceiptFailure,
    RemovedButLockReappeared,
}

impl ApplyStatus {
    pub(crate) fn is_complete(&self) -> bool {
        matches!(self, Self::Removed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct GitMaintenanceLockApplyReport {
    pub schema_version: u32,
    pub action: &'static str,
    pub status: ApplyStatus,
    pub confirmation_sha256: String,
    pub target: Option<String>,
    pub intent: Option<String>,
    pub receipt: Option<String>,
    pub target_unlinked: bool,
    pub objects_directory_synced: bool,
    pub receipt_written: bool,
    pub refusals: Vec<Refusal>,
    pub next_action: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(crate) struct Timestamp {
    seconds: i64,
    nanoseconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct BootProof {
    source: String,
    boot_time: Timestamp,
    safe_before: Timestamp,
    safety_margin_seconds: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct FileIdentity {
    device: u64,
    inode: u64,
    mode: u32,
    uid: u32,
    links: u64,
    size: u64,
    modified: Timestamp,
    changed: Timestamp,
    birth: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct DirectoryIdentity {
    canonical_path_hex: String,
    device: u64,
    inode: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct PlanBinding {
    schema_version: u32,
    repository: DirectoryIdentity,
    git_common_dir: DirectoryIdentity,
    objects_dir: DirectoryIdentity,
    lock_file_name: &'static str,
    file: FileIdentity,
    boot_proof: BootProof,
}

struct RepositoryContext {
    checkout: crate::GitRepo,
    repository_root: PathBuf,
    common_dir: PathBuf,
    objects_dir: PathBuf,
    repository_identity: DirectoryIdentity,
    common_identity: DirectoryIdentity,
    objects_identity: DirectoryIdentity,
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use std::process::Command;

    struct Fixture {
        _owner: tempfile::TempDir,
        root: PathBuf,
        lock: PathBuf,
    }

    fn fixture(lock_bytes: &[u8]) -> Fixture {
        let owner = tempfile::tempdir().expect("temporary fixture root");
        let root = owner.path().join("repository");
        fs::create_dir_all(&root).expect("fixture checkout directory");
        run_git(&root, &["init", "--quiet"]);
        run_git(
            &root,
            &[
                "config",
                "--local",
                "remote.origin.url",
                "https://github.com/example/maintenance-lock-fixture.git",
            ],
        );
        drop(crate::Broker::open(&root).expect("fixture broker"));
        let lock = root.join(".git/objects/maintenance.lock");
        fs::write(&lock, lock_bytes).expect("fixture maintenance lock");
        Fixture {
            _owner: owner,
            root,
            lock,
        }
    }

    fn run_git(root: &Path, args: &[&str]) {
        let mut command = Command::new("git");
        command.current_dir(root).args(args);
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("GIT_")
            {
                command.env_remove(key);
            }
        }
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        let output = command.output().expect("spawn fixture Git");
        assert!(
            output.status.success(),
            "fixture Git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn fake_boot(seconds_from_now: i64) -> BootProof {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock after epoch");
        let boot_time = Timestamp {
            seconds: now.as_secs() as i64 + seconds_from_now,
            nanoseconds: now.subsec_nanos(),
        };
        BootProof {
            source: "private_test_boot_override".into(),
            safe_before: Timestamp {
                seconds: boot_time.seconds - SAFETY_MARGIN_SECONDS,
                nanoseconds: boot_time.nanoseconds,
            },
            boot_time,
            safety_margin_seconds: SAFETY_MARGIN_SECONDS,
        }
    }

    fn refusal_code(plan: &GitMaintenanceLockPlan, code: &str) -> bool {
        plan.refusals.iter().any(|refusal| refusal.code == code)
    }

    #[test]
    fn preboot_empty_lock_is_removed_with_durable_intent_and_receipt() {
        let fixture = fixture(b"");
        let boot = fake_boot(600);
        let plan = plan_with_boot(&fixture.root, Some(boot.clone()));
        assert!(plan.eligible, "{:?}", plan.refusals);
        let digest = plan.confirmation_sha256.clone().unwrap();

        let report = apply_with_boot(&fixture.root, &digest, Some(boot));
        assert_eq!(report.status, ApplyStatus::Removed);
        assert!(report.target_unlinked);
        assert!(report.objects_directory_synced);
        assert!(report.receipt_written);
        assert!(!fixture.lock.exists());
        assert!(Path::new(report.intent.as_deref().unwrap()).is_file());
        assert!(Path::new(report.receipt.as_deref().unwrap()).is_file());
    }

    #[test]
    fn fresh_nonempty_and_symlink_locks_are_retained() {
        let fresh = fixture(b"");
        let plan = plan_with_boot(&fresh.root, Some(fake_boot(-120)));
        assert!(!plan.eligible);
        assert!(refusal_code(&plan, "lock_not_proven_preboot"));
        assert!(fresh.lock.exists());

        let nonempty = fixture(b"lock contents");
        let plan = plan_with_boot(&nonempty.root, Some(fake_boot(600)));
        assert!(!plan.eligible);
        assert!(refusal_code(&plan, "lock_not_empty"));
        assert!(nonempty.lock.exists());

        let symlink = fixture(b"");
        let referent = symlink.root.join("referent");
        fs::write(&referent, b"keep").unwrap();
        fs::remove_file(&symlink.lock).unwrap();
        std::os::unix::fs::symlink(&referent, &symlink.lock).unwrap();
        let plan = plan_with_boot(&symlink.root, Some(fake_boot(600)));
        assert!(!plan.eligible);
        assert!(refusal_code(&plan, "lock_not_regular"));
        assert!(
            fs::symlink_metadata(&symlink.lock)
                .expect("symlink remains")
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(referent).unwrap(), b"keep");
    }

    #[test]
    fn changed_lock_and_changed_objects_parent_refuse_the_reviewed_digest() {
        let touched = fixture(b"");
        let boot = fake_boot(600);
        let plan = plan_with_boot(&touched.root, Some(boot.clone()));
        let digest = plan.confirmation_sha256.unwrap();
        let same_file = std::fs::OpenOptions::new()
            .write(true)
            .open(&touched.lock)
            .unwrap();
        same_file.set_len(1).unwrap();
        same_file.set_len(0).unwrap();
        drop(same_file);
        let report = apply_with_boot(&touched.root, &digest, Some(boot.clone()));
        assert_eq!(report.status, ApplyStatus::Refused);
        assert!(
            report
                .refusals
                .iter()
                .any(|refusal| refusal.code == "confirmation_mismatch")
        );
        assert_eq!(fs::read(&touched.lock).unwrap(), b"");

        let replaced = fixture(b"");
        let plan = plan_with_boot(&replaced.root, Some(boot.clone()));
        let digest = plan.confirmation_sha256.unwrap();
        let old = File::open(&replaced.lock).unwrap();
        fs::remove_file(&replaced.lock).unwrap();
        fs::write(&replaced.lock, b"").unwrap();
        let report = apply_with_boot(&replaced.root, &digest, Some(boot.clone()));
        assert_eq!(report.status, ApplyStatus::Refused);
        assert!(
            report
                .refusals
                .iter()
                .any(|refusal| refusal.code == "confirmation_mismatch")
        );
        assert_eq!(fs::read(&replaced.lock).unwrap(), b"");
        drop(old);

        let parent = fixture(b"");
        let plan = plan_with_boot(&parent.root, Some(boot.clone()));
        let digest = plan.confirmation_sha256.unwrap();
        let objects = parent.root.join(".git/objects");
        fs::rename(&objects, parent.root.join(".git/objects-old")).unwrap();
        fs::create_dir(&objects).unwrap();
        fs::write(objects.join(LOCK_FILE_NAME), b"").unwrap();
        let report = apply_with_boot(&parent.root, &digest, Some(boot));
        assert_eq!(report.status, ApplyStatus::Refused);
        assert!(
            report
                .refusals
                .iter()
                .any(|refusal| refusal.code == "confirmation_mismatch")
        );
        assert_eq!(fs::read(objects.join(LOCK_FILE_NAME)).unwrap(), b"");
    }

    #[test]
    fn unknown_boot_time_refuses_without_a_confirmation() {
        let fixture = fixture(b"");
        let plan = plan_with_boot(&fixture.root, None);
        assert!(!plan.eligible);
        assert!(plan.confirmation_sha256.is_none());
        assert!(refusal_code(&plan, "boot_time_unknown"));
        assert!(fixture.lock.exists());
    }

    #[test]
    fn existing_intent_refuses_without_touching_the_lock() {
        let fixture = fixture(b"");
        let boot = fake_boot(600);
        let plan = plan_with_boot(&fixture.root, Some(boot.clone()));
        assert!(plan.eligible, "{:?}", plan.refusals);
        let digest = plan.confirmation_sha256.unwrap();
        let recovery_directory = fixture.root.join(".aethyme").join(RECOVERY_DIRECTORY);
        fs::create_dir(&recovery_directory).unwrap();
        fs::write(
            recovery_directory.join(format!("intent-{digest}.json")),
            b"existing reviewed intent",
        )
        .unwrap();

        let report = apply_with_boot(&fixture.root, &digest, Some(boot));
        assert_eq!(report.status, ApplyStatus::Refused);
        assert!(
            report
                .refusals
                .iter()
                .any(|refusal| refusal.code == "intent_already_exists")
        );
        assert_eq!(fs::read(&fixture.lock).unwrap(), b"");
    }

    #[test]
    fn only_a_fully_removed_lock_is_a_successful_apply_status() {
        assert!(ApplyStatus::Removed.is_complete());
        assert!(!ApplyStatus::Refused.is_complete());
        assert!(!ApplyStatus::RemovedReceiptFailure.is_complete());
        assert!(!ApplyStatus::RemovedButLockReappeared.is_complete());
    }

    #[test]
    fn active_repository_write_lock_and_unresolved_non_origin_git_write_refuse() {
        let busy = fixture(b"");
        let boot = fake_boot(600);
        let context = capture_repository_context(&busy.root).unwrap();
        let held = crate::operations::try_acquire_local_repository_write_lock(
            &context.repository_root,
            &context.checkout,
        )
        .unwrap()
        .expect("fixture repository write lock");
        let plan = plan_with_boot(&busy.root, Some(boot.clone()));
        let digest = plan.confirmation_sha256.unwrap();
        let report = apply_with_boot(&busy.root, &digest, Some(boot));
        assert_eq!(report.status, ApplyStatus::Refused);
        assert!(
            report
                .refusals
                .iter()
                .any(|refusal| refusal.code == "repository_write_lock_busy")
        );
        assert!(busy.lock.exists());
        drop(held);

        let unresolved = fixture(b"");
        let mut broker = crate::Broker::open(&unresolved.root).unwrap();
        let session = broker
            .store()
            .register_session(&crate::NewSession {
                worktree_path: unresolved.root.to_string_lossy().into_owned(),
                branch: "agent/maintenance-lock-fixture".into(),
                origin: crate::SessionOrigin::Adopted,
                task: Some("maintenance lock fixture".into()),
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        let operation = broker
            .store()
            .create_coordinated_operation(&crate::NewCoordinatedOperation {
                session_id: session.id,
                provider: crate::OperationProvider::Git,
                repository: "github.com/another/repository".into(),
                scope: "repository".into(),
                effect: crate::OperationEffect::Write,
                authorization_reason: Some("test unresolved Git write".into()),
                command_json: "[]".into(),
                pid: std::process::id() as i64,
                host_operation_id: None,
                identity_provenance: crate::OperationIdentityProvenance::LocalRepository,
            })
            .unwrap();
        broker
            .store()
            .transition_coordinated_operation(
                operation.id,
                crate::OperationStatus::Running,
                None,
                None,
            )
            .unwrap();
        drop(broker);

        let plan = plan_with_boot(&unresolved.root, Some(fake_boot(600)));
        assert!(!plan.eligible);
        assert!(refusal_code(&plan, "unresolved_repository_mutation"));
        assert!(unresolved.lock.exists());
    }
}
