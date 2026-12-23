use super::{parse, record_and_strip};
use std::time::Duration;

fn line(at: &str, text: &str) -> String {
    format!(
        "\u{1b}[2m2026-12-23T{at}Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m jj_local_util::lock::unix: {text}"
    )
}

/// A colocated command: 2 s behind JJ's Git lock, 0.8 s of import and export
/// until its operation; what follows is its own work.
#[test]
fn the_wait_for_the_git_lock_and_the_sync_after_it_are_separated() {
    let stderr = [
        line(
            "23:59:58.000000",
            "Attempting to lock \"/r/.jj/repo/git_import_export.lock\"",
        ),
        line(
            "00:00:00.000000",
            "Locked \"/r/.jj/repo/git_import_export.lock\"",
        ),
        line(
            "00:00:00.100000",
            "Attempting to lock \"/r/.jj/working_copy/working_copy.lock\"",
        ),
        line(
            "00:00:00.200000",
            "Locked \"/r/.jj/working_copy/working_copy.lock\"",
        ),
        line(
            "00:00:01.000000",
            "Attempting to lock \"/r/.jj/repo/op_heads/heads/lock\"",
        ),
        line(
            "00:00:01.000100",
            "Locked \"/r/.jj/repo/op_heads/heads/lock\"",
        ),
        "Error: refused".to_string(),
    ]
    .join("\n");
    let phases = parse(&stderr, 3_200_000);
    assert_eq!(phases.git_lock_wait, Some(Duration::from_secs(2)));
    assert_eq!(phases.git_sync, Some(Duration::from_millis(800)));
    // One that records no operation counts until its end.
    let read = stderr
        .lines()
        .filter(|line| !line.contains("op_heads"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        parse(&read, 3_200_000).git_sync,
        Some(Duration::from_secs(3))
    );
    assert_eq!(record_and_strip(&stderr, 3_200_000), "Error: refused");
}

#[test]
fn a_command_that_takes_no_git_lock_has_neither_phase() {
    let stderr = line(
        "10:00:00.000000",
        "Locked \"/r/.jj/working_copy/working_copy.lock\"",
    );
    assert_eq!(parse(&stderr, 0), super::Phases::default());
    assert_eq!(
        parse("Warning: jj_local_util::lock reworded", 0),
        super::Phases::default()
    );
}
