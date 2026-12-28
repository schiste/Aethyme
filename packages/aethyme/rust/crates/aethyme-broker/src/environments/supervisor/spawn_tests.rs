use super::ensure_running_self;

/// This test program is not Aethyme. Started as `env supervise`, its harness
/// would run every test with one of these words in its name.
#[test]
fn a_test_program_does_not_start_itself_as_the_supervisor() {
    let root = tempfile::tempdir().unwrap();
    let error = ensure_running_self(root.path()).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Unsupported, "{error}");
    assert_eq!(
        std::fs::read_dir(root.path()).unwrap().count(),
        0,
        "nothing was started or recorded"
    );
}
