//! Each refusal of the fresh-root recovery apply: the reason reported, and
//! what stays on disk, in the registry and in the binding.

use super::*;

use crate::worktree_registry::FreshRootRegistryState;

type Checkpoint = FreshRootRecoveryApplyCheckpoint;

/// The injection point of an apply: the Nth directory sync, the marker file
/// sync, or a checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    DirectorySync(usize),
    MarkerSync,
    Checkpoint(Checkpoint),
}

/// Apply the current plan, running `tamper` at `at`; the tamper's error is
/// the injected step's failure.
fn apply_tampered(
    fixture: &mut FreshRootFixture,
    at: At,
    mut tamper: impl FnMut(&Path) -> Result<(), String>,
) -> String {
    let plan = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
    assert!(plan.can_apply, "{:?}", plan.refusal);
    let root = fixture.root.clone();
    let tamper = std::cell::RefCell::new(&mut tamper);
    let syncs = std::cell::Cell::new(0);
    fixture
        .broker
        .apply_fresh_worktree_root_recovery_with_checkpoint_and_sync_and_marker_file(
            &plan.digest,
            |checkpoint, path| {
                if at == At::Checkpoint(checkpoint) {
                    (tamper.borrow_mut())(path)?;
                }
                Ok(())
            },
            |path, expected| {
                syncs.set(syncs.get() + 1);
                sync_bound_directory(path, expected)?;
                if at == At::DirectorySync(syncs.get()) {
                    (tamper.borrow_mut())(&root)?;
                }
                Ok(())
            },
            |marker_root, marker, expected_root, expected_file| {
                sync_fresh_root_recovery_marker_file(
                    marker_root,
                    marker,
                    expected_root,
                    expected_file,
                )?;
                if at == At::MarkerSync {
                    (tamper.borrow_mut())(marker_root)?;
                }
                Ok(())
            },
        )
        .unwrap_err()
        .to_string()
}

fn binding_state(fixture: &mut FreshRootFixture) -> RepositoryWorktreeBindingState {
    fixture
        .broker
        .store()
        .repository_worktree_binding()
        .unwrap()
        .state
}

/// The registry's rows, or `None` while there is no registry database.
fn registry_rows(fixture: &FreshRootFixture) -> Option<i64> {
    let path = crate::worktree_registry::registry_path(&fixture.host_operation_database).unwrap();
    path.is_file().then(|| {
        rusqlite::Connection::open(path)
            .unwrap()
            .query_row("SELECT count(*) FROM roots", [], |row| row.get(0))
            .unwrap()
    })
}

fn expected_marker(fixture: &FreshRootFixture) -> WorktreeRootMarker {
    WorktreeRootMarker {
        schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
        repository_key: fixture.reservation.identity.repository_key.clone(),
        repository_root: fixture.reservation.identity.repository_root.clone(),
    }
}

/// Swap the file for one holding the same bytes under another inode.
fn replace_with_same_bytes(file: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let bytes = std::fs::read(file).unwrap();
    let mode = std::fs::metadata(file).unwrap().permissions().mode();
    let next = file.with_extension("next");
    std::fs::write(&next, bytes).unwrap();
    std::fs::set_permissions(&next, std::fs::Permissions::from_mode(mode)).unwrap();
    std::fs::rename(next, file).unwrap();
}

#[test]
fn a_step_that_fails_before_the_marker_leaves_no_marker_and_no_row() {
    let cases = [
        (
            false,
            At::DirectorySync(1),
            "cannot sync recovered root name",
        ),
        (
            true,
            At::DirectorySync(1),
            "cannot sync reviewed recovery root parent",
        ),
        (
            true,
            At::Checkpoint(Checkpoint::BeforeRegistryInitialization),
            "checkpoint refused before registry initialization",
        ),
        (
            true,
            At::Checkpoint(Checkpoint::AfterRegistryInitializationBeforeMarker),
            "checkpoint refused after registry initialization",
        ),
    ];
    for (root_exists, at, reason) in cases {
        let mut fixture = fresh_root_fixture(root_exists);
        let error = apply_tampered(&mut fixture, at, |_| Err("injected".into()));

        assert!(error.contains(reason), "{at:?}: {error}");
        assert!(error.contains("injected"), "{at:?}: {error}");
        assert!(fixture.root.is_dir(), "{at:?}: the root is not removed");
        assert_eq!(std::fs::read_dir(&fixture.root).unwrap().count(), 0);
        assert!(matches!(registry_rows(&fixture), None | Some(0)), "{at:?}");
        assert_reserved_and_unregistered(&mut fixture);
    }
}

