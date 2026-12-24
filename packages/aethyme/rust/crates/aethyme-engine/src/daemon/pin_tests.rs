//! What the runtime pin, update lock and bundle verification refuse.

use std::os::unix::fs::{PermissionsExt, symlink};

use super::*;

const BUNDLE: &str = "v1.0.0-0123456789ab";
const IDENTITY: &str = "1.0.0 (build_revision=r build_commit=c)";

struct Install {
    _temp: tempfile::TempDir,
    root: PathBuf,
    managed: PathBuf,
    bundle: PathBuf,
}

fn mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    mode(path, 0o755);
}

fn banner(program: &str) -> String {
    format!("echo '{program} {IDENTITY} build_date=d'")
}

fn install() -> Install {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let managed = root.join(".aethyme-managed");
    let bundle = managed.join("versions").join(BUNDLE);
    fs::create_dir_all(&bundle).unwrap();
    script(&bundle.join("aethyme"), &banner("aethyme"));
    script(
        &bundle.join("aethyme-engine-cli"),
        &banner("aethyme-engine-cli"),
    );
    Install {
        _temp: temp,
        root,
        managed,
        bundle,
    }
}

fn verify(
    install: &Install,
    budget: &mut RuntimeValidationBudget,
) -> Result<Option<RuntimeBundlePaths>, String> {
    validate_runtime_bundle_pair(&install.managed, BUNDLE, IDENTITY, budget)
}

fn refusal(install: &Install) -> String {
    let mut budget = RuntimeValidationBudget::new(Duration::from_secs(10), 1 << 20);
    verify(install, &mut budget).unwrap_err()
}

#[test]
fn a_verified_pair_reports_its_paths_digests_and_charges_the_budget() {
    let i = install();
    let engine = i.bundle.join("aethyme-engine-cli");
    let router = i.bundle.join("aethyme");
    let bytes = fs::metadata(&engine).unwrap().len() + fs::metadata(&router).unwrap().len();
    let mut budget = RuntimeValidationBudget::new(Duration::from_secs(10), bytes);
    let pair = verify(&i, &mut budget).unwrap().unwrap();
    assert_eq!(pair.managed_root(), i.managed);
    assert_eq!(pair.directory(), i.bundle);
    assert_eq!(pair.router_path(), router);
    let digest = |path: &Path| format!("{:x}", Sha256::digest(fs::read(path).unwrap()));
    assert_eq!(pair.router_sha256(), digest(&router));
    assert_eq!(pair.engine_sha256(), digest(&engine));
    assert_eq!(budget.remaining_binary_bytes(), 0);
    assert_eq!(
        verify(&i, &mut budget).unwrap_err(),
        "managed runtime validation exceeded its byte budget"
    );
    assert!(budget.charge_binary_bytes(1).is_err());

    let capped = RuntimeValidationBudget::new(Duration::MAX, u64::MAX);
    assert_eq!(
        capped.remaining_binary_bytes(),
        MAX_RUNTIME_VALIDATION_BYTES
    );
    assert!(capped.remaining_time().unwrap() <= MAX_RUNTIME_VALIDATION_TIME);
}

#[test]
fn a_binary_that_answers_another_identity_is_a_mismatch() {
    for (name, body) in [
        ("aethyme", banner("other")),
        ("aethyme-engine-cli", banner("other")),
        ("aethyme", format!("{}; exit 1", banner("aethyme"))),
        ("aethyme", "true".to_string()),
    ] {
        let i = install();
        script(&i.bundle.join(name), &body);
        let mut budget = RuntimeValidationBudget::new(Duration::from_secs(10), 1 << 20);
        assert_eq!(verify(&i, &mut budget).unwrap(), None, "{name}: {body}");
    }
}

#[test]
fn an_unbounded_or_multiline_identity_is_refused() {
    let i = install();
    let long = "x".repeat(513);
    for identity in ["", "a\nb", "a\tb", long.as_str()] {
        let mut budget = RuntimeValidationBudget::new(Duration::from_secs(10), 1 << 20);
        assert_eq!(
            validate_runtime_bundle_pair(&i.managed, BUNDLE, identity, &mut budget).unwrap_err(),
            "managed runtime build identity is invalid or unbounded"
        );
    }
    for name in ["1.0.0", "v/..", &format!("v{long}")] {
        let mut budget = RuntimeValidationBudget::new(Duration::from_secs(10), 1 << 20);
        assert_eq!(
            validate_runtime_bundle_pair(&i.managed, name, IDENTITY, &mut budget).unwrap_err(),
            "runtime bundle name is not a bounded safe component"
        );
    }
}

