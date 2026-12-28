use super::hook_check::verdict;
use super::may_pause::may_pause;
use super::paused_state::{GuardState, Paused};
use super::policy::{Action, Policy};
use super::processes::Candidate;
use super::*;

fn candidate(pid: i32, start: u64, footprint_mib: u64) -> Candidate {
    Candidate {
        pid,
        start,
        program: "python3".into(),
        footprint_mib,
    }
}

fn paused(process: &Candidate) -> Paused {
    Paused {
        pid: process.pid,
        start: process.start,
        program: process.program.clone(),
        footprint_mib: process.footprint_mib,
        paused_at_ms: 0,
    }
}

/// The 2026-12-28 crash in small: processes that each grow to 2.6 GiB in
/// about ten seconds, work for 40 more, then exit. A paused one stands still
/// and keeps its memory; compression and swap are left out, so this is the hard
/// case. Returns the highest demand in percent of the host's memory and how
/// many finished within the hour.
fn simulate(guarded: bool) -> (u64, usize) {
    const TOTAL: u64 = 16 * 1024;
    const OTHERS: u64 = 6 * 1024;
    let mut work: Vec<(Candidate, u32)> = (0..15)
        .map(|n| (candidate(100 + n, 1_000 + n as u64, 0), 0))
        .collect();
    let mut stopped: Vec<Paused> = Vec::new();
    let mut policy = Policy::new(TOTAL);
    let (mut highest, mut finished) = (0, 0);
    for second in 0..3_600 {
        for (at, (process, age)) in work.iter_mut().enumerate() {
            let started = second >= at as u32 * 2;
            if started && !stopped.iter().any(|p| p.pid == process.pid) {
                *age += 1;
                process.footprint_mib = (u64::from(*age) * 260).min(2_600);
            }
        }
        let before = work.len();
        work.retain(|(_, age)| *age < 50);
        finished += before - work.len();
        let used: u64 = OTHERS + work.iter().map(|(p, _)| p.footprint_mib).sum::<u64>();
        let available = (TOTAL.saturating_sub(used) * 100 / TOTAL) as u32;
        highest = highest.max(used * 100 / TOTAL);
        if !guarded {
            continue;
        }
        let running = || {
            work.iter()
                .map(|(process, _)| process.clone())
                .filter(|p| {
                    p.footprint_mib >= processes::MIN_FOOTPRINT_MIB
                        && !stopped.iter().any(|s| s.pid == p.pid)
                })
                .collect()
        };
        match policy.tick(available, &stopped, running) {
            Action::Wait => {}
            Action::Pause(victims) => stopped.extend(victims.iter().map(paused)),
            Action::Resume(process) => stopped.retain(|other| *other != process),
        }
    }
    (highest, finished)
}

#[test]
fn the_crash_runs_out_of_memory_without_the_guard_and_finishes_with_it() {
    // The Mac restarted at about twice its memory.
    assert!(simulate(false).0 > 200);
    let (highest, finished) = simulate(true);
    assert!(highest < 150, "demand reached {highest}% of memory");
    assert_eq!(finished, 15, "paused work must still finish");
}

#[test]
fn a_single_short_reading_pauses_nothing_and_a_second_does() {
    let mut policy = Policy::new(16_384);
    let running = || vec![candidate(1, 1, 3_000), candidate(2, 2, 2_000)];
    assert_eq!(policy.tick(8, &[], running), Action::Wait);
    assert_eq!(policy.tick(12, &[], running), Action::Wait);
    assert_eq!(policy.tick(8, &[], running), Action::Wait);
    // The older process goes on although it is the larger one.
    assert_eq!(
        policy.tick(8, &[], running),
        Action::Pause(vec![candidate(2, 2, 2_000)])
    );
    // Almost nothing left: no second reading.
    let mut policy = Policy::new(16_384);
    assert_eq!(
        policy.tick(4, &[], running),
        Action::Pause(vec![candidate(2, 2, 2_000)])
    );
}

#[test]
fn a_process_with_half_of_the_memory_is_paused_even_alone() {
    let mut policy = Policy::new(16_384);
    let runaway = candidate(1, 1, 9_000);
    let small = candidate(2, 2, 300);
    let both = vec![small.clone(), runaway.clone()];
    assert_eq!(policy.choose(both), vec![runaway.clone()]);
    assert_eq!(policy.choose(vec![small]), vec![]);
    // It continues once memory is back, not merely because nothing else runs.
    let stopped = [paused(&runaway)];
    for _ in 0..20 {
        assert_eq!(policy.tick(15, &stopped, Vec::new), Action::Wait);
    }
    policy.tick(40, &stopped, Vec::new);
    policy.tick(40, &stopped, Vec::new);
    let last = policy.tick(40, &stopped, Vec::new);
    assert_eq!(last, Action::Resume(stopped[0].clone()));
}

#[test]
fn the_oldest_paused_process_continues_once_memory_is_back() {
    let stopped = [
        paused(&candidate(2, 20, 900)),
        paused(&candidate(1, 10, 900)),
    ];
    let mut policy = Policy::new(16_384);
    assert_eq!(policy.tick(40, &stopped, Vec::new), Action::Wait);
    assert_eq!(policy.tick(40, &stopped, Vec::new), Action::Wait);
    assert_eq!(
        policy.tick(40, &stopped, Vec::new),
        Action::Resume(stopped[1].clone())
    );
}

