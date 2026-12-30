use super::heavy::{known, learn};
use super::rehearsal::{Rehearsed, flagged, steps};
use super::rehearsal_report::{Score, score};
use super::*;

fn run(command: &str, peak_mib: u64, started_ms: i64) -> CommandCost {
    CommandCost {
        ended_ms: started_ms + 60_000,
        repository: Some("/repo".into()),
        command: command.into(),
        largest: command.into(),
        largest_mib: peak_mib,
        peak_mib,
        processes: 1,
        cpu_ms: 5_000,
        wall_ms: 60_000,
        queued: false,
    }
}

#[test]
fn a_command_line_gives_the_names_the_watcher_uses() {
    let line = "cd app && FOO=1 nice -n 15 pnpm run db:test | tail -3; bash -c 'python3 a/gen.py'";
    let found = steps(line);
    for name in ["pnpm db:test", "tail", "python gen.py"] {
        assert!(found.iter().any(|step| step == name), "{name}: {found:?}");
    }
}

#[test]
fn a_command_is_flagged_in_its_repository_once_it_was_heavy() {
    let folder = tempfile::tempdir().unwrap();
    let check = |text: &str, repository: &str| {
        flagged(text, Some(repository.into()), &known(folder.path()), 9)
    };
    learn(folder.path(), &run("pytest", 900, 0)).unwrap();
    assert_eq!(check("pytest -q", "/repo"), None);
    learn(folder.path(), &run("pytest", 2_000, 0)).unwrap();
    assert!(check("pytest -q", "/repo").unwrap().usually);
    learn(folder.path(), &run("pytest", 300, 0)).unwrap();
    learn(folder.path(), &run("pytest", 300, 0)).unwrap();
    assert!(!check("cd x && pytest -q", "/repo").unwrap().usually);
    assert_eq!(check("pytest -q", "/other"), None);
    let queued = "aethyme broker advanced resources run --units 3 -- pytest";
    assert_eq!(check(queued, "/repo"), None);
    // A week without a heavy run, and it is forgotten.
    learn(folder.path(), &run("pytest", 300, 8 * 86_400_000)).unwrap();
    assert_eq!(check("pytest", "/repo"), None);
}

#[test]
fn a_rehearsal_is_scored_by_what_the_commands_used() {
    let hour = 3_600_000;
    let row = |command: &str, at_ms: i64| Rehearsed {
        at_ms,
        repository: Some("/repo".into()),
        command: command.into(),
        usually: true,
    };
    let mut queued = run("build", 4_000, 3 * hour);
    queued.queued = true;
    let costs = [
        // Ran a minute before the first note, so nobody missed it.
        run("other", 3_000, hour - 61_000),
        run("pytest", 2_000, hour),
        run("pytest", 500, 2 * hour),
        queued,
        run("other", 3_000, 4 * hour),
    ];
    let rows = [
        row("pytest", hour - 1_000),
        row("pytest", 2 * hour - 1_000),
        row("build", 3 * hour),
        // Left no record: small and short. The last one may still run.
        row("pytest", 5 * hour),
        row("pytest", 9 * hour),
    ];
    let expected = Score {
        heavy: 1,
        light: 2,
        missed: 1,
        already_queued: 1,
        pending: 1,
    };
    assert_eq!(score(&rows, &costs, hour - 1_000, 9 * hour + 1), expected);
}
