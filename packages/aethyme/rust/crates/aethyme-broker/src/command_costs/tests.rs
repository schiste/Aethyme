use super::feedback::{Notes, leave, take};
use super::label::label;
use super::readings::{Reading, reading, root_of};
use super::report::summarise;
use super::*;
use crate::resource_pressure::ProcessUsage;
use crate::session_holder::AgentProcess;

const HOST_MIB: u64 = 16_384;

fn cost(command: &str, peak_mib: u64, ended_ms: i64) -> CommandCost {
    CommandCost {
        ended_ms,
        repository: Some("/repo".into()),
        command: command.into(),
        largest: command.into(),
        largest_mib: peak_mib,
        peak_mib,
        processes: 1,
        cpu_ms: 5_000,
        wall_ms: 6_000,
        queued: false,
    }
}

fn seen(shell: i64, mib: u64, cpu_ms: u64, command: &str) -> Reading {
    Reading {
        shell: (shell, 1_000_000),
        agent_pid: 7,
        mib,
        cpu_ms,
        processes: 2,
        queued: false,
        pids: vec![shell, shell + 1],
        largest_pid: shell + 1,
        largest_mib: mib,
        names: Some((command.into(), command.into())),
    }
}

#[test]
fn a_label_names_the_program_and_script_and_nothing_else() {
    let cases = [
        (
            "/usr/bin/Python -u whole/b/named.py --token s3cret",
            "python named.py",
        ),
        ("python3 -m pytest tests/secret", "pytest"),
        ("python3 -c print('s3cret')", "python (inline code)"),
        ("node /opt/bin/pnpm db:scratch -- pytest", "pnpm db:scratch"),
        ("pnpm run build --filter x", "pnpm build"),
        ("/Users/me/.cargo/bin/cargo test -p x", "cargo test"),
        ("bash tools/gen.sh out", "gen.sh"),
        ("curl https://user:s3cret@host/", "curl"),
        ("node https://user:s3cret@host/?q", "node"),
    ];
    for (command, expected) in cases {
        assert_eq!(label(command).as_deref(), Some(expected), "{command}");
    }
    for wrapper in [
        "/bin/zsh -c eval 'pytest'",
        "bash packages/with-host-capacity.sh -- cargo test",
        "timeout 60 pytest",
        "aethyme broker advanced resources run --units 3 -- pytest",
    ] {
        assert_eq!(label(wrapper), None, "{wrapper}");
    }
}

#[test]
fn a_command_is_all_its_processes_named_by_its_largest_step() {
    let process = |pid: i64, command: &str| AgentProcess {
        pid,
        started: String::new(),
        command: command.into(),
    };
    let usage = |mib: u64, cpu_ms: u64| ProcessUsage {
        footprint_bytes: mib * 1024 * 1024,
        cpu_ms,
    };
    let agent = process(1, "claude");
    let shell = process(2, "/bin/zsh -c x");
    let slot = process(3, "aethyme broker advanced resources run --units 3 -- x");
    let tests = process(4, "python3 control_tests.py");
    let worker = process(5, "python3 -c worker");
    let chain = |own: &[&AgentProcess]| own.iter().map(|p| (*p).clone()).collect::<Vec<_>>();
    let tree = [
        (chain(&[&shell, &agent]), usage(2, 10)),
        (chain(&[&slot, &shell, &agent]), usage(10, 20)),
        (chain(&[&tests, &slot, &shell, &agent]), usage(100, 300)),
        (
            chain(&[&worker, &tests, &slot, &shell, &agent]),
            usage(2_000, 4_000),
        ),
    ];
    let found = reading((2, 9), &tree).unwrap();
    assert_eq!(
        (found.mib, found.cpu_ms, found.processes),
        (2_112, 4_330, 4)
    );
    assert_eq!(
        (found.agent_pid, found.largest_mib, found.queued),
        (1, 2_000, true)
    );
    let (step, largest) = found.names.unwrap();
    assert_eq!(step, "python control_tests.py");
    assert_eq!(largest, "python (inline code)");
}

