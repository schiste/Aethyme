//! `mcp intercept`: only its own shims are created, replaced or removed.

use super::child_tests::{Host, Run, write, write_executable};
use super::setup_tests::{read, refused, succeeded};

fn with_path(host: &Host, args: &[&str], path: &str) -> Run {
    let mut command = host.command(args);
    command.env("PATH", path);
    Run::from(command.output().unwrap())
}

#[test]
fn a_directory_it_did_not_create_is_refused_and_left_alone() {
    let host = Host::new();
    let directory = host.root.join("mine");
    write(&directory.join("npx"), "my own file\n");
    let path = directory.display().to_string();
    refused(
        &host,
        &["intercept", "install", "--dir", &path],
        3,
        "is not empty and was not created by `aethyme mcp intercept install`",
    );
    assert_eq!(read(&directory.join("npx")), b"my own file\n");
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
    refused(
        &host,
        &["intercept", "install", "--dir", "shims"],
        3,
        "--dir shims must be absolute",
    );
    assert!(!host.work.join("shims").exists());
    for (args, message) in [
        (
            &["intercept"][..],
            "use `aethyme mcp intercept install|uninstall|status`",
        ),
        (
            &["intercept", "install", "--bogus"][..],
            "unknown option --bogus",
        ),
        (
            &["intercept", "uninstall", "x"][..],
            "unexpected argument x",
        ),
        (&["intercept", "status", "x"][..], "unexpected argument x"),
        (&["bypass", "x"][..], "unexpected argument x"),
    ] {
        refused(&host, args, 2, message);
    }
}

#[test]
fn status_names_what_is_missing_broken_or_shadowed() {
    let host = Host::new();
    let shims = host.state.join("mcp/shims");
    let shim_path = shims.display().to_string();
    let status = succeeded(&host, &["intercept", "status"]);
    assert_eq!(
        status.stdout,
        "interception: not installed (`aethyme mcp intercept install`)\n"
    );

    let installed = succeeded(&host, &["intercept", "install"]);
    assert!(
        installed
            .stdout
            .starts_with(&format!("Installed 6 shims in {shim_path} -> ")),
        "{}",
        installed.stdout
    );
    assert!(installed.stdout.contains("\n  managed entries: 0\n"));
    assert!(
        installed
            .stdout
            .contains(&format!("\n  export PATH=\"{shim_path}:$PATH\"\n"))
    );
    assert!(
        installed
            .stdout
            .contains("Aethyme never edits a shell profile.")
    );
    assert!(!installed.stdout.contains("already has it first"));
    assert_eq!(
        std::fs::read_dir(&host.home).unwrap().count(),
        0,
        "a profile was written"
    );

    let status = succeeded(&host, &["intercept", "status"]).stdout;
    assert!(
        status.starts_with(&format!(
            "interception: complete ({shim_path}), match file current\n"
        )),
        "{status}"
    );
    assert!(
        status.contains("  not on this shell's PATH; add: export PATH="),
        "{status}"
    );

    let first = format!("{shim_path}:/usr/bin:/bin");
    let run = with_path(&host, &["intercept", "status"], &first);
    assert!(
        run.stdout
            .contains("  on PATH ahead of the real launchers in this shell\n"),
        "{}",
        run.stdout
    );
    let run = with_path(&host, &["intercept", "install"], &first);
    assert!(
        run.stdout
            .contains("This shell already has it first in PATH.\n"),
        "{}",
        run.stdout
    );

    let real = host.root.join("real");
    write_executable(&real.join("npx"), "#!/bin/sh\n");
    let behind = format!("{}:{first}", real.display());
    let run = with_path(&host, &["intercept", "status"], &behind);
    assert!(
        run.stdout
            .contains("  on PATH but behind a real launcher in this shell\n"),
        "{}",
        run.stdout
    );

    std::fs::remove_file(shims.join("npx")).unwrap();
    std::fs::remove_file(shims.join("npm")).unwrap();
    write(&shims.join("npm"), "replaced by hand\n");
    let status = succeeded(&host, &["intercept", "status"]).stdout;
    assert!(status.starts_with("interception: incomplete ("), "{status}");
    assert!(status.contains("  missing shims: npx\n"), "{status}");
    assert!(status.contains("  broken shims: npm\n"), "{status}");
    refused(
        &host,
        &["intercept", "install"],
        3,
        "is a file this command did not create",
    );
    assert_eq!(read(&shims.join("npm")), b"replaced by hand\n");

    // Uninstall leaves the hand-written file and therefore the directory.
    let removed = succeeded(&host, &["intercept", "uninstall"]).stdout;
    assert!(
        removed.contains(" shims and the match file.\n"),
        "{removed}"
    );
    assert!(removed.ends_with("Remove the PATH line you added for agent hosts, if any.\n"));
    assert_eq!(read(&shims.join("npm")), b"replaced by hand\n");
}

#[test]
fn a_clean_uninstall_removes_the_directory_and_reports_each_part() {
    let host = Host::new();
    succeeded(&host, &["intercept", "install"]);
    let removed = succeeded(&host, &["intercept", "uninstall"]).stdout;
    assert!(
        removed.starts_with("Removed 6 shims and the shim directory and the match file.\n"),
        "{removed}"
    );
    assert!(!host.state.join("mcp/shims").exists());
    let again = succeeded(&host, &["intercept", "uninstall", "--json"]).json();
    assert_eq!(again["report"]["removed"], serde_json::json!([]));
    assert_eq!(again["report"]["match_file_removed"], false);
    let status = succeeded(&host, &["intercept", "status", "--json"]).json();
    assert_eq!(status["status"]["installed"], false);
    let installed = succeeded(&host, &["intercept", "install", "--json"]).json();
    assert_eq!(installed["action"], "install");
    assert_eq!(installed["status"]["complete"], true);
}

#[test]
fn a_match_file_that_cannot_be_removed_is_a_failure() {
    let host = Host::new();
    succeeded(&host, &["intercept", "install"]);
    let status = succeeded(&host, &["intercept", "status", "--json"]).json();
    let match_file = std::path::PathBuf::from(status["status"]["match_file"].as_str().unwrap());
    std::fs::remove_file(&match_file).unwrap();
    std::fs::create_dir(&match_file).unwrap();
    refused(
        &host,
        &["intercept", "uninstall"],
        1,
        "cannot remove the match file",
    );
}

#[test]
fn changing_the_managed_list_refreshes_the_shims_or_says_why_not() {
    let host = Host::new();
    succeeded(&host, &["intercept", "install"]);
    let run = succeeded(&host, &["manage", "add", "dev", "--executable", "dev-tool"]);
    assert!(
        run.stdout
            .ends_with("  interception refreshed (shims and match file)\n"),
        "{}",
        run.stdout
    );
    let shims = host.state.join("mcp/shims");
    assert!(shims.join("dev-tool").is_symlink());

    write(&shims.join("other-tool"), "mine\n");
    let run = succeeded(
        &host,
        &["manage", "add", "other", "--executable", "other-tool"],
    );
    assert!(
        run.stdout.contains("  interception NOT refreshed: "),
        "{}",
        run.stdout
    );
    assert_eq!(read(&shims.join("other-tool")), b"mine\n");
}
