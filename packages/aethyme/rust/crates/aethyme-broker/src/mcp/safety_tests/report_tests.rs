//! `mcp resolve` and `mcp status`: each refusal and why, what changed since
//! the last look, and no secret value in anything printed or recorded.

use super::child_tests::{Host, Run, git, write, write_executable};

const SECRETS: [&str; 2] = ["from-env-file-7f3a", "from-caller-9c1d"];

fn run_with_secret(host: &Host, args: &[&str]) -> Run {
    let mut command = host.command(args);
    command.env("API_TOKEN", SECRETS[1]);
    Run::from(command.output().unwrap())
}

fn without_secrets(run: &Run, host: &Host) {
    for secret in SECRETS {
        let said = [&run.stdout, &run.stderr, &host.events()];
        assert!(
            said.iter().all(|text| !text.contains(secret)),
            "{secret}: {}",
            run.stdout
        );
    }
}

#[test]
fn resolve_says_why_it_refuses_and_records_it() {
    let host = Host::new();
    let script = host.work.join("server.sh");
    write_executable(&script, "#!/bin/sh\n");
    host.services(&format!(
        "[[servers]]\nname = \"relative\"\nargv = [\"x\"]\ncwd = \"not/absolute\"\n\n\
         [[servers]]\nname = \"gone\"\nargv = [{:?}]\ncwd = {:?}\n",
        script.display().to_string(),
        host.root.join("removed").display().to_string(),
    ));
    let cases: [(&[&str], i32, &str, &str); 5] = [
        (&["resolve"], 2, "usage", "resolve needs an entry name"),
        (&["resolve", "a", "b"], 2, "usage", "unexpected argument b"),
        (
            &["resolve", "nope"],
            3,
            "unknown_entry",
            "no MCP entry named \"nope\"",
        ),
        (
            &["resolve", "relative"],
            3,
            "invalid_entry",
            "relative_path",
        ),
        (&["resolve", "gone"], 6, "missing_cwd", "does not exist"),
    ];
    for (args, code, reason, said) in cases {
        let mut json: Vec<&str> = args.to_vec();
        json.push("--json");
        let run = host.run(&json);
        assert_eq!(run.code, Some(code), "{args:?}: {}", run.stderr);
        let value = run.json();
        assert_eq!(value["code"], reason, "{value}");
        assert!(value["message"].as_str().unwrap().contains(said), "{value}");
        let text = host.run(args);
        assert_eq!(
            (text.code, text.stdout.as_str()),
            (Some(code), ""),
            "{args:?}"
        );
        assert!(
            text.stderr.starts_with("aethyme mcp: ") && text.stderr.contains(said),
            "{}",
            text.stderr
        );
    }
    let events = host.events();
    for reason in ["unknown_entry", "invalid_entry", "missing_cwd"] {
        assert!(
            events.contains(&format!("\"reason\":\"{reason}\"")),
            "{reason}: {events}"
        );
    }
}

#[test]
fn resolve_and_status_show_the_choice_without_any_secret_value() {
    let host = Host::new();
    let script = host.work.join("server.sh");
    write_executable(&script, "#!/bin/sh\necho one\n");
    write(
        &host.work.join("server.env"),
        "PASSWORD=from-env-file-7f3a\n",
    );
    host.services(&format!(
        "[[servers]]\nname = \"server\"\nflavour = \"staging\"\nargv = [{:?}, \"two words\"]\n\
         cwd = {:?}\nenv_file = \"server.env\"\nenv_allow = [\"API_TOKEN\"]\n",
        script.display().to_string(),
        host.work.display().to_string(),
    ));
    let first = run_with_secret(&host, &["resolve", "server"]);
    assert_eq!(first.code, Some(0), "{}", first.stderr);
    let shown = &first.stdout;
    assert!(
        shown.starts_with("server (host, direct, stdio, flavour staging)\n  copy: stable ("),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("  resolved: {} 'two words'  [", script.display())),
        "{shown}"
    );
    assert!(
        shown.contains(&format!("  executable: {} (19 bytes)\n", script.display())),
        "{shown}"
    );
    assert!(shown.contains("  interpreter: #!/bin/sh\n"), "{shown}");
    assert!(!shown.contains("changed since last resolution"), "{shown}");
    without_secrets(&first, &host);

    write_executable(&script, "#!/bin/sh\necho second-version\n");
    let second = run_with_secret(&host, &["resolve", "server"]);
    assert!(
        second.stdout.contains("  changed since last resolution: "),
        "{}",
        second.stdout
    );
    let json = run_with_secret(&host, &["resolve", "server", "--json"]);
    without_secrets(&json, &host);
    without_secrets(&run_with_secret(&host, &["status"]), &host);
    without_secrets(&run_with_secret(&host, &["status", "--json"]), &host);
}

#[test]
fn status_names_everything_it_will_not_run() {
    let host = Host::new();
    assert!(
        host.run(&["status"])
            .stdout
            .contains("No MCP entries are configured.\n")
    );
    assert_eq!(host.run(&["status", "--yes"]).code, Some(2));

    git(&host.work, &["init", "-q", "-b", "main"]);
    write_executable(&host.work.join("server.sh"), "#!/bin/sh\n");
    write(
        &host.work.join(".aethyme/mcp.toml"),
        "schema = 1\n[[servers]]\nname = \"repo\"\nargv = [\"./server.sh\"]\ncwd = \".\"\n\n\
         [[servers]]\nname = \"gone\"\nargv = [\"./server.sh\"]\ncwd = \"removed\"\n\n\
         [[servers]]\nname = \"host\"\nargv = [\"./server.sh\"]\n",
    );
    host.services(&format!(
        "[[servers]]\nname = \"host\"\nargv = [\"npx\", \"-y\", \"not-installed@1.0.0\"]\ncwd = {:?}\n\n\
         [[servers]]\nname = \"relative\"\nargv = [\"x\"]\ncwd = \"not/absolute\"\n",
        host.work.display().to_string()
    ));
    assert_eq!(host.run(&["connect", "host"]).code, Some(6));
    let run = host.run(&["status"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let shown = &run.stdout;
    for line in [
        "host file: ",
        "repository file: ",
        "repo (repository): untrusted; `connect` refuses it\n",
        "gone (repository): cannot plan: ",
        "(missing_cwd)\n",
        "  resolved: no (",
        "  recorded: error 1\n",
        "  failure reasons: ",
        "refused: ",
        "[relative]",
        "ignored: the repository entry host (a host entry has the same name)\n",
        "(run `aethyme mcp trust` after reviewing it)\n",
        "hub: not running (started by the first shared connect)\n",
    ] {
        assert!(shown.contains(line), "{line:?}: {shown}");
    }
}
