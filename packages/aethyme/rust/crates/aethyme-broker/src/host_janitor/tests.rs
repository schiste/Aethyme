//! Whole passes on temporary roots with every outside reading injected.

use super::*;
use crate::host_janitor::rules::tests::{age, age_hours};
use std::cell::RefCell;

const GIB: u64 = 1024 * 1024 * 1024;

struct Fixture {
    _tmp: tempfile::TempDir,
    host_state: PathBuf,
    roots: Roots,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let home = base.join("home");
    let agent_temp = base.join("claude-501");
    let host_state = base.join("state");
    for dir in [&home, &agent_temp, &host_state] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let roots = Roots {
        home: home.clone(),
        agent_temp,
        volume: base.clone(),
        host_caches: vec![home.join("Library/Caches/Aethyme")],
        // SAFETY: geteuid has no preconditions.
        owner_uid: unsafe { libc::geteuid() },
    };
    Fixture {
        _tmp: tmp,
        host_state,
        roots,
    }
}

fn write(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"0123456789").unwrap();
}

/// A populated home: something every rule removes, and things none may.
fn populate(roots: &Roots) {
    let caches = roots.caches();
    for path in [
        caches.join("Homebrew/old.tar"),
        caches.join("Aethyme/gates/old.bin"),
        caches.join("com.apple.Safari/old.db"),
        caches.join("Renamed-Aethyme-Cache/old.bin"),
    ] {
        write(&path);
        age(&path, 40);
    }
    write(&caches.join("Homebrew/fresh.tar"));
    let pad = roots.agent_temp.join("s/1/scratchpad/notes.md");
    write(&pad);
    for path in [
        pad.clone(),
        pad.parent().unwrap().to_path_buf(),
        roots.agent_temp.join("s/1"),
    ] {
        age_hours(&path, 100);
    }
    let alias = roots.agent_temp.join("s/2/ae501/abc");
    write(&alias);
    for path in [
        alias.clone(),
        roots.agent_temp.join("s/2/ae501"),
        roots.agent_temp.join("s/2"),
    ] {
        age_hours(&path, 100);
    }
}

struct Outside {
    free: RefCell<Vec<Option<u64>>>,
    tools: RefCell<Vec<String>>,
    notes: RefCell<Vec<String>>,
    repositories: RefCell<Vec<String>>,
    memory_critical: bool,
}

impl Outside {
    fn new(free: u64) -> Self {
        Self {
            free: RefCell::new(vec![Some(free)]),
            tools: RefCell::new(Vec::new()),
            notes: RefCell::new(Vec::new()),
            repositories: RefCell::new(Vec::new()),
            memory_critical: false,
        }
    }
}

fn run(
    fixture: &Fixture,
    policy: &Policy,
    mode: Mode,
    scheduled: bool,
    now_ms: u64,
    outside: &Outside,
) -> Result<PassReport, PassError> {
    let mut free = |_: &Path| {
        let readings = outside.free.borrow();
        *readings.last().unwrap()
    };
    let mut cwds = || Cwds::Known(vec![PathBuf::from("/")]);
    let mut tool = |program: &Path, _: &[&str], _: Duration| {
        outside
            .tools
            .borrow_mut()
            .push(program.file_name().unwrap().to_string_lossy().into_owned());
        "ok".to_string()
    };
    let mut notify = |text: &str| {
        outside.notes.borrow_mut().push(text.to_string());
        true
    };
    let mut repository = |path: &Path, args: &[&str], _: Duration| {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        outside
            .repositories
            .borrow_mut()
            .push(format!("{name}:{}", args[2]));
        "ok".to_string()
    };
    let mut toolchain_evidence = |_: Instant| toolchains::Evidence {
        pins: Ok(String::new()),
        open: Cwds::Known(Vec::new()),
    };
    let mut memory_critical = || outside.memory_critical;
    let mut seams = Seams {
        now_ms,
        free: &mut free,
        cwds: &mut cwds,
        tool: &mut tool,
        notify: &mut notify,
        repository: &mut repository,
        memory_critical: &mut memory_critical,
        live_scratch: Vec::new(),
        toolchain_evidence: &mut toolchain_evidence,
        tool_path: vec![fixture.roots.home.join(".cargo/bin")],
    };
    pass(
        PassInputs {
            host_state: &fixture.host_state,
            policy,
            roots: &fixture.roots,
            mode,
            scheduled,
        },
        &mut seams,
    )
}

