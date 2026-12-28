//! `mcp repair`: nothing is written without a backup of the exact bytes, and
//! a run that cannot make one writes nothing.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use super::child_tests::{Host, Run, write};
use super::setup_tests::{backups, read, refused};

const CODEX: &str = "# keep me\nmodel = \"m\"\n\n[mcp_servers.dev]\ncommand = \"npx\"\n\
                     args = [\"-y\", \"dev-package\"]\nenv = { TOKEN = \"secret-value-77\" }\n";
const CLAUDE: &str = "{\n  \"mcpServers\": {\"dev\": {\"command\": \"npx\", \"args\": [\"-y\", \"dev-package\"]}}\n}\n";

/// Run with this test binary first on `PATH` under its installed name: an
/// entry is rewritten only to a program called `aethyme`.
fn run(host: &Host, args: &[&str]) -> Run {
    let bin = host.root.join("bin");
    if !bin.exists() {
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), bin.join("aethyme")).unwrap();
    }
    let mut command = host.command(args);
    command.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    Run::from(command.output().unwrap())
}

fn succeeded(host: &Host, args: &[&str]) -> Run {
    let run = run(host, args);
    assert_eq!(run.code, Some(0), "{args:?}: {}{}", run.stdout, run.stderr);
    run
}

fn host() -> (Host, PathBuf, PathBuf) {
    let host = Host::new();
    host.services(
        "[[servers]]\nname = \"dev\"\nargv = [\"npx\", \"-y\", \"dev-package\"]\n\
         managed = true\nmatch_packages = [\"dev-package\"]\nrepair = \"auto\"\n",
    );
    let codex = host.home.join(".codex/config.toml");
    let claude = host.home.join(".claude.json");
    write(&codex, CODEX);
    write(&claude, CLAUDE);
    (host, codex, claude)
}

#[test]
fn a_usage_error_changes_nothing() {
    let (host, codex, claude) = host();
    for (args, message) in [
        (&["repair", "--bogus"][..], "unknown option --bogus"),
        (
            &["repair", "--check", "--apply"][..],
            "use --check or --apply, not both",
        ),
        (
            &["repair", "--apply", "--agent", "other"][..],
            "--agent takes codex or claude",
        ),
    ] {
        refused(&host, args, 2, message);
    }
    assert_eq!(read(&codex), CODEX.as_bytes());
    assert_eq!(read(&claude), CLAUDE.as_bytes());
    assert!(backups(&host).is_empty());
}