#[test]
fn only_what_an_agent_started_may_be_paused() {
    let lineage = |commands: &[&str]| commands.iter().map(|c| c.to_string()).collect::<Vec<_>>();
    let agent = "/Users/x/.local/bin/claude --resume";
    assert!(may_pause(&lineage(&[
        "python3 a.py",
        "/bin/zsh -c x",
        agent
    ])));
    for refused in [
        &[agent][..],
        &["/usr/bin/git status", agent],
        &["/x/bin/aethyme broker submit", agent],
        &["claude -p hello", "/bin/zsh -c x", agent],
        &["Chrome --headless", "node .bin/playwright-mcp", agent],
    ] {
        assert!(!may_pause(&lineage(refused)), "{refused:?}");
    }
}

#[test]
fn heavy_commands_are_refused_only_while_memory_is_short() {
    for heavy in [
        "pytest -q",
        "cd a && nice -n 15 python3 -m pytest x",
        "python3 resources/control_tests.py --changed",
        "ls | xargs -P 2 -n 1 python3 run.py",
        "FOO=1 cargo -q test -p x",
        "timeout 10m pnpm run test:unit",
        "npx vitest run",
        "bash -c 'cd x; cargo build'",
        "uv run pytest",
    ] {
        assert!(
            matches!(verdict(heavy, 9), Some(Verdict::Refuse(_))),
            "{heavy}"
        );
        assert!(
            matches!(verdict(heavy, 19), Some(Verdict::Advise(_))),
            "{heavy}"
        );
        assert_eq!(verdict(heavy, 20), None, "{heavy}");
    }
    for light in [
        "git commit -m 'run pytest'",
        "cat tests/test_a.py",
        "cargo fmt",
        "npm install",
        "rg -n pytest",
        "echo a | xargs -P 1 ls",
        "aethyme broker advanced resources run --units 3 -- pytest -q",
        "packages/aethyme/scripts/with-host-capacity.sh -- cargo test",
    ] {
        assert_eq!(verdict(light, 1), None, "{light}");
    }
}

#[test]
fn events_other_than_shell_commands_are_ignored() {
    let edit = serde_json::json!({"tool_name": "Edit", "tool_input": {"command": "pytest"}});
    assert_eq!(before_command(&edit), None);
    assert_eq!(before_command(&serde_json::Value::Null), None);
}

/// A real child is stopped, recorded, and continued: `sleep` cannot end while
/// it is stopped, and does once it continues.
#[cfg(unix)]
#[test]
fn a_real_process_stops_and_continues() {
    let directory = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new("sleep")
        .arg("0.3")
        .spawn()
        .unwrap();
    let pid = child.id() as i32;
    let start = crate::gates::process_start_time(pid).unwrap();
    let mut state = GuardState::default();
    let victims = vec![candidate(pid, start, 700), candidate(pid, start + 1, 700)];
    // Just notified: the test shows no desktop message.
    let mut notified = thresholds::now_ms();
    let act = Action::Pause(victims);
    watcher::apply(directory.path(), &mut state, act, 4, &mut notified);
    // The second names a reused pid: it is neither signalled nor recorded.
    assert_eq!(GuardState::load(directory.path()).paused.len(), 1);
    std::thread::sleep(std::time::Duration::from_millis(600));
    assert!(child.try_wait().unwrap().is_none(), "it was not stopped");

    let process = state.paused[0].clone();
    watcher::resume(directory.path(), &mut state, &process, 40);
    assert!(child.wait().unwrap().success());
    assert_eq!(GuardState::load(directory.path()), GuardState::default());
    let log = std::fs::read_to_string(directory.path().join("memory-guard.jsonl")).unwrap();
    let events: Vec<_> = log.lines().filter_map(|l| l.split('"').nth(5)).collect();
    assert_eq!(events.len(), 3, "{log}");
}

#[test]
fn a_process_that_ended_is_forgotten() {
    let mut state = GuardState {
        paused: vec![paused(&candidate(i32::MAX - 1, 5, 900))],
        hold_until_ms: 0,
    };
    assert!(state.forget_ended());
    assert!(state.paused.is_empty());
}

/// Run by hand from an agent's shell: only there does a child have an agent
/// above it. Uses 600 MiB for a few seconds.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs an agent as an ancestor"]
fn a_large_child_of_an_agent_is_found_and_paused() {
    let mut child = std::process::Command::new("python3")
        .args([
            "-c",
            "import os,time; a=os.urandom(600<<20); print(1,flush=True); time.sleep(20)",
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = [0u8; 1];
    std::io::Read::read_exact(child.stdout.as_mut().unwrap(), &mut ready).unwrap();
    let began = std::time::Instant::now();
    let found = processes::large_agent_processes(&[]);
    eprintln!("scan took {:?}: {found:?}", began.elapsed());
    let own: Vec<_> = found
        .into_iter()
        .filter(|process| process.pid == child.id() as i32)
        .collect();
    let directory = tempfile::tempdir().unwrap();
    let mut state = GuardState::default();
    let mut notified = thresholds::now_ms();
    let count = own.len();
    watcher::apply(
        directory.path(),
        &mut state,
        Action::Pause(own),
        4,
        &mut notified,
    );
    let hidden = processes::large_agent_processes(&state.paused);
    let listed = hidden
        .iter()
        .any(|process| process.pid == child.id() as i32);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(count, 1, "the child was not found");
    assert_eq!(state.paused.len(), 1);
    assert!(!listed, "a paused process is not a candidate again");
}