#[test]
fn directories_and_binaries_others_could_change_are_refused() {
    let not_private = "managed runtime directory is not a private real directory";
    for relative in ["", "versions", "versions/v1.0.0-0123456789ab"] {
        let i = install();
        mode(&i.managed.join(relative), 0o777);
        assert!(refusal(&i).starts_with(not_private), "{relative}");
    }
    let i = install();
    fs::remove_dir_all(i.managed.join("versions")).unwrap();
    assert!(refusal(&i).starts_with("inspect managed runtime directory "));

    let unprotected = "managed runtime executable is not a protected unique file";
    type Damage = fn(&Install, &Path);
    let damages: [Damage; 4] = [
        |_, path| mode(path, 0o777),
        |_, path| mode(path, 0o644),
        |i, path| fs::hard_link(path, i.root.join("second-name")).unwrap(),
        |i, path| {
            let moved = i.root.join("moved");
            fs::rename(path, &moved).unwrap();
            symlink(&moved, path).unwrap();
        },
    ];
    for name in ["aethyme", "aethyme-engine-cli"] {
        for damage in damages {
            let i = install();
            damage(&i, &i.bundle.join(name));
            assert!(refusal(&i).starts_with(unprotected), "{name}");
        }
        let i = install();
        let file = OpenOptions::new()
            .write(true)
            .open(i.bundle.join(name))
            .unwrap();
        // Sparse: the length alone must be enough to refuse it.
        file.set_len(MAX_RUNTIME_BINARY_BYTES + 1).unwrap();
        assert_eq!(
            refusal(&i),
            "managed runtime binary exceeds the identity budget"
        );
    }
}

#[test]
fn a_bundle_that_changes_while_it_is_verified_is_refused() {
    let i = install();
    script(
        &i.bundle.join("aethyme"),
        &format!("echo '# grown' >> \"$0\"\n{}", banner("aethyme")),
    );
    assert_eq!(
        refusal(&i),
        "managed runtime pair changed during version verification"
    );

    let i = install();
    script(
        &i.bundle.join("aethyme-engine-cli"),
        &format!(
            "chmod 700 \"$(dirname \"$0\")\"\n{}",
            banner("aethyme-engine-cli")
        ),
    );
    mode(&i.bundle, 0o755);
    assert_eq!(
        refusal(&i),
        "managed runtime directory chain changed during verification"
    );
}

#[test]
fn hashing_refuses_a_file_that_is_not_the_one_inspected() {
    let i = install();
    let router = i.bundle.join("aethyme");
    let budget = RuntimeValidationBudget::new(Duration::from_secs(10), 1 << 20);
    let identity = runtime_executable_identity(&router).unwrap();
    let engine = i.bundle.join("aethyme-engine-cli");
    assert_eq!(
        runtime_binary_digest(&engine, identity, &budget).unwrap_err(),
        "managed runtime executable changed or exceeds the hash budget"
    );
    let absent = i.bundle.join("absent");
    assert!(
        runtime_binary_digest(&absent, identity, &budget)
            .unwrap_err()
            .starts_with("open managed runtime binary ")
    );
    let spent = RuntimeValidationBudget::new(Duration::ZERO, 1 << 20);
    let timeout = "managed runtime validation exceeded its time budget";
    assert_eq!(
        runtime_binary_digest(&router, identity, &spent).unwrap_err(),
        timeout
    );
    assert_eq!(
        probe_version_banner(&router, "aethyme", IDENTITY, &spent).unwrap_err(),
        timeout
    );
}

#[test]
fn the_version_probe_is_bounded_in_output_and_time() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("probe");
    let error = |limit: u64| {
        bounded_version_output(&path, Duration::from_millis(limit))
            .err()
            .unwrap()
    };
    assert!(error(1000).starts_with(&format!("run {} --version: ", path.display())));
    script(&path, "head -c 5000 /dev/zero");
    assert_eq!(
        error(10_000),
        "managed runtime version probe exceeded its output budget"
    );
    // It never ends on its own, so only the budget can end the probe.
    script(&path, "exec sleep 60");
    assert_eq!(
        error(100),
        "managed runtime version probe exceeded its time budget"
    );
}

