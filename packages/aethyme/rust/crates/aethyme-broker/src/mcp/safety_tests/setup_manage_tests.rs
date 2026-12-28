//! `mcp manage`: the host services file is edited in place or not at all.

use std::os::unix::fs::PermissionsExt;

use super::child_tests::{Host, write};
use super::setup_tests::{read, refused, succeeded};

/// A host file with comments and an entry that is not managed.
const HOST_FILE: &str = "# owner's notes\nschema = 1\n\n[[servers]]\nname = \"dev\"  # kept\n\
                         argv = [\"npx\", \"-y\", \"dev-package\"]\n# last line\n";

fn host() -> (Host, std::path::PathBuf) {
    let host = Host::new();
    let file = host.state.join("mcp/services.toml");
    write(&file, HOST_FILE);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
    (host, file)
}

#[test]
fn a_refused_add_or_remove_leaves_the_host_file_untouched() {
    let (host, file) = host();
    for (args, code, message) in [
        (
            &["manage"][..],
            2,
            "use `aethyme mcp manage list|add|remove`",
        ),
        (
            &["manage", "drop"][..],
            2,
            "use `aethyme mcp manage list|add|remove`",
        ),
        (&["manage", "list", "dev"][..], 2, "unexpected argument dev"),
        (
            &["manage", "add", "--bogus"][..],
            2,
            "unknown option --bogus",
        ),
        (
            &["manage", "add", "--package", "p"][..],
            2,
            "manage add needs an entry name",
        ),
        (
            &["manage", "add", "dev"][..],
            2,
            "manage add needs at least one --package or --executable",
        ),
        (
            &["manage", "add", "dev", "--package", "p", "--args", "all"][..],
            2,
            "--args takes caller or pinned",
        ),
        (
            &["manage", "add", "dev", "--package", "p", "--repair", "now"][..],
            2,
            "--repair takes auto or report",
        ),
        (
            &["manage", "remove", "--bogus"][..],
            2,
            "unknown option --bogus",
        ),
        (
            &["manage", "remove"][..],
            2,
            "manage remove needs an entry name",
        ),
        (
            &["manage", "remove", "other"][..],
            3,
            "no host entry named \"other\"",
        ),
        (
            &["manage", "remove", "dev"][..],
            3,
            "\"dev\" is not managed",
        ),
    ] {
        refused(&host, args, code, message);
        assert_eq!(read(&file), HOST_FILE.as_bytes(), "{args:?}");
    }
    let run = host.run(&["manage", "remove", "dev", "--json"]);
    assert_eq!(run.code, Some(3));
    assert_eq!(run.json()["code"], "manage_refused");
}

#[test]
fn a_host_file_that_cannot_be_edited_safely_is_never_rewritten() {
    for (text, message) in [
        (
            "schema = 1\n[broken\n",
            "is not valid TOML (line 2); fix it first",
        ),
        (
            "schema = 1\nservers = 1\n",
            "is not an array of [[servers]] tables",
        ),
    ] {
        let host = Host::new();
        let file = host.state.join("mcp/services.toml");
        write(&file, text);
        refused(
            &host,
            &["manage", "add", "dev", "--package", "p"],
            3,
            message,
        );
        assert_eq!(read(&file), text.as_bytes());
    }

    // An edit that parses but would not validate is not written either.
    let (host, file) = host();
    refused(
        &host,
        &["manage", "add", "dev", "--package", "Not A Package"],
        3,
        "the edit would be refused, so nothing was written",
    );
    assert_eq!(read(&file), HOST_FILE.as_bytes());
}

