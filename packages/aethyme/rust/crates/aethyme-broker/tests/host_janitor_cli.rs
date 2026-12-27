//! `aethyme storage janitor` end to end, against a fake home, agent temp root
//! and host state named in `janitor.toml`: the real home is never read.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

const CLI: &str = env!("CARGO_BIN_EXE_broker-cli-shim");
mod common;

struct Fixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    agent: PathBuf,
    state: PathBuf,
}

/// The janitor learns which scratchpads a process still works in from
/// `/usr/sbin/lsof`, which exists on macOS (the platform the janitor serves).
/// Where it is absent the working directories are unknown and, by the
/// documented rule, no scratchpad is proposed or removed.
const SCRATCH_CWDS_KNOWN: bool = cfg!(target_os = "macos");

fn backdate(path: &Path, hours: u64) {
    let when = SystemTime::now() - Duration::from_secs(hours * 3600 + 60);
    std::fs::File::options()
        .read(true)
        .write(path.is_file())
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

fn file(path: &Path, hours_old: u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"regenerable bytes").unwrap();
    backdate(path, hours_old);
}

fn fixture(extra_config: &str) -> Fixture {
    let root = common::canonical_tempdir();
    let home = root.path().join("home");
    let agent = root.path().join("claude-501");
    let state = root.path().join("state");
    for dir in [&home, &agent, &state] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(
        state.join("janitor.toml"),
        format!(
            "tool_gc = false\nnotify = false\n{extra_config}\n[roots]\nhome = {:?}\nagent_temp = {:?}\nvolume = {:?}\n",
            home, agent, root.path()
        ),
    )
    .unwrap();
    let days = 24;
    file(&home.join("Library/Caches/Homebrew/old.tar"), 40 * days);
    file(&home.join("Library/Caches/Homebrew/new.tar"), 1);
    file(
        &home.join("Library/Caches/Aethyme/gates/old.bin"),
        40 * days,
    );
    file(
        &home.join("Library/Caches/com.apple.Safari/old.db"),
        40 * days,
    );
    let pad = agent.join("s/111/scratchpad/notes.md");
    file(&pad, 100);
    backdate(pad.parent().unwrap(), 100);
    backdate(&agent.join("s/111"), 100);
    let aethyme = agent.join("s/222/.aethyme-session-scratch/s1-abc/out.log");
    file(&aethyme, 100);
    Fixture {
        _root: root,
        home,
        agent,
        state,
    }
}

fn janitor(fixture: &Fixture, args: &[&str]) -> Output {
    let mut command = Command::new(CLI);
    command
        .arg("storage")
        .arg("janitor")
        .args(args)
        .env("HOME", &fixture.home)
        .env("AETHYME_HOST_STATE_DIR", &fixture.state)
        .env(
            "AETHYME_HOST_CACHE_DIR",
            fixture.home.join("Library/Caches/Aethyme"),
        )
        .env_remove("AETHYME_HOST_JANITOR_GENERATION")
        .env_remove("AETHYME_SESSION_SCRATCH_DIR")
        .env_remove("AETHYME_COMMAND_TEMP_DIR");
    command.output().unwrap()
}