/// What appears in the reviewed root just before the marker is written stops
/// the write, and is left where it is.
#[test]
fn a_root_that_changes_before_the_marker_is_refused_and_left_as_found() {
    let at = At::Checkpoint(Checkpoint::AfterRegistryInitializationBeforeMarker);

    let mut fixture = fresh_root_fixture(true);
    let error = apply_tampered(&mut fixture, at, |root| {
        std::fs::write(root.join("stranger"), "not ours").unwrap();
        Ok(())
    });
    assert!(
        error.contains("cannot recheck recovery root before marker creation")
            || error.contains("inventory changed before marker creation"),
        "{error}"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("stranger")).unwrap(),
        "not ours"
    );
    assert!(!fixture.root.join(WORKTREE_ROOT_MARKER).exists());
    assert_eq!(registry_rows(&fixture), Some(0));
    assert_eq!(
        binding_state(&mut fixture),
        RepositoryWorktreeBindingState::FreshReserved
    );

    let mut fixture = fresh_root_fixture(true);
    let marker = expected_marker(&fixture);
    let error = apply_tampered(&mut fixture, at, |root| {
        let identity = bound_directory_identity(root)?;
        create_fresh_root_recovery_marker(root, &marker, &identity).map(drop)
    });
    assert!(
        error.contains("unmarked root identity or inventory changed before marker creation"),
        "{error}"
    );
    assert!(fixture.root.join(WORKTREE_ROOT_MARKER).is_file());
    assert_reserved_and_unregistered(&mut fixture);

    let mut fixture = fresh_root_fixture(false);
    exact_marker_without_target_row(&mut fixture);
    let file = fixture.root.join(WORKTREE_ROOT_MARKER);
    let error = apply_tampered(&mut fixture, at, |root| {
        replace_with_same_bytes(&root.join(WORKTREE_ROOT_MARKER));
        Ok(())
    });
    assert!(
        error.contains("exact marker root changed before registry completion"),
        "{error}"
    );
    assert!(file.is_file());
    assert_reserved_and_unregistered(&mut fixture);
}

#[test]
fn a_marker_that_changes_during_its_file_sync_is_not_recorded() {
    let mut fixture = fresh_root_fixture(true);
    let error = apply_tampered(&mut fixture, At::MarkerSync, |root| {
        replace_with_same_bytes(&root.join(WORKTREE_ROOT_MARKER));
        Ok(())
    });
    assert!(
        error.contains("recovery marker changed during file sync"),
        "{error}"
    );
    assert!(fixture.root.join(WORKTREE_ROOT_MARKER).is_file());
    assert_reserved_and_unregistered(&mut fixture);

    let mut fixture = fresh_root_fixture(true);
    let error = apply_tampered(&mut fixture, At::MarkerSync, |root| {
        std::fs::write(root.join("stranger"), "not ours").unwrap();
        Ok(())
    });
    assert!(
        error.contains("cannot verify recovery marker after file sync"),
        "{error}"
    );
    assert!(fixture.root.join("stranger").is_file());
    assert_eq!(
        binding_state(&mut fixture),
        RepositoryWorktreeBindingState::FreshReserved
    );
}

#[test]
fn a_registry_that_cannot_be_written_stops_the_apply() {
    // No database can be created where a directory stands.
    let mut fixture = fresh_root_fixture(true);
    let path = crate::worktree_registry::registry_path(&fixture.host_operation_database).unwrap();
    let error = apply_tampered(
        &mut fixture,
        At::Checkpoint(Checkpoint::BeforeRegistryInitialization),
        |_| std::fs::create_dir_all(&path).map_err(|error| error.to_string()),
    );
    assert!(
        error.contains("cannot durably initialize the missing recovery registry"),
        "{error}"
    );
    assert!(!fixture.root.join(WORKTREE_ROOT_MARKER).exists());
    assert_eq!(
        binding_state(&mut fixture),
        RepositoryWorktreeBindingState::FreshReserved
    );

    // The same directory there from the start refuses before the plan.
    let error = fixture
        .broker
        .apply_fresh_worktree_root_recovery(&"0".repeat(64))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("cannot lock and inspect worktree registry for recovery"),
        "{error}"
    );
    assert_eq!(std::fs::read_dir(&fixture.root).unwrap().count(), 0);

    // The row is refused after the marker is durable: the marker stays, the
    // binding stays reserved.
    let mut fixture = fresh_root_fixture(true);
    let path = crate::worktree_registry::registry_path(&fixture.host_operation_database).unwrap();
    let error = apply_tampered(
        &mut fixture,
        At::Checkpoint(Checkpoint::MarkerDurablyPublishedBeforeRegistryRecord),
        |_| {
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch(
                    "CREATE TRIGGER refuse_row BEFORE INSERT ON roots \
                     BEGIN SELECT RAISE(ABORT, 'row refused'); END",
                )
                .map_err(|error| error.to_string())
        },
    );
    assert!(
        error.contains("cannot durably record recovered worktree root"),
        "{error}"
    );
    assert!(fixture.root.join(WORKTREE_ROOT_MARKER).is_file());
    assert_eq!(registry_rows(&fixture), Some(0));
    assert_eq!(
        binding_state(&mut fixture),
        RepositoryWorktreeBindingState::FreshReserved
    );
}

