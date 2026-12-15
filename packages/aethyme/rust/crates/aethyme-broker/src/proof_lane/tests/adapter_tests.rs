use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use crate::proof_lane::adapter::{
    AdapterRun, TARGET_SCHEMA, TargetBudget, TargetFile, run_adapter,
};
use crate::proof_lane::ledger::ProofOutcome;

pub(super) const OK_RESULT: &str = r#"{"schema":"aethyme.proof-result/v1","outcome":"proved","replayed":false,"tokens":{"input":0,"output":0},"compiles":0,"report_path":null,"assumptions":[]}"#;

/// Run a throwaway bash adapter; `$out` is its output directory.
pub(super) fn run_script(
    body: &str,
    max_tokens: u64,
    wall: Duration,
) -> (AdapterRun, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let adapter = root.join("adapter.sh");
    let script = format!(
        "#!/usr/bin/env bash\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do case \"$1\" in --out) out=\"$2\"; shift 2;; *) shift;; esac; done\n{body}\n"
    );
    std::fs::write(&adapter, script).unwrap();
    std::fs::set_permissions(&adapter, std::fs::Permissions::from_mode(0o755)).unwrap();
    let target = TargetFile {
        schema: TARGET_SCHEMA,
        repo_root: root.display().to_string(),
        revision: "head".into(),
        node_ref: "function:f".into(),
        path: "src/a.py".into(),
        symbol_identity: Some("f".into()),
        start_line: 1,
        end_line: 2,
        content_digest: "d".into(),
        budget: TargetBudget {
            max_tokens,
            max_wall_seconds: wall.as_secs(),
        },
    };
    let run = run_adapter(&adapter, &target, &root.join("out"), &root, wall);
    (run, dir)
}

pub(super) fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only probes for the process.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[test]
fn a_run_that_ends_without_a_decision_and_reports_no_tokens_is_charged_the_cap() {
    let (killed, _dir) = run_script("sleep 30", 1_000, Duration::from_secs(1));
    assert_eq!(killed.outcome, ProofOutcome::Unknown);
    assert!(killed.tokens_estimated);
    assert_eq!(killed.tokens.total(), 1_000);

    let (crashed, _dir) = run_script("exit 3", 1_000, Duration::from_secs(5));
    assert_eq!(crashed.outcome, ProofOutcome::Error);
    assert_eq!(
        (crashed.tokens_estimated, crashed.tokens.total()),
        (true, 1_000)
    );

    // A decisive answer, or tokens the adapter reported, are never replaced.
    let (proved, _dir) = run_script(
        &format!("printf '%s' '{OK_RESULT}' >\"$out/result.json\""),
        1_000,
        Duration::from_secs(5),
    );
    assert_eq!(proved.outcome, ProofOutcome::Proved);
    assert_eq!((proved.tokens_estimated, proved.tokens.total()), (false, 0));
}

#[test]
fn an_oversized_result_is_an_error_and_long_fields_are_truncated() {
    let (huge, _dir) = run_script(
        "head -c 70000 /dev/zero | tr '\\0' 'x' >\"$out/result.json\"",
        0,
        Duration::from_secs(5),
    );
    assert_eq!(huge.outcome, ProofOutcome::Error);
    assert!(huge.reason.as_deref().unwrap().contains("larger than"));

    let body = r#"
long="$(head -c 3000 /dev/zero | tr '\0' 'r')"
assumptions="$(for i in $(seq 1 80); do printf '"a%s",' "$i"; done)"
printf '{"schema":"aethyme.proof-result/v1","outcome":"unknown","tokens":{"input":5,"output":5},"reason":"%s","report_path":"%s","assumptions":[%s"last"]}' "$long" "$long" "$assumptions" >"$out/result.json"
"#;
    let (long, _dir) = run_script(body, 0, Duration::from_secs(5));
    assert_eq!(long.outcome, ProofOutcome::Unknown);
    assert!(long.reason.as_deref().unwrap().chars().count() <= 520);
    assert!(long.report_path.as_deref().unwrap().chars().count() <= 520);
    assert_eq!(long.assumptions.len(), 50);
}

#[test]
fn an_adapter_log_past_its_cap_kills_the_adapter() {
    let started = std::time::Instant::now();
    let (run, dir) = run_script(
        "head -c 3000000 /dev/zero; sleep 30",
        0,
        Duration::from_secs(20),
    );
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(run.outcome, ProofOutcome::Error);
    assert!(run.reason.as_deref().unwrap().contains("adapter.log"));
    let log = dir.path().canonicalize().unwrap().join("out/adapter.log");
    assert!(Path::new(&log).metadata().unwrap().len() <= 1024 * 1024);
}

#[test]
fn a_grandchild_left_behind_by_a_normal_exit_is_killed() {
    let body = format!(
        "sleep 60 &\necho $! >\"$out/pid\"\nprintf '%s' '{OK_RESULT}' >\"$out/result.json\"\nexit 0"
    );
    let (run, dir) = run_script(&body, 0, Duration::from_secs(10));
    assert_eq!(run.outcome, ProofOutcome::Proved);
    let pid: i32 = std::fs::read_to_string(dir.path().canonicalize().unwrap().join("out/pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut gone = false;
    for _ in 0..40 {
        if !alive(pid) {
            gone = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if !gone {
        // SAFETY: clean up the stray test process before failing.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(gone, "the grandchild outlived the adapter");
}
