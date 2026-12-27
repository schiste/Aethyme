//! A gate that was cancelled, could not start, lost its resources or could
//! not be admitted is never a pass, and nothing reusable is recorded for it.

use super::*;

fn marker(root: &Path) -> GateArtifactUseGuard {
    match crate::file_lock::artifact_use::begin_artifact_use(root, root, 0, "gate-test:0:refusal")
        .unwrap()
    {
        crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => {
            GateArtifactUseGuard::with_producer(*producer)
        }
        crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => {
            panic!("Unix test filesystem should support directory sync")
        }
    }
}

/// Whether the checkout has no producer marker left that would block reclaim.
fn settled(root: &Path) -> bool {
    matches!(
        crate::file_lock::artifact_use::try_artifact_use_reclaimer(root, root).unwrap(),
        crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(_)
    )
}

struct Fixture {
    temp: tempfile::TempDir,
    root: PathBuf,
    run_dir: PathBuf,
    log: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("repo");
    init_repo(&root);
    std::fs::create_dir_all(root.join(".git/info")).unwrap();
    std::fs::write(root.join(".git/info/exclude"), ".aethyme/\nran\n").unwrap();
    let run_dir = base.join("run");
    std::fs::create_dir(&run_dir).unwrap();
    Fixture {
        temp,
        root,
        run_dir,
        log: base.join("gate.log"),
    }
}

/// What a command context borrows, so one test can adjust the context.
struct Parts {
    environment: GateEnvironment,
    database: std::cell::OnceCell<crate::GateBrokerDatabase>,
    labels: crate::gate_debris::GateRunLabels,
    lines: Lines,
}

impl Parts {
    fn new() -> Self {
        Self {
            environment: GateEnvironment::default(),
            database: std::cell::OnceCell::new(),
            labels: crate::gate_debris::GateRunLabels::new("refusal", None, "synthetic"),
            lines: Lines::default(),
        }
    }

    fn context<'a>(&'a self, fixture: &'a Fixture) -> GateCommandContext<'a> {
        command_context(
            &fixture.root,
            &fixture.run_dir,
            &fixture.log,
            &self.environment,
            &self.lines,
            &self.database,
            &self.labels,
        )
    }
}

/// Cancelled from the `from`th time it is asked.
struct CancelledFrom {
    asked: std::sync::atomic::AtomicUsize,
    from: usize,
}

impl GateProgressSink for CancelledFrom {
    fn report(&self, _line: &str) {}

    fn early_verification_cancelled(&self) -> Option<bool> {
        let asked = self
            .asked
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(asked >= self.from)
    }
}

#[test]
fn a_superseded_candidate_is_not_dispatched_before_or_after_setup() {
    for (from, log_exists) in [(0, false), (1, true)] {
        let fixture = fixture();
        let progress = CancelledFrom {
            asked: Default::default(),
            from,
        };
        let parts = Parts::new();
        let mut context = parts.context(&fixture);
        context.progress = &progress;
        let mut guard = marker(&fixture.root);
        let error = run_gate_command("touch ran", context, &mut guard)
            .err()
            .unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
        assert!(error.to_string().contains("superseded"), "{error}");
        assert!(!fixture.root.join("ran").exists());
        assert_eq!(fixture.log.exists(), log_exists);
    }
}

#[test]
fn a_gate_without_headroom_names_its_cache_and_does_not_start() {
    let fixture = fixture();
    let directory = fixture.temp.path().join("cache/unit-build");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("artifact"), [0_u8; 4096]).unwrap();
    let cache = ManagedGateCacheRuntime {
        directory,
        provenance: ManagedGateCacheProvenance {
            key: "unit-build".into(),
            max_bytes: 1024,
            bytes_before: 0,
            bytes_after: None,
            inodes_before: 0,
            inodes_after: None,
            rotated_before_run: false,
            sources_refreshed: 0,
        },
    };
    let parts = Parts::new();
    let mut context = parts.context(&fixture);
    context.available_bytes = Some(0);
    context.managed_cache = Some(&cache);
    let error = run_gate_command(
        "touch ran",
        context,
        &mut GateArtifactUseGuard::without_marker(),
    )
    .err()
    .unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::StorageFull);
    assert!(error.to_string().contains("unit-build"), "{error}");
    assert!(!fixture.root.join("ran").exists());
    assert!(!fixture.log.exists(), "refused before the log is created");
    assert!(cache.directory.join("artifact").exists());
}