#[test]
fn check_says_what_would_change_and_apply_backs_up_the_exact_bytes() {
    let (host, codex, claude) = host();
    let check = succeeded(&host, &["repair"]).stdout;
    assert!(check.contains("  dev ["), "{check}");
    assert!(check.contains("): would_repair"), "{check}");
    assert!(
        check.contains("Run `aethyme mcp repair --apply` to rewrite them"),
        "{check}"
    );
    assert!(check.contains("for the JSON configurations while no agent host is running"));
    assert!(!check.contains("secret-value-77"), "{check}");
    assert_eq!(read(&codex), CODEX.as_bytes());
    assert_eq!(read(&claude), CLAUDE.as_bytes());
    assert!(backups(&host).is_empty());

    let applied = succeeded(&host, &["repair", "--apply"]).stdout;
    assert!(applied.contains("): repaired"), "{applied}");
    assert!(applied.contains("\n  backup: "), "{applied}");
    assert!(!applied.contains("secret-value-77"), "{applied}");
    let saved: Vec<Vec<u8>> = backups(&host).iter().map(|path| read(path)).collect();
    assert_eq!(saved.len(), 2);
    assert!(saved.contains(&CODEX.as_bytes().to_vec()));
    assert!(saved.contains(&CLAUDE.as_bytes().to_vec()));
    for path in backups(&host) {
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let (after_codex, after_claude) = (read(&codex), read(&claude));
    assert!(after_codex.starts_with(b"# keep me\nmodel = \"m\"\n"));

    let again = succeeded(&host, &["repair", "--apply"]).stdout;
    assert!(
        again.contains(" already start through connect\n"),
        "{again}"
    );
    assert!(!again.contains("Run `aethyme mcp repair"), "{again}");
    assert_eq!((read(&codex), read(&claude)), (after_codex, after_claude));
    assert_eq!(backups(&host).len(), 2);
}

#[test]
fn an_automatic_run_touches_only_the_codex_file_and_is_silent_when_done() {
    let (host, codex, claude) = host();
    let first = succeeded(&host, &["repair", "--auto", "--apply"]).stdout;
    assert_eq!(
        first,
        "aethyme mcp: repaired 1 managed server entry; it takes effect at the next agent start\n"
    );
    assert_ne!(read(&codex), CODEX.as_bytes());
    assert_eq!(read(&claude), CLAUDE.as_bytes());
    assert_eq!(
        succeeded(&host, &["repair", "--auto", "--apply"]).stdout,
        ""
    );

    let second = "[mcp_servers.one]\ncommand = \"npx\"\nargs = [\"-y\", \"dev-package\"]\n\
                  [mcp_servers.two]\ncommand = \"npx\"\nargs = [\"-y\", \"dev-package\"]\n";
    write(&codex, second);
    let both = succeeded(&host, &["repair", "--auto", "--apply"]).stdout;
    assert!(
        both.contains("repaired 2 managed server entries;"),
        "{both}"
    );
}

#[test]
fn without_a_backup_nothing_is_written() {
    let (host, codex, claude) = host();
    write(&host.state.join("mcp/repair-backups"), "not a directory\n");
    let ran = self::run(&host, &["repair", "--apply"]);
    assert_eq!(ran.code, Some(1), "{}{}", ran.stdout, ran.stderr);
    assert!(
        ran.stdout
            .contains("write_failed (cannot write the backup: "),
        "{}",
        ran.stdout
    );
    assert_eq!(read(&codex), CODEX.as_bytes());
    assert_eq!(read(&claude), CLAUDE.as_bytes());
    let json = self::run(&host, &["repair", "--apply", "--json"]);
    assert_eq!(json.code, Some(1));
    assert_eq!(json.json()["report"]["files"][0]["state"], "write_failed");
}

#[test]
fn one_agent_or_one_named_file_and_an_unreadable_text_are_respected() {
    let (host, codex, claude) = host();
    std::fs::write(&claude, b"\xff\xfe").unwrap();
    let run = succeeded(&host, &["repair", "--agent", "claude", "--apply"]).stdout;
    assert!(run.contains("parse_error (not UTF-8)"), "{run}");
    assert_eq!(read(&claude), b"\xff\xfe");
    assert_eq!(read(&codex), CODEX.as_bytes());

    let other = host.root.join("other.toml");
    write(&other, CODEX);
    let path = other.display().to_string();
    let run = succeeded(
        &host,
        &[
            "repair",
            "--agent",
            "codex",
            "--codex-config",
            &path,
            "--apply",
        ],
    );
    assert!(run.stdout.contains(&path), "{}", run.stdout);
    assert_ne!(read(&other), CODEX.as_bytes());
    assert_eq!(read(&codex), CODEX.as_bytes());
}

#[test]
fn with_nothing_managed_repair_says_so_and_bypass_has_nothing_to_look_for() {
    let host = Host::new();
    let codex = host.home.join(".codex/config.toml");
    write(&codex, CODEX);
    assert_eq!(
        succeeded(&host, &["repair", "--apply"]).stdout,
        "No managed MCP servers are configured (`aethyme mcp manage add`).\n"
    );
    assert_eq!(read(&codex), CODEX.as_bytes());
    assert_eq!(
        succeeded(&host, &["bypass"]).stdout,
        "bypass: no managed MCP servers are configured\n"
    );
    assert!(succeeded(&host, &["bypass", "--json"]).json()["report"].is_object());
}

#[test]
fn status_shows_the_managed_entries_with_interception_and_bypass() {
    let (host, _, _) = host();
    let status = succeeded(&host, &["status"]).stdout;
    assert!(status.contains("managed: dev\n"), "{status}");
    assert!(status.contains("interception: not installed"), "{status}");
    assert!(status.contains("bypass: "), "{status}");
    let status = succeeded(&host, &["status", "--json"]).json();
    assert!(
        status.to_string().contains("repair_on_session_start"),
        "{status}"
    );
}