fn now() -> u64 {
    crate::storage_ledger::now_ms()
}

#[test]
fn plan_and_dry_run_remove_nothing_and_write_no_receipt() {
    let fixture = fixture();
    populate(&fixture.roots);
    let outside = Outside::new(100 * GIB);
    for mode in [Mode::Plan, Mode::DryRun] {
        let report = run(&fixture, &Policy::default(), mode, false, now(), &outside).unwrap();
        assert!(report.dry_run);
        assert_eq!(report.bytes_reclaimed, 0);
        let paths: Vec<_> = report.candidates.iter().map(|c| c.path.clone()).collect();
        assert!(paths.contains(&fixture.roots.caches().join("Homebrew")));
        assert!(paths.contains(&fixture.roots.agent_temp.join("s/1")));
    }
    assert!(fixture.roots.caches().join("Homebrew/old.tar").exists());
    assert!(fixture.roots.agent_temp.join("s/1").exists());
    assert!(!receipt::path(&fixture.host_state).exists());
    assert!(outside.tools.borrow().is_empty(), "nothing spawned");
}

#[test]
fn an_applied_pass_removes_only_what_the_rules_allow_and_records_it() {
    let fixture = fixture();
    populate(&fixture.roots);
    let mut policy = Policy::default();
    policy.tool_gc = false;
    let outside = Outside::new(100 * GIB);
    let report = run(&fixture, &policy, Mode::Apply, false, now(), &outside).unwrap();
    let caches = fixture.roots.caches();
    assert!(!caches.join("Homebrew/old.tar").exists());
    assert!(caches.join("Homebrew/fresh.tar").exists());
    assert!(
        !caches.join("Renamed-Aethyme-Cache/old.bin").exists(),
        "only exact Aethyme names are excluded"
    );
    assert!(
        caches.join("Aethyme/gates/old.bin").exists(),
        "Aethyme's host cache is the ledger's"
    );
    assert!(caches.join("com.apple.Safari/old.db").exists());
    assert!(!fixture.roots.agent_temp.join("s/1").exists());
    assert!(
        fixture.roots.agent_temp.join("s/2/ae501/abc").exists(),
        "Aethyme scratch stays"
    );
    assert!(report.bytes_reclaimed > 0);
    assert_eq!(report.rules["agent_scratch"].removed, 1);
    assert_eq!(report.rules["agent_scratch"].kept, 1);
    let receipt = receipt::read(&fixture.host_state);
    assert_eq!(
        receipt.last_pass.as_ref().unwrap().bytes_reclaimed,
        report.bytes_reclaimed
    );
    assert!(receipt.last_routine_unix_ms.is_some());
    assert!(
        report
            .phase_timings_ms
            .contains_key("host_janitor_discover")
    );
}

#[test]
fn a_host_cache_directory_under_any_name_is_excluded() {
    let fixture = fixture();
    let mut roots = fixture.roots.clone();
    let custom = roots.caches().join("CustomName");
    write(&custom.join("old.bin"));
    age(&custom.join("old.bin"), 40);
    roots.host_caches.push(custom.clone());
    let fixture = Fixture { roots, ..fixture };
    let outside = Outside::new(100 * GIB);
    let report = run(
        &fixture,
        &Policy::default(),
        Mode::Plan,
        false,
        now(),
        &outside,
    )
    .unwrap();
    assert!(report.candidates.is_empty(), "{:?}", report.candidates);
    assert_eq!(report.skipped[0].reason, "aethyme_host_cache");
}

