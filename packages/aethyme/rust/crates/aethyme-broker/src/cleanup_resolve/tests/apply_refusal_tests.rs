//! Archive-then-remove refusals: whatever stops the apply, the checkout and
//! its work stay, and an interrupted archive can be finished later.

use super::*;

type BundleWriter =
    fn(&GitRepo, &[String], &[String], u64, Instant, &mut std::fs::File) -> Result<u64, String>;

/// What one apply is run with.
struct Apply<'a> {
    retirement: bool,
    witness: Option<&'a str>,
    sync: &'a dyn Fn(&Path) -> std::io::Result<()>,
    headroom: &'a dyn Fn(),
    writer: BundleWriter,
}

impl Default for Apply<'_> {
    fn default() -> Self {
        Self {
            retirement: true,
            witness: None,
            sync: &sync_archive_directory,
            headroom: &|| {},
            writer: write_recovery_bundle_to_file,
        }
    }
}

struct Closed {
    _owner: tempfile::TempDir,
    repository: PathBuf,
    _storage: crate::test_storage::TestStorage,
    broker: Broker,
    session: crate::types::Session,
    worktree: PathBuf,
    head: String,
    branch_ref: String,
}

impl Closed {
    fn new(task: &str) -> Self {
        let (_owner, repository, _storage, broker, session, worktree, _base, head, branch_ref) =
            closed_unique_commit_fixture(task);
        Self {
            _owner,
            repository,
            _storage,
            broker,
            session,
            worktree,
            head,
            branch_ref,
        }
    }

    fn retirement_plan(&mut self) -> CleanupResolvePlan {
        self.broker
            .cleanup_resolve_retirement_plan(self.session.id, false)
            .unwrap()
    }

    fn apply(&mut self, digest: &str, with: Apply<'_>) -> Result<CleanupResolveOutcome, String> {
        let headroom = with.headroom;
        self.broker
            .cleanup_resolve_apply_with_bundle_writer_mode(
                self.session.id,
                digest,
                || {},
                with.sync,
                |_, _| {
                    headroom();
                    Some(crate::disk_headroom::DiskHeadroom {
                        bytes: u64::MAX,
                        inodes: None,
                    })
                },
                with.retirement,
                false,
                with.witness,
                None,
                None,
                RecoveryBundleWriter {
                    max_bytes: MAX_RECOVERY_BUNDLE_BYTES,
                    write_to: with.writer,
                },
            )
            .map_err(|error| error.to_string())
    }

    fn assert_work_kept(&self) {
        assert_eq!(
            std::fs::read(self.worktree.join("preserve.txt")).unwrap(),
            b"uncommitted recovery data\n"
        );
        assert_eq!(
            git_output(
                &self.repository,
                &["rev-parse", "--verify", &self.branch_ref]
            ),
            self.head
        );
        assert!(
            self.broker
                .store_ref()
                .session(self.session.id)
                .unwrap()
                .cleanup_completed_at
                .is_none()
        );
    }

    fn assert_removed_and_archived(&self, outcome: &CleanupResolveOutcome) {
        assert!(outcome.worktree_removed, "{outcome:?}");
        assert!(!self.worktree.exists());
        assert!(outcome.archive.join(MANIFEST_FILE).is_file());
    }
}

fn staging(plan: &CleanupResolvePlan) -> PathBuf {
    plan.archive_root
        .join(format!("{}.retirement-v6.partial", plan.session_id))
}

fn archive_path(plan: &CleanupResolvePlan) -> PathBuf {
    plan.archive_root
        .join(pinned_retirement_archive_name(plan.session_id, &plan.head, &plan.digest).unwrap())
}

fn refuse_partial_sync(path: &Path) -> std::io::Result<()> {
    if path.to_string_lossy().ends_with(".partial") {
        return Err(std::io::Error::other("injected staging sync failure"));
    }
    sync_archive_directory(path)
}