#[test]
fn a_command_that_cannot_be_spawned_settles_its_marker() {
    let fixture = fixture();
    let parts = Parts::new();
    let mut guard = marker(&fixture.root);
    let error = run_gate_command("true\0", parts.context(&fixture), &mut guard)
        .err()
        .unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    drop(guard);
    assert!(settled(&fixture.root), "no child exists to protect");
}

#[test]
fn a_database_prepared_twice_refuses_the_command() {
    let fixture = fixture();
    let parts = Parts::new();
    let run = |script: &str| {
        run_gate_command(
            script,
            parts.context(&fixture),
            &mut GateArtifactUseGuard::without_marker(),
        )
    };
    assert_eq!(run("true").unwrap().exit_code, Some(0));
    let error = run("touch ran").err().unwrap();
    assert!(error.to_string().contains("prepared twice"), "{error}");
    assert!(!fixture.root.join("ran").exists());
}

#[test]
fn a_gate_that_cannot_be_tracked_is_killed() {
    let fixture = fixture();
    std::fs::create_dir(fixture.run_dir.join("7-bounded-output.pid")).unwrap();
    let group = std::sync::atomic::AtomicI32::new(0);
    let parts = Parts::new();
    let mut context = parts.context(&fixture);
    context.session_id = Some(7);
    context.command_process_group = Some(&group);
    let result = run_gate_command(
        "sleep 30; touch ran",
        context,
        &mut GateArtifactUseGuard::without_marker(),
    );
    assert!(result.is_err());
    assert!(!fixture.root.join("ran").exists());
    let pid = group.load(std::sync::atomic::Ordering::Acquire);
    assert!(pid > 0);
    // SAFETY: signal zero only probes the reaped child.
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "the child was reaped");
}

#[test]
fn the_command_runs_with_the_sanitized_path() {
    let fixture = fixture();
    let parts = Parts::new();
    let path = std::ffi::OsStr::new("/usr/bin:/bin");
    let mut context = parts.context(&fixture);
    context.subprocess_path = Some(path);
    let outcome = run_gate_command(
        "printf %s \"$PATH\" > ran",
        context,
        &mut GateArtifactUseGuard::without_marker(),
    )
    .unwrap();
    assert_eq!(outcome.exit_code, Some(0));
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("ran")).unwrap(),
        "/usr/bin:/bin"
    );
}

fn exclusive_key(name: &str) -> crate::HostResourceRequirement {
    crate::HostResourceRequirement {
        key: "build".into(),
        resource: crate::HostResourceKind::ExclusiveKey { name: name.into() },
    }
}

/// Take away this process's ownership of every lease in `database`.
fn revoke_leases(database: &Path) {
    let changed = rusqlite::Connection::open(database)
        .unwrap()
        .execute("UPDATE resource_leases SET ownership_token = 'revoked'", [])
        .unwrap();
    assert!(changed > 0, "a lease was held");
}

#[test]
fn a_lease_that_cannot_be_renewed_stops_the_running_gate() {
    let fixture = fixture();
    let database = fixture.temp.path().join("resources.db");
    let mut gate = synthetic_gate("leased", false, "true");
    gate.resources = vec![exclusive_key("renewal")];
    let lines = Lines::default();
    let mut runtime = acquire_gate_resources(
        &gate,
        "synthetic",
        &fixture.root,
        "synthetic",
        "worker",
        &lines,
        None,
        GateStorageLocations::Captured {
            host_resource_db_path: Some(database.clone()),
            host_cache_dir: None,
        },
    )
    .unwrap()
    .unwrap();
    revoke_leases(&database);
    // The last confirmed authority is about to lapse.
    runtime.grant.lease.expires_at = crate::clock::epoch_ms();
    runtime.ttl_seconds = 3;
    let parts = Parts::new();
    let mut context = parts.context(&fixture);
    context.resources = Some(&runtime);
    context.timeout_seconds = Some(60);
    let outcome = run_gate_command(
        "sleep 30; touch ran",
        context,
        &mut GateArtifactUseGuard::without_marker(),
    )
    .unwrap();
    assert!(outcome.resource_error.is_some(), "the lease was lost");
    assert_eq!(outcome.exit_code, None, "stopped by signal");
    assert!(!outcome.timed_out);
    assert!(!fixture.root.join("ran").exists());
}

/// Runs `on_line` for each progress line containing `needle`.
struct On<F: Fn() + Send + Sync> {
    needle: &'static str,
    on_line: F,
    lines: Lines,
}