#[test]
fn scheduled_ticks_are_cheap_until_the_routine_is_due_or_space_is_low() {
    let fixture = fixture();
    populate(&fixture.roots);
    let policy = Policy::default();
    let outside = Outside::new(100 * GIB);
    let start = now();
    let first = run(&fixture, &policy, Mode::Apply, true, start, &outside).unwrap();
    assert_eq!(first.decision, Some(TickDecision::Routine));
    assert!(
        outside.tools.borrow().is_empty(),
        "no tool is installed in the fixture's search path"
    );
    // Thirty minutes later: one statvfs, no walk.
    write(&fixture.roots.caches().join("Homebrew/again.tar"));
    age(&fixture.roots.caches().join("Homebrew/again.tar"), 40);
    let idle = run(
        &fixture,
        &policy,
        Mode::Apply,
        true,
        start + 1_800_000,
        &outside,
    )
    .unwrap();
    assert_eq!(idle.decision, Some(TickDecision::Idle));
    assert!(idle.rules.is_empty() && idle.candidates.is_empty());
    assert!(fixture.roots.caches().join("Homebrew/again.tar").exists());
    let receipt = receipt::read(&fixture.host_state);
    assert_eq!(
        receipt.last_tick.as_ref().unwrap().decision,
        TickDecision::Idle
    );
    assert_eq!(receipt.last_routine_unix_ms, Some(start));
    assert_eq!(
        receipt.last_pass.as_ref().unwrap().started_at_unix_ms,
        start,
        "an idle tick keeps the last pass"
    );
    // Low on space: the next tick escalates at once.
    *outside.free.borrow_mut() = vec![Some(20 * GIB)];
    let escalated = run(
        &fixture,
        &policy,
        Mode::Apply,
        true,
        start + 3_600_000,
        &outside,
    )
    .unwrap();
    assert_eq!(escalated.decision, Some(TickDecision::Escalate));
    assert_eq!(escalated.tier, Some(Tier::Low));
    assert!(!fixture.roots.caches().join("Homebrew/again.tar").exists());
    assert_eq!(
        receipt::read(&fixture.host_state).last_routine_unix_ms,
        Some(start)
    );
    // A day later the routine is due again.
    *outside.free.borrow_mut() = vec![Some(100 * GIB)];
    let daily = run(
        &fixture,
        &policy,
        Mode::Apply,
        true,
        start + 86_400_000,
        &outside,
    )
    .unwrap();
    assert_eq!(daily.decision, Some(TickDecision::Routine));
}

#[test]
fn critical_space_reports_top_consumers_and_notifies_once_per_interval() {
    let fixture = fixture();
    populate(&fixture.roots);
    write(
        &fixture
            .roots
            .home
            .join("Library/Application Support/Big/blob"),
    );
    let policy = Policy::default();
    let outside = Outside::new(5 * GIB);
    let start = now();
    let report = run(&fixture, &policy, Mode::Apply, true, start, &outside).unwrap();
    assert_eq!(report.tier, Some(Tier::Critical));
    let top = report.top_consumers.as_ref().unwrap();
    assert!(!top.is_empty() && top.len() <= 5);
    assert!(report.notified);
    assert_eq!(outside.notes.borrow().len(), 1);
    assert!(outside.notes.borrow()[0].starts_with("Only 5.0 GB free"));
    let again = run(
        &fixture,
        &policy,
        Mode::Apply,
        true,
        start + 1_800_000,
        &outside,
    )
    .unwrap();
    assert!(!again.notified, "at most one notification per interval");
    assert_eq!(outside.notes.borrow().len(), 1);
    // A dry run never notifies.
    let dry = run(
        &fixture,
        &policy,
        Mode::DryRun,
        false,
        start + 86_400_000,
        &outside,
    )
    .unwrap();
    assert!(!dry.notified && dry.top_consumers.is_some());
}