/// A registry that filled up after the plan was built takes no marker.
#[test]
fn a_registry_filled_after_initialization_takes_no_marker() {
    let mut fixture = fresh_root_fixture(true);
    apply_tampered(
        &mut fixture,
        At::Checkpoint(Checkpoint::AfterRegistryInitializationBeforeMarker),
        |_| Err("leave an empty registry behind".into()),
    );
    let path = crate::worktree_registry::registry_path(&fixture.host_operation_database).unwrap();
    let error = apply_tampered(
        &mut fixture,
        At::Checkpoint(Checkpoint::BeforeRegistryInitialization),
        |_| {
            let mut connection = rusqlite::Connection::open(&path).unwrap();
            let transaction = connection.transaction().unwrap();
            for index in 0..crate::worktree_registry::MAX_RECORDS {
                transaction
                    .execute(
                        "INSERT INTO roots(key, payload) VALUES(?1, '{}')",
                        [format!("fixture-{index}")],
                    )
                    .unwrap();
            }
            transaction.commit().map_err(|error| error.to_string())
        },
    );
    assert!(
        error.contains("recovery capacity check failed before marker creation"),
        "{error}"
    );
    assert!(!fixture.root.join(WORKTREE_ROOT_MARKER).exists());
    assert_eq!(
        binding_state(&mut fixture),
        RepositoryWorktreeBindingState::FreshReserved
    );
}

/// Past the durable row, a failure keeps the row and the marker so the same
/// recovery can be applied again.
#[test]
fn a_failure_after_the_row_keeps_it_and_a_retry_binds() {
    // The last directory sync of an existing root is the parent's, third.
    let mut fixture = fresh_root_fixture(true);
    let error = apply_tampered(&mut fixture, At::DirectorySync(3), |_| {
        Err("injected".into())
    });
    assert!(
        error.contains("cannot sync recovered root parent before binding"),
        "{error}"
    );
    assert_eq!(registry_rows(&fixture), Some(1));
    assert!(fixture.root.join(WORKTREE_ROOT_MARKER).is_file());
    assert_eq!(
        binding_state(&mut fixture),
        RepositoryWorktreeBindingState::FreshReserved
    );
    let retry = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
    assert_eq!(retry.registry.state, FreshRootRegistryState::ExactTargetRow);
    fixture
        .broker
        .apply_fresh_worktree_root_recovery(&retry.digest)
        .unwrap();
    assert_eq!(
        binding_state(&mut fixture),
        RepositoryWorktreeBindingState::Bound
    );

    // A bound repository has nothing left to recover.
    assert!(
        fixture
            .broker
            .apply_fresh_worktree_root_recovery(&retry.digest)
            .is_err()
    );
    assert_eq!(registry_rows(&fixture), Some(1));
}

/// The parent the reservation named must still be the parent once it has been
/// synced for the last time.
#[test]
fn a_parent_replaced_during_its_last_sync_is_not_bound() {
    let mut fixture = fresh_root_fixture(true);
    let error = apply_tampered(&mut fixture, At::DirectorySync(3), |root| {
        let parent = root.parent().unwrap();
        let moved = parent.with_file_name("managed-roots-replaced");
        std::fs::rename(parent, &moved).unwrap();
        create_private_directory(parent);
        std::fs::rename(moved.join("worktrees"), root).unwrap();
        Ok(())
    });
    assert!(
        error.contains("reserved root parent changed while syncing before binding"),
        "{error}"
    );
    assert!(fixture.root.join(WORKTREE_ROOT_MARKER).is_file());
    assert_eq!(registry_rows(&fixture), Some(1));
    assert_eq!(
        binding_state(&mut fixture),
        RepositoryWorktreeBindingState::FreshReserved
    );
}

/// The broker database refusing the last write leaves the row and marker, and
/// the reservation, for the next apply.
#[test]
fn a_refused_binding_write_leaves_the_reservation_to_retry() {
    let mut fixture = fresh_root_fixture(true);
    let database = fixture.broker.store_ref().db_path().to_path_buf();
    let execute = |sql: &str| {
        rusqlite::Connection::open(&database)
            .unwrap()
            .execute_batch(sql)
            .map_err(|error| error.to_string())
    };
    let error = apply_tampered(
        &mut fixture,
        At::Checkpoint(Checkpoint::RegistryRowDurablyRecordedBeforeBinding),
        |_| {
            execute(
                "CREATE TRIGGER refuse_bound BEFORE UPDATE ON repository_worktree_binding \
                 BEGIN SELECT RAISE(ABORT, 'binding refused'); END",
            )
        },
    );
    assert!(error.contains("binding refused"), "{error}");
    assert_eq!(registry_rows(&fixture), Some(1));
    assert_eq!(
        binding_state(&mut fixture),
        RepositoryWorktreeBindingState::FreshReserved
    );

    execute("DROP TRIGGER refuse_bound").unwrap();
    let retry = fixture.broker.fresh_worktree_root_recovery_plan().unwrap();
    fixture
        .broker
        .apply_fresh_worktree_root_recovery(&retry.digest)
        .unwrap();
    assert_eq!(
        binding_state(&mut fixture),
        RepositoryWorktreeBindingState::Bound
    );
}