impl<F: Fn() + Send + Sync> GateProgressSink for On<F> {
    fn report(&self, line: &str) {
        if line.contains(self.needle) {
            (self.on_line)();
        }
        self.lines.report(line);
    }
}

/// Early verification: never cancelled, but not a submission either.
struct Early;

impl GateProgressSink for Early {
    fn report(&self, _line: &str) {}

    fn early_verification_cancelled(&self) -> Option<bool> {
        Some(false)
    }
}

struct Selected<'a> {
    cache: CachePolicy,
    progress: &'a dyn GateProgressSink,
    host: &'a dyn crate::gate_admission::AdmissionHost,
    deadline: Option<Instant>,
    storage: GateStorageLocations,
    handoff: Option<&'a dyn VerificationSlotHandoff>,
}

impl<'a> Selected<'a> {
    fn new(progress: &'a dyn GateProgressSink, host: &'a SequencedAdmissionHost) -> Self {
        Self {
            cache: CachePolicy::Use,
            progress,
            host,
            deadline: None,
            storage: GateStorageLocations::default(),
            handoff: None,
        }
    }

    fn run(
        self,
        fixture: &Fixture,
        store: &mut BrokerStore,
        gate: &Gate,
    ) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
        let checkout = GitRepo::discover(&fixture.root).unwrap();
        let profile = crate::gate_profile::ExecutionProfile::fixture_complete();
        run_selections_with_profile_capture(
            store,
            &fixture.root,
            &checkout,
            vec![Selection {
                gate,
                triggered_by: None,
                owner_paths: Vec::new(),
            }],
            None,
            self.cache,
            GateRuntimeContext {
                fresh_checkout: false,
                slot_handoff: self.handoff,
                progress: self.progress,
                admission_host: self.host,
                deadline: self.deadline,
                comparison_base: None,
                storage: self.storage,
            },
            |_, _| None,
            |_, _, _, _| None,
            |_, _| profile.clone(),
        )
    }
}

fn open_store(fixture: &Fixture) -> BrokerStore {
    BrokerStore::open(&fixture.temp.path().join("broker.db")).unwrap()
}

fn captured(fixture: &Fixture, cache_dir: bool) -> GateStorageLocations {
    GateStorageLocations::Captured {
        host_resource_db_path: Some(fixture.temp.path().join("host/resources.db")),
        host_cache_dir: cache_dir.then(|| fixture.temp.path().join("cache")),
    }
}

fn live_leases(fixture: &Fixture) -> usize {
    crate::HostResourceCoordinator::open(&fixture.temp.path().join("host/resources.db"))
        .unwrap()
        .list(false)
        .unwrap()
        .len()
}

/// The recorded verdict is not a pass and no later run can reuse it.
fn not_reusable(store: &BrokerStore, gate: &Gate, outcome: &GateRunOutcome) {
    assert_ne!(outcome.status, GateStatus::Pass, "{outcome:?}");
    let cached = store
        .cached_gate_result(&gate.name, &outcome.tree_hash)
        .unwrap();
    assert!(cached.is_none(), "{cached:?}");
}

#[test]
fn a_managed_cache_that_cannot_be_prepared_is_an_environment_error() {
    let fixture = fixture();
    let mut store = open_store(&fixture);
    let mut gate = synthetic_gate("cache-less", true, "touch ran");
    gate.managed_cache = Some(ManagedGateCache {
        key: "build".into(),
        max_bytes: 1024,
    });
    let host = SequencedAdmissionHost::new(vec![None]);
    for _ in 0..2 {
        let lines = Lines::default();
        let mut run = Selected::new(&lines, &host);
        run.storage = captured(&fixture, false);
        let outcomes = run.run(&fixture, &mut store, &gate).unwrap();
        let outcome = &outcomes[0];
        assert_eq!(outcome.status, GateStatus::Error);
        assert_eq!(outcome.failure_class, Some(GateFailureClass::Environment));
        assert!(outcome.is_host_fault() && !outcome.cached);
        not_reusable(&store, &gate, outcome);
        let log = std::fs::read_to_string(outcome.log_path.as_ref().unwrap()).unwrap();
        assert!(log.contains("managed cache preparation failed"), "{log}");
        assert!(!fixture.root.join("ran").exists());
        assert_eq!(live_leases(&fixture), 0, "the lease was released");
    }
}

