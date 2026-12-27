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