#[test]
fn an_apply_is_refused_without_the_reviewed_confirmation_or_the_session_lock() {
    let mut fixture = Closed::new("confirmation and lock");
    let plan = fixture.retirement_plan();

    let error = fixture.apply("not-a-digest", Apply::default()).unwrap_err();
    assert!(error.contains("SHA-256"), "{error}");
    fixture.assert_work_kept();

    let held = crate::file_lock::try_acquire_retirement_archive_lock(
        fixture.broker.main_root(),
        fixture.session.id,
    )
    .unwrap()
    .unwrap();
    let error = fixture.apply(&plan.digest, Apply::default()).unwrap_err();
    assert!(
        error.contains("another process is handling this session's retirement archive"),
        "{error}"
    );
    fixture.assert_work_kept();
    assert!(!plan.archive_root.exists());
    drop(held);

    let outcome = fixture.apply(&plan.digest, Apply::default()).unwrap();
    fixture.assert_removed_and_archived(&outcome);
}

#[test]
fn a_path_that_is_not_a_directory_is_never_replaced() {
    for (in_the_way, reason) in [
        (
            archive_path as fn(&CleanupResolvePlan) -> PathBuf,
            "archive destination already exists and cannot be reused",
        ),
        (
            staging,
            "retirement staging path exists but is not a real directory",
        ),
    ] {
        let mut fixture = Closed::new("something in the way");
        let plan = fixture.retirement_plan();
        std::fs::create_dir_all(&plan.archive_root).unwrap();
        let path = in_the_way(&plan);
        std::fs::write(&path, "someone else's file").unwrap();

        let error = fixture.apply(&plan.digest, Apply::default()).unwrap_err();

        assert!(error.contains(reason), "{error}");
        fixture.assert_work_kept();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "someone else's file"
        );
    }
}

#[test]
fn a_destination_taken_during_staging_keeps_the_checkout_and_the_staging() {
    let mut fixture = Closed::new("destination appears late");
    let plan = fixture.retirement_plan();
    let destination = archive_path(&plan);
    let error = fixture
        .apply(
            &plan.digest,
            Apply {
                headroom: &|| std::fs::write(&destination, "late").unwrap(),
                ..Apply::default()
            },
        )
        .unwrap_err();
    assert!(!error.is_empty());
    fixture.assert_work_kept();
    assert_eq!(std::fs::read_to_string(&destination).unwrap(), "late");
    assert!(staging(&plan).join(MANIFEST_FILE).is_file());

    let mut fixture = Closed::new("staging appears late");
    let plan = fixture.retirement_plan();
    let partial = staging(&plan);
    let error = fixture
        .apply(
            &plan.digest,
            Apply {
                headroom: &|| std::fs::create_dir(&partial).unwrap(),
                ..Apply::default()
            },
        )
        .unwrap_err();
    assert!(error.contains(".partial"), "{error}");
    fixture.assert_work_kept();
    assert_eq!(std::fs::read_dir(&partial).unwrap().count(), 0);
}

/// A staging whose durability cannot be proven is kept, not published, and the
/// next apply that can sync it publishes it and removes the checkout.
#[test]
fn a_staging_that_cannot_be_synced_is_published_by_a_later_apply() {
    let mut fixture = Closed::new("staging sync failure");
    let plan = fixture.retirement_plan();
    for _ in 0..2 {
        let error = fixture
            .apply(
                &plan.digest,
                Apply {
                    sync: &refuse_partial_sync,
                    ..Apply::default()
                },
            )
            .unwrap_err();
        assert!(error.contains("injected staging sync failure"), "{error}");
        fixture.assert_work_kept();
        assert!(staging(&plan).join(MANIFEST_FILE).is_file());
        assert!(!archive_path(&plan).exists());
    }

    let outcome = fixture.apply(&plan.digest, Apply::default()).unwrap();
    fixture.assert_removed_and_archived(&outcome);
    assert_eq!(outcome.archive, archive_path(&plan));
    assert!(!staging(&plan).exists());
}