#[test]
fn escalation_runs_the_pressure_tools_but_not_the_daily_ones() {
    use std::os::unix::fs::PermissionsExt as _;
    let fixture = fixture();
    let bin = fixture.roots.home.join(".cargo/bin");
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["brew", "pip3", "go"] {
        std::fs::write(bin.join(name), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let policy = Policy::default();
    let outside = Outside::new(100 * GIB);
    let start = now();
    run(&fixture, &policy, Mode::Apply, true, start, &outside).unwrap();
    assert_eq!(*outside.tools.borrow(), vec!["brew".to_string()]);
    outside.tools.borrow_mut().clear();
    *outside.free.borrow_mut() = vec![Some(20 * GIB)];
    run(
        &fixture,
        &policy,
        Mode::Apply,
        true,
        start + 1_800_000,
        &outside,
    )
    .unwrap();
    assert_eq!(
        *outside.tools.borrow(),
        vec!["pip3".to_string(), "go".to_string()]
    );
}

#[test]
fn a_held_lock_refuses_a_second_applied_pass() {
    let fixture = fixture();
    let directory = receipt::directory(&fixture.host_state);
    std::fs::create_dir_all(&directory).unwrap();
    let _held = crate::storage_ledger::check::WorkerLock::acquire_at(
        &directory.join(receipt::LOCK_FILE),
        "host janitor",
    )
    .unwrap();
    let outside = Outside::new(100 * GIB);
    let error = run(
        &fixture,
        &Policy::default(),
        Mode::Apply,
        false,
        now(),
        &outside,
    )
    .unwrap_err();
    assert!(matches!(error, PassError::Busy(ref message) if message.contains("host janitor lock")));
    assert!(
        run(
            &fixture,
            &Policy::default(),
            Mode::Plan,
            false,
            now(),
            &outside
        )
        .is_ok()
    );
}

#[test]
fn cargo_sources_go_only_as_whole_crate_directories() {
    let fixture = fixture();
    let src = fixture.roots.cargo().join("registry/src/index.crates.io-x");
    let old = src.join("old-1.0.0");
    let used = src.join("used-1.0.0");
    for crate_dir in [&old, &used] {
        write(&crate_dir.join("src/lib.rs"));
        write(&crate_dir.join(".cargo-ok"));
        // Extracted files keep the tarball's (old) mtimes.
        age(&crate_dir.join("src/lib.rs"), 400);
        age(&crate_dir.join("src"), 400);
    }
    for path in [old.join(".cargo-ok"), old.clone()] {
        age(&path, 90);
    }
    let mut policy = Policy::default();
    policy.tool_gc = false;
    let outside = Outside::new(100 * GIB);
    run(&fixture, &policy, Mode::Apply, false, now(), &outside).unwrap();
    assert!(!old.exists(), "a crate extracted 90 days ago goes whole");
    assert!(
        used.join("src/lib.rs").exists(),
        "a recently extracted crate keeps every file"
    );
}

#[test]
fn an_untrusted_agent_temp_root_skips_its_rules_but_not_the_pass() {
    let fixture = fixture();
    populate(&fixture.roots);
    // Replace the agent temp root with a link to a directory holding the
    // same layout: nothing behind the link may be touched.
    let victim = fixture.roots.agent_temp.with_file_name("victim");
    std::fs::rename(&fixture.roots.agent_temp, &victim).unwrap();
    std::os::unix::fs::symlink(&victim, &fixture.roots.agent_temp).unwrap();
    let mut policy = Policy::default();
    policy.tool_gc = false;
    let outside = Outside::new(5 * GIB);
    let report = run(&fixture, &policy, Mode::Apply, false, now(), &outside).unwrap();
    assert!(victim.join("s/1/scratchpad/notes.md").exists());
    assert!(
        !fixture.roots.caches().join("Homebrew/old.tar").exists(),
        "the other rules still ran"
    );
    let skipped: Vec<_> = report
        .skipped
        .iter()
        .filter(|skip| skip.path == fixture.roots.agent_temp)
        .map(|skip| (skip.rule, skip.reason.as_str()))
        .collect();
    assert_eq!(
        skipped,
        vec![
            (RuleId::AgentScratch, "untrusted_directory (symlink)"),
            (RuleId::TaskOutput, "untrusted_directory (symlink)"),
        ]
    );
    assert!(
        report
            .top_consumers
            .iter()
            .flatten()
            .all(|consumer| !consumer.path.starts_with(&fixture.roots.agent_temp)),
        "no scratchpad measured through the link"
    );
    let receipt = receipt::read(&fixture.host_state);
    let last = receipt.last_pass.unwrap();
    assert!(
        last.skipped
            .iter()
            .any(|skip| skip.reason == "untrusted_directory (symlink)")
    );
}