#[test]
fn an_allowance_used_up_before_dispatch_runs_nothing() {
    let fixture = fixture();
    let mut store = open_store(&fixture);
    let mut gate = synthetic_gate("late", false, "touch ran");
    gate.resources = vec![exclusive_key("late")];
    let host = SequencedAdmissionHost::new(vec![None]);
    let lines = Lines::default();
    let mut run = Selected::new(&lines, &host);
    run.storage = captured(&fixture, true);
    // Less than one whole second left: no time to give the command.
    run.deadline = Some(Instant::now() + Duration::from_millis(999));
    let outcomes = run.run(&fixture, &mut store, &gate).unwrap();
    not_reusable(&store, &gate, &outcomes[0]);
    let log = std::fs::read_to_string(outcomes[0].log_path.as_ref().unwrap()).unwrap();
    assert!(
        log.contains("allowance exhausted") || log.contains("deadline"),
        "{log}"
    );
    assert!(!fixture.root.join("ran").exists());
    assert_eq!(live_leases(&fixture), 0);
}

#[test]
fn a_gate_whose_lease_cannot_be_released_is_not_a_pass() {
    // The second command cannot even be spawned: the release failure is
    // still what the verdict carries.
    for script in ["true", "true\0"] {
        let fixture = fixture();
        let mut store = open_store(&fixture);
        let mut gate = synthetic_gate("unreleased", true, script);
        gate.resources = vec![exclusive_key("unreleased")];
        let database = fixture.temp.path().join("host/resources.db");
        let progress = On {
            needle: "started",
            on_line: || revoke_leases(&database),
            lines: Lines::default(),
        };
        let host = SequencedAdmissionHost::new(vec![None]);
        let mut run = Selected::new(&progress, &host);
        run.storage = captured(&fixture, true);
        let outcomes = run.run(&fixture, &mut store, &gate).unwrap();
        assert_eq!(outcomes[0].status, GateStatus::Error, "{outcomes:?}");
        assert!(outcomes[0].is_host_fault(), "{outcomes:?}");
        not_reusable(&store, &gate, &outcomes[0]);
    }
}

#[test]
fn a_repeated_uncached_timeout_becomes_a_verdict_on_the_change() {
    let fixture = fixture();
    let mut store = open_store(&fixture);
    let mut gate = synthetic_gate("hangs", false, "sleep 30");
    gate.timeout_seconds = Some(1);
    let host = SequencedAdmissionHost::new(vec![None]);
    let mut run = || {
        let lines = Lines::default();
        Selected::new(&lines, &host)
            .run(&fixture, &mut store, &gate)
            .unwrap()
            .remove(0)
    };
    let first = run();
    let second = run();
    assert!(first.is_host_fault(), "{first:?}");
    assert!(!second.is_host_fault(), "{second:?}");
    assert_ne!(second.status, GateStatus::Pass);
    let log = std::fs::read_to_string(second.log_path.unwrap()).unwrap();
    assert!(log.contains("also timed out on an earlier run"), "{log}");
}

fn producer_claim(fixture: &Fixture, gate: &Gate) -> crate::file_lock::ExclusiveFileLock {
    let tree = GitRepo::discover(&fixture.root)
        .unwrap()
        .working_tree_hash()
        .unwrap();
    let profile = crate::gate_profile::ExecutionProfile::fixture_complete();
    let shard = gate_verdict_shard(gate, &tree, profile.digest().unwrap());
    crate::file_lock::ExclusiveFileLock::try_acquire(
        crate::file_lock::open_gate_verdict_lock(&fixture.root, shard).unwrap(),
    )
    .unwrap()
    .unwrap()
}

#[test]
fn inputs_that_change_while_waiting_for_a_shared_verdict_are_refused() {
    let fixture = fixture();
    let mut store = open_store(&fixture);
    let gate = synthetic_gate("shared", true, "touch ran");
    let claim = std::sync::Mutex::new(Some(producer_claim(&fixture, &gate)));
    let progress = On {
        needle: "Waiting for an in-flight gate verdict",
        on_line: || {
            std::fs::write(fixture.root.join("file.txt"), "edited meanwhile\n").unwrap();
            drop(claim.lock().unwrap().take());
        },
        lines: Lines::default(),
    };
    let host = SequencedAdmissionHost::new(vec![None]);
    let error = Selected::new(&progress, &host)
        .run(&fixture, &mut store, &gate)
        .unwrap_err();
    assert!(error.to_string().contains("gate inputs changed"), "{error}");
    assert!(!fixture.root.join("ran").exists());
}