/// The bundle's prerequisites must be pinned before the archive is published.
#[test]
fn a_prerequisite_pin_that_cannot_be_written_keeps_the_checkout() {
    let mut fixture = Closed::new("prerequisite pin failure");
    let plan = fixture.retirement_plan();
    // A ref named like the namespace's parent blocks every pin below it.
    git(
        &fixture.repository,
        &["update-ref", "refs/aethyme", &fixture.head],
    );
    for _ in 0..2 {
        let error = fixture.apply(&plan.digest, Apply::default()).unwrap_err();
        assert!(error.contains("failed verification"), "{error}");
        fixture.assert_work_kept();
        assert!(staging(&plan).join(MANIFEST_FILE).is_file());
        assert!(!archive_path(&plan).exists());
    }
    git(&fixture.repository, &["update-ref", "-d", "refs/aethyme"]);

    let outcome = fixture.apply(&plan.digest, Apply::default()).unwrap();
    fixture.assert_removed_and_archived(&outcome);
}

#[test]
fn an_incomplete_staging_is_restarted_only_when_that_is_safe() {
    let mut fixture = Closed::new("incomplete staging");
    let plan = fixture.retirement_plan();
    let interrupted = || Apply {
        writer: interrupt_retirement_bundle_write,
        ..Apply::default()
    };
    // Twice: a fresh staging, then a restart of it, both cut short.
    for _ in 0..2 {
        let error = fixture.apply(&plan.digest, interrupted()).unwrap_err();
        assert!(error.contains("simulated interrupted"), "{error}");
        fixture.assert_work_kept();
        assert!(staging(&plan).is_dir());
        assert!(!staging(&plan).join(MANIFEST_FILE).exists());
    }

    // Pins naming this staging exist: removing it could strand them.
    let record = read_retirement_archive_record(&staging(&plan)).unwrap().0;
    let pins = record.prerequisite_refs.unwrap();
    assert!(!pins.is_empty());
    for pin in &pins {
        git(
            &fixture.repository,
            &["update-ref", &pin.ref_name, &pin.object_id],
        );
    }
    let error = fixture.apply(&plan.digest, Apply::default()).unwrap_err();
    assert!(error.contains("cannot be restarted safely"), "{error}");
    assert!(staging(&plan).is_dir());
    fixture.assert_work_kept();
    for pin in &pins {
        git(&fixture.repository, &["update-ref", "-d", &pin.ref_name]);
    }

    // A staging that cannot be removed is kept and named.
    use std::os::unix::fs::PermissionsExt;
    let stuck = staging(&plan).join("stuck");
    std::fs::create_dir(&stuck).unwrap();
    std::fs::write(stuck.join("file"), "x").unwrap();
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o500)).unwrap();
    let result = fixture.apply(&plan.digest, Apply::default());
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o700)).unwrap();
    let error = result.unwrap_err();
    assert!(
        error.contains("could not safely restart the verified incomplete staging attempt"),
        "{error}"
    );
    fixture.assert_work_kept();
}

/// The plan refuses a checkout it could only archive in part.
#[test]
fn a_checkout_that_cannot_be_archived_whole_is_not_planned() {
    let refused = |fixture: &mut Closed, reason: &str| {
        let error = fixture
            .broker
            .cleanup_resolve_plan(fixture.session.id)
            .unwrap_err()
            .to_string();
        assert!(error.contains(reason), "{error}");
    };

    let mut fixture = Closed::new("nested repository");
    let nested = fixture.worktree.join("nested");
    std::fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "-q"]);
    std::fs::write(nested.join("child.txt"), "child\n").unwrap();
    refused(&mut fixture, "is a nested repository");
    assert!(nested.join("child.txt").is_file());
    fixture.assert_work_kept();

    let mut fixture = Closed::new("submodule metadata");
    std::fs::create_dir_all(fixture.repository.join(".git/modules/child")).unwrap();
    refused(&mut fixture, "submodule Git metadata");
    fixture.assert_work_kept();

    let mut fixture = Closed::new("head on a tag");
    git(&fixture.repository, &["tag", "pinned", &fixture.head]);
    git(
        &fixture.worktree,
        &["symbolic-ref", "HEAD", "refs/tags/pinned"],
    );
    refused(&mut fixture, "non-branch symbolic ref");
    fixture.assert_work_kept();

    let mut fixture = Closed::new("checkout gone, branch left");
    std::fs::remove_dir_all(&fixture.worktree).unwrap();
    refused(&mut fixture, "nothing to archive");
    assert_eq!(
        git_output(
            &fixture.repository,
            &["rev-parse", "--verify", &fixture.branch_ref]
        ),
        fixture.head
    );

    git(&fixture.repository, &["worktree", "prune"]);
    git(
        &fixture.repository,
        &["update-ref", "-d", &fixture.branch_ref],
    );
    refused(&mut fixture, "nothing is retained");
}

