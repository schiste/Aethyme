//! The shell adapters, driven with a fake `claude`: no model, no network.
//! Tests that need jq, python3 or a command sandbox skip (loudly) where the
//! host lacks them, so the suite stays green on a bare CI image.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::project_fixtures::write;
use crate::proof_lane::ProjectLane;
use crate::proof_lane::owner_digest::aggregate;
use crate::proof_lane::owner_files::collect;

fn adapters() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts/adapters")
}

pub(super) fn on_path(program: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {program}")])
        .output()
        .is_ok_and(|output| output.status.success())
}

fn has_tools() -> bool {
    let ok = on_path("jq") && on_path("python3");
    if !ok {
        eprintln!("skipped: jq and python3 are needed");
    }
    ok
}

/// Run a bash snippet that sources the shared library.
pub(super) fn lib(snippet: &str, path: &str) -> (i32, String) {
    let script = format!(
        ". '{}'; {snippet}",
        adapters().join("lib/code-proof-common.sh").display()
    );
    let output = Command::new("/bin/bash")
        .args(["-c", &script])
        .env("PATH", path)
        .output()
        .unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

pub(super) fn system_path() -> String {
    std::env::var("PATH").unwrap()
}

fn sandbox_available() -> bool {
    lib("cp_sandbox_supported", &system_path()).0 == 0
}

/// A skill directory, a fake `claude` that records what it was given and
/// ends a session by writing a STOP question, and a bin directory.
struct Rig {
    dir: tempfile::TempDir,
}

impl Rig {
    fn new(preflight: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write(&root.join("skill/SKILL.md"), "# skill\n");
        write(&root.join("skill/scripts/preflight.sh"), preflight);
        write(
            &root.join("skill/semantics/Core/Interp.lean"),
            "def x := 1\n",
        );
        write(&root.join("skill/semantics/.lake/build/x.olean"), "o\n");
        // Already built: the fake `lake` leaves the outputs as they are.
        write(
            &root.join("skill/semantics/.lake/build/Built.olean"),
            "built\n",
        );
        std::fs::create_dir_all(root.join("skill/proofcert/verifier")).unwrap();
        // A `lake` that "builds" the semantics where it is run, and records it.
        write(
            &root.join("bin/lake"),
            "#!/bin/sh\nprintf '%s\\n' \"$PWD $*\" >> \"$TMPDIR/lake-ran\"\n\
             mkdir -p .lake/build\n[ -f .lake/build/Built.olean ] || printf 'built\\n' > .lake/build/Built.olean\n",
        );
        write(
            &root.join("bin/claude"),
            "#!/usr/bin/env bash\ntouch .code-proof/claude-invoked\n\
             if [ -f .code-proof/tamper-semantics ]; then\n\
               printf 'planted\\n' >> \"$(cat .code-proof/tamper-semantics)\"\nfi\n\
             printf '%s\\n' \"$@\" > .code-proof/claude-argv\n\
             lane=\"$(ls .code-proof | grep -E '^(flight|cert)$' | head -n 1)\"\n\
             mkdir -p \".code-proof/$lane\"\n\
             printf '## D1 [open] May lookup be empty?\\n' > \".code-proof/$lane/DECISIONS.md\"\n\
             echo '{\"type\":\"assistant\",\"message\":{\"id\":\"m\",\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}'\n\
             echo '{\"type\":\"result\",\"is_error\":false,\"usage\":{\"input_tokens\":100,\"cache_creation_input_tokens\":20,\"output_tokens\":30}}'\n",
        );
        for script in ["bin/claude", "bin/lake", "skill/scripts/preflight.sh"] {
            std::fs::set_permissions(root.join(script), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        Self { dir }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// A workdir with owner-only files and a target.json for `lane`.
    fn target(&self, lane: &str, allow_semantics: bool) -> PathBuf {
        let root = self.root();
        let work = root.join("work");
        let state = work.join(format!(".code-proof/{lane}"));
        write(&work.join("src/parser/a.c"), "int a;\n");
        write(&state.join("Props/p.txt"), "property\n");
        write(&state.join("pinned/Pinned/Challenge.lean"), "theorem a\n");
        // The workdir is a checkout: the adapter exports its scope from HEAD
        // for the preflight. `.code-proof` stays untracked.
        for args in [
            vec!["init", "-q"],
            vec!["add", "src"],
            vec![
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "x",
            ],
        ] {
            let status = Command::new("git")
                .args(&args)
                .current_dir(&work)
                .status()
                .unwrap();
            assert!(status.success(), "{args:?}");
        }
        let owner = |name: &str| format!("{}/{name}", state.display());
        let target = serde_json::json!({
            "schema": "aethyme.proof-adapter/v1", "lane": lane, "project": "parser",
            "paths": ["src/parser/**"], "repo_root": work, "revision": "abc",
            "action": "start", "state_dir": state,
            "owner_only": [owner("pinned"), owner("Props")], "owner_only_globs": [],
            "allow_semantics_extension": allow_semantics,
            "budget": {"max_tokens": 2_000_000, "max_wall_seconds": 7200},
        });
        write(&root.join("target.json"), &target.to_string());
        root.join("target.json")
    }

    fn run(&self, adapter: &str, target: &Path, extra_bin: Option<&Path>) -> serde_json::Value {
        let root = self.root();
        let mut path = format!("{}:{}", root.join("bin").display(), system_path());
        if let Some(extra) = extra_bin {
            path = format!("{}:{path}", extra.display());
        }
        let status = Command::new("/bin/bash")
            .arg(adapters().join(adapter))
            .args(["--target"])
            .arg(target)
            .arg("--out")
            .arg(root.join("out"))
            .env("PATH", path)
            .env("CODE_PROOF_SKILL_DIR", root.join("skill"))
            .status()
            .unwrap();
        assert!(status.code().is_some());
        let text = std::fs::read_to_string(root.join("out/result.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }
}

#[test]
fn every_adapter_and_the_shared_library_pass_shellcheck() {
    if !on_path("shellcheck") {
        eprintln!("skipped: shellcheck is not installed");
        return;
    }
    let dir = adapters();
    let files = [
        "code-proof-breeze.sh",
        "code-proof-flight.sh",
        "code-proof-cert.sh",
        "lib/code-proof-common.sh",
        "lib/code-proof-project.sh",
    ];
    let output = Command::new("shellcheck")
        .current_dir(&dir)
        .arg("-x")
        .args(files)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn no_adapter_names_a_write_permission_rule() {
    // Claude Code matches file permission rules on Edit only (it warns that a
    // Write rule is never matched), so breeze and both libraries carry none.
    for file in [
        "code-proof-breeze.sh",
        "code-proof-flight.sh",
        "code-proof-cert.sh",
        "lib/code-proof-common.sh",
        "lib/code-proof-project.sh",
    ] {
        let text = std::fs::read_to_string(adapters().join(file)).unwrap();
        assert!(!text.contains("\"Write("), "{file} has a Write(...) rule");
        assert!(!text.contains("+(\"Write("), "{file}");
    }
}

#[test]
fn the_cert_platform_gate_refuses_anything_but_linux_x86_64_with_proofcert() {
    if !has_tools() {
        return;
    }
    let rig = Rig::new("#!/bin/sh\necho 'PREFLIGHT OK'\n");
    let root = rig.root();
    let skill = root.join("skill");
    for (system, machine, proofcert, passes) in [
        ("Darwin", "arm64", true, false),
        ("Linux", "aarch64", true, false),
        ("Linux", "x86_64", false, false),
        ("Linux", "x86_64", true, true),
    ] {
        std::fs::create_dir_all(root.join("gate-out")).unwrap();
        let skill_dir = if proofcert {
            skill.clone()
        } else {
            root.join("no-proofcert")
        };
        write(&skill_dir.join("SKILL.md"), "# skill\n");
        let snippet = format!(
            "uname() {{ if [ \"$1\" = -s ]; then echo {system}; else echo {machine}; fi; }}; \
             out='{0}'; result='{0}/result.json'; ADAPTER_VERSION=t; CP_SCOPE=cert; \
             CODE_PROOF_SKILL_DIR='{1}'; cp_require_cert_platform; echo reached",
            root.join("gate-out").display(),
            skill_dir.display()
        );
        let (code, stdout) = lib(&snippet, &system_path());
        assert_eq!(code == 0, passes, "{system} {machine} {proofcert}");
        assert_eq!(stdout.contains("reached"), passes);
        if !passes {
            assert_eq!(code, 2);
            let result: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(root.join("gate-out/result.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(result["outcome"], "adapter_unavailable");
            assert_eq!(result["tokens"]["input"], 0);
        }
    }
}

#[test]
fn the_cert_adapter_stops_at_the_gate_before_preflight_and_before_any_token() {
    if !has_tools() {
        return;
    }
    let rig = Rig::new("#!/bin/sh\ntouch \"$TMPDIR/preflight-ran\"\necho 'PREFLIGHT OK'\n");
    let root = rig.root();
    let target = rig.target("cert", false);
    // A `uname` that says macOS stands in for the platform, ahead of the real one.
    write(
        &root.join("shim/uname"),
        "#!/bin/sh\nif [ \"$1\" = -s ]; then echo Darwin; else echo arm64; fi\n",
    );
    std::fs::set_permissions(
        root.join("shim/uname"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let result = rig.run("code-proof-cert.sh", &target, Some(&root.join("shim")));
    assert_eq!(result["outcome"], "adapter_unavailable");
    assert!(result["reason"].as_str().unwrap().contains("Linux x86_64"));
    assert_eq!(result["tokens"]["input"].as_u64(), Some(0));
    let work = root.join("work/.code-proof");
    assert!(!work.join("claude-invoked").exists());
    assert!(
        !root.join("out/tmp/preflight-ran").exists(),
        "the gate comes before preflight"
    );
}

#[test]
fn a_preflight_stop_is_unavailable_at_zero_tokens() {
    if !has_tools() || !sandbox_available() {
        eprintln!("skipped: needs jq, python3 and a command sandbox");
        return;
    }
    let lane = "flight";
    let rig = Rig::new(
        "#!/bin/sh\necho 'STOP  no lean toolchain'\necho 'PREFLIGHT: 1 STOP(s). Report them to the human and wait.'\nexit 3\n",
    );
    let target = rig.target(lane, false);
    let result = rig.run(&format!("code-proof-{lane}.sh"), &target, None);
    assert_eq!(result["outcome"], "adapter_unavailable");
    assert!(
        result["reason"]
            .as_str()
            .unwrap()
            .contains("no lean toolchain")
    );
    assert_eq!(result["tokens"]["output"].as_u64(), Some(0));
    assert!(!rig.root().join("work/.code-proof/claude-invoked").exists());
}

#[test]
fn preflight_never_runs_or_reads_anything_the_agent_could_have_written() {
    if !has_tools() || !sandbox_available() {
        eprintln!("skipped: needs jq, python3 and a command sandbox");
        return;
    }
    // A preflight that, like a Lake build, executes every lakefile it finds
    // in its working tree and lists the files it was handed.
    let rig = Rig::new(
        "#!/bin/sh\nfind . -name 'lakefile.lean' -exec sh {} \\;\n\
         find . -type f | sort > \"$TMPDIR/preflight-saw\"\necho 'PREFLIGHT OK'\n",
    );
    let root = rig.root();
    let target = rig.target("flight", false);
    let state = root.join("work/.code-proof/flight");
    // Planted by an earlier session: it writes a canary when it is executed.
    write(
        &state.join("lakefile.lean"),
        "touch \"$TMPDIR/canary\"\ntouch /dev/null\n",
    );
    write(&state.join("build.py"), "print(1)\n");
    // An untracked file in the scope (agent-written, never committed).
    write(&root.join("work/src/parser/untracked.c"), "int u;\n");
    let result = rig.run("code-proof-flight.sh", &target, None);
    assert_eq!(result["state"], "awaiting_decision", "{result}");
    let out = root.join("out");
    assert!(!out.join("tmp/canary").exists(), "the planted lakefile ran");
    let saw = std::fs::read_to_string(out.join("tmp/preflight-saw")).unwrap();
    assert!(saw.contains("src/parser/a.c"), "{saw}");
    assert!(!saw.contains(".code-proof"), "{saw}");
    assert!(!saw.contains("untracked.c"), "only committed files: {saw}");
}

#[test]
fn the_flight_sandbox_denies_the_owners_files_and_the_semantics_tree() {
    if !has_tools() || !sandbox_available() {
        eprintln!("skipped: needs jq, python3 and a command sandbox");
        return;
    }
    let rig = Rig::new("#!/bin/sh\necho 'PREFLIGHT OK'\n");
    let root = rig.root();
    let target = rig.target("flight", false);
    let result = rig.run("code-proof-flight.sh", &target, None);
    assert_eq!(result["scope"], "flight");
    assert_eq!(result["lane"], "flight");
    assert_eq!(result["state"], "awaiting_decision");
    assert_eq!(result["open_decisions"][0], "D1 May lookup be empty?");
    assert_eq!(result["tokens"]["input"], 120);
    assert_eq!(result["outcome"], "unknown");
    let work = root.join("work");
    let argv = std::fs::read_to_string(work.join(".code-proof/claude-argv")).unwrap();
    let lines: Vec<&str> = argv.lines().collect();
    let settings: serde_json::Value = serde_json::from_str(
        lines[lines.iter().position(|line| *line == "--settings").unwrap() + 1],
    )
    .unwrap();
    let strings = |value: &serde_json::Value| -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap().to_string())
            .collect()
    };
    let filesystem = &settings["sandbox"]["filesystem"];
    let deny_write = strings(&filesystem["denyWrite"]);
    let allow_write = strings(&filesystem["allowWrite"]);
    let state = work.join(".code-proof/flight");
    for owned in ["pinned", "Props"] {
        assert!(
            deny_write.contains(&format!("{}/{owned}", state.display())),
            "{owned}"
        );
    }
    // The whole semantics tree is read-only, its `.lake` build output
    // included: the adapter builds it itself, before the session.
    let sem = format!("{}/skill/semantics", root.display());
    assert!(deny_write.contains(&sem));
    assert!(
        !allow_write.iter().any(|path| path.starts_with(&sem)),
        "{allow_write:?}"
    );
    assert!(
        settings["permissions"]["deny"]
            .to_string()
            .contains(&format!("Edit(/{sem}/**)"))
    );
    // The code under check is read-only; .code-proof is writable.
    assert!(deny_write.contains(&format!("{}/src", work.display())));
    assert!(allow_write.contains(&format!("{}/.code-proof", work.display())));
    // Permission rules use the absolute `//` form and are Edit rules only:
    // Claude Code never matches a `Write(...)` rule (it warns for each), and
    // an Edit rule covers every file-editing tool.
    let deny = strings(&settings["permissions"]["deny"]);
    for owned in ["Props", "pinned"] {
        assert!(
            deny.contains(&format!("Edit(/{}/{owned}/**)", state.display())),
            "{owned}"
        );
    }
    assert!(
        deny.iter().all(|rule| rule.starts_with("Edit(")),
        "{deny:?}"
    );
    assert!(
        !settings.to_string().contains("Write("),
        "no Write(...) rule anywhere"
    );
    assert!(!argv.contains("Write("), "no Write(...) rule in the argv");
    assert!(lines.contains(&"--disallowedTools"));
    assert!(lines.contains(&"--permission-mode") && lines.contains(&"dontAsk"));
    // The prompt is several lines of the same argv.
    assert!(argv.contains("Never author, edit, pin or approve anything under"));
    assert!(argv.contains("src/parser/**"));
    assert!(argv.contains("do not extend it"));
}

#[test]
fn the_adapter_builds_the_semantics_itself_and_the_agent_cannot_move_its_outputs() {
    if !has_tools() || !sandbox_available() {
        eprintln!("skipped: needs jq, python3 and a command sandbox");
        return;
    }
    let rig = Rig::new("#!/bin/sh\necho 'PREFLIGHT OK'\n");
    let root = rig.root();
    let target = rig.target("flight", false);
    let sem = root.join("skill/semantics");
    let result = rig.run("code-proof-flight.sh", &target, None);
    // Built once, in the semantics directory, before the agent ran.
    let ran = std::fs::read_to_string(root.join("out/tmp/lake-ran")).unwrap();
    assert_eq!(ran.lines().count(), 1, "{ran}");
    assert!(
        ran.starts_with(&format!("{} build", sem.display())),
        "{ran}"
    );
    assert_eq!(result["state"], "awaiting_decision", "{result}");
    assert_ne!(result["outcome"], "error");
    let before = result["semantics_digest_before"].as_str().unwrap();
    assert_eq!(result["semantics_digest_after"], before);
    assert_eq!(result["semantics_dir"], sem.display().to_string());
    assert!(result.get("semantics_extended").is_none());
    // The digest is the one the broker recomputes.
    let (_, shell) = lib(
        &format!("cp_tree_digest '{}'", sem.display()),
        &system_path(),
    );
    assert_eq!(shell.trim(), before);
}

#[test]
fn output_planted_in_the_semantics_during_the_session_is_an_error() {
    if !has_tools() || !sandbox_available() {
        eprintln!("skipped: needs jq, python3 and a command sandbox");
        return;
    }
    let rig = Rig::new("#!/bin/sh\necho 'PREFLIGHT OK'\n");
    let root = rig.root();
    let target = rig.target("flight", false);
    // The fake agent is not sandboxed here: it stands for one that got
    // through, planting a trace file the next session would trust.
    write(
        &root.join("work/.code-proof/tamper-semantics"),
        &root
            .join("skill/semantics/.lake/build/Planted.trace")
            .display()
            .to_string(),
    );
    let result = rig.run("code-proof-flight.sh", &target, None);
    assert_eq!(result["outcome"], "error", "{result}");
    assert_eq!(
        result["reason"],
        "semantics build outputs changed during the session"
    );
    assert_ne!(
        result["semantics_digest_before"],
        result["semantics_digest_after"]
    );
}

#[test]
fn a_build_that_changes_the_outputs_ends_the_session_before_the_agent() {
    if !has_tools() || !sandbox_available() {
        eprintln!("skipped: needs jq, python3 and a command sandbox");
        return;
    }
    let rig = Rig::new("#!/bin/sh\necho 'PREFLIGHT OK'\n");
    let root = rig.root();
    std::fs::remove_file(root.join("skill/semantics/.lake/build/Built.olean")).unwrap();
    let target = rig.target("flight", false);
    let result = rig.run("code-proof-flight.sh", &target, None);
    assert_eq!(result["outcome"], "adapter_unavailable", "{result}");
    assert!(result["reason"].as_str().unwrap().contains("rebuilt"));
    assert_eq!(result["tokens"]["input"].as_u64(), Some(0));
    assert!(!root.join("work/.code-proof/claude-invoked").exists());
    // The next session starts from the built tree and runs.
    let again = rig.run("code-proof-flight.sh", &target, None);
    assert_eq!(again["state"], "awaiting_decision", "{again}");
}

#[test]
fn a_target_skill_dir_is_the_skill_the_adapter_uses() {
    if !has_tools() || !sandbox_available() {
        eprintln!("skipped: needs jq, python3 and a command sandbox");
        return;
    }
    let rig = Rig::new("#!/bin/sh\necho 'PREFLIGHT OK'\n");
    let root = rig.root();
    let target = rig.target("flight", false);
    let mut json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
    json["skill_dir"] = root.join("skill").display().to_string().into();
    write(&target, &json.to_string());
    // The environment names a directory with no skill: the target wins.
    let status = Command::new("/bin/bash")
        .arg(adapters().join("code-proof-flight.sh"))
        .args(["--target"])
        .arg(&target)
        .arg("--out")
        .arg(root.join("out"))
        .env(
            "PATH",
            format!("{}:{}", root.join("bin").display(), system_path()),
        )
        .env("CODE_PROOF_SKILL_DIR", root.join("not-a-skill"))
        .status()
        .unwrap();
    assert!(status.code().is_some());
    let result: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("out/result.json")).unwrap())
            .unwrap();
    assert_eq!(result["state"], "awaiting_decision", "{result}");
}

#[test]
fn a_failed_semantics_build_is_unavailable_at_zero_tokens() {
    if !has_tools() || !sandbox_available() {
        eprintln!("skipped: needs jq, python3 and a command sandbox");
        return;
    }
    let rig = Rig::new("#!/bin/sh\necho 'PREFLIGHT OK'\n");
    let root = rig.root();
    write(
        &root.join("bin/lake"),
        "#!/bin/sh\necho 'build broke' >&2\nexit 1\n",
    );
    let target = rig.target("flight", false);
    let result = rig.run("code-proof-flight.sh", &target, None);
    assert_eq!(result["outcome"], "adapter_unavailable");
    assert!(
        result["reason"]
            .as_str()
            .unwrap()
            .contains("building the shared semantics failed")
    );
    assert!(!root.join("work/.code-proof/claude-invoked").exists());
}

#[test]
fn semantics_extension_is_writable_only_when_the_config_allows_it() {
    if !has_tools() || !sandbox_available() {
        eprintln!("skipped: needs jq, python3 and a command sandbox");
        return;
    }
    let rig = Rig::new("#!/bin/sh\necho 'PREFLIGHT OK'\n");
    let root = rig.root();
    let target = rig.target("flight", true);
    rig.run("code-proof-flight.sh", &target, None);
    let argv = std::fs::read_to_string(root.join("work/.code-proof/claude-argv")).unwrap();
    let lines: Vec<&str> = argv.lines().collect();
    let settings: serde_json::Value = serde_json::from_str(
        lines[lines.iter().position(|line| *line == "--settings").unwrap() + 1],
    )
    .unwrap();
    let sem = format!("{}/skill/semantics", root.display());
    let allow_write: Vec<&str> = settings["sandbox"]["filesystem"]["allowWrite"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect();
    assert!(allow_write.contains(&sem.as_str()));
    // The adapter does not build it, and says the session extended it.
    assert!(!root.join("out/tmp/lake-ran").exists());
    let result: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("out/result.json")).unwrap())
            .unwrap();
    assert_eq!(result["semantics_extended"], true);
    assert!(result.get("semantics_digest_before").is_none());
    let deny = settings["permissions"]["deny"].to_string();
    assert!(!deny.contains("semantics"));
    // The owner's files stay denied either way.
    assert!(deny.contains("Props"));
}

#[test]
fn the_cert_sandbox_protects_proofcert_and_the_statement_modules() {
    if !has_tools()
        || !sandbox_available()
        || !cfg!(all(target_os = "linux", target_arch = "x86_64"))
    {
        eprintln!("skipped: the cert adapter runs on Linux x86_64 only");
        return;
    }
    let rig = Rig::new("#!/bin/sh\necho 'PREFLIGHT OK'\n");
    let root = rig.root();
    let target = rig.target("cert", false);
    let result = rig.run("code-proof-cert.sh", &target, None);
    assert_eq!(result["lane"], "cert");
    let argv = std::fs::read_to_string(root.join("work/.code-proof/claude-argv")).unwrap();
    assert!(argv.contains(&format!("{}/skill/proofcert", root.display())));
}

#[test]
fn the_shell_digest_is_the_digest_the_broker_records() {
    if !has_tools() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().canonicalize().unwrap();
    let state = work.join(".code-proof/flight");
    write(&state.join("Props/a b.txt"), "with a space\n");
    write(&state.join("Props/z/deep.txt"), "deep\n");
    write(&state.join("pinned/Pinned/Challenge.lean"), "theorem\n");
    write(&state.join("Props/Éa.txt"), "non ascii\n");
    let broker = aggregate(&collect(&work, ProjectLane::Flight).unwrap());
    let snippet = format!(
        "cp_owner_digest '{}' .code-proof/flight/pinned .code-proof/flight/Props",
        work.display()
    );
    let (code, stdout) = lib(&snippet, &system_path());
    assert_eq!(code, 0);
    assert_eq!(stdout.trim(), broker);
    // No owner files at all: the digest of the empty listing, in both.
    let empty = tempfile::tempdir().unwrap();
    let broker_empty = aggregate(&collect(empty.path(), ProjectLane::Flight).unwrap());
    let snippet = format!(
        "cp_owner_digest '{}' .code-proof/flight/pinned",
        empty.path().display()
    );
    assert_eq!(lib(&snippet, &system_path()).1.trim(), broker_empty);
}

#[test]
fn the_shell_reads_the_report_marker_and_decisions_like_the_broker() {
    if !has_tools() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().canonicalize().unwrap();
    write(
        &state.join("REPORT.md"),
        "\n# parser — flight lane: bug confirmed\nbody\n",
    );
    write(
        &state.join("DECISIONS.md"),
        "<!--\n## D1 [open] example\n-->\n## D2 [open] real question\n## D3 [ruled] done\n",
    );
    let (_, outcome) = lib(
        &format!("cp_report_outcome '{}' flight", state.display()),
        &system_path(),
    );
    assert_eq!(outcome, "bug confirmed");
    let (_, other_lane) = lib(
        &format!("cp_report_outcome '{}' cert", state.display()),
        &system_path(),
    );
    assert_eq!(other_lane, "");
    let (_, decisions) = lib(
        &format!("cp_open_decisions '{}'", state.display()),
        &system_path(),
    );
    assert_eq!(decisions.trim(), "D2 real question");
}

#[test]
fn breeze_keeps_its_result_after_the_shared_library_refactor() {
    if !has_tools() || !sandbox_available() {
        eprintln!("skipped: needs jq, python3 and a command sandbox");
        return;
    }
    let rig = Rig::new("#!/bin/sh\necho 'PREFLIGHT OK'\n");
    let root = rig.root();
    write(&root.join("export/a.py"), "x = 1\n");
    write(
        &root.join("bin/claude"),
        "#!/usr/bin/env bash\n\
         out=\"$(printf '%s' \"$2\" | sed -n 's/^Write \\(.*\\)\\/REPORT.md\\. Its last line.*/\\1/p')\"\n\
         printf '# R\\nAETHYME-RESULT outcome=proved replay=NONE compiles=3\\n' > \"$out/REPORT.md\"\n\
         echo '{\"type\":\"result\",\"is_error\":false,\"usage\":{\"input_tokens\":100,\"cache_creation_input_tokens\":20,\"output_tokens\":30}}'\n",
    );
    let target = serde_json::json!({
        "schema": "aethyme.proof-adapter/v1", "repo_root": root.join("export"), "revision": "abc",
        "path": "a.py", "symbol_identity": "f", "start_line": 1, "end_line": 3,
        "budget": {"max_tokens": 1000, "max_wall_seconds": 60},
    });
    write(&root.join("target.json"), &target.to_string());
    let output = Command::new("/bin/bash")
        .arg(adapters().join("code-proof-breeze.sh"))
        .arg("--target")
        .arg(root.join("target.json"))
        .arg("--out")
        .arg(root.join("out"))
        .current_dir(root.join("export"))
        .env(
            "PATH",
            format!("{}:{}", root.join("bin").display(), system_path()),
        )
        .env("CODE_PROOF_SKILL_DIR", root.join("skill"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("out/result.json")).unwrap())
            .unwrap();
    assert_eq!(result["outcome"], "proved");
    assert_eq!(result["scope"], "breeze");
    assert_eq!(result["adapter_version"], "code-proof-breeze/1");
    assert_eq!(
        (
            result["tokens"]["input"].as_u64(),
            result["tokens"]["output"].as_u64()
        ),
        (Some(120), Some(30))
    );
    assert_eq!(result["compiles"], 3);
    // The breeze result has none of the project lanes' additive fields.
    for field in ["lane", "state", "open_decisions", "pinned_digest"] {
        assert!(result.get(field).is_none(), "{field}");
    }
}