#[test]
fn an_expired_wait_for_a_shared_verdict_is_not_a_verdict() {
    let fixture = fixture();
    let mut store = open_store(&fixture);
    let gate = synthetic_gate("shared", true, "touch ran");
    let _claim = producer_claim(&fixture, &gate);
    let host = SequencedAdmissionHost::new(vec![None]);
    let lines = Lines::default();
    let mut run = Selected::new(&lines, &host);
    run.deadline = Some(Instant::now() + Duration::from_secs(3));
    let outcomes = run.run(&fixture, &mut store, &gate).unwrap();
    assert_eq!(
        outcomes[0].failure_class,
        Some(GateFailureClass::ResourceContention)
    );
    not_reusable(&store, &gate, &outcomes[0]);
    assert!(!fixture.root.join("ran").exists());

    // Early verification does not wait at all, and reports nothing.
    let early = Selected::new(&Early, &host)
        .run(&fixture, &mut store, &gate)
        .unwrap();
    assert!(early.is_empty(), "{early:?}");
    assert!(!fixture.root.join("ran").exists());
}

#[test]
fn early_verification_yields_no_outcome_instead_of_waiting() {
    let fixture = fixture();
    let mut store = open_store(&fixture);
    let calm = SequencedAdmissionHost::new(vec![None]);

    // No reusable profile for an uncached gate.
    let uncached = synthetic_gate("early", false, "touch ran");
    let outcomes = Selected::new(&Early, &calm)
        .run(&fixture, &mut store, &uncached)
        .unwrap();
    assert!(outcomes.is_empty(), "{outcomes:?}");

    let gate = synthetic_gate("early", true, "touch ran");
    let mut passed = Selected::new(&Early, &calm);
    passed.deadline = Some(Instant::now());
    let error = passed.run(&fixture, &mut store, &gate).unwrap_err();
    assert!(error.to_string().contains("deadline exhausted"), "{error}");

    // Its owner lock is held.
    let held = hold_gate_owner_lock_for_tests(&fixture.root, "early", "other", None);
    let mut run = Selected::new(&Early, &calm);
    run.deadline = Some(Instant::now() + Duration::from_secs(3));
    let outcomes = run.run(&fixture, &mut store, &gate).unwrap();
    assert!(outcomes.is_empty(), "{outcomes:?}");
    drop(held);

    // The host stays loaded.
    let loaded = SequencedAdmissionHost::new(vec![Some(crate::gate_admission::LoadSample {
        load_1m: 90.0,
        cpus: 10,
    })]);
    let mut heavy = synthetic_gate("early", true, "touch ran");
    heavy.max_load_per_cpu = Some(1.0);
    heavy.resource_wait_seconds = 1;
    let outcomes = Selected::new(&Early, &loaded)
        .run(&fixture, &mut store, &heavy)
        .unwrap();
    assert!(outcomes.is_empty(), "{outcomes:?}");
    assert!(!fixture.root.join("ran").exists());
    let tree = GitRepo::discover(&fixture.root)
        .unwrap()
        .working_tree_hash()
        .unwrap();
    assert!(store.cached_gate_result("early", &tree).unwrap().is_none());
}

/// Gives a slot back and then does `reacquire` when asked for one again.
struct Handoff<F: Fn() -> Result<Option<GitRepo>, crate::broker::BrokerOpError>>(F);

impl<F: Fn() -> Result<Option<GitRepo>, crate::broker::BrokerOpError>> VerificationSlotHandoff
    for Handoff<F>
{
    fn release(&self, _store: &BrokerStore) {}

    fn reacquire(
        &self,
        _keepalive: &mut dyn FnMut(),
    ) -> Result<Option<GitRepo>, crate::broker::BrokerOpError> {
        (self.0)()
    }
}