fn json(output: &Output) -> serde_json::Value {
    assert!(
        output.status.success(),
        "stdout {}\nstderr {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn candidate_paths(pass: &serde_json::Value) -> Vec<String> {
    pass["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|candidate| candidate["path"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn plan_and_dry_run_list_candidates_and_change_nothing() {
    let fixture = fixture("");
    for args in [&["plan", "--json"][..], &["run", "--dry-run", "--json"][..]] {
        let pass = json(&janitor(&fixture, args));
        assert_eq!(pass["schema"], "aethyme.host-janitor-pass/v1");
        assert_eq!(pass["dry_run"], true);
        assert_eq!(pass["tier"], "routine");
        let paths = candidate_paths(&pass);
        let homebrew = fixture.home.join("Library/Caches/Homebrew");
        let scratch = fixture.agent.join("s/111");
        assert!(paths.contains(&homebrew.display().to_string()), "{paths:?}");
        assert_eq!(
            paths.contains(&scratch.display().to_string()),
            SCRATCH_CWDS_KNOWN,
            "{paths:?}"
        );
        assert!(
            paths
                .iter()
                .all(|path| !path.contains("Aethyme") && !path.contains("s/222")),
            "{paths:?}"
        );
        let reasons: Vec<&str> = pass["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .map(|skip| skip["reason"].as_str().unwrap())
            .collect();
        assert!(reasons.contains(&"excluded_cache"), "{reasons:?}");
        // Without a process listing every idle scratchpad is kept, by rule.
        assert_eq!(
            reasons.contains(&"process_cwds_unknown"),
            !SCRATCH_CWDS_KNOWN,
            "{reasons:?}"
        );
        // The Aethyme-owned scratchpad (s/222) is recognised by walking it,
        // which happens only after the process-cwd check has let it through.
        assert_eq!(
            reasons
                .iter()
                .any(|reason| reason.starts_with("aethyme_owned")),
            SCRATCH_CWDS_KNOWN,
            "{reasons:?}"
        );
    }
    assert!(
        fixture
            .home
            .join("Library/Caches/Homebrew/old.tar")
            .exists()
    );
    assert!(fixture.agent.join("s/111").exists());
    assert!(!fixture.state.join("host-janitor/receipt.json").exists());
}

#[test]
fn a_scheduled_run_applies_the_policy_writes_the_receipt_then_idles() {
    let fixture = fixture("");
    let pass = json(&janitor(&fixture, &["run", "--scheduled", "--json"]));
    assert_eq!(pass["decision"], "routine");
    assert!(pass["bytes_reclaimed"].as_u64().unwrap() > 0);
    assert!(
        !fixture
            .home
            .join("Library/Caches/Homebrew/old.tar")
            .exists()
    );
    assert!(
        fixture
            .home
            .join("Library/Caches/Homebrew/new.tar")
            .exists()
    );
    assert!(
        fixture
            .home
            .join("Library/Caches/Aethyme/gates/old.bin")
            .exists()
    );
    assert!(
        fixture
            .home
            .join("Library/Caches/com.apple.Safari/old.db")
            .exists()
    );
    // A scheduled pass runs at background priority, where `lsof` can use up its
    // 30 s on a busy machine (0.8.292's macOS tests). The scratchpad is then
    // kept by rule; any other reason for keeping it on macOS is a failure.
    let unknown = pass["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .any(|skip| skip["reason"] == "process_cwds_unknown");
    let listing_ms = pass["phase_timings_ms"]["host_janitor_process_cwds"]
        .as_u64()
        .unwrap();
    assert!(
        unknown != SCRATCH_CWDS_KNOWN || (unknown && listing_ms >= 30_000),
        "unknown: {unknown} after {listing_ms} ms"
    );
    assert_eq!(
        fixture.agent.join("s/111").exists(),
        unknown,
        "an idle scratchpad goes only when process working directories are known"
    );
    assert!(
        fixture
            .agent
            .join("s/222/.aethyme-session-scratch/s1-abc/out.log")
            .exists()
    );
    let receipt: serde_json::Value = serde_json::from_slice(
        &std::fs::read(fixture.state.join("host-janitor/receipt.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(receipt["schema"], "aethyme.host-janitor-receipt/v1");
    assert!(receipt["last_routine_unix_ms"].as_u64().is_some());

    file(
        &fixture.home.join("Library/Caches/Homebrew/again.tar"),
        40 * 24,
    );
    let tick = json(&janitor(&fixture, &["run", "--scheduled", "--json"]));
    assert_eq!(tick["decision"], "idle");
    assert!(
        fixture
            .home
            .join("Library/Caches/Homebrew/again.tar")
            .exists()
    );

    let status = json(&janitor(&fixture, &["status", "--json"]));
    assert_eq!(status["receipt"]["last_tick"]["decision"], "idle");
    assert_eq!(status["config"]["valid"], true);
}

#[test]
fn low_space_escalates_a_scheduled_tick_to_the_shorter_ages() {
    // Thresholds above any real disk: this volume is always "low".
    let fixture = fixture("tier1_below_gb = 1000000000\ntier2_below_gb = 0\n");
    let cache = fixture.home.join("Library/Caches/pip/http/old-wheel");
    file(&cache, 5 * 24);
    let pass = json(&janitor(&fixture, &["plan", "--json"]));
    assert_eq!(pass["tier"], "low");
    assert!(
        candidate_paths(&pass).contains(
            &fixture
                .home
                .join("Library/Caches/pip")
                .display()
                .to_string()
        )
    );
}

#[test]
fn an_invalid_config_refuses_the_pass_and_is_recorded() {
    let fixture = fixture("");
    std::fs::write(
        fixture.state.join("janitor.toml"),
        "tier1_below_gb = 5\ntier2_below_gb = 50\n",
    )
    .unwrap();
    let output = janitor(&fixture, &["run", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("must not exceed"));
    assert!(
        fixture
            .home
            .join("Library/Caches/Homebrew/old.tar")
            .exists()
    );
    let status = json(&janitor(&fixture, &["status", "--json"]));
    assert_eq!(status["config"]["valid"], false);
    assert!(
        status["receipt"]["last_error"]
            .as_str()
            .unwrap()
            .contains("must not exceed")
    );
}
