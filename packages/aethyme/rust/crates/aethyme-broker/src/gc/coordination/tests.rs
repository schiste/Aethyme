use super::*;

#[test]
fn one_waiter_per_repo_and_a_dead_owner_cannot_block_a_peer() {
    let host = tempfile::tempdir().unwrap();
    let a = queue::path(host.path(), Path::new("one")).unwrap();
    let b = queue::path(host.path(), Path::new("two")).unwrap();
    let first = queue::take(a.clone()).unwrap().unwrap();
    assert!(queue::take(a.clone()).unwrap().is_none());
    let second = queue::take(b.clone()).unwrap().unwrap();
    let dir = a.parent().unwrap();
    assert_ne!(
        queue::ahead(dir, Some(&first)).unwrap(),
        queue::ahead(dir, Some(&second)).unwrap()
    );
    assert!(queue::waiting(host.path()));
    drop(first);
    assert!(!queue::ahead(dir, Some(&second)).unwrap());
    drop(second);
    assert!(!queue::waiting(host.path()));
    assert!(queue::take(a).unwrap().is_some());
}

#[test]
fn off_is_compatible_and_enforcement_coalesces_only_same_repository() {
    let host = tempfile::tempdir().unwrap();
    let a = Path::new("one");
    let ticket = queue::take(queue::path(host.path(), a).unwrap())
        .unwrap()
        .unwrap();
    assert!(!before_spawn(Some(host.path()), a));
    std::fs::write(host.path().join("maintenance-mode"), "enforce\n").unwrap();
    assert!(before_spawn(Some(host.path()), a));
    assert!(!before_spawn(Some(host.path()), Path::new("two")));
    assert!(!queue::ahead(&host.path().join("run/maintenance-v1"), Some(&ticket)).unwrap());
    drop(ticket);
    assert!(!before_spawn(Some(host.path()), a));
}

#[cfg(unix)]
#[test]
fn a_redirected_queue_cannot_create_tickets_elsewhere() {
    let host = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), host.path().join("run")).unwrap();
    assert!(queue::path(host.path(), Path::new("one")).is_err());
    assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);
}

/// A broken queue must cost the ordering, not the maintenance.
#[cfg(unix)]
#[test]
fn a_broken_queue_still_lets_maintenance_run() {
    let root = Path::new("one");
    let redirected = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), redirected.path().join("run")).unwrap();
    let blocked = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(queue::path(blocked.path(), root).unwrap()).unwrap();
    for host in [redirected.path(), blocked.path()] {
        std::fs::write(host.join("maintenance-mode"), "enforce").unwrap();
        assert!(!before_spawn(Some(host), root));
        assert!(wake::wait_turn_on(host, root).is_some());
        assert!(!turn::dispatching());
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_ticket_of_another_repository_is_passed_over() {
    use std::os::unix::fs::PermissionsExt as _;
    let host = tempfile::tempdir().unwrap();
    let mine = queue::take(queue::path(host.path(), Path::new("one")).unwrap())
        .unwrap()
        .unwrap();
    let other = queue::path(host.path(), Path::new("two")).unwrap();
    std::fs::write(&other, "").unwrap();
    std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(!queue::ahead(other.parent().unwrap(), Some(&mine)).unwrap());
}