/// Run a gate that gives its slot back for host load.
fn yielded(
    fixture: &Fixture,
    handoff: &dyn VerificationSlotHandoff,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError> {
    let mut store = open_store(fixture);
    let mut gate = synthetic_gate("yields", false, "touch ran");
    gate.max_load_per_cpu = Some(1.0);
    gate.resource_wait_seconds = 60;
    gate.resources = vec![exclusive_key("yields")];
    let host = loaded_then_calm_host();
    let lines = Lines::default();
    let mut run = Selected::new(&lines, &host);
    run.cache = CachePolicy::Bypass;
    run.storage = captured(fixture, true);
    run.handoff = Some(handoff);
    let result = run.run(fixture, &mut store, &gate);
    if let Ok(outcomes) = &result {
        for outcome in outcomes {
            not_reusable(&store, &gate, outcome);
        }
    }
    result
}

#[test]
fn a_slot_that_cannot_be_retaken_releases_the_gates_resources() {
    let fixture = fixture();
    let handoff = Handoff(|| {
        Err(crate::BrokerError::Io {
            path: fixture.root.clone(),
            source: std::io::Error::other("injected slot failure"),
        }
        .into())
    });
    let error = yielded(&fixture, &handoff).unwrap_err();
    assert!(
        error.to_string().contains("injected slot failure"),
        "{error}"
    );
    assert_eq!(live_leases(&fixture), 0);
    assert!(!fixture.root.join("ran").exists());
}

#[test]
fn a_retaken_checkout_that_cannot_be_hashed_is_refused() {
    let fixture = fixture();
    let handoff = Handoff(|| {
        // A checkout that is gone by the time it is read.
        let gone = fixture.temp.path().join("gone");
        init_repo(&gone);
        let checkout = GitRepo::discover(&gone)?;
        std::fs::remove_dir_all(&gone).unwrap();
        Ok(Some(checkout))
    });
    let error = yielded(&fixture, &handoff).unwrap_err();
    assert!(
        error.to_string().contains("its tree could not be hashed"),
        "{error}"
    );
    assert_eq!(live_leases(&fixture), 0);
    assert!(!fixture.root.join("ran").exists());
}

#[test]
fn a_lease_lost_while_waiting_for_a_slot_defers_the_gate() {
    let fixture = fixture();
    let database = fixture.temp.path().join("host/resources.db");
    let handoff = Handoff(|| {
        revoke_leases(&database);
        Ok(Some(GitRepo::discover(&fixture.root)?))
    });
    let outcomes = yielded(&fixture, &handoff).unwrap();
    assert_eq!(
        outcomes[0].failure_class,
        Some(GateFailureClass::ResourceContention)
    );
    let log = std::fs::read_to_string(outcomes[0].log_path.as_ref().unwrap()).unwrap();
    assert!(log.contains("lapsed while waiting"), "{log}");
    assert!(!fixture.root.join("ran").exists());
}

/// Run `test` again in a child process of its own, for limits that would
/// otherwise reach every test sharing this one.
fn ran_in_a_child(test: &str) -> bool {
    const CHILD: &str = "AETHYME_GATE_LOG_LIMIT_CHILD";
    if std::env::var_os(CHILD).is_some() {
        return false;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "stdout={stdout}\nstderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

/// Refuse this process's writes past `bytes` in any file, then lift the limit.
fn with_file_size_limit<T>(bytes: libc::rlim_t, run: impl FnOnce() -> T) -> T {
    let mut before = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both calls take a valid pointer to one rlimit, and ignoring
    // SIGXFSZ makes an over-limit write fail instead of killing the process.
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        assert_eq!(libc::getrlimit(libc::RLIMIT_FSIZE, &raw mut before), 0);
        let limited = libc::rlimit {
            rlim_cur: bytes,
            rlim_max: before.rlim_max,
        };
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &raw const limited), 0);
    }
    let result = run();
    // SAFETY: restores the limit read above.
    unsafe {
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &raw const before), 0);
    }
    result
}

/// The command succeeds, but the broker cannot keep the whole of its output:
/// the run reports an incomplete capture and is neither a pass nor reusable.
#[test]
fn a_gate_whose_log_cannot_be_stored_is_an_incomplete_capture_and_not_a_pass() {
    if ran_in_a_child(
        "gates::tests::run_refusals::a_gate_whose_log_cannot_be_stored_is_an_incomplete_capture_and_not_a_pass",
    ) {
        return;
    }
    let fixture = fixture();
    let parts = Parts::new();
    let outcome = with_file_size_limit(1024 * 1024, || {
        run_gate_command(
            "head -c 3000000 /dev/zero",
            parts.context(&fixture),
            &mut GateArtifactUseGuard::without_marker(),
        )
    })
    .unwrap();

    assert_eq!(outcome.exit_code, Some(0));
    assert_eq!(
        outcome.capture_error.as_deref(),
        Some("gate output log could not be stored completely")
    );
    let (status, _, _) = classify_gate_result("head", &fixture.log, Ok(outcome));
    assert_eq!(status, GateStatus::Error);
    assert_eq!(cached_failure_class(status), None);
}