#[test]
fn a_command_is_recorded_once_it_ended_with_its_highest_readings() {
    let mut recorder = Recorder::default();
    let place = |_| Some("/repo".to_owned());
    let now = 1_000;
    assert!(
        recorder
            .observe(vec![seen(10, 300, 100, "a")], now, place)
            .is_empty()
    );
    assert!(
        recorder
            .observe(vec![seen(10, 900, 4_000, "b")], now + 3_000, place)
            .is_empty()
    );
    assert!(
        recorder
            .observe(vec![seen(10, 200, 4_500, "c")], now + 6_000, place)
            .is_empty()
    );
    let ended = recorder.observe(Vec::new(), now + 9_000, place);
    assert_eq!(ended.len(), 1);
    let (agent, cost) = &ended[0];
    assert_eq!((*agent, cost.command.as_str()), (7, "b"));
    assert_eq!(
        (cost.peak_mib, cost.cpu_ms, cost.wall_ms),
        (900, 4_500, 6_000)
    );
    assert!(recorder.observe(Vec::new(), now + 12_000, place).is_empty());
}

#[test]
fn a_cheap_command_leaves_no_record() {
    let mut recorder = Recorder::default();
    recorder.observe(vec![seen(10, 20, 50, "ls")], 2_000, |_| None);
    assert!(recorder.observe(Vec::new(), 5_000, |_| None).is_empty());
}

#[test]
fn an_agent_hears_about_an_expensive_command_once_and_again_when_it_grows() {
    let mut notes = Notes::default();
    let history = || vec![cost("python named.py", 4_000, 1), cost("other", 9_000, 1)];
    assert_eq!(
        notes.about(7, &cost("ls", 300, 10), HOST_MIB, history),
        None
    );
    let first = notes
        .about(7, &cost("python named.py", 4_096, 10), HOST_MIB, history)
        .unwrap();
    assert!(first.contains("`python named.py`: up to 4.0 GB of memory (25% of this computer)"));
    assert!(first.contains("over 1 earlier runs: 3.9 GB"), "{first}");
    assert!(first.contains("work through the data in parts"), "{first}");
    assert!(first.contains("resources run --units 2"), "{first}");
    let again = cost("python named.py", 4_200, 20);
    assert_eq!(notes.about(7, &again, HOST_MIB, history), None);
    assert!(notes.about(8, &again, HOST_MIB, history).is_some());
    let grown = cost("python named.py", 8_000, 30);
    assert!(notes.about(7, &grown, HOST_MIB, history).is_some());
}

#[test]
fn a_note_is_taken_once_by_its_own_agent() {
    let folder = tempfile::tempdir().unwrap();
    for note in ["one", "two", "three"] {
        leave(folder.path(), 7, note).unwrap();
    }
    assert_eq!(take(folder.path(), 8), None);
    assert_eq!(take(folder.path(), 7).as_deref(), Some("two\nthree"));
    assert_eq!(take(folder.path(), 7), None);
}

#[test]
fn the_report_groups_runs_and_says_what_changed() {
    let mut runs: Vec<CommandCost> = (0..5).map(|n| cost("pytest", 1_000, n)).collect();
    runs.push(cost("pytest", 3_000, 9));
    runs.push(cost("tsc", 2_000, 9));
    let rows = summarise(runs, HOST_MIB);
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].command.as_str(), rows[0].runs), ("pytest", 6));
    assert_eq!(
        (rows[0].usual_peak_mib, rows[0].highest_peak_mib),
        (1_000, 3_000)
    );
    assert!(rows[0].suggestions[0].contains("Its memory grew"));
}

#[test]
fn a_queued_build_is_told_its_slots_and_not_to_split_its_data() {
    let mut build = cost("cargo test", 8_659, 0);
    build.largest = "rustc".into();
    build.queued = true;
    let found = advice::suggestions(&build, &[], HOST_MIB);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].contains("A compiler (rustc)"), "{found:?}");
    assert!(found[1].contains("--units 4"), "{found:?}");
    // Two slots hold 5.3 GB of a 16 GB computer.
    build.peak_mib = 5_000;
    assert_eq!(advice::suggestions(&build, &[], HOST_MIB).len(), 1);
}

#[test]
fn a_full_log_keeps_its_newer_half_in_whole_lines() {
    let folder = tempfile::tempdir().unwrap();
    for n in 0..20 {
        log::append(folder.path(), log::COSTS, &cost("pytest", 1_000, n)).unwrap();
    }
    let path = folder.path().join("command-costs.jsonl");
    log::trim(
        &path,
        usize::try_from(std::fs::metadata(&path).unwrap().len()).unwrap() - 1,
    )
    .unwrap();
    let left: Vec<CommandCost> = log::load(folder.path(), log::COSTS);
    assert!((9..=10).contains(&left.len()), "{}", left.len());
    assert_eq!(left.last().unwrap().ended_ms, 19);
}