/// The reason a resolve plan is refused with, having checked that the checkout,
/// its work and its branch are still there and nothing was archived.
fn disposition_refusal(fixture: &Closed, status_output_bytes: usize) -> String {
    let error = fixture
        .broker
        .cleanup_resolve_plan_with_limits(
            fixture.session.id,
            status_output_bytes,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
        )
        .expect_err("resolve must not plan an archive of this checkout");
    fixture.assert_work_kept();
    assert!(!fixture.broker.recovery_archive_root().unwrap().exists());
    let BrokerOpError::CleanupResolveRefused { id, reason } = error else {
        panic!("expected a resolve refusal, got {error:?}");
    };
    assert_eq!(id, fixture.session.id);
    reason
}

#[test]
fn a_checkout_with_an_unsafe_path_is_refused_with_that_disposition() {
    // The registered path is now a link to a checkout outside the pool.
    let fixture = Closed::new("unsafe path");
    let moved = fixture.repository.with_file_name("moved-checkout");
    std::fs::rename(&fixture.worktree, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &fixture.worktree).unwrap();

    let reason = disposition_refusal(&fixture, crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES);

    assert!(
        reason.starts_with("its worktree is unsafe_path (")
            && reason.ends_with("), which resolve does not archive"),
        "{reason}"
    );
    assert!(
        std::fs::symlink_metadata(&fixture.worktree)
            .unwrap()
            .is_symlink()
    );
    assert!(moved.join("preserve.txt").is_file());
}

/// The status listing does not fit its bound, so nothing about the checkout is
/// known.
#[test]
fn a_checkout_that_cannot_be_inspected_is_refused_with_that_disposition() {
    let fixture = Closed::new("failed inspection");

    let reason = disposition_refusal(&fixture, 1);

    assert!(
        reason.starts_with("its worktree is inspection_failed (")
            && reason.ends_with("), which resolve does not archive"),
        "{reason}"
    );
}

/// Cut an apply short after its staging directory and record exist.
fn leave_incomplete_staging(fixture: &mut Closed, plan: &CleanupResolvePlan) {
    let error = fixture
        .apply(
            &plan.digest,
            Apply {
                writer: interrupt_retirement_bundle_write,
                ..Apply::default()
            },
        )
        .unwrap_err();
    assert!(error.contains("simulated interrupted"), "{error}");
    assert!(staging(plan).is_dir());
}

#[test]
fn a_retirement_lock_that_cannot_be_opened_refuses_the_apply() {
    let mut fixture = Closed::new("unopenable lock");
    let plan = fixture.retirement_plan();
    let lock = crate::file_lock::repository_runtime_lock_path(
        fixture.broker.main_root(),
        &format!("checkout-retirement-{}.lock", fixture.session.id),
    )
    .unwrap();
    let _ = std::fs::remove_file(&lock);
    std::fs::create_dir(&lock).unwrap();

    let error = fixture.apply(&plan.digest, Apply::default()).unwrap_err();

    assert!(
        error.contains("cannot acquire the per-session retirement archive lock"),
        "{error}"
    );
    fixture.assert_work_kept();
    assert!(!plan.archive_root.exists());
}

/// A checkout that changes while an incomplete staging is being restarted is
/// no longer what was confirmed: the staging is kept as it was.
#[test]
fn a_checkout_that_changes_before_the_restart_keeps_the_staging() {
    let mut fixture = Closed::new("changes before restart");
    let plan = fixture.retirement_plan();
    leave_incomplete_staging(&mut fixture, &plan);
    let added = fixture.worktree.join("late.txt");
    BEFORE_RESTART_PLAN_FOR_TEST.set(Some(Box::new({
        let added = added.clone();
        move || std::fs::write(added, "written after the plan\n").unwrap()
    })));

    let error = fixture.apply(&plan.digest, Apply::default()).unwrap_err();

    assert!(error.contains("is stale"), "{error}");
    assert!(added.is_file());
    fixture.assert_work_kept();
    let partial = staging(&plan);
    assert!(partial.join(BUNDLE_FILE).is_file(), "the staging is kept");
    assert!(!partial.join(MANIFEST_FILE).exists());
    assert!(!archive_path(&plan).exists());
}