#[test]
fn only_the_engine_inside_a_versions_bundle_is_managed() {
    let locate = |original: &str, resolved: &str| {
        managed_bundle_location(Path::new(original), Path::new(resolved))
    };
    let good = "/i/.aethyme-managed/versions/v1/aethyme-engine-cli";
    assert_eq!(
        locate("/i/engine", good).unwrap(),
        Some((PathBuf::from("/i/.aethyme-managed"), "v1".to_string()))
    );
    for unmanaged in ["/", "engine", "/usr/bin/engine", "/usr/engine"] {
        assert_eq!(locate(unmanaged, unmanaged).unwrap(), None, "{unmanaged}");
    }
    let via = "/i/.aethyme-managed/x";
    for (resolved, error) in [
        ("/", "has no containing bundle"),
        ("engine", "has no versions directory"),
        ("/i/current/engine", "is not in an immutable version bundle"),
        (
            "/i/versions/v1/aethyme-engine-cli",
            "is not a recognized runtime bundle",
        ),
        (
            "/i/.aethyme-managed/versions/v1/aethyme",
            "is not a recognized runtime bundle",
        ),
        (
            "/i/.aethyme-managed/versions/next/aethyme-engine-cli",
            "not a bounded safe component",
        ),
    ] {
        let refused = locate(via, resolved).unwrap_err();
        assert!(refused.contains(error), "{resolved}: {refused}");
    }
}

