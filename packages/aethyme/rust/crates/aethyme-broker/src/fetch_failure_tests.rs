use super::*;

fn git_error(stderr: &str) -> GitError {
    GitError::Git {
        args: "fetch".into(),
        stderr: stderr.into(),
    }
}

#[test]
fn the_metric_class_is_a_fixed_name_that_carries_no_text() {
    for (stderr, class) in [
        (
            "fatal: Unable to create '/r/.git/objects/info/commit-graphs/commit-graph-chain.lock': File exists.",
            "start_base_fetch_failed_commit_graph_lock",
        ),
        (
            "error: cannot lock ref 'refs/remotes/origin/topic-x': is at 1111 but expected 2222",
            "start_base_fetch_failed_ref_lock_race",
        ),
        (
            "fatal: unable to access 'https://example.invalid/o/r.git/': Could not resolve host: example.invalid",
            "start_base_fetch_failed_network",
        ),
        (
            "fatal: something about topic-x",
            "start_base_fetch_failed_other",
        ),
    ] {
        assert_eq!(class_counter(&git_error(stderr)), class, "{stderr}");
    }
}

#[test]
fn the_summary_keeps_gits_error_without_credentials_and_stays_bounded() {
    let summary = summarize(&git_error(&format!(
        "hint: noise\nfatal: unable to access 'https://user:hunter2@example.invalid/o/r.git/': {}",
        "x".repeat(1000)
    )));
    assert!(summary.starts_with("fatal: unable to access"), "{summary}");
    assert!(!summary.contains("hunter2"), "{summary}");
    assert!(!summary.contains("noise"), "{summary}");
    assert!(summary.chars().count() <= SUMMARY_CHARS + 1, "{summary}");
}