/// A restarted staging must pass the same pin and durability steps as a fresh
/// one before it is published.
#[test]
fn a_restarted_staging_that_cannot_be_pinned_or_synced_is_not_published() {
    let mut fixture = Closed::new("restart pin failure");
    let plan = fixture.retirement_plan();
    leave_incomplete_staging(&mut fixture, &plan);
    // A ref named like the namespace's parent blocks every pin below it.
    git(
        &fixture.repository,
        &["update-ref", "refs/aethyme", &fixture.head],
    );
    let error = fixture.apply(&plan.digest, Apply::default()).unwrap_err();
    assert!(error.contains("failed verification"), "{error}");
    fixture.assert_work_kept();
    assert!(staging(&plan).join(MANIFEST_FILE).is_file());
    assert!(!archive_path(&plan).exists());

    // The staging is synced once when written and again once pinned; the
    // second of those fails, on a restart and on a fresh staging.
    for restart in [true, false] {
        let mut fixture = Closed::new("sync after pinning");
        let plan = fixture.retirement_plan();
        if restart {
            leave_incomplete_staging(&mut fixture, &plan);
        }
        let partial = staging(&plan);
        let syncs = std::cell::Cell::new(0);
        let error = fixture
            .apply(
                &plan.digest,
                Apply {
                    sync: &|path: &Path| {
                        if path.file_name() == partial.file_name() {
                            syncs.set(syncs.get() + 1);
                            if syncs.get() == 2 {
                                return Err(std::io::Error::other("injected pinned sync failure"));
                            }
                        }
                        sync_archive_directory(path)
                    },
                    ..Apply::default()
                },
            )
            .unwrap_err();
        assert!(
            error.contains("injected pinned sync failure"),
            "restart={restart}: {error}"
        );
        assert_eq!(syncs.get(), 2, "restart={restart}");
        fixture.assert_work_kept();
        assert!(partial.join(MANIFEST_FILE).is_file());
        assert!(!archive_path(&plan).exists(), "restart={restart}");

        let outcome = fixture.apply(&plan.digest, Apply::default()).unwrap();
        fixture.assert_removed_and_archived(&outcome);
    }
}

/// The owner witness is part of what was confirmed, and a restart plans with
/// the same witness.
#[test]
fn a_witnessed_retirement_is_confirmed_and_restarted_only_with_its_witness() {
    let mut fixture = Closed::new("witnessed retirement");
    let witness = "a".repeat(64);
    let context = fixture
        .broker
        .cleanup_resolve_retirement_context_until(None)
        .unwrap();
    let plan = fixture
        .broker
        .cleanup_resolve_retirement_plan_with_witness_and_context(
            fixture.session.id,
            &witness,
            &context,
        )
        .unwrap();

    let error = fixture.apply(&plan.digest, Apply::default()).unwrap_err();
    assert!(error.contains("is stale"), "{error}");
    fixture.assert_work_kept();
    assert!(!plan.archive_root.exists());

    let witnessed = || Apply {
        witness: Some(&witness),
        ..Apply::default()
    };
    let error = fixture
        .apply(
            &plan.digest,
            Apply {
                writer: interrupt_retirement_bundle_write,
                ..witnessed()
            },
        )
        .unwrap_err();
    assert!(error.contains("simulated interrupted"), "{error}");
    fixture.assert_work_kept();

    let outcome = fixture.apply(&plan.digest, witnessed()).unwrap();
    fixture.assert_removed_and_archived(&outcome);
    assert_eq!(
        outcome.plan.retirement_witness_sha256.as_deref(),
        Some(witness.as_str())
    );
}