#[test]
fn an_install_receipt_marks_a_directory_as_managed() {
    let temp = tempfile::tempdir().unwrap();
    let engine = temp.path().join("aethyme-engine-cli");
    assert!(!path_is_managed_install(&engine));
    assert!(
        RuntimeBundlePin::for_executable(&engine, IDENTITY)
            .unwrap()
            .is_none()
    );
    fs::write(temp.path().join("install-receipt.json"), b"{}").unwrap();
    assert!(path_is_managed_install(&engine));
    assert!(
        RuntimeBundlePin::for_executable(&engine, IDENTITY)
            .unwrap_err()
            .starts_with("resolve managed engine executable ")
    );
    // This test binary is not an installed engine.
    assert!(
        RuntimeBundlePin::for_current_executable(IDENTITY)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_managed_engine_of_another_build_is_not_pinned() {
    let i = install();
    let engine = i.bundle.join("aethyme-engine-cli");
    let error = RuntimeBundlePin::for_executable(&engine, "2.0.0 other").unwrap_err();
    assert!(error.starts_with("managed engine bundle does not match its running build identity"));
    assert!(!i.managed.join(RUNTIME_PIN_DIRECTORY).exists());
}

/// Waits out the fixed ten second budget for an updater to finish.
#[test]
fn resolution_gives_up_while_an_updater_holds_the_lock() {
    let i = install();
    let _updater = RuntimeUpdateLock::try_exclusive(&i.managed)
        .unwrap()
        .unwrap();
    let engine = i.bundle.join("aethyme-engine-cli");
    let error = RuntimeBundlePin::for_executable(&engine, IDENTITY).unwrap_err();
    assert!(error.starts_with("managed runtime update is still in progress at "));
    assert!(error.contains(RUNTIME_UPDATE_LOCK_FILENAME));
}

#[test]
fn an_update_lock_must_be_a_private_single_file_under_a_managed_root() {
    let protected = "managed runtime update lock is not a protected unique file";
    let lock = |i: &Install| {
        RuntimeUpdateLock::try_exclusive(&i.managed)
            .err()
            .map(|error| error.to_string())
    };
    let i = install();
    assert!(
        RuntimeUpdateLock::try_shared(&i.root).is_err(),
        "not a managed root"
    );
    assert!(!i.root.join(RUNTIME_UPDATE_LOCK_FILENAME).exists());

    let path = i.managed.join(RUNTIME_UPDATE_LOCK_FILENAME);
    fs::write(&path, b"").unwrap();
    mode(&path, 0o644);
    assert_eq!(lock(&i).as_deref(), Some(protected));
    mode(&path, 0o600);
    assert_eq!(lock(&i), None);
    fs::hard_link(&path, i.root.join("second-name")).unwrap();
    assert_eq!(lock(&i).as_deref(), Some(protected));

    fs::remove_file(&path).unwrap();
    symlink(i.root.join("second-name"), &path).unwrap();
    assert!(lock(&i).is_some(), "a symlink is not followed");

    mode(&i.managed, 0o777);
    assert_eq!(
        acquire_shared_update_lock(&i.managed).unwrap_err(),
        "acquire managed runtime shared update lock: managed runtime root is not a private real directory"
    );
}

fn kind(error: std::io::Result<RuntimeBundlePinAttempt>) -> std::io::ErrorKind {
    error.unwrap_err().kind()
}

#[test]
fn a_pin_must_live_in_a_private_directory_as_a_private_file() {
    let exclusive = |i: &Install| RuntimeBundlePin::try_acquire_exclusive(&i.managed, BUNDLE);
    let i = install();
    assert!(matches!(
        exclusive(&i),
        Ok(RuntimeBundlePinAttempt::Missing)
    ));
    let directory = i.managed.join(RUNTIME_PIN_DIRECTORY);
    fs::create_dir(&directory).unwrap();
    mode(&directory, 0o700);
    assert!(matches!(
        exclusive(&i),
        Ok(RuntimeBundlePinAttempt::Missing)
    ));

    mode(&directory, 0o777);
    assert_eq!(kind(exclusive(&i)), std::io::ErrorKind::InvalidInput);
    fs::remove_dir(&directory).unwrap();
    fs::write(&directory, b"").unwrap();
    assert!(exclusive(&i).is_err());
    assert!(RuntimeBundlePin::acquire_shared(&i.managed, BUNDLE).is_err());
    fs::remove_file(&directory).unwrap();

    fs::create_dir(&directory).unwrap();
    mode(&directory, 0o700);
    let elsewhere = i.root.join("elsewhere");
    fs::write(&elsewhere, b"keep").unwrap();
    symlink(&elsewhere, directory.join(format!("{BUNDLE}.lock"))).unwrap();
    assert!(exclusive(&i).is_err());
    assert!(RuntimeBundlePin::acquire_shared(&i.managed, BUNDLE).is_err());
    assert_eq!(fs::read(&elsewhere).unwrap(), b"keep");
}

#[test]
fn a_descriptor_is_a_pin_only_for_its_own_protected_path() {
    let i = install();
    let pin = RuntimeBundlePin::acquire_shared(&i.managed, BUNDLE).unwrap();
    assert_eq!(pin.managed_root(), i.managed);
    assert_eq!(pin.bundle_name(), BUNDLE);
    let check = |path: &Path| {
        validate_open_runtime_pin_file(pin.file().try_clone().unwrap(), path)
            .err()
            .map(|error| error.to_string())
    };
    assert_eq!(check(pin.pin_path()), None);
    let other = i.root.join("other");
    fs::write(&other, b"").unwrap();
    assert_eq!(
        check(&other).as_deref(),
        Some("runtime pin is not a protected unique file")
    );

    let open = |path: &Path| {
        let file = File::create(path).unwrap();
        mode(path, 0o600);
        validate_open_runtime_pin_file(file, path)
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        open(&i.bundle.join("v1.lock")),
        "managed runtime root is not a private real directory"
    );
    let stray = i.managed.join("stray");
    fs::create_dir(&stray).unwrap();
    assert_eq!(
        open(&stray.join("v1.lock")),
        "runtime pin path is outside the managed pin directory"
    );
    let pins = i.managed.join(RUNTIME_PIN_DIRECTORY);
    assert_eq!(open(&pins.join("v1.txt")), "invalid pin filename");
}

#[test]
fn a_pin_file_is_removed_only_while_it_is_still_the_locked_file() {
    let i = install();
    drop(RuntimeBundlePin::acquire_shared(&i.managed, BUNDLE).unwrap());
    let claim = || match RuntimeBundlePin::try_acquire_exclusive(&i.managed, BUNDLE).unwrap() {
        RuntimeBundlePinAttempt::Acquired(pin) => pin,
        other => panic!("{other:?}"),
    };
    let pin = claim();
    let path = pin.pin_path().to_path_buf();
    // The locked file stays linked elsewhere, so only its identity tells the
    // two apart.
    fs::rename(&path, i.root.join("moved-pin")).unwrap();
    fs::write(&path, b"someone else's").unwrap();
    assert_eq!(
        pin.remove_pin_file().unwrap_err().to_string(),
        "runtime pin path changed before removal"
    );
    assert_eq!(fs::read(&path).unwrap(), b"someone else's");
    drop(pin);

    mode(&path, 0o600);
    let pin = claim();
    pin.remove_pin_file().unwrap();
    assert!(!path.exists());
    assert!(pin.remove_pin_file().is_err());
}

#[test]
fn close_on_exec_is_set_and_cleared_on_a_live_descriptor() {
    let temp = tempfile::tempfile().unwrap();
    let flag = || {
        // SAFETY: `F_GETFD` reads the flags of a descriptor this test holds.
        unsafe { libc::fcntl(temp.as_raw_fd(), libc::F_GETFD) & libc::FD_CLOEXEC }
    };
    set_close_on_exec(temp.as_raw_fd(), false).unwrap();
    assert_eq!(flag(), 0);
    set_close_on_exec(temp.as_raw_fd(), true).unwrap();
    assert_eq!(flag(), libc::FD_CLOEXEC);
    assert_eq!(
        set_close_on_exec(-1, true).unwrap_err().raw_os_error(),
        Some(libc::EBADF)
    );
}

const INHERIT_ENV: &str = "AETHYME_TEST_INHERITED_PIN_CASE";
const INHERIT_TEST: &str = "daemon::pin_tests::inherited_pin_child_process";

/// Not a test of its own: a process that was handed a pin, or claims to be.
#[test]
fn inherited_pin_child_process() {
    if std::env::var_os(INHERIT_ENV).is_none() {
        return;
    }
    match RuntimeBundlePin::take_inherited_from_environment() {
        Ok(None) => eprintln!("outcome: none"),
        Ok(Some(_)) => eprintln!("outcome: pinned"),
        Err(error) => eprintln!("outcome: {error}"),
    }
}

fn inherit(program: &Path, stdin: Stdio, env: &[(&str, &std::ffi::OsStr)]) -> String {
    let mut command = Command::new(program);
    command
        .args(["--exact", INHERIT_TEST, "--nocapture", "--test-threads=1"])
        .env(INHERIT_ENV, "1")
        .env_remove(RUNTIME_PIN_STDIN_ENV)
        .env_remove(RUNTIME_PIN_PATH_ENV)
        .envs(env.iter().copied())
        .stdin(stdin);
    let output = command.output().unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let line = stderr
        .lines()
        .find_map(|line| line.strip_prefix("outcome: "));
    line.unwrap_or_else(|| panic!("no outcome: {stderr}"))
        .to_string()
}

#[test]
fn an_inherited_pin_is_accepted_only_with_a_marker_a_path_and_the_right_bundle() {
    let i = install();
    let pin = RuntimeBundlePin::acquire_shared(&i.managed, BUNDLE).unwrap();
    let me = std::env::current_exe().unwrap();
    let path = pin.pin_path().as_os_str();
    let one = std::ffi::OsStr::new("1");
    let two = std::ffi::OsStr::new("2");
    let held = || Stdio::from(pin.file().try_clone().unwrap());

    assert_eq!(inherit(&me, Stdio::null(), &[]), "none");
    for marker in [
        vec![(RUNTIME_PIN_STDIN_ENV, two)],
        vec![(RUNTIME_PIN_PATH_ENV, path)],
    ] {
        assert_eq!(
            inherit(&me, held(), &marker),
            "inherited runtime pin marker is invalid"
        );
    }
    assert_eq!(
        inherit(&me, held(), &[(RUNTIME_PIN_STDIN_ENV, one)]),
        "inherited runtime pin path is missing"
    );
    let marked = [(RUNTIME_PIN_STDIN_ENV, one), (RUNTIME_PIN_PATH_ENV, path)];
    assert!(
        inherit(&me, Stdio::null(), &marked)
            .starts_with("validate inherited runtime pin: runtime pin is not")
    );
    assert_eq!(
        inherit(&me, held(), &marked),
        "inherited runtime pin does not name the running engine bundle"
    );
    // Run from inside the bundle, but the router beside it is another build.
    let engine = i.bundle.join("aethyme-engine-cli");
    fs::remove_file(&engine).unwrap();
    fs::copy(&me, &engine).unwrap();
    mode(&engine, 0o755);
    // A test binary built with full debug information is over the size limit.
    let expected = if fs::metadata(&engine).unwrap().len() > MAX_RUNTIME_BINARY_BYTES {
        "managed runtime binary exceeds the identity budget"
    } else {
        "inherited runtime pin bundle does not match the running engine build"
    };
    assert_eq!(inherit(&engine, held(), &marked), expected);
}