#[test]
fn marking_and_unmarking_an_entry_restores_the_file_byte_for_byte() {
    let (host, file) = host();
    let added = succeeded(
        &host,
        &[
            "manage",
            "add",
            "dev",
            "--package",
            "dev-package",
            "--executable",
            "dev-tool",
            "--repair",
            "report",
        ],
    );
    assert_eq!(
        added.stdout,
        format!(
            "dev is managed ({}).\n  interception is not installed (`aethyme mcp intercept \
             install`)\n",
            file.display()
        )
    );
    let text = String::from_utf8(read(&file)).unwrap();
    for line in [
        "# owner's notes",
        "name = \"dev\"  # kept",
        "managed = true",
        "# last line",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o640
    );

    let listed = succeeded(&host, &["manage", "list"]);
    assert_eq!(
        listed.stdout,
        "dev: packages [dev-package], executables [dev-tool], repair report\n"
    );
    let listed = succeeded(&host, &["manage", "list", "--json"]).json();
    assert_eq!(listed["entries"][0]["match_executables"][0], "dev-tool");

    // Naming only an executable drops the package match.
    let again = succeeded(
        &host,
        &["manage", "add", "dev", "--executable", "dev-tool", "--json"],
    )
    .json();
    assert_eq!(again["created"], false);
    assert_eq!(again["entries"][0]["match_packages"], serde_json::json!([]));
    succeeded(&host, &["manage", "add", "dev", "--package", "dev-package"]);
    let only_package = succeeded(&host, &["manage", "list"]);
    assert_eq!(
        only_package.stdout,
        "dev: packages [dev-package], executables [], repair report\n"
    );

    let removed = succeeded(&host, &["manage", "remove", "dev"]);
    assert!(
        removed
            .stdout
            .starts_with("dev is no longer managed; the entry itself is kept.\n"),
        "{}",
        removed.stdout
    );
    let text = String::from_utf8(read(&file)).unwrap();
    assert_eq!(text, HOST_FILE);
    let listed = succeeded(&host, &["manage", "list"]);
    assert_eq!(
        listed.stdout,
        format!("No managed MCP servers ({}).\n", file.display())
    );
}

#[test]
fn a_new_entry_starts_from_what_was_named() {
    let host = Host::new();
    let file = host.state.join("mcp/services.toml");
    let run = succeeded(
        &host,
        &["manage", "add", "tool", "--executable", "tool-bin"],
    );
    assert!(
        run.stdout
            .contains("  new entry: argv = tool-bin; edit argv in the host file"),
        "{}",
        run.stdout
    );
    let run = succeeded(
        &host,
        &[
            "manage",
            "add",
            "pkg",
            "--package",
            "pkg-name",
            "--args",
            "pinned",
        ],
    );
    let text = String::from_utf8(read(&file)).unwrap();
    assert!(text.contains("args = \"pinned\""), "{text}");
    assert!(
        run.stdout.contains("new entry: argv = npx -y pkg-name;"),
        "{}",
        run.stdout
    );
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let json = succeeded(&host, &["manage", "remove", "tool", "--json"]).json();
    assert_eq!(
        (json["action"].as_str(), json["name"].as_str()),
        (Some("remove"), Some("tool"))
    );
    assert_eq!(json["entries"].as_array().unwrap().len(), 1);
}

#[test]
fn a_refused_entry_is_listed_with_why() {
    let host = Host::new();
    host.services("[[servers]]\nname = \"bad\"\nargv = [\"tool\"]\nmanaged = true\n");
    let run = succeeded(&host, &["manage", "list"]);
    assert!(run.stdout.contains("\nrefused: "), "{}", run.stdout);
    assert!(run.stdout.contains("bad"), "{}", run.stdout);
}

#[test]
fn without_a_host_directory_nothing_is_managed_or_repaired() {
    let host = Host::new();
    for args in [
        &["manage", "list"][..],
        &["manage", "add", "dev", "--package", "p"][..],
        &["manage", "remove", "dev"][..],
        &["intercept", "install"][..],
        &["intercept", "uninstall"][..],
        &["intercept", "status"][..],
        &["bypass"][..],
        &["repair", "--apply"][..],
    ] {
        let mut command = host.command(args);
        command
            .env_remove("HOME")
            .env_remove("AETHYME_HOST_STATE_DIR");
        let run = super::child_tests::Run::from(command.output().unwrap());
        assert_eq!(run.code, Some(6), "{args:?}: {}", run.stderr);
        assert!(
            run.stderr
                .contains("the host state directory cannot be resolved"),
            "{args:?}: {}",
            run.stderr
        );
    }
    assert!(!host.state.join("mcp").exists());
}