#[cfg(target_os = "macos")]
#[test]
fn processor_time_includes_finished_children() {
    let before = crate::resource_pressure::process_usage(i64::from(std::process::id())).unwrap();
    let status = std::process::Command::new("/bin/sh")
        .args(["-c", "i=0; while [ $i -lt 200000 ]; do i=$((i+1)); done"])
        .status()
        .unwrap();
    assert!(status.success());
    let after = crate::resource_pressure::process_usage(i64::from(std::process::id())).unwrap();
    assert!(after.footprint_bytes > 0);
    assert!(after.cpu_ms >= before.cpu_ms + 50, "{before:?} {after:?}");
}

#[test]
fn a_command_that_replaced_its_shell_is_still_a_command() {
    let line = |commands: &[&str]| -> Vec<AgentProcess> {
        let processes = commands.iter().zip(1..);
        processes
            .map(|(command, pid)| AgentProcess {
                pid,
                started: String::new(),
                command: (*command).into(),
            })
            .collect()
    };
    let root = |commands: &[&str], later: bool| {
        let agent = i64::try_from(commands.len()).unwrap();
        root_of(&line(commands), &[agent].into(), |_, _| later)
    };
    assert_eq!(root(&["pytest", "/bin/zsh -lc x", "codex"], false), Some(2));
    assert_eq!(root(&["worker", "pytest -q", "codex"], true), Some(2));
    // What starts with the agent is one of its helpers.
    assert_eq!(root(&["helper --serve", "codex"], false), None);
    for helper in ["caffeinate -i", "node_repl", "(python3)", "npx some-mcp"] {
        assert_eq!(root(&[helper, "codex"], true), None, "{helper}");
    }
    assert_eq!(root(&["codex"], true), None);
}

#[test]
fn a_worktree_belongs_to_its_main_checkout() {
    let folder = tempfile::tempdir().unwrap();
    let main = folder.path().join("main");
    let tree = folder.path().join("tree/deep");
    std::fs::create_dir_all(main.join(".git/worktrees/tree")).unwrap();
    std::fs::create_dir_all(&tree).unwrap();
    let link = format!("gitdir: {}\n", main.join(".git/worktrees/tree").display());
    std::fs::write(folder.path().join("tree/.git"), link).unwrap();
    assert_eq!(place::repository(&tree), Some(main.clone()));
    assert_eq!(place::repository(&main), Some(main));
}

#[test]
fn heavy_commands_without_a_slot_count_against_the_pool() {
    let holders = |pids: &[i64]| pids.iter().copied().collect();
    let light = seen(10, 900, 0, "a");
    let heavy = seen(20, 1_500, 0, "b");
    let other = seen(30, 2_000, 0, "c");
    let mut queued = seen(40, 8_000, 0, "d");
    queued.queued = true;
    let count =
        |readings: &[Reading], slots: &[i64]| unqueued::units(readings, &holders(slots), HOST_MIB);
    assert_eq!(count(&[light.clone(), queued], &[]), 0);
    // 1.5 GB of 16 GB is one unit of six; 3.5 GB are two.
    assert_eq!(count(&[light, heavy.clone()], &[]), 1);
    assert_eq!(count(&[heavy.clone(), other.clone()], &[]), 2);
    // A script that took a slot by itself holds it in one of its processes.
    assert_eq!(count(&[heavy, other], &[31]), 1);
    assert_eq!(count(&[seen(50, 40_000, 0, "e")], &[]), 6);
}

#[test]
fn a_script_in_a_folder_with_a_space_keeps_its_name() {
    let folder = "/Volumes/T7/Application Support/Aethyme";
    let name = |command: String| label(&command);
    let script = name(format!("/usr/bin/python3 {folder}/work.py --all"));
    assert_eq!(script.as_deref(), Some("python work.py"));
    let program = name(format!("{folder}/target/debug/tool run"));
    assert_eq!(program.as_deref(), Some("tool"));
    assert_eq!(name("(python3)".into()), None);
}

#[test]
fn short_times_keep_a_decimal() {
    assert_eq!(words::time(178), "0.2 s");
    assert_eq!(words::time(9_400), "9.4 s");
    assert_eq!(words::time(45_000), "45 s");
}
