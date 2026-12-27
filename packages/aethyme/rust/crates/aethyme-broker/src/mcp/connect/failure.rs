use super::*;

/// Test-only seam: panic inside `connect` to prove the fallback still runs.
/// Honoured only in debug builds started by the test harness.
pub(super) fn injected_panic() -> bool {
    cfg!(debug_assertions)
        && ["CARGO_MANIFEST_DIR", "CARGO_BIN_EXE_aethyme"]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
        && std::env::var_os("AETHYME_TEST_MCP_CONNECT_PANIC").is_some()
}

/// Report a failure; run the fallback when one was given.
pub(super) fn fail(
    parsed: &ConnectArgs,
    recorder: &Recorder,
    reason: &str,
    message: &str,
    code: u8,
) -> u8 {
    eprintln!("aethyme mcp: {}: {message}", parsed.name);
    let Some(fallback) = &parsed.fallback else {
        recorder.record("error", Some(reason), None, false);
        return code;
    };
    recorder.record("fallback", Some(reason), None, true);
    exec_fallback(&parsed.name, fallback)
}

/// Exec the fallback command with the caller's environment.
pub(super) fn exec_fallback(name: &str, fallback: &Fallback) -> u8 {
    eprintln!("aethyme mcp: {name}: running the fallback command");
    let mut command = Command::new(&fallback.command[0]);
    command
        .args(&fallback.command[1..])
        .env(super::super::caller::FALLBACK_MARKER, name);
    if let Some(directory) = &fallback.cwd {
        command.current_dir(directory);
    }
    let error = command.exec();
    eprintln!(
        "aethyme mcp: {name}: the fallback command {} could not start: {error}",
        fallback.command[0]
    );
    exit_status::ENVIRONMENT
}
