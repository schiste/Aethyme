//! `mcp connect`: a server that is untrusted, changed, unknown or refused
//! never starts, and each failure before the `exec` is said, recorded and
//! handed to the fallback.

use super::child_tests::{Host, Run, git, write, write_executable};

/// A server that leaves a mark when anything starts it.
fn marker_server(host: &Host, name: &str) -> String {
    let script = host.work.join(format!("{name}.sh"));
    write_executable(
        &script,
        &format!(
            "#!/bin/sh\necho ran > \"{}/{name}.ran\"\n",
            host.root.display()
        ),
    );
    script.display().to_string()
}

fn ran(host: &Host, name: &str) -> bool {
    host.root.join(format!("{name}.ran")).exists()
}

/// An argument too long for any `exec`: the program passes every check that
/// can be made beforehand and then cannot start.
pub(super) fn unstartable_argv(host: &Host) -> String {
    let script = host.work.join("unstartable.sh");
    write_executable(&script, "#!/bin/sh\n");
    format!(
        "[{:?}, \"{}\"]",
        script.display().to_string(),
        "x".repeat(2 << 20)
    )
}

fn refused(host: &Host, args: &[&str], code: i32, said: &str, reason: &str) -> Run {
    let run = host.run(args);
    assert_eq!(run.code, Some(code), "{}\n{}", run.stdout, run.stderr);
    assert_eq!(run.stdout, "", "stdout belongs to the protocol");
    assert!(run.stderr.contains(said), "{said}: {}", run.stderr);
    let events = host.events();
    assert!(
        events.contains(&format!("\"reason\":\"{reason}\"")),
        "{reason}: {events}"
    );
    run
}

#[test]
fn an_untrusted_changed_or_unknown_repository_server_never_starts() {
    let host = Host::new();
    git(&host.work, &["init", "-q", "-b", "main"]);
    marker_server(&host, "repository");
    let file = host.work.join(".aethyme/mcp.toml");
    let declared =
        "schema = 1\n[[servers]]\nname = \"repo\"\nargv = [\"./repository.sh\"]\ncwd = \".\"\n";
    write(&file, declared);
    let untrusted = "is not trusted on this host";
    let connect = ["connect", "repo"];
    refused(&host, &connect, 3, untrusted, "untrusted_repository_entry");
    assert!(!ran(&host, "repository"));
    // The fallback is the agent's own command, never the refused server.
    let run = host.run(&[
        "connect",
        "repo",
        "--fallback",
        "--",
        "/bin/echo",
        "own-command",
    ]);
    assert_eq!(
        (run.code, run.stdout.as_str()),
        (Some(0), "own-command\n"),
        "{}",
        run.stderr
    );
    assert!(!ran(&host, "repository"));

    let digest = host.run(&["trust", "--json"]).json()["sha256"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        host.run(&["trust", "--yes", "--digest", &digest]).code,
        Some(0)
    );
    assert_eq!(host.run(&connect).code, Some(0));
    assert!(ran(&host, "repository"));

    std::fs::remove_file(host.root.join("repository.ran")).unwrap();
    write(&file, &format!("{declared}# one more line\n"));
    refused(&host, &connect, 3, untrusted, "untrusted_repository_entry");
    let unknown = refused(
        &host,
        &["connect", "other"],
        3,
        "no MCP entry named \"other\"",
        "unknown_entry",
    );
    assert!(
        unknown.stderr.contains("(looked in: "),
        "{}",
        unknown.stderr
    );
    assert!(
        unknown.stderr.contains("services.toml"),
        "{}",
        unknown.stderr
    );
    assert!(!ran(&host, "repository"));
}

#[test]
fn an_entry_that_validation_or_the_callers_arguments_spoil_never_starts() {
    let host = Host::new();
    let script = marker_server(&host, "server");
    host.services(&format!(
        "[[servers]]\nname = \"relative\"\nargv = [{script:?}]\ncwd = \"not/absolute\"\n\n\
         [[servers]]\nname = \"plain\"\nargv = [{script:?}]\n\n\
         [[servers]]\nname = \"required\"\nargv = [\"npx\", \"-y\", \"dev-package\"]\n\
         require_argv = [\"dev-package\"]\nmanaged = true\nmatch_packages = [\"dev-package\"]\n"
    ));
    // The caller's version replaces the package the owner requires by name.
    refused(
        &host,
        &[
            "connect",
            "required",
            "--caller-package",
            "dev-package@1.0.0",
        ],
        3,
        "argv must contain \"dev-package\"",
        "missing_required_argument",
    );
    refused(
        &host,
        &["connect", "relative"],
        3,
        "relative_path",
        "invalid_entry",
    );
    refused(
        &host,
        &["connect", "plain", "--caller-args", "1", "--", "--port=1"],
        2,
        "plain takes no caller arguments",
        "caller_arguments",
    );
    assert!(!ran(&host, "server"));
}

