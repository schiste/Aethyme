//! Router stand-in for the hook end-to-end tests (`tests/hooks_e2e.rs`).
//!
//! Installed hooks invoke `<binary> broker hooks <hook>`; in production
//! that binary is the `aethyme` router (aethyme-engine), which this crate
//! cannot depend on. This shim mimics the router's broker dispatch so the
//! tests can exercise real `git commit` runs end to end. Not a
//! user-facing entrypoint.

use std::process::ExitCode;

fn main() -> ExitCode {
    // A fixed test-only label: the shim's processes must recognise each other
    // (service, install record), and no product build can match it.
    aethyme_engine::build_identity::install("broker-cli-shim", "");
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = aethyme_broker::agent_supervisor::dispatch(&args) {
        return ExitCode::from(code);
    }
    // `aethyme env ...`, which the router hands to the environments CLI.
    // Any broker command may ask for the host's supervisor, which stays five
    // minutes by default. A test has a host state of its own, so each one
    // would leave a supervisor behind: only a test that sets how long it
    // stays gets one.
    if args.starts_with(&["env".into(), "supervise".into()])
        && std::env::var_os(aethyme_broker::environments::supervisor::LINGER_ENV).is_none()
    {
        eprintln!("broker-cli-shim: no supervisor without a linger time");
        return ExitCode::FAILURE;
    }
    if args.first().map(String::as_str) == Some("env") {
        return ExitCode::from(aethyme_broker::environments::cli::run(&args[1..]));
    }
    // `aethyme storage ...` (the host storage ledger and janitor).
    if args.first().map(String::as_str) == Some("storage") {
        return ExitCode::from(aethyme_broker::storage_ledger::cli::run(&args[1..]));
    }
    let rest = match args.first().map(String::as_str) {
        Some("broker") => &args[1..],
        _ => &args[..],
    };
    ExitCode::from(aethyme_broker::cli::run(rest))
}
