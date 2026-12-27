//! Running a test body in a child process.

/// Runs `body` in a child copy of this test binary. The child owns its
/// stdin, working directory and environment, so a test can drive prompts,
/// remove the current directory, shadow `gh` on `PATH` and assert on what
/// was printed. Returns `None` in the child and the child's output in the
/// parent. `test` is `concat!(module_path!(), "::name")`.
pub fn in_child(
    test: &str,
    setup: impl FnOnce(&mut std::process::Command),
    stdin: &str,
    body: impl FnOnce(),
) -> Option<std::process::Output> {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    const MARKER: &str = "AQ_CHILD_TEST";
    let name = test.split_once("::").map_or(test, |(_, rest)| rest);
    if std::env::var(MARKER).as_deref() == Ok(name) {
        body();
        return None;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(MARKER, name)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    setup(&mut command);
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "child test {name} failed: {output:?}"
    );
    Some(output)
}

/// Text a child printed on stdout and stderr.
pub fn printed(output: &std::process::Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}