#[test]
fn a_usage_error_names_itself_and_still_reaches_a_fallback() {
    let host = Host::new();
    let run = host.run(&["connect", "server", "--verbose"]);
    assert_eq!(run.code, Some(2));
    assert_eq!(
        run.stderr,
        "aethyme mcp connect: unknown option --verbose\nRun `aethyme mcp --help` for usage.\n"
    );
    let run = host.run(&[
        "connect",
        "server",
        "--verbose",
        "--fallback",
        "--",
        "/nonexistent/own",
    ]);
    assert_eq!(run.code, Some(6), "{}", run.stderr);
    assert!(
        run.stderr
            .contains("the fallback command /nonexistent/own could not start"),
        "{}",
        run.stderr
    );
    assert!(
        host.events().contains("\"reason\":\"usage\""),
        "{}",
        host.events()
    );
}

#[test]
fn checks_before_the_exec_refuse_a_server_that_could_not_run() {
    let host = Host::new();
    let script = host.work.join("kept-shim.sh");
    write_executable(&script, "#!/bin/sh\nif true; then exec node ./cli.js; fi\n");
    let data = host.work.join("data.txt");
    write(&data, "not a program\n");
    host.services(&format!(
        "[[servers]]\nname = \"shim\"\nargv = [{:?}]\nenv_inherit = \"none\"\n\n\
         [[servers]]\nname = \"data\"\nargv = [{:?}]\n\n\
         [[servers]]\nname = \"gone\"\nargv = [{:?}]\ncwd = {:?}\n",
        script.display().to_string(),
        data.display().to_string(),
        script.display().to_string(),
        host.root.join("removed").display().to_string(),
    ));
    // No `node` anywhere the server could look.
    let missing = "runs `node`, which is not on the server's PATH";
    refused(&host, &["connect", "shim"], 6, missing, "preflight_failed");
    let run = host.run(&["connect", "data"]);
    assert_eq!(run.code, Some(6), "{}", run.stderr);
    assert!(
        run.stderr.contains("neither executable nor a script"),
        "{}",
        run.stderr
    );
    refused(
        &host,
        &["connect", "gone"],
        6,
        "does not exist",
        "missing_cwd",
    );
}

#[test]
fn a_server_that_cannot_be_executed_is_recorded_as_a_failure_and_falls_back() {
    let host = Host::new();
    host.services(&format!(
        "[[servers]]\nname = \"server\"\nargv = {}\n",
        unstartable_argv(&host)
    ));
    let run = host.run(&["connect", "server"]);
    assert_eq!(run.code, Some(6), "{}", run.stderr);
    assert!(
        run.stderr.contains("aethyme mcp: server: could not start "),
        "{}",
        run.stderr
    );
    let events = host.events();
    assert!(events.contains("\"outcome\":\"exec_failed\""), "{events}");
    let run = host.run(&[
        "connect",
        "server",
        "--fallback",
        "--",
        "/bin/echo",
        "own-command",
    ]);
    assert_eq!(
        (run.code, run.stdout.as_str()),
        (Some(0), "own-command\n"),
        "{}",
        run.stderr
    );
}

#[test]
fn a_changed_executable_is_announced_and_an_unusable_key_secret_shares_nothing() {
    let host = Host::new();
    let script = host.work.join("server.sh");
    write_executable(&script, "#!/bin/sh\necho one\n");
    host.services(&format!(
        "[[servers]]\nname = \"server\"\nargv = [{:?}]\n",
        script.display().to_string()
    ));
    let first = host.run(&["connect", "server"]);
    assert_eq!(first.stdout, "one\n", "{}", first.stderr);
    assert!(!first.stderr.contains("changed since"), "{}", first.stderr);
    write_executable(&script, "#!/bin/sh\necho second-version\n");
    let second = host.run(&["connect", "server"]);
    assert_eq!(second.stdout, "second-version\n", "{}", second.stderr);
    assert!(
        second
            .stderr
            .contains("the executable changed since it was last resolved ("),
        "{}",
        second.stderr
    );

    write(&host.state.join("mcp/key-secret"), "short");
    let run = host.run(&["connect", "server"]);
    assert_eq!(run.stdout, "second-version\n", "{}", run.stderr);
    assert!(
        run.stderr.contains("the per-host key secret is unusable"),
        "{}",
        run.stderr
    );
    assert!(
        host.events().contains("key_secret_unavailable"),
        "{}",
        host.events()
    );
    assert_eq!(
        std::fs::read_to_string(host.state.join("mcp/key-secret")).unwrap(),
        "short"
    );
}
