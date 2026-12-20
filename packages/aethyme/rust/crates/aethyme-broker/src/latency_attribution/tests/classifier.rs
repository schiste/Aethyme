use super::super::{Bucket, child_process_bucket};

#[test]
fn child_process_labels_use_only_known_verbs() {
    assert_eq!(
        child_process_bucket("/usr/bin/git", Some("fetch"), &[]),
        Bucket::NetworkProviderWait
    );
    assert_eq!(
        child_process_bucket("gh", None, &["run".into(), "watch".into()]),
        Bucket::NetworkProviderWait
    );
    assert_eq!(
        child_process_bucket("cargo", None, &["test".into()]),
        Bucket::RepositoryTest
    );
    assert_eq!(
        child_process_bucket("cargo", None, &["build".into()]),
        Bucket::RepositoryDependency
    );
    assert_eq!(
        child_process_bucket("poller", None, &["/secret/path".into()]),
        Bucket::ChildProcessWait
    );
}
